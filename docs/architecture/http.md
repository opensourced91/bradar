# Architecture: HTTP

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## HTTP routes and the session model

### Endpoints

Every response passes three layers first (outermost first): `security_headers` → `guard_host` →
`guard_origin` → (session routes) `require_session` → handler
([details](#middleware-headers-and-guards)). **Session** = the request presents **both** the
session cookie `bt_session_<port>` and the page key in the `X-BT-Key` header (the event stream:
`?k=`), each matching the current session; without them a data route answers **401** — before
its body is read (D44, [Session model](#session-model)).
**Origin** = a non-GET/HEAD request needs an exact loopback `Origin` (else **403**). **KDF** =
takes the single scrypt slot (**429** if busy; a wrong passphrase holds it 1 s more).
**Activity** = resets the idle timer (D28). Body limits are axum's default (2 MiB) unless
stated; `/setup` and `/config` take at most 256 KiB, `/unlock` and `/passphrase` 16 KiB.
`main` gives the loopback listener to `server::serve`: at most 64 accepted connections, 10 s to
read request headers and 30 s without progress between request-body frames. A per-connection
accept error is skipped; any other accept error is logged by `ErrorKind` and retried after 1 s,
without returning from the server. The event stream has no response deadline; its heartbeats
continue for the life of the session.

The **Errors** column lists each route's own outcomes. Besides them, a DB read, a blocking-pool
job or a task that fails answers **500** with the error's text (`server/blocking.rs`: `read_db`,
`run_blocking`, `off_runtime` → `AppError::internal`).

| Method | Path | Gate | Body (limit) | Success | Errors | Activity |
|---|---|---|---|---|---|---|
| GET | `/` | — | — | 200 HTML: `index.html` (the session cookie), else `unlock.html` (a vault exists), else `setup.html` | — | — |
| GET | `/unlock` | — | — | 200 HTML: `unlock.html` (a vault exists), else `setup.html` | — | — |
| GET | `/app.js` `/app.css` `/setup.js` `/unlock.js` `/auth.css` `/icon.svg` | — | — | 200, exact `Content-Type` | — | — |
| POST | `/setup` | Origin · KDF | JSON config + passphrase (256 KiB) | 200 `{key}` + cookie | 400 · 409 vault exists (before parsing) or orphan `history.db` · 413 · 429 · 500 | yes |
| POST | `/unlock` | Origin · KDF | form `passphrase` (sent by `fetch`, 16 KiB) | 200 `{key}` + cookie | 401 (after 1 s) · 409 · 429 · 500 | yes |
| POST | `/logout` | Origin · session (checked in the handler) | — | 303 → `/` | (no session: 303 → `/`, nothing changes) | — |
| GET | `/api/config` | session | — | 200 config + per wallet `id`, `kind`, `multisig`, `first_address` + `revision` | 401 | — |
| POST | `/api/wallet-id` | Origin · session | JSON `{descriptor}` (16 KiB) | 200 `{id}` | 400 not a descriptor · 401 · 413 | — |
| POST | `/config` | Origin · session · passphrase · KDF | JSON config + passphrase + `revision` (256 KiB) | 200 | 400 · 401 · 403 (after 1 s) · 409 old-format vault or settings changed meanwhile (stale/missing revision or another save) · 413 · 429 · 500 | yes |
| POST | `/passphrase` | Origin · session · current passphrase · KDF | JSON `{current, new}` (16 KiB) | 200 | 400 · 401 · 403 (after 1 s) · 409 old-format vault · 413 · 429 · 500 | yes |
| POST | `/rescan` | Origin · session | — | 202 | 401 · 409 | yes |
| GET | `/api/live` | session | — | 200 `LiveView` | 401 | never |
| GET | `/api/lightning` | session | — | 200 `LightningView` (D45) + `privacy_findings` (D50) | 401 | never |
| GET | `/api/lightning/accounts` | session · one at a time | — | 200 `{missing, proposal}` (D48) | 401 · 404 no node · 409 · 429 · 502 node unreachable / refusing | never |
| GET | `/api/events?k=<page key>` | session (key in the query) · ≤ 4 per session, ≤ 8 in all | — | 200 `text/event-stream` | 401 · 429 | never |
| POST | `/api/activity` | Origin · session | — | 204 | 401 | yes |
| GET | `/api/portfolio/stored` | session | — | 200 `Portfolio` | 401 · 500 | — |
| GET | `/api/history` | session | — | 200 `[(unix_time, cumulative_sats)]` | 401 | — |
| GET | `/api/transactions` | session | query `wallet type before limit q source failed` | 200 a page of the feed — on-chain and Lightning (D58) — (+ pending and unpaid invoices on page 1) | 400 · 401 | — |
| GET | `/api/transactions/{txid}` | session | — | 200 detail (stored, else pending) with its `labels` and `privacy` findings | 400 · 401 · 404 | — |
| GET | `/api/privacy` | session | — | 200 `{sources: [SourceInfo], spent_sources: [SourceInfo], coins: [CoinPrivacy], groups: [Group], advice: [Advice], wallets: [WalletProfile], lightning?: LightningReport, next_spend: {checking, unchecked}}` | 401 · 500 | — |
| GET | `/api/privacy/history?coin=<txid>:<vout>` | session | — | 200 `{coin, steps: [Step]}` | 400 · 401 · 404 · 500 | — |
| GET | `/api/privacy/sources?coin=<txid>:<vout>` | session | — | 200 `{sources: [{source, nearest, how, links}]}` | 400 · 401 · 404 · 500 | — |
| GET | `/api/receive` | session | query `wallet index` | 200 `ReceiveAddress` | 400 · 401 · 409 at the gap limit | — |
| GET | `/api/receive/qr` | session | query `wallet index` | 200 `image/svg+xml` | 400 · 401 · 409 | — |
| GET | `/api/labels` | session | — | 200 counts | 401 | — |
| POST | `/api/labels` | Origin · session | JSON `{type, ref, label}` (16 KiB) | 200 `{label}` | 400 · 401 · 404 not yours · 413 | yes |
| GET | `/api/labels/coins` | session | query `q` | 200 `{matches}` | 400 · 401 | — |
| GET | `/api/labels/sources` | session | — | 200 `{sources: ["…", …]}` (the KYC source names used in your labels and wallet defaults) | 401 | — |
| GET | `/api/labels/forget-preview` | session | query `wallet` | 200 `{transactions, labels}` | 400 · 401 | — |
| POST | `/api/labels/export` | Origin · session · passphrase · KDF | JSON `{passphrase, format}` (16 KiB) | 200 file (`attachment`; `X-Labels-Export-Warning: 1` when over an import limit) | 400 · 401 · 403 (after 1 s) · 409 no labels · 413 · 429 | yes |
| POST | `/api/labels/import` | Origin · session · KDF if `.age` | the file (64 MiB) | 200 preview + token | 400 · 401 · 403 (after 1 s) · 413 · 429 | yes |
| POST | `/api/labels/import/confirm` | Origin · session · KDF | JSON `{token}` (16 KiB) | 200 `{imported, dropped}` | 400 · 401 · 404 unknown · 410 expired · 413 · 429 | yes |
| POST | `/api/labels/import/cancel` | Origin · session | JSON `{token}` (16 KiB) | 204 | 400 · 401 · 413 | — |

The retired `GET /api/portfolio` and `POST /sync` answer **404** ([The retired
Refresh](sync.md#the-retired-refresh-d30)). Every error body is plain text the page shows with
`textContent`.

<details>
<summary>Route details — what each handler does, field by field</summary>

| Route | Gate | Does |
|-------|------|------|
| `GET /` | — | Serves `index.html` if the session **cookie** matches (a navigation can't carry the page key; the dashboard is static HTML and every request it makes needs the key), else `unlock.html` if the data directory holds a vault, else `setup.html`. |
| `GET /unlock` | — | The unlock page whenever a vault exists, even with a valid cookie: where a dashboard without a page key goes (D44). No vault → `setup.html`. |
| `GET /app.js`, `/app.css`, `/setup.js`, `/unlock.js`, `/auth.css`, `/icon.svg` | — (Host guard, headers) | The static assets (D32), compiled in with `include_str!` (the `ASSETS` table; `/app.js` is `APP_JS`, its parts joined by `concat!`, D56) and served with their exact `Content-Type` (`text/javascript; charset=utf-8`, `text/css; charset=utf-8`, `image/svg+xml`). `/icon.svg` is the browser tab's icon (D60), linked by all three pages. No session needed — they hold no data — but the Host guard and every security header apply, `no-store` included. |
| `POST /setup` (JSON, ≤ 256 KiB) | Origin; KDF slot | Refuses with **409** if a vault exists **before** parsing anything (D44: no session is needed here, so a local process can't make it do work); parses and validates **on the blocking pool** (**400**: config — ≤ 50 wallets, descriptors ≤ 4,096 bytes —, passphrase < 12 chars, `auto_lock_minutes` ∉ 1..=720 — absent = 15, `dust_threshold_sats` ∉ 1..=100 000 — absent = 1 000), then — all-or-nothing, inside the KDF slot — refuses with **409** if a vault exists (checked again: the slot makes it race-free), or if a `history.db` is already there without one (`ORPHAN_DB_MSG`, nothing touched, D38), generates a random DB key, writes the vault, creates the history DB under that key (on failure the new vault is deleted → 500), opens a session — answering `{key}`, the page key — and **starts the live engine** (D27). Counts as activity (D28). **429** if busy. |
| `POST /unlock` (form-encoded, sent by `fetch`) | Origin; KDF slot | Decrypts the vault, has `store::listing_at` read the ownership listing through a read-only connection **before any migration or write**, and `access::check_listed` decides that the history holds nothing the vault doesn't list unless a pending-removal mark explains it (**428** `AccessError::Unlisted` with what to do, `history.db` unchanged), then opens the DB with the key it holds, runs any pending migration, `reconcile`s and **starts the live engine**: **200** + cookie + `{key}` (the page key, D44); wrong passphrase → **401** after a 1 s throttle; data this app doesn't open (an old-format vault, a vault asking for more scrypt work than 2^22, a stored config with a non-mainnet descriptor key or breaking D29, a `history.db` outside the schemas it opens) → **409** with what to do, nothing changed (D38); **429** if busy. Counts as activity. |
| `POST /logout` | Origin; session | **The Lock path** (`lock_session`, shared with auto-lock): takes the session out — dropping its `alive` signal first, so its event streams send `locked` and end at once — stops the engine (bounded wait, then detach), closes the DB, clears the cookie (the **Lock** button), then redirects (303) to `/`. Without a valid session: redirect to `/`, nothing changes. |
| `GET /api/portfolio/stored` | session | Store-first portfolio — no network (D17); the page's only portfolio source. Each wallet carries its type label `kind` and `multisig` (D32), `node` and `receive` (D49: your node's wallet; one Receive may offer), each coin its block `time` (`null` for a pending coin — the Coins view's age). While the engine is Live: real confirmation counts from the tip, each wallet's pending sats, pending coin rows and `spending` marks (D27, D30). Each coin carries `label` (`{ text, from: coin\|address\|transaction }` or `null`, D34). |
| `POST /rescan` | Origin; session | **Rescan from scratch** (D30; Settings → Data, and the pill's Restart): sends `Rescan` to the engine (clear every stored status, full catch-up) and answers **202** at once — the progress and outcome surface in the pill via the event stream. **409** while a config save restarts the engine or an earlier rescan is unanswered. Counts as activity. |
| `GET /api/live` | session | The engine's view: `{ phase: connecting\|catching_up\|live\|offline\|failed\|too_many_addresses, tip, version, store_version, pending_version, pending: [{wallet, sats}], progress: null\|{stage: walking, checked}\|{stage: processing, done, total}, last_contact, retry_at, address_limit (the ceiling, only while `too_many_addresses`), error }`. `version` grows on every change, across engine restarts too; `store_version` only when the store changed; `pending_version` only when the pending transactions changed (D31). No address or coin; only the `error` text may name a txid (for the signed-in user). While a config save restarts the engine it reads `connecting` with zeros. Never counts as activity. The page asks it when its event stream fails (401 → unlock screen). |
| `GET /api/events?k=<page key>` | session — the key in the query, since `EventSource` can't send headers (D44); ≤ 4 per session, ≤ 8 in all (**429**) | **Server-Sent Events** (D30): `event: state` / `id: <version>` / `retry: 3000` / `data: <the /api/live view>`; at most one per 500 ms (coalesced), a `: heartbeat` comment after 15 s of silence; `event: locked` and the end of the stream when the session ends (Lock, logout, auto-lock, a new unlock); `event: lightning` / `data: <version>` when the Lightning snapshot changed (D45, a nudge). Follows the engine across a config-save restart. **401** without a session. Never counts as activity. See [Live updates to the page](sync.md#live-updates-to-the-page-get-apievents-d30). |
| `POST /api/activity` | Origin; session | The page's heartbeat on real input (D28): resets the idle timer. **204**; **401** when locked. |
| `GET /api/history` | session | `(unix_time, cumulative_sats)` points for the chart. |
| `GET /api/transactions?wallet=&type=&before=&limit=&q=&source=&failed=` | session | A page of the **Activity feed** (D58): your transactions and, with a Lightning node, your Lightning payments, merged newest first behind one cursor — see [The merged feed](page.md#the-merged-feed-d58). `source=all\|onchain\|lightning` (default `all`; anything else **400**), `failed=0\|1` (failed payments, default 0). Each item carries `source`: `onchain` with the fields below, or `lightning` with `{kind, status, amount_msat, fee_msat, time, memo, keysend, destination, cursor}` (D46). Lightning is left out under a wallet filter and a label search. With Lightning listed: `failed_count`; on the first page `waiting` (open, unexpired invoices, ≤ 50) and `ln_missing` (the list calls the credential lacks; absent when none). `before` is the feed's cursor `o:<height:txid>\|l:<time:kind:index>` (≤ 160 bytes). The on-chain part: a page of the transaction history (D25), newest first; each row (and pending row) carries `label` = `{ text, inherited }` or `null` (D34); with `q` (a label search, ≤ 255 chars, else **400**) only matching txs, and on the first page `match_count`; optionally of one **type** (D32: `received`, `sent` or `internal` = `to_yourself` + `between_wallets`; anything else **400**) — the pending list is filtered the same way: `{ items: [{ txid, height, time, type, net, fee, fee_shared, vsize, wallets, label }], next_cursor }`; on the **first page only** (no `before`) also `pending_available` and, when it is `true` (engine Live), `pending: [{ txid, type, nets, net, fee, fee_shared, vsize, first_seen, height (0\|-1), replaceable, wallets, label }]` (D31; the wallet filter applies; the cursor covers stored txs only). `vsize` (vB, D26) is `null` if it isn't stored; the browser computes the rate `fee / vsize`. `net` is the filtered wallet's, else all wallets'. **400** for a malformed cursor, `limit` ∉ 1..=200 (default 50), a wallet id not in the config, or an unparseable query string. Read-only. |
| `GET /api/transactions/{txid}` | session | One stored tx: `type`, `net`, `nets` per wallet, `fee`, `fee_shared`, `tx_fee` (the fee whoever paid it, also on a received tx; `null` for a coinbase), `vsize` (`null` if not stored), `height`, `time`, `wallets`, and every input (`value` may be `null` = unknown, `address`, `owner` = wallet id or `null`, `path` = `[chain, index]` of an owned address or `null`, `change`) and output. Not stored but pending (engine Live): the same shape with `pending: true`, `first_seen`, `replaceable`, `height` 0/-1 and no `time` (D31). Both carry `labels: { tx, inputs: [CoinLabel\|null], outputs: [...] }` (D34; `CoinLabel` = `{ text, from: coin\|address }`, for your rows only) and `privacy: [Finding]` (D37, always present, maybe empty — see [Privacy findings](privacy.md#privacy-findings-privacy-d37)). **400** if the txid isn't 64 lowercase hex, **404** if it is neither stored nor pending. Read-only. |
| `GET /api/privacy` | session | Your coins' privacy, from one computation: every unspent coin's notes and linked KYC sources (D40, D67 §3; `sources` is the report's sources linked to an unspent coin — `SourceInfo` `{source, first_time?, last_time?}`, named then `null` for *Source not named*, indexed by each coin's `sources`, the times those of its tagged withdrawals and deposits; `spent_sources` is the same for sources linked only to spent coins, D67 §4), the groups an observer could link and what you can do (D41), each wallet's fingerprint (`wallets`, D43, see [Wallet fingerprint](privacy.md#wallet-fingerprint-privacyfingerprintrs-d43)), `next_spend` (D53: `{checking, unchecked}` — the setting, and how many of your payments can't be decided yet) and, with a Lightning node, `lightning` (D50, see [Lightning privacy](lightning.md#lightning-privacy-privacylightningrs-d50); `unavailable` lists findings not checked and why, omitted when empty, and `channels.taproot` is `null` when the node doesn't report the type, D62) — see [Coin privacy](privacy.md#coin-privacy-privacy-d40) and [The Privacy tab](privacy.md#the-privacy-tab-privacy-d41). Fetched by Coins and Privacy only. Read-only, no network request. |
| `GET /api/privacy/history?coin=<txid>:<vout>` | session | One coin's history (D42), held or spent: its steps back through your transactions — see [A coin's history](privacy.md#a-coins-history-privacyprovenancers-d42). Strict reference (400), not yours or unknown (404). Read-only, no network request. |
| `GET /api/privacy/sources?coin=<txid>:<vout>` | session | The KYC sources linked to one coin and the reason for each (D67 §3): `{sources: [{source, nearest, how, links}]}` — for each source linked to the coin, the nearest coin it directly knows, how it knows it (`paid_you` · `deposit` · `deposit_change` · `wallet_default`) and the links from the opened coin to it — see [Coin privacy](privacy.md#coin-privacy-privacy-d40). Strict reference (400), not yours or unknown (404). Read-only, no network request. |
| `GET /api/labels/sources` | session | The KYC source names already used in your labels and as wallet default origins, lower-cased and sorted (`{ sources: ["…", …] }`) — see [Labels](page.md#labels-d34). Read-only, through `read_db`; stores nothing. |
| `GET /api/labels` · `POST /api/labels` · `GET /api/labels/coins` · `GET /api/labels/forget-preview` · `POST /api/labels/export` · `POST /api/labels/import` · `…/import/confirm` · `…/import/cancel` | session; POSTs Origin; body limits | The labels (D34) — see [Labels](page.md#labels-d34). |
| `GET /api/config` | session | The decrypted config plus, per wallet, its `id` (D21), `kind` (the type label from the parsed descriptor, `config::wallet_kind`), `multisig` and `first_address` (index 0 of its first chain: a change wallet's is a change address) — display only; `origin` / `origin_source` (D40, D67 §1, §6; a bad stored name is omitted or lower-cased) and `source` / `chain` come with the wallet (D49), the vault format is unchanged (D32) — and `dust_threshold_sats` (D37). `revision` is the session's config revision, in memory only: a save sends it back and a missing or older one is refused (**409**). The DB key is never part of it. `lightning` (D45, D62): `null`, or `{ kind, onion, port, calls, missing, cert_pinned }` with `kind` `lnd` \| `cln` and `calls` / `missing` in the kind's own names — for Core Lightning `missing` includes `"unavailable on Core Lightning"` (the on-chain wallet, D62 §7); **never the credential (macaroon or rune) or the certificate**. |
| `GET /api/lightning/accounts` | session; one at a time (`AppState::ln_accounts`, 429) | Reads your node's on-chain wallet accounts **now** (`WalletKit.ListAccounts` over Tor — only on Settings' button for LND; the Core Lightning section hides the button and shows the reason, D48) and answers `{ missing: null \| "/walletrpc.WalletKit/ListAccounts" \| "unavailable on Core Lightning", proposal: { accounts: [{name, kind, path, receive, change, watch_only, skipped, wallets: [{name, descriptor, id, chains, watched_by, source, chain, mark: [{id, source, chain}]}], gap: [{chain, derived, needed}]}], gap_limit, gap_needed } }`. A credential without the call (for Core Lightning the on-chain wallet is unavailable, D62 §7: `missing` is `"unavailable on Core Lightning"`): `missing`, nothing sent. **Changes nothing** — the page saves the ticked wallets through `POST /config`. **404** no node; **502** the node's reason. The operation task owns the permit until the node read and proposal finish, including when the browser disconnects. See [Watching the node's wallet](lightning.md#watching-the-nodes-wallet-d48). |
| `GET /api/lightning` | session | The Lightning snapshot (D45), from memory: `{ kind: lnd\|cln, state: not_configured\|connecting\|connected\|syncing\|offline\|refused, error, retry_at, last_contact, node, balance, channels, pending, closed, history: {payments, invoices, loading, capped} \| null, latest: [≤ 3 movements] (D46), unavailable: [{feature, reason}], version }`; `node.announced` = the node's announced addresses **counted by kind** `{onion, ipv4, ipv6, other}` (never the addresses), channels' `taproot`, pending channels' `private` / `taproot`, closed channels' `private` when the node says it (D50, D62), `approximate` on locked money (D62) and `state` when the kind is `unknown` (D62) — the page reads a `null` `closed[].close_height` as *block unknown*; with a node, `privacy_findings` = how many node findings the Privacy tab shows (a few indexed queries; a failure leaves it out). No credential (macaroon or rune), certificate or onion. The page reads it at start and on `event: lightning`. Never counts as activity. |
| `POST /api/wallet-id` (JSON `{descriptor}`) | Origin; session | The wallet id (D21: the canonical descriptor's checksum, `config::wallet_id`) the descriptor — trimmed — would have: exactly what a config save compares in `ownership::forgotten_ids`. Settings asks it for every descriptor whose text changed before it warns that a save deletes a wallet's history, so an equivalent re-typing (`84'` → `84h`, a `#checksum` added) is the same wallet, as on the server. A POST so the descriptor (it carries the xpub) never sits in a URL. **400** with the parse error (`not a valid descriptor: …`) or for a malformed body, **413** past 16 KiB. Read-only; not activity. |
| `GET /api/receive?wallet=<id>&index=<n>` | session | The Receive view's address (D32): `{ wallet, index, address, uri: "bitcoin:<address>", max_index, label }` (`label`: yours for that address, D34) — the **lowest unused** receive (chain 0) address: not in `addresses`, not (while Live) a pending coin's index or a pending tx's owned output. With `index`, the first unused one **at or after** it (the page's *Next address*; the server keeps no state). Never past `max_index` = last used receive index + `gap_limit` (`gap_limit − 1` when none is used; never above 99 999) → **409** with the reason. Your node's wallet → **409** *take its addresses from your node* (it only sees payments to addresses it derived itself); a wallet that is only a change chain → **409** (D49). **400**: no or unknown wallet, `index` not plain digits ≤ 100 000, a duplicate parameter. Derivation + DB read on the blocking pool. Read-only. |
| `GET /api/receive/qr?wallet=<id>&index=<n>` | session | The same pick, as an SVG QR code (`Content-Type: image/svg+xml`, `no-store`) of `BITCOIN:<UPPERCASE ADDRESS>` (bech32 is case-insensitive; upper case lets QR use its denser alphanumeric mode) — base58 addresses keep `bitcoin:<address>`. Rendered by the `qrcode` crate; it only ever encodes an address the server derived. Header-only like every gated route: the page fetches it through `api()` and shows the SVG from an object URL (`img-src blob:`, D51) — an `<img src>` to it would send the cookie alone and get a 401. Same errors as above. |
| `POST /config` (JSON, ≤ 256 KiB) | Origin; session **and** passphrase; KDF slot | Compares the payload's revision with the session's (**409** if missing or stale, before validation, whatever the payload holds), validates on the blocking pool (**400**, incl. D29's onion/proxy rules, D67's wallet source name and the 50-wallet / 4,096-byte caps), takes the KDF slot (**429** if busy), then re-checks the session, captured config and revision (**401** if the session changed; **409** if the payload's revision is not the session's current revision, or the captured config was replaced while validating; nothing changed in either case). Then, in order, in a task of its own that a dropped request can't cancel ([the config save](#the-config-save-post-config)): **stop the engine** (so no engine write and no rescan — which needs a running engine — can touch the purge) → re-verify the passphrase (**403** if wrong, throttled 1 s) → record what the save removes in the removal mark in `meta` (`pending_forget`, only when it changes; if it can't be written the save is refused) → re-encrypt the vault (same DB key, taken from that decryption) → forget the removed wallets in the DB — history **and labels**, D34 — (D44: mark before, vault write, then purge; a failed vault write restores the mark and deletes nothing; a purge that fails is logged and the mark left, and the next unlock's `reconcile` finishes only what the mark names) → clear the mark once both purges succeeded → swap the in-memory config → **restart the engine** with the config in force (the one the vault holds: the new one; the old one if the vault write failed) → on success, drop the labels import waiting for its confirm (`drop_pending_import`). The KDF slot is held throughout, which also keeps an import confirm out (it takes the slot too). **409** if the vault on disk is in an old format (`OLD_VAULT_MSG`), the revision is missing or stale (settings read before an earlier save, possibly in another tab, or before a lost answer), or another save replaced the config during validation; **500** if the removal mark or the vault can't be written, and with the session locked if the sequence fails unexpectedly (a panic). Counts as activity. |
| `POST /passphrase` (JSON `{current, new}`) | Origin; session **and** current passphrase; KDF slot | Decrypts the vault with `current` (**403** if wrong, throttled 1 s; **409** if the vault on disk is in an old format, `OLD_VAULT_MSG`, as at unlock) → checks `new` (**400** if < 12 chars) → re-encrypts the *same* contents (config + DB key) under `new`, atomically, at the pinned work factor (**500** `could not save the vault` if that write fails). The DB and the session are untouched. **429** if busy. |

</details>

### Middleware: headers and guards

Layers wrap outward, so the last added runs first:

1. **`security_headers`** — on every response, including the guards' 403s:
   `Cache-Control: no-store`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
   `Referrer-Policy: no-referrer` and the CSP `default-src 'none'; script-src 'self';
   style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; form-action 'self';
   frame-ancestors 'none'; base-uri 'none'` (the `SECURITY_HEADERS` table; the test pins it
   whole).
2. **`guard_host`** — the `Host` header must be exactly `{127.0.0.1|localhost|[::1]}:<port>`:
   a loopback name **and** the bound port. A missing header, a missing or other port, or any
   other name → 403.
3. **`guard_origin`** — a non-GET/HEAD request needs an `Origin` exactly equal to
   `http://{127.0.0.1|localhost|[::1]}:<port>`; a missing or `null` Origin → 403.
4. **`require_session`** (D44) — only on the session routes, as a `route_layer` of the router
   that holds them all: first one `auto_lock_tick` at the present `Moment` locks a
   session already past its idle limit (through the same Lock path as the 30 s task), then the
   request's `Creds` (cookie + page key, read from the request head by a `FromRequestParts`
   extractor) must match the current session, else **401** — before the handler runs, so before
   a large body is read. A route added to that router can't forget it; a test walks every one
   (`GATED_ROUTES`), and another checks that list against the router's own source. Each refusal
   is one stderr line, `session: refused <METHOD> <route pattern> (401: …)` — the pattern
   (`/api/transactions/{txid}`), never a path value, a query or a key.

**Port and Host handling.** `--port` (default 3000) selects only the port; the bind address is
always `127.0.0.1` (`SocketAddr::from((Ipv4Addr::LOCALHOST, port))`). `main` builds one
`Loopback { port, hosts, origins }` from the actual port and hands it (an `Arc`) to both guards
as state via `middleware::from_fn_with_state`. The startup `Dashboard: …` line comes from it
too, so no port is hard-coded anywhere (the unlock page's 403 text names none either). Edge
case: for port 80 browsers omit the default port from `Host` and `Origin`, so `Loopback::new(80)`
also allows the bare forms.

### Single-flight slots

**The KDF slot** (`AppState.kdf`, a 1-permit `tokio::sync::Semaphore`). Setup, unlock, save
config, change passphrase, the labels export and an `.age` import take it with
`try_acquire_owned` (429 if taken) and run their `access` / age work (scrypt via
`vault::load`/`save`, `store::open`) in `spawn_blocking`. The labels **import confirm** takes it
too, without scrypt work: a config save holds the slot from before its vault write until its
new config is in force, so a confirm can never check ownership against a config the DB no longer
matches ([Labels](page.md#labels-d34)).

- `run_blocking` moves the permit **into** the blocking task, so a client that disconnects
  mid-request can't free the slot while the work still runs.
- After a wrong passphrase, `throttle` keeps the permit for 1 s in a spawned task (it
  completes even if the request is aborted).
- A config save moves its permit into the spawned task that runs its whole sequence
  ([below](#the-config-save-post-config)), so the slot stays taken until the new config is in
  force, request or no request.

**No network slot.** D30 retired it: its only users were the old Refresh and the waiting
`/sync`. A rescan is single-flight inside the engine (`Engine::rescan` refuses while one is
unanswered), and a config save stops the engine, whose write gate makes a detached one
harmless.

### Session model

`AppState` holds `Mutex<Option<Unlocked>>`; `None` = locked (the state at every start).
Setup/unlock fill it with:

| Field | What |
|---|---|
| `alive` | A `watch::Sender<()>` that is never sent on: it is **dropped** with the session, which closes every receiver at once — the end of the session's event streams (D30). First field, so it drops first. |
| `streams` | The count of this session's open event streams (≤ 4). |
| `config` | The decrypted `Config`, behind an `Arc`. |
| `config_revision` | A counter raised whenever `restart_engine` puts a different config in force (a failed save puts the same `Arc` back, keeping it). Returned by `GET /api/config` and sent back by a save; in memory only. |
| `db` | The open, keyed `rusqlite::Connection`, behind `Arc<Mutex<…>>`. |
| `token` | A fresh 32-byte random token, hex — the cookie. |
| `page_key` | A second fresh 32-byte random secret, hex — the page key (D44). |
| `engine` | The **live engine** handle (D27); `None` only while a config save restarts it. |
| `lightning` | The Lightning node (D45): the `Hub` (snapshot, in memory only), the session's DB handle and the poll task — aborted when the session drops, suspended before a config save and restarted after it (for the same node with the view kept), restarted fresh by a rescan (D46). |
| `pending_import` | A previewed labels import waiting for its confirm (D34); dropped by a successful config save. |

The token goes to the browser as cookie **`bt_session_<port>`** (`HttpOnly`, `SameSite=Strict`,
`Path=/`); the page key goes to the page in the JSON body of `/unlock` or `/setup` — never in a
cookie. The page keeps it in `localStorage` and sends it as the `X-BT-Key` header on every
request (the event stream as `?k=`, since `EventSource` can't send headers). A session needs
**both** (`Creds::matches`, each compared in constant time by `token_eq`); handlers take cheap
`Arc` clones of the config/DB, so the state lock is never held across slow work.

**Why two credentials** ([D44](../adr/0044-hardening.md)): cookies are not isolated by port, so any other local web
server the user opens while unlocked receives the cookie and could replay it from a plain client
(the guards stop browsers, not plain clients). The page key never leaves this origin:
`localStorage` is scoped to scheme + host + **port** and shared by this origin's tabs, and a
browser adds no custom header by itself. The key is minted per session (useless after Lock,
auto-lock or a restart); the page forgets it on Lock, on the `locked` event and on any 401, but
only while the stored value is still the key that page loaded — a tab left on an earlier
session leaves the newer key another tab stored after a new unlock in place. A
dashboard without a key (storage cleared or blocked) goes to `GET /unlock`, which says so if the
browser refuses to store it. The page's three keys — `key`, `unit`, `hide_amounts` — are
`bradar.*`; a load copies each old `btc_tracker.*` one that is there and drops it (D60). The
cookie's per-port name stops another app's `session` cookie or a second instance from
overwriting ours.

- **One session at a time.** A new unlock replaces the old one: its engine is signalled to stop
  (the handle drops), its streams end with `locked`.
- **Nothing survives a restart**, and neither the passphrase nor the DB key is kept — only the
  keyed DB connection is. Routes that rewrite the vault (`/config`, `/passphrase`) decrypt it
  anyway to verify the passphrase and take the key from that decryption (D23).

### The config save (`POST /config`)

A save changes three things that must agree: the history DB (the purge), the vault, and the
session (config, engine, waiting import). In an axum handler, every `.await` is a point where
the future may be **dropped** — a browser that disconnects cancels the request there — so the
sequence can't live in the handler: a drop after the purge or the vault write would leave the
session running the old config over a new vault.

```mermaid
sequenceDiagram
  participant H as save_config (the request)
  participant S as supervise_save (task)
  participant C as ConfigSave::commit (task)
  participant B as blocking pool
  H->>H: session (401, before the body), revision check (409), validate + forgotten ids (blocking pool, 400)
  H->>H: KDF permit (429), then same DB, config and revision? session 401 / changed settings 409, nothing changed
  H->>S: tokio::spawn — the permit moves in
  S->>C: tokio::spawn
  C->>C: take this session DB's engine and stop it
  C->>B: run_blocking: verify passphrase → mark removal in meta → write vault → purge → align chains (D49) → clear mark
  B-->>C: the config the vault holds (or the error)
  C->>C: swap config + restart engine, drop the import — only if the session is still this DB's
  C-->>S: answer (the permit drops here)
  S-->>H: answer → the HTTP response
  Note over H,S: dropping H drops only its JoinHandle: the tasks run on
  Note over S,C: C panicked → S locks the session (if still this DB's) → 500
```

- **Not cancellable.** The handler only awaits the supervisor's `JoinHandle`; dropping a
  `JoinHandle` detaches its task, it doesn't stop it.
- **The failure rule: the config in force is always the one the vault holds.** The vault write
  is atomic (temp file + `rename`), so `access::save_config` either replaced the vault or left
  the old one. The session switches to the new config exactly when it succeeded and keeps the
  old one on any error it returns — wrong passphrase, or a removal mark or vault write that
  failed. **The removal mark comes before the vault write, and the purge after (D44):** the save
  writes what it is removing into `meta.pending_forget` first (the forgotten wallet ids, and
  `lightning` when no node remains and rows are stored; only when it changes; if the mark can't
  be written the save is refused and nothing changes). A failed vault write puts the earlier
  mark back and has deleted nothing — above all no label, the one thing a rescan can't bring
  back; a crash leaves the new mark (beside the old vault the next unlock keeps everything and
  clears it). A purge that fails after the vault write doesn't fail the save: it is logged, the
  mark stays, and the next unlock finishes only what the mark names (`ownership::reconcile`,
  `lightning::store::reconcile`) and then clears it; an unlisted history no mark explains is
  refused before any migration by `access::check_listed` on `store::listing_at`'s read-only
  listing (428, nothing changed). `VACUUM` is
  best effort (logged): `secure_delete` already overwrote the rows. An engine is restarted for
  the config in force either way (`Engine::start` can't fail; a connection problem shows in its
  phase).
- **The Lightning node (D45, D62).** `GET /api/config` never returns the credential (macaroon
  or rune) or the certificate, so a save can't send them back: `lightning` absent from the body =
  **keep** the node of the config in force; present = the Lightning section's change
  (`LightningPayload::merge`): `kind` (absent = keep the stored kind, LND when adding a node),
  new macaroon (hex) or rune (the selected kind's), and certificate (PEM → DER) only when sent,
  else the stored ones for the same kind; exactly one credential is stored for the selected kind
  (switching kinds does not carry the other kind's credential); `remove` clears it. The merged
  config is validated with the rest. After the vault write,
  `Lightning::apply` restarts the poll task only if the node's settings or the Tor proxy changed.
  **D46:** the task is *suspended* before the vault write (its generation moves on, so nothing
  it has in flight can write afterwards) and restarted after; with no node left in the saved
  config, `access::save_config` marks `lightning` in `meta.pending_forget` before the vault
  write and deletes the Lightning history after it (a failed purge is finished at the next
  unlock only when the mark names it).
- **Unknown outcome → locked.** A panic in the sequence (in the blocking work or after it)
  means nobody knows how far it got: the session is locked (`lock_session_of`), and the next
  unlock reads the vault.
- **Settings a save is based on (revision).** The session keeps a config revision in memory,
  starting at 0 on unlock and raised by `restart_engine` whenever it puts a different config in
  force (a failed save puts the same `Arc` back, keeping the revision); it is never in the vault or
  the database. `GET /api/config` returns it as `revision`, and each section's save sends it back
  in `ConfigPayload::revision`. `save_config` compares it with the session's revision when the
  request starts (a missing or stale revision answers **409** before validation, whatever the
  payload holds) and again with the captured config under the lock after the KDF slot. A new
  session starts at 0 and a page from an earlier session still gets **401** from the page key
  check. Setup shares `ConfigPayload` and has no revision.
- **Session replacement while validating or saving.** A Lock + new unlock may replace the session
  during validation, before the save owns the KDF slot. Another save may also change this session's
  config while this save validates, or the save may be based on settings that have changed since
  it read them (its revision missing or older — read before an earlier save, possibly in another
  tab, or before a save whose answer was lost). Immediately after acquiring the slot, the save
  checks the active session's DB, its captured config (`Arc::ptr_eq`) and the payload's revision
  against the session's revision: a different session answers **401**; settings changed meanwhile
  answer **409** (*settings changed meanwhile — reload*). Either refusal changes nothing — no
  engine stop, vault write or purge. Engine removal is scoped to that DB as well. Once the commit
  holds the slot, no other unlock or setup can replace the session and no second save can change
  its config. Lock, logout and auto-lock may still take it away mid-save (the save already took its
  own engine out and stops it itself). Every later step checks the session is still this save's DB,
  so nothing is restarted for a locked session; the vault write lands and is what the next unlock
  reads.

### Idle auto-lock (D28)

- `AppState.last_activity` is set by `POST /api/activity` and by the user-initiated POSTs
  (setup, unlock, config save, change passphrase, rescan, the label writes, export and import)
  — never by a GET, and never by an open event stream, so a page left open can't keep the app
  open. Each activity records a `Moment`: the uptime clock (`Instant`) and the wall clock
  (`SystemTime`) together.
- Idle time is the **larger** of the two elapsed times: `Instant` stops while the computer
  sleeps (macOS and Linux), while `SystemTime` counts sleep but can be set by hand. A wall clock
  set backwards counts as zero, so the uptime clock decides then; a clock moved far forward can
  lock once early, which fails safe.
- A tokio task (`auto_lock_task`) checks every 30 s. `auto_lock_tick(state, now)` (the clock is
  a parameter, so tests use a fake one) runs **exactly the Lock path** when
  `idle time > auto_lock_minutes + 60 s`.
- The same `auto_lock_tick` runs at the top of `require_session`, before every gated route's
  handler: a session already past its limit is locked there and answered **401**, so the first
  mouse move after a sleep cannot renew it before the next 30 s check.
- The 60 s grace matches the page's heartbeat throttle: `app.js` sends `POST /api/activity` on
  `keydown`/`pointerdown`/`pointermove`/`wheel` at most once a minute, so the last report can
  be up to a minute older than the last real input. Without the grace, a 1-minute setting could
  lock a user who is active.
- The session's event streams get `locked` at once and the page goes to the unlock screen.

### Errors

Errors map to `AppError(StatusCode, String)`; the common three have constructors —
`AppError::locked()` (401 `locked`), `::bad(msg)` (400) and `::internal(e)` (500, the error's
text). The frontend renders the message text with
`textContent` (never `innerHTML`), with its own wording for 403/429; a 409 on any other route
(a passphrase change, for example) shows the server's text. A 409 on a save closes the confirm
and reloads the settings: when its body is `SETTINGS_CHANGED` it shows the page's own message,
any other 409 (such as an old-format vault) the server's text. A 401 on a data route
(or on `/api/live` after the event stream failed) makes the page forget its page key — if it is
still the stored one — and navigate to `/`.

**Two kinds of 403.** Inside a session a wrong passphrase is a 403 (a 401 would mean "locked"),
and so is a request the guards refuse. The page tells them apart by the body: the Origin
guard answers exactly `ORIGIN_REFUSED` (`forbidden: request origin not allowed`), the Host
guard nothing; `app.js` `failure()` compares with the same constant (a Rust test keeps the two
equal) and says *This request was blocked: reload the page from http://127.0.0.1:<port>*
instead of *Wrong passphrase*. A 429 gets the page's own wording (*Busy — another passphrase
check is running…*); a 400 shows the server's reason.
