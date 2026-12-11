# Architecture

How B-Radar is built — for going deeper or preparing to contribute. For *using* the app see
[`user-guide.md`](user-guide.md); for *why* each choice was made see the decision records
[`adr/README.md`](adr/README.md) (one file per decision, with an index of what still holds); for
where each thing is in the code see [`code-map.md`](code-map.md); for how to contribute see
[`CONTRIBUTING.md`](../CONTRIBUTING.md). A
module's own responsibilities and invariants are its `//!` header, an item's details its `///`
doc — run `cargo doc --no-deps --open`.

**North star:** a private, self-sovereign viewer for your Bitcoin — trust your own node, leak
nothing. Every component below is shaped by it.

---

## Overview

### What it is

- **One binary** (`bradar`, Rust edition 2024, `unsafe_code = "forbid"`). It serves a web
  dashboard on **loopback only** (`127.0.0.1:<port>`, D14) to a browser on the same machine:
  three slim HTML pages, five same-origin script/style files, a small JSON API and one
  **Server-Sent Events** stream (D30).
- **Watch-only** (D1): it reads output descriptors (public keys), never a private key.
- **Your node, over Tor only** (D29): it talks to *your* Electrum server, a v3 `.onion`, through
  a Tor SOCKS5 proxy on the same machine.
- **Two files at rest**, both encrypted, in a private data directory (D22): `vault.age` (the
  config and the database key, under your passphrase — D15, D23) and `history.db` (the
  transaction graph and your labels, SQLCipher — D16, D34).
- **A live engine per unlocked session** (D27): one `std::thread` that keeps `history.db` a
  mirror of the chain, driven by the node's notifications. The page has no Sync or Refresh
  button; it reloads what the event stream tells it changed.
- **Blocking where it pays** ([D64](adr/0064-blocking-node-client.md)): the node client is blocking
  (sequential requests on one Tor connection); short blocking work (the KDF, DB reads) runs on
  `tokio::task::spawn_blocking`; the long-lived engine has its own thread and talks to the HTTP
  layer through a command channel, a shared state and a `tokio::sync::watch` of its latest
  view. A tokio task locks the app after inactivity (D28).

### Components and trust boundaries

```mermaid
flowchart LR
  subgraph machine["Your machine"]
    subgraph browser["Browser — same machine, same user"]
      page["Dashboard page<br/>index.html + app.js"]
    end
    subgraph proc["bradar process — listens on 127.0.0.1 only"]
      http["HTTP layer — server/ (main.rs starts it)<br/>headers, Host + Origin guards, session"]
      engine["Live engine thread — chain/live.rs<br/>one per unlocked session"]
      ln["Lightning task — lightning/mod.rs<br/>tokio, one per unlocked session"]
      store["Store — storage/store.rs, chain/sync.rs, labels/store.rs"]
    end
    subgraph disk["Data directory — 0700, files 0600"]
      vault[("vault.age<br/>config + DB key<br/>age / scrypt")]
      db[("history.db<br/>tx graph + labels<br/>SQLCipher, raw key")]
    end
    tor["Tor daemon<br/>SOCKS5 on loopback"]
  end
  subgraph tornet["Tor network — end-to-end to the onion"]
    electrum["Your Electrum server<br/>v3 .onion"]
    lnd["Your LND — REST<br/>v3 .onion (optional)"]
  end
  node["Your Bitcoin full node"]
  page -- "HTTP + SSE, session cookie" --> http
  http -- "Stop / Rescan commands" --> engine
  engine -- "watch: latest LiveView" --> http
  http -- "reads, label writes" --> store
  engine -- "writes through the write gate" --> store
  http -- "passphrase: decrypt / re-encrypt" --> vault
  store --- db
  engine -- "JSON-RPC over SOCKS5" --> tor
  tor --> electrum
  electrum --> node
  http -- "start / abort; reads the snapshot" --> ln
  ln -- "TLS + HTTP/1.1 GET over SOCKS5,<br/>a macaroon for eight reads" --> tor
  tor -.-> lnd
```

Each box border is a trust boundary. The **browser** is trusted only with what the session
cookie unlocks (the guards stop other sites and DNS-rebinding pages — see
[Security model](#security-model)). The **process** holds the decrypted config and the keyed DB
connection only while unlocked. The **files** are useless without the passphrase. The
**Electrum server** is trusted for data (that's why it must be yours), but every transaction it
sends is verified against its txid and every history against its status hash. **Your LND**, if
connected, is reached with a macaroon that can only make the app's eight reads (D45, D46, D48); its channel
snapshot stays in memory, its payments, invoices and channel transactions are stored encrypted.

<details>
<summary>The same picture as text, with the main calls (the original sketch)</summary>

```
 browser (same machine) ── http://127.0.0.1:<port> ── headers · Host guard · Origin guard · session cookie
   ▲ EventSource                   │
   │ (event: state / locked)       ▼
        server/  (routes; AppState: session = alive-signal + config + db + token + engine; last_activity)
     │                  │                     │                     │                      │
 setup / unlock   POST /rescan        GET /api/events (SSE)   GET /api/live         reads on demand
 / save config    (202; Rescan cmd)   coalesced ≤ 1 / 500 ms,  (same view)          GET /api/portfolio/stored
 / passphrase          │              heartbeat 15 s, ends         │                GET /api/history
 / Lock / idle         │              on the session's end         │                GET /api/transactions[/{txid}]
     │                 ▼                     │ watch::Receiver      │                      │
  storage/access.rs    ┌── chain/live.rs: Engine handle ── channel (Stop, Rescan) ── watch<LiveView> ──┐ │
  → storage/vault.rs   │   + Arc<Mutex<LiveState>> (phase, tip, versions, progress, pending       │ │
     │         │     overlay, last contact; shared, poison-tolerant)                     │ │
     ▼         │   ── the engine thread (one per session) ──                             │ │
  vault.age    │   catch-up · notifications · correction rules · pending overlay         │ │
  (config +    └────────┬─────────────────────────────┬─────────────────────────────────┘ │
   DB key)              │ owns one client               │ sync::apply_histories             │
                        ▼                               ▼                                   ▼
               chain/provider.rs: ElectrumClient        storage/store.rs ◄── reads (portfolio::portfolio_from_stored
               (calls · batches · notification       │          + the live overlay)
                queue · status_of · last contact)    ▼
                        │ SOCKS5 (chain/socks5.rs)      history.db (SQLCipher)
                        ▼
            Tor ──► your Electrum server (v3 .onion only, D29) ──► your full node

  wallet/derivation.rs (descriptor → address → scripthash) is used by chain/live.rs and chain/provider.rs.
  chain/gap_walk.rs (THE gap-limit walk, pluggable batched probe) is called by the live engine's
  catch-up (`chain/live/catch_up.rs::Worker::catch_up`, imported in `chain/live.rs`).
  wallet/transactions.rs (SQL: page + rows) → wallet/classify.rs (pure: type, nets, fee, change) for the tx list.
```

</details>

### Where things are

Every file, its key items, a first reading order and where to start for a change are in
[`code-map.md`](code-map.md). What a module does and what must hold in it is its `//!` header;
this document is the overview of how the modules work together.

### Contents

- [Module map](#module-map) — every file and its key items: [`code-map.md`](code-map.md)
- [HTTP routes and the session model](#http-routes-and-the-session-model) — [endpoints](#endpoints), [guards](#middleware-headers-and-guards), [session](#session-model), [config save](#the-config-save-post-config), [auto-lock](#idle-auto-lock-d28)
- [Data at rest](#data-at-rest) — [key hierarchy](#key-hierarchy-d23), [which data opens](#which-data-opens-d38), [schema v15](#schema-v15), [ownership](#wallet-identity-and-ownership-d21)
- [The live engine](#the-live-engine-chainlivers-d27) — [phases](#phases-the-state-machine), [from the node to the page](#from-the-node-to-the-page)
- [The store pipeline](#the-store-pipeline-chainsyncrs) · [Notification routing](#notification-routing-and-statuses-chainproviderrs-d24c) · [The gap walk](#the-gap-walk-chaingap_walkrs-d24)
- [Live updates to the page](#live-updates-to-the-page-get-apievents-d30) · [The page](#the-page-indexhtml--appjs--appcss-d32)
- [The transaction history view](#the-transaction-history-view-apitransactions-d25) ([the merged feed](#the-merged-feed-d58)) · [The portfolio](#the-portfolio-stored--the-live-overlay)
- [Lightning](#lightning-d45) — [the macaroon check](#the-macaroon-check), [transport and TLS](#transport-and-tls), [the task and the snapshot](#the-task-and-the-snapshot)
- [Lightning payments](#lightning-payments-d46) — [the fetch](#the-fetch-paging-as-lnd-documents-it), [the store](#the-store-one-node-at-a-time), [the list](#the-list-in-the-activity-feed)
- [Watching the node's wallet](#watching-the-nodes-wallet-d48) · [Channel transactions](#channel-transactions-d48) · [Lightning privacy](#lightning-privacy-privacylightningrs-d50)
- [Labels](#labels-d34) · [Privacy findings](#privacy-findings-privacy-d37) · [Coin privacy](#coin-privacy-privacy-d40) · [The Privacy tab](#the-privacy-tab-privacy-d41) · [Wallet fingerprint](#wallet-fingerprint-privacyfingerprintrs-d43) · [What published chain analysis adds](#what-published-chain-analysis-adds-privacy-d52) · [Change found by its next spend](#change-found-by-its-next-spend-privacynext_spendrs-d53) · [A coin's history](#a-coins-history-privacyprovenancers-d42)
- [Limits and caps](#limits-and-caps) · [Security model](#security-model) · [Testing](#testing) · [Measuring](#measuring)
- [The retired Refresh](#the-retired-refresh-d30) · [Where to look next](#where-to-look-next)

---

## Module map

One line per file, with its key items, is [`code-map.md`](code-map.md); each module's
responsibilities and invariants are its `//!` header (`cargo doc --no-deps --open`).

---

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
| GET | `/app.js` `/app.css` `/setup.js` `/unlock.js` `/auth.css` | — | — | 200, exact `Content-Type` | — | — |
| POST | `/setup` | Origin · KDF | JSON config + passphrase (256 KiB) | 200 `{key}` + cookie | 400 · 409 vault exists (before parsing) or orphan `history.db` · 413 · 429 · 500 | yes |
| POST | `/unlock` | Origin · KDF | form `passphrase` (sent by `fetch`, 16 KiB) | 200 `{key}` + cookie | 401 (after 1 s) · 409 · 429 · 500 | yes |
| POST | `/logout` | Origin · session (checked in the handler) | — | 303 → `/` | (no session: 303 → `/`, nothing changes) | — |
| GET | `/api/config` | session | — | 200 config + per wallet `id`, `kind`, `multisig`, `first_address` | 401 | — |
| POST | `/api/wallet-id` | Origin · session | JSON `{descriptor}` (16 KiB) | 200 `{id}` | 400 not a descriptor · 401 · 413 | — |
| POST | `/config` | Origin · session · passphrase · KDF | JSON config + passphrase (256 KiB) | 200 | 400 · 401 · 403 (after 1 s) · 409 old-format vault or settings changed meanwhile · 413 · 429 · 500 | yes |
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
| GET | `/api/privacy` | session | — | 200 `{coins: [CoinPrivacy], groups: [Group], advice: [Advice], wallets: [WalletProfile], lightning?: LightningReport, next_spend: {checking, unchecked}}` | 401 · 500 | — |
| GET | `/api/privacy/history?coin=<txid>:<vout>` | session | — | 200 `{coin, steps: [Step]}` | 400 · 401 · 404 · 500 | — |
| GET | `/api/receive` | session | query `wallet index` | 200 `ReceiveAddress` | 400 · 401 · 409 at the gap limit | — |
| GET | `/api/receive/qr` | session | query `wallet index` | 200 `image/svg+xml` | 400 · 401 · 409 | — |
| GET | `/api/labels` | session | — | 200 counts | 401 | — |
| POST | `/api/labels` | Origin · session | JSON `{type, ref, label}` (16 KiB) | 200 `{label}` | 400 · 401 · 404 not yours · 413 | yes |
| GET | `/api/labels/coins` | session | query `q` | 200 `{matches}` | 400 · 401 | — |
| GET | `/api/labels/forget-preview` | session | query `wallet` | 200 `{transactions, labels}` | 400 · 401 | — |
| POST | `/api/labels/export` | Origin · session · passphrase · KDF | JSON `{passphrase, format}` (16 KiB) | 200 file (`attachment`) | 400 · 401 · 403 (after 1 s) · 409 no labels · 413 · 429 | yes |
| POST | `/api/labels/import` | Origin · session · KDF if `.age` | the file (10 MiB) | 200 preview + token | 400 · 401 · 403 (after 1 s) · 413 · 429 | yes |
| POST | `/api/labels/import/confirm` | Origin · session · KDF | JSON `{token}` (16 KiB) | 200 `{imported, dropped}` | 400 · 401 · 404 unknown · 410 expired · 413 · 429 | yes |
| POST | `/api/labels/import/cancel` | Origin · session | JSON `{token}` (16 KiB) | 204 | 400 · 401 · 413 | — |

The retired `GET /api/portfolio` and `POST /sync` answer **404** ([The retired
Refresh](#the-retired-refresh-d30)). Every error body is plain text the page shows with
`textContent`.

<details>
<summary>Route details — what each handler does, field by field</summary>

| Route | Gate | Does |
|-------|------|------|
| `GET /` | — | Serves `index.html` if the session **cookie** matches (a navigation can't carry the page key; the dashboard is static HTML and every request it makes needs the key), else `unlock.html` if the data directory holds a vault, else `setup.html`. |
| `GET /unlock` | — | The unlock page whenever a vault exists, even with a valid cookie: where a dashboard without a page key goes (D44). No vault → `setup.html`. |
| `GET /app.js`, `/app.css`, `/setup.js`, `/unlock.js`, `/auth.css` | — (Host guard, headers) | The static assets (D32), compiled in with `include_str!` (the `ASSETS` table; `/app.js` is `APP_JS`, its parts joined by `concat!`, D56) and served with their exact `Content-Type` (`text/javascript; charset=utf-8`, `text/css; charset=utf-8`). No session needed — they hold no data — but the Host guard and every security header apply, `no-store` included. |
| `POST /setup` (JSON, ≤ 256 KiB) | Origin; KDF slot | Refuses with **409** if a vault exists **before** parsing anything (D44: no session is needed here, so a local process can't make it do work); parses and validates **on the blocking pool** (**400**: config — ≤ 50 wallets, descriptors ≤ 4,096 bytes —, passphrase < 12 chars, `auto_lock_minutes` ∉ 1..=720 — absent = 15, `dust_threshold_sats` ∉ 1..=100 000 — absent = 1 000), then — all-or-nothing, inside the KDF slot — refuses with **409** if a vault exists (checked again: the slot makes it race-free), or if a `history.db` is already there without one (`ORPHAN_DB_MSG`, nothing touched, D38), generates a random DB key, writes the vault, creates the history DB under that key (on failure the new vault is deleted → 500), opens a session — answering `{key}`, the page key — and **starts the live engine** (D27). Counts as activity (D28). **429** if busy. |
| `POST /unlock` (form-encoded, sent by `fetch`) | Origin; KDF slot | Decrypts the vault and opens the DB with the key it holds, then `reconcile` and **starts the live engine**: **200** + cookie + `{key}` (the page key, D44); wrong passphrase → **401** after a 1 s throttle; data this app doesn't open (an old-format vault, a vault asking for more scrypt work than 2^22, a stored config with a non-mainnet descriptor key or breaking D29, a `history.db` outside the schemas it opens) → **409** with what to do, nothing changed (D38); **429** if busy. Counts as activity. |
| `POST /logout` | Origin; session | **The Lock path** (`lock_session`, shared with auto-lock): takes the session out — dropping its `alive` signal first, so its event streams send `locked` and end at once — stops the engine (bounded wait, then detach), closes the DB, clears the cookie (the **Lock** button), then redirects (303) to `/`. Without a valid session: redirect to `/`, nothing changes. |
| `GET /api/portfolio/stored` | session | Store-first portfolio — no network (D17); the page's only portfolio source. Each wallet carries its type label `kind` and `multisig` (D32), `node` and `receive` (D49: your node's wallet; one Receive may offer), each coin its block `time` (`null` for a pending coin — the Coins view's age). While the engine is Live: real confirmation counts from the tip, each wallet's pending sats, pending coin rows and `spending` marks (D27, D30). Each coin carries `label` (`{ text, from: coin\|address\|transaction }` or `null`, D34). |
| `POST /rescan` | Origin; session | **Rescan from scratch** (D30; Settings → Data, and the pill's Restart): sends `Rescan` to the engine (clear every stored status, full catch-up) and answers **202** at once — the progress and outcome surface in the pill via the event stream. **409** while a config save restarts the engine or an earlier rescan is unanswered. Counts as activity. |
| `GET /api/live` | session | The engine's view: `{ phase: connecting\|catching_up\|live\|offline\|failed\|too_many_addresses, tip, version, store_version, pending_version, pending: [{wallet, sats}], progress: null\|{stage: walking, checked}\|{stage: processing, done, total}, last_contact, retry_at, address_limit (the ceiling, only while `too_many_addresses`), error }`. `version` grows on every change, across engine restarts too; `store_version` only when the store changed; `pending_version` only when the pending transactions changed (D31). No address or coin; only the `error` text may name a txid (for the signed-in user). While a config save restarts the engine it reads `connecting` with zeros. Never counts as activity. The page asks it when its event stream fails (401 → unlock screen). |
| `GET /api/events?k=<page key>` | session — the key in the query, since `EventSource` can't send headers (D44); ≤ 4 per session, ≤ 8 in all (**429**) | **Server-Sent Events** (D30): `event: state` / `id: <version>` / `retry: 3000` / `data: <the /api/live view>`; at most one per 500 ms (coalesced), a `: heartbeat` comment after 15 s of silence; `event: locked` and the end of the stream when the session ends (Lock, logout, auto-lock, a new unlock); `event: lightning` / `data: <version>` when the Lightning snapshot changed (D45, a nudge). Follows the engine across a config-save restart. **401** without a session. Never counts as activity. See [Live updates to the page](#live-updates-to-the-page-get-apievents-d30). |
| `POST /api/activity` | Origin; session | The page's heartbeat on real input (D28): resets the idle timer. **204**; **401** when locked. |
| `GET /api/history` | session | `(unix_time, cumulative_sats)` points for the chart. |
| `GET /api/transactions?wallet=&type=&before=&limit=&q=&source=&failed=` | session | A page of the **Activity feed** (D58): your transactions and, with a Lightning node, your Lightning payments, merged newest first behind one cursor — see [The merged feed](#the-merged-feed-d58). `source=all\|onchain\|lightning` (default `all`; anything else **400**), `failed=0\|1` (failed payments, default 0). Each item carries `source`: `onchain` with the fields below, or `lightning` with `{kind, status, amount_msat, fee_msat, time, memo, keysend, destination, cursor}` (D46). Lightning is left out under a wallet filter and a label search. With Lightning listed: `failed_count`; on the first page `waiting` (open, unexpired invoices, ≤ 50) and `ln_missing` (the list calls the macaroon lacks; absent when none). `before` is the feed's cursor `o:<height:txid>\|l:<time:kind:index>` (≤ 160 bytes). The on-chain part: a page of the transaction history (D25), newest first; each row (and pending row) carries `label` = `{ text, inherited }` or `null` (D34); with `q` (a label search, ≤ 255 chars, else **400**) only matching txs, and on the first page `match_count`; optionally of one **type** (D32: `received`, `sent` or `internal` = `to_yourself` + `between_wallets`; anything else **400**) — the pending list is filtered the same way: `{ items: [{ txid, height, time, type, net, fee, fee_shared, vsize, wallets, label }], next_cursor }`; on the **first page only** (no `before`) also `pending_available` and, when it is `true` (engine Live), `pending: [{ txid, type, nets, net, fee, fee_shared, vsize, first_seen, height (0\|-1), replaceable, wallets, label }]` (D31; the wallet filter applies; the cursor covers stored txs only). `vsize` (vB, D26) is `null` if it isn't stored; the browser computes the rate `fee / vsize`. `net` is the filtered wallet's, else all wallets'. **400** for a malformed cursor, `limit` ∉ 1..=200 (default 50), a wallet id not in the config, or an unparseable query string. Read-only. |
| `GET /api/transactions/{txid}` | session | One stored tx: `type`, `net`, `nets` per wallet, `fee`, `fee_shared`, `tx_fee` (the fee whoever paid it, also on a received tx; `null` for a coinbase), `vsize` (`null` if not stored), `height`, `time`, `wallets`, and every input (`value` may be `null` = unknown, `address`, `owner` = wallet id or `null`, `path` = `[chain, index]` of an owned address or `null`, `change`) and output. Not stored but pending (engine Live): the same shape with `pending: true`, `first_seen`, `replaceable`, `height` 0/-1 and no `time` (D31). Both carry `labels: { tx, inputs: [CoinLabel\|null], outputs: [...] }` (D34; `CoinLabel` = `{ text, from: coin\|address }`, for your rows only) and `privacy: [Finding]` (D37, always present, maybe empty — see [Privacy findings](#privacy-findings-privacy-d37)). **400** if the txid isn't 64 lowercase hex, **404** if it is neither stored nor pending. Read-only. |
| `GET /api/privacy` | session | Your coins' privacy, from one computation: every unspent coin's notes (D40), the groups an observer could link and what you can do (D41), each wallet's fingerprint (`wallets`, D43, see [Wallet fingerprint](#wallet-fingerprint-privacyfingerprintrs-d43)), `next_spend` (D53: `{checking, unchecked}` — the setting, and how many of your payments can't be decided yet) and, with a Lightning node, `lightning` (D50, see [Lightning privacy](#lightning-privacy-privacylightningrs-d50)) — see [Coin privacy](#coin-privacy-privacy-d40) and [The Privacy tab](#the-privacy-tab-privacy-d41). Fetched by Coins and Privacy only. Read-only, no network request. |
| `GET /api/privacy/history?coin=<txid>:<vout>` | session | One coin's history (D42), held or spent: its steps back through your transactions — see [A coin's history](#a-coins-history-privacyprovenancers-d42). Strict reference (400), not yours or unknown (404). Read-only, no network request. |
| `GET /api/labels` · `POST /api/labels` · `GET /api/labels/coins` · `GET /api/labels/forget-preview` · `POST /api/labels/export` · `POST /api/labels/import` · `…/import/confirm` · `…/import/cancel` | session; POSTs Origin; body limits | The labels (D34) — see [Labels](#labels-d34). |
| `GET /api/config` | session | The decrypted config plus, per wallet, its `id` (D21), `kind` (the type label from the parsed descriptor, `config::wallet_kind`), `multisig` and `first_address` (index 0 of its first chain: a change wallet's is a change address) — display only; `source` / `chain` come with the wallet (D49), the vault format is unchanged (D32) — and `dust_threshold_sats` (D37). The DB key is never part of it. `lightning` (D45): `null`, or `{ onion, port, calls, missing, cert_pinned }` — **never the macaroon or the certificate**. |
| `GET /api/lightning/accounts` | session; one at a time (`AppState::ln_accounts`, 429) | Reads your node's on-chain wallet accounts **now** (`WalletKit.ListAccounts` over Tor — only on Settings' button, D48) and answers `{ missing: null \| "/walletrpc.WalletKit/ListAccounts", proposal: { accounts: [{name, kind, path, receive, change, watch_only, skipped, wallets: [{name, descriptor, id, chains, watched_by, source, chain, mark: [{id, source, chain}]}], gap: [{chain, derived, needed}]}], gap_limit, gap_needed } }`. A macaroon without the call: `missing`, nothing sent. **Changes nothing** — the page saves the ticked wallets through `POST /config`. **404** no node; **502** the node's reason. The operation task owns the permit until the node read and proposal finish, including when the browser disconnects. See [Watching the node's wallet](#watching-the-nodes-wallet-d48). |
| `GET /api/lightning` | session | The Lightning snapshot (D45), from memory: `{ state: not_configured\|connecting\|connected\|syncing\|offline\|refused, error, retry_at, last_contact, node, balance, channels, pending, closed, history: {payments, invoices, loading, capped} \| null, latest: [≤ 3 movements] (D46), unavailable: [{feature, reason}], version }`; `node.announced` = the node's announced addresses **counted by kind** `{onion, ipv4, ipv6, other}` (never the addresses), channels' `taproot`, pending channels' `private` / `taproot` (D50); with a node, `privacy_findings` = how many node findings the Privacy tab shows (a few indexed queries; a failure leaves it out). No macaroon, certificate or onion. The page reads it at start and on `event: lightning`. Never counts as activity. |
| `POST /api/wallet-id` (JSON `{descriptor}`) | Origin; session | The wallet id (D21: the canonical descriptor's checksum, `config::wallet_id`) the descriptor — trimmed — would have: exactly what a config save compares in `ownership::forgotten_ids`. Settings asks it for every descriptor whose text changed before it warns that a save deletes a wallet's history, so an equivalent re-typing (`84'` → `84h`, a `#checksum` added) is the same wallet, as on the server. A POST so the descriptor (it carries the xpub) never sits in a URL. **400** with the parse error (`not a valid descriptor: …`) or for a malformed body, **413** past 16 KiB. Read-only; not activity. |
| `GET /api/receive?wallet=<id>&index=<n>` | session | The Receive view's address (D32): `{ wallet, index, address, uri: "bitcoin:<address>", max_index, label }` (`label`: yours for that address, D34) — the **lowest unused** receive (chain 0) address: not in `addresses`, not (while Live) a pending coin's index or a pending tx's owned output. With `index`, the first unused one **at or after** it (the page's *Next address*; the server keeps no state). Never past `max_index` = last used receive index + `gap_limit` (`gap_limit − 1` when none is used; never above 99 999) → **409** with the reason. Your node's wallet → **409** *take its addresses from your node* (it only sees payments to addresses it derived itself); a wallet that is only a change chain → **409** (D49). **400**: no or unknown wallet, `index` not plain digits ≤ 100 000, a duplicate parameter. Derivation + DB read on the blocking pool. Read-only. |
| `GET /api/receive/qr?wallet=<id>&index=<n>` | session | The same pick, as an SVG QR code (`Content-Type: image/svg+xml`, `no-store`) of `BITCOIN:<UPPERCASE ADDRESS>` (bech32 is case-insensitive; upper case lets QR use its denser alphanumeric mode) — base58 addresses keep `bitcoin:<address>`. Rendered by the `qrcode` crate; it only ever encodes an address the server derived. Header-only like every gated route: the page fetches it through `api()` and shows the SVG from an object URL (`img-src blob:`, D51) — an `<img src>` to it would send the cookie alone and get a 401. Same errors as above. |
| `POST /config` (JSON, ≤ 256 KiB) | Origin; session **and** passphrase; KDF slot | Validates on the blocking pool (**400**, incl. D29's onion/proxy rules and the 50-wallet / 4,096-byte caps), takes the KDF slot (**429** if busy), then re-checks the session and captured config (**401** if the session changed, **409** if another save changed settings; nothing changed in either case). Then, in order, in a task of its own that a dropped request can't cancel ([the config save](#the-config-save-post-config)): **stop the engine** (so no engine write and no rescan — which needs a running engine — can touch the purge) → re-verify the passphrase (**403** if wrong, throttled 1 s) → re-encrypt the vault (same DB key, taken from that decryption) → forget the removed wallets in the DB — history **and labels**, D34 — (D44: only after the vault write; a purge that fails then is logged, and the next unlock's `reconcile` finishes it) → swap the in-memory config → **restart the engine** with the config in force (the one the vault holds: the new one; the old one if the vault write failed) → on success, drop the labels import waiting for its confirm (`drop_pending_import`). The KDF slot is held throughout, which also keeps an import confirm out (it takes the slot too). **409** if the vault on disk is in an old format (`OLD_VAULT_MSG`) or another save changed settings during validation; **500** if the vault can't be written, and with the session locked if the sequence fails unexpectedly (a panic). Counts as activity. |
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
   that holds them all: the request's `Creds` (cookie + page key, read from the request head by
   a `FromRequestParts` extractor) must match the current session, else **401** — before the
   handler runs, so before a large body is read. A route added to that router can't forget it;
   a test walks every one (`GATED_ROUTES`), and another checks that list against the router's
   own source. Each refusal is one stderr line, `session: refused <METHOD> <route pattern> (401:
   …)` — the pattern (`/api/transactions/{txid}`), never a path value, a query or a key.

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
matches ([Labels](#labels-d34)).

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

**Why two credentials** ([D44](adr/0044-hardening.md)): cookies are not isolated by port, so any other local web
server the user opens while unlocked receives the cookie and could replay it from a plain client
(the guards stop browsers, not plain clients). The page key never leaves this origin:
`localStorage` is scoped to scheme + host + **port** and shared by this origin's tabs, and a
browser adds no custom header by itself. The key is minted per session (useless after Lock,
auto-lock or a restart); the page forgets it on Lock, on the `locked` event and on any 401. A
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
  H->>H: session (401, before the body), validate + forgotten ids (blocking pool, 400)
  H->>H: KDF permit (429), then same DB and config? session 401 / changed settings 409, nothing changed
  H->>S: tokio::spawn — the permit moves in
  S->>C: tokio::spawn
  C->>C: take this session DB's engine and stop it
  C->>B: run_blocking: verify passphrase → write vault → purge → align chains (D49)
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
  old one on any error it returns — wrong passphrase, or a vault write that failed. **The vault
  write comes first, the purge after (D44):** a failed (or crashed) vault write has deleted
  nothing — above all no label, the one thing a rescan can't bring back. A purge that fails
  after it doesn't fail the save: it is logged, and `ownership::reconcile` at the next unlock
  forgets every wallet id the vault's config no longer has (its `addresses`, history and
  labels). `VACUUM` is best effort (logged): `secure_delete` already overwrote the rows. An
  engine is restarted for the config in force either way (`Engine::start` can't fail; a
  connection problem shows in its phase).
- **The Lightning node (D45).** `GET /api/config` never returns the macaroon or the certificate,
  so a save can't send them back: `lightning` absent from the body = **keep** the node of the
  config in force; present = the Lightning section's change (`LightningPayload::merge`): new
  macaroon (hex) and certificate (PEM → DER) only when sent, else the stored ones; `remove`
  clears it. The merged config is validated with the rest. After the vault write,
  `Lightning::apply` restarts the poll task only if the node's settings or the Tor proxy changed.
  **D46:** the task is *suspended* before the vault write (its generation moves on, so nothing
  it has in flight can write afterwards) and restarted after; with no node left in the saved
  config, `access::save_config` deletes the Lightning history after the vault write.
- **Unknown outcome → locked.** A panic in the sequence (in the blocking work or after it)
  means nobody knows how far it got: the session is locked (`lock_session_of`), and the next
  unlock reads the vault.
- **Session replacement while validating or saving.** A Lock + new unlock may replace the session
  during validation, before the save owns the KDF slot. Another save may also change this session's
  config while this save validates. Immediately after acquiring the slot, the save checks both the
  active session's DB and its captured config (`Arc::ptr_eq`): a different session answers **401**;
  settings changed meanwhile answer **409** (*settings changed meanwhile — reload*). Either refusal
  changes nothing — no engine stop, vault write or purge. Engine removal is scoped to that DB as
  well. Once the commit holds the slot, no other unlock or setup can replace the session and no
  second save can change its config. Lock, logout and auto-lock may still take it away mid-save
  (the save already took its own engine out and stops it itself). Every later step checks the
  session is still this save's DB, so nothing is restarted for a locked session; the vault write
  lands and is what the next unlock reads.

### Idle auto-lock (D28)

- `AppState.last_activity` is set by `POST /api/activity` and by the user-initiated POSTs
  (setup, unlock, config save, change passphrase, rescan, the label writes, export and import)
  — never by a GET, and never by an open event stream, so a page left open can't keep the app
  open.
- A tokio task (`auto_lock_task`) checks every 30 s. `auto_lock_tick(state, now)` (the clock is
  a parameter, so tests use a fake one) runs **exactly the Lock path** when
  `now − last_activity > auto_lock_minutes + 60 s`.
- The 60 s grace matches the page's heartbeat throttle: `app.js` sends `POST /api/activity` on
  `keydown`/`pointerdown`/`pointermove`/`wheel` at most once a minute, so the last report can
  be up to a minute older than the last real input. Without the grace, a 1-minute setting could
  lock a user who is active.
- The session's event streams get `locked` at once and the page goes to the unlock screen.

### Errors

Errors map to `AppError(StatusCode, String)`; the common three have constructors —
`AppError::locked()` (401 `locked`), `::bad(msg)` (400) and `::internal(e)` (500, the error's
text). The frontend renders the message text with
`textContent` (never `innerHTML`), with its own wording for 403/429 (a 409 shows the server's
text). A 401 on a data route (or on `/api/live` after the event stream failed) makes the page
forget its page key and navigate to `/`.

**Two kinds of 403.** Inside a session a wrong passphrase is a 403 (a 401 would mean "locked"),
and so is a request the guards refuse. The page tells them apart by the body: the Origin
guard answers exactly `ORIGIN_REFUSED` (`forbidden: request origin not allowed`), the Host
guard nothing; `app.js` `failure()` compares with the same constant (a Rust test keeps the two
equal) and says *This request was blocked: reload the page from http://127.0.0.1:<port>*
instead of *Wrong passphrase*. A 429 gets the page's own wording (*Busy — another passphrase
check is running…*); a 400 shows the server's reason.

---

## Data at rest

### Location (D22)

Both files live in one **data directory**, resolved once at startup and carried in
`AppState.paths` (`paths::Paths`) — never a global constant, never the working directory.

- **Default:** `dirs::data_dir()` + `bradar` — macOS
  `~/Library/Application Support/bradar`, Linux `$XDG_DATA_HOME/bradar` or
  `~/.local/share/bradar`. `--data-dir <path>` overrides it (made absolute). Arg parsing is
  a few dozen lines (`cli::parse_args`, `OsString`-based); unknown args or bad values → usage +
  exit 2, before anything touches the disk.
- **Private:** `ensure_private_dir` creates it `0700` (`DirBuilderExt::mode`) or tightens a
  looser existing one to `0700` with a warning. Both files are `0600` on Unix. Startup prints
  the data dir path — paths only.
- **One-time move (D60):** before the default folder is used, `paths::move_legacy_dir` renames
  `<base>/btc_tracker` to `<base>/bradar` — the same parent, so atomic — while holding the old
  folder's lock (D44); a running copy therefore refuses the move. If both folders exist, the new
  one is used and the old one is left untouched with a warning. A failed lock or rename stops
  startup: the app never starts on an empty new folder, which would look like a first run.
  `--data-dir` never triggers the move. The move is temporary: it goes once every
  existing folder has had a release to pass through it (D38).

### `vault.age` — config + DB key (D15, D23)

`toml::to_string(&VaultContents)` → `age` passphrase encryption (scrypt KDF + AEAD, salt
embedded). The passphrase *is* the key: no hash or copy of it is stored, and a wrong passphrase
simply fails to decrypt. The vault is written via `vault.age.tmp` next to it (created `0600`,
`sync_all`, then `rename` over the target, then the containing directory is opened and `sync_all`
called), so a crash mid-save never leaves a truncated vault and the replacement's directory entry
is persisted. A directory-sync failure after the rename is logged and the save still succeeds:
the new vault has already replaced the old one.
Format 2:

```toml
format = 2
migration_pending = false       # always false; true is refused (see below)
db_key = "<64 lowercase hex>"   # 256 bits from the OS CSPRNG
[config]                        # the unchanged Config: wallets, tor_proxy, …, gap_limit
```

`vault::load` returns the `VaultContents` or a typed error: `WrongPassphrase` (didn't decrypt),
`OldFormat` (a plaintext with no `format` field — a bare `Config` from before D23 — or with
`migration_pending = true`, a vault left half-way through that era's key move), or a plain error
for a higher `format` (a newer app wrote it). None of them touches the file; unlock turns them
into the refusals of [Which data opens](#which-data-opens-d38). `migration_pending` is kept so
the on-disk format stays exactly as it is. `gap_limit`, `auto_lock_minutes` and `dust_threshold_sats` have
serde defaults, so a stored config without them still loads (D38). The plaintext is held in `Zeroizing`
buffers (decrypt output, TOML text); copies inside `age`/`toml` are out of reach (best
effort). Ciphertext and decrypted plaintext are each capped at 1 MiB: an oversized file is refused
from its metadata before its contents are read, a take bound covers growth during the read, and the
plaintext reader has the same ceiling. Fifty maximum-length descriptors need about 200 KiB, so
this leaves ample room for the remaining config and age overhead.

### `history.db` — the transaction graph and your labels (D16, D34)

SQLite via `rusqlite` with bundled SQLCipher (4.x: the file format is SQLCipher 4's), keyed
with the vault's **raw key**:
`PRAGMA key = "x'<64 hex>'"` (the SQL text in a `Zeroizing` buffer), so SQLCipher uses the 256
bits directly and runs no KDF — the passphrase never reaches SQLCipher. The first read after
keying (the schema-version check) is what verifies the key. Every open also sets
`PRAGMA secure_delete = ON` (per connection), so deleted rows are overwritten with zeros rather
than just unlinked, and **`PRAGMA cache_size = -65536`: a 64 MiB page cache** (D47). Every page
read from the file is decrypted and its HMAC checked, and the OS file cache only holds
ciphertext, so with SQLite's default 2 MB a whole-history query (privacy, the chart, the coins)
decrypted the same pages again and again — 4–7× slower from about 10,000 transactions up. The
cache fills only as pages are read (a small DB takes a few MB) and is freed when the connection
closes at Lock.

**The file format is pinned by a fixture.** `tests/vectors/history_v9_sqlcipher.db` is a
schema-v9 DB (test key, test data) written by an older build — rusqlite 0.40.2, SQLCipher
4.14.0. Every build must open it through `store::open` and read every row back
(`storage/store/fixture_tests.rs`), and the test asserts SQLCipher's major version is 4. A dependency
upgrade that changed the encryption format or how the raw key is applied fails there, not on
someone's real `history.db`. The fixture is never regenerated.

**Not only a cache any more (v8, D34).** Since the `labels` table, `history.db` holds data the
node can't give back. The transaction graph is still rebuilt by the live engine; the labels are
backed up by a labels export (age-encrypted BIP329). That is why the user guide's backup advice
is *`vault.age` + a labels export*, and every "move `history.db` away" step says to export
labels first.

### Key hierarchy (D23)

```mermaid
flowchart LR
  pass["Your passphrase"] -- "scrypt (age)" --> vault["vault.age<br/>config + db_key"]
  vault -- "db_key: 256 random bits" --> key["SQLCipher raw key<br/>x'64 hex' — no PBKDF2"]
  key --> db["history.db"]
```

The DB is never keyed by the passphrase through SQLCipher's PBKDF2, which is far cheaper to
brute-force offline than the vault's scrypt: an attacker holding only
`history.db` faces a random 256-bit key; one holding both files must still go through scrypt.
Consequences: `vault.age` is needed to read `history.db` (lose the vault → rebuild the history
by syncing, and the labels from an export), and changing the passphrase re-encrypts only the
vault. Rationale: [D23](adr/0023-db-key-vault.md).

```mermaid
sequenceDiagram
  autonumber
  participant P as Page
  participant H as server/
  participant A as storage/access.rs
  participant V as vault.age
  participant S as history.db
  Note over P,S: Setup — POST /setup
  P->>H: config + passphrase (JSON, Origin checked)
  H->>H: validate config (400), passphrase at least 12 chars (400), take the KDF slot (429)
  H->>A: create — on the blocking pool
  A->>A: DbKey::generate — 32 bytes from the OS CSPRNG
  A->>V: age-encrypt format 2 with config + db_key — scrypt, 0600 temp file, fsync, rename, fsync folder
  A->>A: a history.db already there without a vault? → 409, nothing written
  A->>S: open with the raw key, run the migrations up to v15
  H->>H: reconcile ownership, open the session, start the live engine
  H-->>P: 200 + session cookie
  Note over P,S: Unlock — POST /unlock
  P->>H: passphrase (form, sent by fetch)
  H->>A: open — on the blocking pool, in the KDF slot
  A->>V: age-decrypt — scrypt
  alt wrong passphrase
    H-->>P: 401 after a 1 s throttle
  else old-format vault, a non-mainnet descriptor key, or a config breaking the onion/proxy rule
    H-->>P: 409 with what to do — both files unchanged
  else right passphrase
    A->>S: read-only peek — PRAGMA key = x'…', user_version (verifies the key)
    opt a hot journal (the app stopped mid-write, D47)
      A->>S: the same read through a read-write open (no CREATE) — SQLite rolls the journal back
    end
    alt schema below v8, or newer than this app
      H-->>P: 409 with what to do — history.db unchanged
    else v8 (up to v15)
      A->>S: open read-write, run any pending migration (v8 → v9 → v10 → v11 → v12 → v13 → v14 → v15)
      H->>H: reconcile, open the session, start the live engine
      H-->>P: 200 + session cookie
    end
  end
  Note over P,S: Change passphrase — POST /passphrase
  P->>H: current + new
  H->>A: change_passphrase
  A->>V: decrypt with current, re-encrypt the same contents under new
  Note right of S: history.db is not touched
```

#### Which data opens (D38)

Unlock (`access::open`) and Setup (`access::create`) open only what this version can use as
it is; everything else is answered with **409** and a message saying what to do, and the files
are only **read** — byte-identical afterwards (tested: SHA-256, size, mode and mtime of every
file in the data dir).

| Found | Answer |
|---|---|
| A current vault (format 2, flag off) whose descriptors have mainnet extended keys and whose config passes the onion/proxy rules, over a `history.db` at schema **8** (`store::BASELINE_VERSION`) up to the latest | Opens; any pending migration runs |
| A current vault and **no** `history.db` | Opens; a new DB is created through every migration |
| `vault.age` in the old format (`vault::OldFormat`) | 409 `OLD_VAULT_MSG`: move `vault.age` and `history.db` aside, set up again |
| A stored descriptor with a non-mainnet extended key | 409: move both aside, set up again with mainnet descriptors |
| A stored config that breaks D29 | 409: move both aside, set up again with an onion host, an Electrum port from 1 to 65535 and a local proxy |
| `history.db` below schema 8 (`SchemaRefusal::TooOld`) | 409: move `history.db` aside, unlock again (rebuilt from the node), import a labels export |
| `history.db` newer than this app knows (`SchemaRefusal::TooNew`) | 409: run that newer version, or restore the copy made before it |
| Setup next to a `history.db` with no `vault.age` | 409 `ORPHAN_DB_MSG`: move it aside, or put its vault back |

The DB check is `store::check_version`: a connection opened with
`SQLITE_OPEN_READ_ONLY`, keyed, reading `PRAGMA user_version` — which also verifies the key —
before `connect` creates, writes or re-permissions anything. Version 0 is treated as new: each
migration commits together with its version bump, so a version-0 file holds no data (e.g. a
zero-length file left by a crash during setup). A wrong key fails in the same peek, also without
writing.

#### Crash recovery: a hot journal (D47)

`history.db` runs in SQLite's default **rollback-journal** mode (`journal_mode=delete`): before a
write changes a page of the DB file, the page's original is copied to `history.db-journal`; a
commit deletes the journal. If the app stops mid-write (killed, a crash, a power cut), the
journal stays behind — a **hot journal** — and the DB file may hold half of that write. The next
connection that reads must first copy the originals back (the *rollback*): that is SQLite's own
crash recovery, and it returns the file to its last committed state.

A read-only connection is not allowed to do it: its first read fails with
`SQLITE_READONLY_ROLLBACK` (extended code 776), which used to make every unlock answer 500
("attempt to write a readonly database") until the journal was dealt with by hand.
`check_version` now keeps the read-only peek and, **only on that error**, reads the version
again through a connection opened `SQLITE_OPEN_READ_WRITE` **without** `SQLITE_OPEN_CREATE`;
its first read performs the rollback. Then the same checks apply — a schema outside 8…latest is
still refused with its 409, the file being in its last committed state. Every other error is
answered as before.

The rollback copies the journal's page images back **as they are**: SQLCipher journals the
*encrypted* pages, so the rollback decrypts nothing and doesn't depend on the key — a wrong key
(which can't happen with the vault's own key, but is tested) still fails to open, after
restoring exactly the committed bytes. Tested with a real hot journal made deterministically
(`store::hot_journal_copy`: a write larger than an 8-page cache, the DB and its journal copied
before the commit): the read-only peek fails with 776, `open` succeeds, committed rows stay,
uncommitted ones are gone, the journal is gone, `integrity_check` is `ok`; a wrong key leaves
the committed bytes; and `POST /unlock` on such a data folder answers 200.

**Changing the passphrase** (`access::change_passphrase`) decrypts the vault with the current
passphrase, checks the new one, and re-encrypts the same `VaultContents` under it (atomic
write). The DB file is not touched (tested byte-for-byte). A vault in the old format is refused
with the same 409 as at unlock.

### Schema (v15)

Current `user_version` = **15**. Ownership and label references are logical links (JOINs on a
column's value), not SQL foreign keys — dotted lines below.

```mermaid
erDiagram
  txs ||--o{ outputs : "has every output"
  txs ||--o{ inputs : "has every input"
  outputs |o..o| inputs : "spent by (prev_txid, prev_vout)"
  addresses |o..o{ outputs : "owns, by address"
  addresses |o..o{ inputs : "spends from, by address"
  labels }o..o| txs : "type tx: ref = txid"
  labels }o..o| outputs : "type output or input: ref = txid:vout"
  labels }o..o| addresses : "type addr: ref = address"
  txs ||..o{ next_spends : "your spend: txid"
  txs {
    TEXT txid PK
    INTEGER height "1 confirmation or more"
    INTEGER block_time
    INTEGER fee "NULL for a coinbase"
    INTEGER vsize "v6"
    INTEGER version "v9, nVersion"
    INTEGER locktime "v9, nLockTime"
  }
  outputs {
    TEXT txid PK
    INTEGER vout PK
    INTEGER value
    TEXT address "indexed, v3"
  }
  inputs {
    TEXT txid PK
    INTEGER vin PK
    TEXT prev_txid "indexed with prev_vout"
    INTEGER prev_vout
    INTEGER value "v2"
    TEXT address "v2, indexed v7"
    INTEGER sequence "v9, nSequence"
    INTEGER low_r "v9, 0/1, NULL unknown"
  }
  addresses {
    TEXT address PK
    TEXT wallet_id "descriptor checksum"
    INTEGER chain
    INTEGER addr_index
    TEXT status "v7, Electrum status"
  }
  meta {
    TEXT key PK
    TEXT value
  }
  labels {
    TEXT type PK
    TEXT ref PK
    TEXT label "NULL = spendable only"
    TEXT origin
    INTEGER spendable
    TEXT wallet_id "addr labels"
  }
  next_spends {
    TEXT txid PK "your spend"
    INTEGER vout PK "the payment"
    TEXT state "v14"
    INTEGER checked_height
  }
```

| Table | Columns | Notes |
|-------|---------|-------|
| `txs` | `txid` PK, `height`, `block_time`, `fee`, **v6:** `vsize` | Only confirmed txs are stored (D18), from 1 confirmation; the live engine moves a row whose height a reorg changed and deletes one no longer confirmed (D27); `fee` is `NULL` for coinbase. `vsize` = virtual size in vB (`bitcoin`'s `Transaction::vsize`, weight/4 rounded up), set by every insert (D26); the API still reads a `NULL` as unknown. Index on (`height`, `txid`) (**v5**, the transaction list's order). **v9:** `version` (`nVersion`, signed) and `locktime` (`nLockTime`), set by every insert from the decoded tx; `NULL` = a row stored before v9, read as unknown — no fingerprint (D43). |
| `outputs` | (`txid`, `vout`) PK, `value`, `address` | **Every** output of a stored tx. Whether it is ours is never stored (D21). Index on `address` (**v3**, the ownership JOIN). **v4** dropped the legacy positional stamps `wallet`/`chain`/`addr_index` and their index. |
| `inputs` | (`txid`, `vin`) PK, `prev_txid`, `prev_vout`, **v2:** `value`, `address` | The spent outpoint plus its resolved value/address (both `NULL` for a coinbase; `address` alone `NULL` for a non-standard script); the API reads any other `NULL` as unknown. Index on (`prev_txid`, `prev_vout`); **v7:** on `address` ("which stored txs spend from this address?"). **v9:** `sequence` (`nSequence`, a `u32` in an INTEGER) and `low_r` (1 = every ECDSA signature low-R, 0 = not, `NULL` = Taproot, unknown script, unparseable, or stored before v9 — `privacy::fingerprint::low_r`, D43). |
| **v3** `addresses` | `address` PK, `wallet_id`, `chain`, `addr_index`, **v7:** `status` | Every **used** address of every configured wallet, under the wallet's id. The ownership source of truth. Index on (`wallet_id`, `chain`, `addr_index`). `status` = the Electrum status of the history the store last mirrored for it (`NULL` = not processed yet, or cleared by a rescan); saved only together with the store changes it stands for (D27). An address whose history becomes empty (every tx it had vanished in a reorg) has its row removed — it is unused again. |
| **v3** `meta` | `key` PK, `value` | Key/value flags. `rescan_refetch` = a rescan from scratch began (written with `clear_statuses`, in one transaction) and its catch-up hasn't completed; removed when it does (D44). `ln_node` = the node pubkey the Lightning rows belong to; `ln_older_payments` / `ln_older_invoices` = `done` or `capped` once the older entries were all fetched (D46). |
| **v10** `ln_payments` | (`node_pubkey`, `idx`) PK, `payment_hash`, `amount_msat`, `fee_msat`, `status`, `created`, `settled`, `destination` | Your node's payments (D46): `idx` = LND's `payment_index`; `status` `in_flight` \| `succeeded` \| `failed`; `destination` = the last hop of the succeeded attempt. Indexes on (`node_pubkey`, `created`, `idx`), (`node_pubkey`, `payment_hash`), (`node_pubkey`, `status`, `idx`). See [Lightning payments](#lightning-payments-d46). |
| **v10** `ln_invoices` | (`node_pubkey`, `idx`) PK, `payment_hash`, `amount_msat`, `status`, `created`, `settled`, `expires`, `memo`, `keysend`, **v13:** `route_hints` | Your node's invoices: `idx` = `add_index`; `status` `open` \| `settled` \| `canceled`; `amount_msat` = paid when settled, asked otherwise; `memo` ≤ 1,024 bytes, `NULL` for keysend / AMP; `route_hints` = how many route hints it carried (`NULL` = stored before v13, refilled by a rescan from scratch, D50). Indexes on (`node_pubkey`, `settled`, `idx`), **v11:** (`node_pubkey`, `payment_hash`, `idx`) — the hash lookups, the Payments memo in `idx` order —, (`node_pubkey`, `status`, `idx`). |
| **v12** `ln_channel_txs` | (`node_pubkey`, `txid`, `role`, `channel_point`) PK, `peer_pubkey`, `capacity`, **v13:** `public`, `taproot` | Your node's channel transactions (D48): `role` `open` \| `close` \| `sweep`; `channel_point` = the funding outpoint. Filled each poll round from the channel lists; purged with the payments. Indexes on (`txid`) and, **v15**, (`node_pubkey`, `channel_point`) for learning channel facts. `public` / `taproot` (D50): 1 / 0 as the node said while the channel was open, `NULL` = not known (never read as private). See [Channel transactions](#channel-transactions-d48). |
| **v14** `next_spends` | (`txid`, `vout`) PK, `state`, `spender_txid`, `version`, `rbf`, `locktime_kind`, `segwit`, `spender_height`, `checked_height` | What your server said of each payment output of your spends (D53, [Change found by its next spend](#change-found-by-its-next-spend-privacynext_spendrs-d53)): `state` `unspent` \| `spent` \| `unknown_busy` \| `error`; for `spent`, the spender's id and its four settings (`locktime_kind` `zero` \| `height` \| `time`) and block (`NULL` in the mempool); `checked_height` = the tip when asked. Written only while `txid` is stored; deleted with its spend (a vanished tx, a wallet removal's purge `purge_next_spends`, the reconcile at unlock) and cleared by a rescan from scratch. |
| **v8** `labels` | (`type`, `ref`) PK, `label`, `origin`, `spendable`, `wallet_id` | Your BIP329 labels (D34). `ref` canonical per type; `label` NULL = a row that only carries an imported `spendable`; `wallet_id` = the owner of an `addr` label (for an address not used yet). See [Labels](#labels-d34). |

**Migrations** are an append-only array `MIGRATIONS` in `storage/store/migrations.rs`: entry *i* upgrades version
*i* → *i+1*; `migrate()` runs every entry above the DB's `PRAGMA user_version`, each in its own
transaction together with its version bump. Never edit a shipped entry — add a new one.
Migrations run at open, *before* `reconcile`. **Baseline (D38):** an *existing* DB opens only at
`BASELINE_VERSION` = **8** or later — older and newer ones are refused untouched
([Which data opens](#which-data-opens-d38)) — so an existing DB runs at most the v9 to v15 steps (the
previous version's v8 → v9 → v10 → v11 → v12 → v13 → v14 → v15), and the earlier steps only ever run in full, on a new DB. Before 1.0 they are squashed into one baseline schema
([D38](adr/0038-pre-release-compatibility.md)).

| Version | Change | Why |
|---|---|---|
| v1 | `txs`, `outputs` (with `wallet`/`chain`/`addr_index` stamps), `inputs`; indexes `idx_inputs_prev`, `idx_outputs_owned` | The initial transaction graph. |
| v2 | `inputs.value`, `inputs.address` | Fees *and* future privacy analysis read input provenance from the store without refetching. |
| v3 | `addresses`, `meta`, `idx_addresses_wallet`, `idx_outputs_address` | Wallet identity by descriptor id; ownership derived (D21). |
| v4 | drops `idx_outputs_owned`, then `outputs.wallet`, `outputs.chain`, `outputs.addr_index` (`ALTER TABLE … DROP COLUMN`) | Nothing after v4 can read the stamps even by mistake. Needs SQLite ≥ 3.35; the bundled SQLCipher builds SQLite 3.54.1 (`Cargo.lock`), and the test `bundled_sqlite_supports_drop_column` fails if a dependency downgrade drops below 3.35. |
| v5 | `idx_txs_height_txid` on `txs(height, txid)` | The transaction list's order (D25); additive. |
| v6 | `txs.vsize INTEGER` | Fee rate (D26). |
| v7 | `addresses.status`, `idx_inputs_address` | The live engine (D27): a `NULL` status means "process this address at the next catch-up". |
| v8 | `labels` | Your labels (D34) — the first data the node can't give back. |
| v9 | `txs.version`, `txs.locktime`, `inputs.sequence`, `inputs.low_r` | The wallet fingerprint (D43). No fill-in: older rows stay `NULL` until a rescan from scratch stores every tx again. |
| v10 | `ln_payments`, `ln_invoices` + their indexes | Your Lightning payments and invoices (D46); additive. The committed v9 fixture is migrated on a copy by its test. |
| v11 | `idx_ln_invoices_hash_idx` on `ln_invoices(node_pubkey, payment_hash, idx)`; drops `idx_ln_invoices_hash` | The Payments list's memo lookup ("the first invoice with this hash", in `idx` order) walked the primary key — every invoice for every payment row, 1–2 s a page at 100,000 payments; now one index search (D47). Its first two columns serve every lookup the dropped index served (`EXPLAIN QUERY PLAN` asserted by `lightning::store`'s `the_hash_lookups_use_the_memo_index`). The v9 fixture migrates on a copy to v11. |
| v12 | `ln_channel_txs` + `idx_ln_channel_txs_txid` | Your channels' opens, closes and sweeps (D48), so Activity and a coin's history can name them; additive. The v9 fixture migrates on a copy to v12. |
| v13 | `ln_channel_txs.public`, `ln_channel_txs.taproot`, `ln_invoices.route_hints` (three `ALTER TABLE … ADD COLUMN`, one transaction) | What your node shows an observer (D50): publicity and Taproot are only readable while a channel is open, so they are kept; route hints counted. Older rows stay `NULL` (unknown); a rescan from scratch refetches the invoices. The v9 fixture migrates on a copy to v13. |
| v14 | `next_spends` (one `CREATE TABLE`, one transaction) | Change found by its next spend (D53): your server's answers, kept so each payment is asked once (re-asked only when it can still change). Additive. The v9 fixture migrates on a copy to v14. |
| v15 | `idx_ln_channel_txs_node_point` on `ln_channel_txs(node_pubkey, channel_point)` | Channel facts (D50) spread with one set-based update: the index serves both the per-channel aggregate and the rows that can learn a fact. No channel history is pruned. Additive. The v9 fixture and a populated v14 fixture migrate on copies to v15. |

### Wallet identity and ownership (D21)

A wallet's **id** is the 8-character BIP-380 checksum of its canonical descriptor
(`config::wallet_id`: parse as `Descriptor<DescriptorPublicKey>`, print with miniscript's
`Display`, take the part after `#`). Re-printing normalizes `h`/`'`, an optional pasted checksum
and hex case, so one wallet = one id; names and list order play no part.

**Mainnet keys at every input boundary.** `Config::validate` walks every key of every parsed
descriptor at setup and config save: each extended key must have `NetworkKind::Main`, including
every cosigner and both single-path and multipath forms. Raw public keys have no network marker
and stay accepted. `Config::check_connection` repeats the key check when a vault opens and before
the live worker connects. This keeps `descriptor_address`'s mainnet derivation from ever receiving
a testnet extended key.

**Ownership is derived, never stamped.** An output is ours iff its `address` is in `addresses`;
the queries JOIN on it:

- **UTXOs** (`current_utxos`): owned outputs that no stored input spends, each with its
  `wallet_id`, `chain`, `addr_index`.
- **Balance over time** (`balance_over_time`): +value at each owned output's tx time, −value at
  the time of the tx that spends it. Deltas with the same timestamp are netted before the running
  sum, giving one deterministic point per timestamp.
- **Store-first portfolio** (`portfolio::portfolio_from_stored`): maps `wallet_id` → the
  wallet's position in the **current** config at render time (positions are never stored), so
  renaming/reordering is harmless.

**Invariant:** `addresses` only holds wallets present in the current config, so no query needs
an extra filter. It is kept by:

1. **Validation** — `Config::validate` rejects duplicate ids and any address shared by two
   wallets in indices 0..20 of every chain (400 on `/setup` and `/config`).
2. **Discovery** (the live engine's catch-up and gap extension) records only used addresses
   (`store::record_addresses`, one transaction). Same id → no-op; a different id →
   `AddressConflict`, which sync turns into an error naming both wallets (the overlap backstop
   beyond index 20).
3. **Forget on remove** (`store::forget_wallets`), on `/config` save for every id in the old
   config but not the new one (editing a descriptor = remove + add). ONE transaction: delete
   those wallets' `addresses` rows, then every tx that no longer touches a remaining owned
   address — no output paying an owned address, no input whose `address` is owned, and no input
   whose `(prev_txid, prev_vout)` leads to a stored output paying an owned address (the path
   for an input row with a `NULL` `address`) — with its outputs and inputs, and the labels
   that go with them (`LabelPurge`, D34). Txs shared with a remaining wallet stay. Then `VACUUM`
   outside the transaction (best effort, D44). **Order** in `/config` (D44): verify the
   passphrase → save the vault atomically → purge. A failed vault write (or a crash before it)
   deletes nothing — no label is lost; a purge that fails, or a crash between the two, leaves
   the new vault over stale rows, which step 4 forgets at the next unlock.
4. **Self-healing at unlock** (`ownership::reconcile`, also at setup): forget every `wallet_id`
   in `addresses` that isn't in the decrypted config, then align the chains (step 5). A reconcile failure is logged
   (`history: ownership check failed …`) but doesn't block unlocking, so the config can still be
   fixed; it retries at the next unlock.
5. **A wallet's chain follows its marker** (D49, `ownership::align_chains`): a single-path
   wallet's addresses all sit on its one chain, numbered by `Wallet::chains` (its `chain`
   marker, absent = 0). When a save changes the marker — the node's change wallet marked
   `change` after it synced as chain 0 — the same save, after the vault write, rewrites that
   wallet's `addresses.chain` in one transaction (`store::set_chains`). Nothing else is keyed by
   chain (outputs, inputs and labels name an address; the engine's cursors and pending overlay
   are rebuilt by its restart) and statuses stay, so nothing is fetched again. A failure is
   logged; the next unlock's reconcile finishes it.

---

## The live engine (`chain/live.rs`, D27)

While the app is unlocked, the store keeps itself in sync — and mirrors the chain, reorgs
included — with no button: a catch-up at open, then incremental updates driven only by the
node's subscription notifications. Rationale: [D27](adr/0027-live-engine.md), [D30](adr/0030-live-updates-sse.md),
[D31](adr/0031-pending-transactions.md).

### Lifecycle and threads

`server::gate::open_session` (after setup or unlock, and after `reconcile`) calls
`live::Engine::start(config, db)`: one `std::thread` named `live-engine`, owning ONE
`ElectrumClient`. The HTTP layer keeps the `Engine` handle in the session; they share:

| Shared thing | What it carries |
|---|---|
| `mpsc` **command channel** | `Command::Stop`, `Command::Rescan { reply }` — `reply` is an `mpsc::Sender<Result<(), String>>` the engine answers when the rescan is done. |
| `Arc<Mutex<LiveState>>` | Phase, tip, the pending overlay and pending txs, `version`, `store_version`, `pending_version`, `progress`, `last_contact`, and the `watch::Sender<LiveView>` it publishes on (D30) — locked only through `util::locked` (poison-tolerant) and only briefly. |
| `Arc<AtomicBool>` **rescanning** | Set by `Engine::rescan` (compare-exchange, so a second request while one is unanswered gets `None` → 409), cleared when the engine answers the waiting rescans or when the command cannot be sent. |
| `Arc<AtomicBool>` **stop flag** | Set by `Engine::stop` / `Drop` together with the Stop command. Shared with the engine's `ElectrumClient` too (`with_stop`, D44): every call checks it between reply lines and before each pipelined chunk and then returns `provider::Stopped`, and block times aren't retried after it — so a long batch (a rescan's refetch, thousands of txs over Tor) ends within one reply after a Lock instead of running on detached. |
| a "done" channel | Its sender lives in the thread: when the thread ends — however it ends — the receiver disconnects. `Engine::stop(wait)` waits on it with `recv_timeout(5 s)` (std's `JoinHandle` has no timed join), joins if it ended, else **detaches** (returns `false`; the HTTP response never hangs). |

**The write gate** makes a detached engine harmless: every DB write the engine does
(`apply_changes`, `record_addresses`, `clear_statuses`) first takes
the DB lock, then checks the stop flag, and refuses (`Stopped`) once it is set. Since a Lock / a
config save sets the flag *before* touching the DB, no engine write can land after it.

### Phases: the state machine

The state machine is drawn in the header of [`src/chain/live.rs`](../src/chain/live.rs) (its one
home, with the API names of the phases); it follows `Worker::run`, `Worker::session`,
`Worker::follow` and `supervise`. What each waiting phase does:

- **Offline** keeps `last_contact`, sets `retry_at`, clears the pending overlay and pending txs,
  and waits out the backoff: 5 s doubling to 5 min, ±20 % jitter, reset after a successful
  catch-up. Commands are still checked every second; a Rescan cuts the wait short.
- **Failed** answers any waiting rescan with the panic text and waits for exactly one command:
  a Rescan restarts the engine, a Stop ends it.
- **TooManyAddresses** (D47): the wallets need more watched addresses than `MAX_SUBSCRIPTIONS`
  (20,000) — every used address plus the unused ones the walk checks past each chain's last used
  one. Retrying would walk to the same ceiling, so there is no backoff and no countdown: the
  engine clears the pending overlay and waits for a Rescan (which walks again) or a Stop; a
  config save with fewer wallets or a lower gap limit starts a new engine. The view carries
  `address_limit`; the error says it in words.
- **Only a config that passes the mainnet-key rules and D29 starts it.** Setup and config save
  validate the config, unlock refuses a stored one with a non-mainnet extended key or one that
  breaks the onion/proxy rule (D38) — so the engine never gets one. `run` still checks
  `Config::check_connection` before connecting, as defense in depth: a breach panics, which
  `supervise` turns into **Failed** (`internal error: not connecting — …`) before anything is sent;
  a Rescan only fails again (tested: the fake node sees no request).

### From the node to the page

```mermaid
sequenceDiagram
  participant N as Electrum node, via Tor
  participant E as Engine thread
  participant Y as chain/sync.rs + storage/store.rs
  participant L as LiveState + watch
  participant H as GET /api/events
  participant P as Page, app.js
  Note over N,P: Catch-up — at open, after a reconnect, after an overflow, as a rescan
  E->>N: blockchain.headers.subscribe
  N-->>E: tip
  loop every wallet and chain, windows of 100
    E->>N: batched blockchain.scripthash.subscribe
    N-->>E: one status per address (null = unused)
  end
  E->>N: batched get_history, changed addresses only
  E->>E: each history must hash to its status (3 retries)
  E->>Y: record_addresses, then apply_histories
  Y->>N: transaction.get (verified), block headers, missing parents
  Y->>Y: ONE SQL transaction — inserts, moves, deletes, statuses
  Y->>L: Committed hook, still under the DB lock
  E->>N: the seed — get_balance + listunspent
  E->>L: overlay, pending txs, phase Live
  L-->>H: latest LiveView (a watch keeps only the newest)
  H-->>P: event: state (at most one per 500 ms)
  P->>P: planReload, then fetch what changed
  Note over N,P: Live — notifications only
  loop until an error, an overflow, a Rescan or Stop
    N-->>E: scripthash or header notification
    E->>E: coalesce for 1 s, last status per scripthash
    E->>Y: process the changed addresses, as above
    E->>N: get_balance + listunspent for the mempool set
    E->>L: update_state, which publishes when the version moved
    H-->>P: event: state
  end
```

### Catch-up

Runs at open, after every reconnect, after an overflow, and as a rescan. Its progress is
published (D30): `Walking { checked: 0 }`, then the running count of addresses subscribed after
each window, then `Processing { done, total }` per chunk; leaving `CatchingUp` clears it.

1. `subscribe_headers` → the tip.
2. For each wallet and chain: the shared gap walk (`gap_walk::walk`) with the **subscribe
   probe** — one batched `blockchain.scripthash.subscribe` per window of 100 addresses, which
   both subscribes and returns each status (`null` = unused). Every probed address is now
   watched (`scripthash → wallet id, chain, index`), unused ones in the window included.
3. Process only the addresses that need it (`needs_processing`, pure): the node's status
   differs from the stored one; or the stored one is `NULL` (never processed); or the address is
   recorded but its status is now `null` (its txs vanished).
4. Seed the pending overlay: unchanged statuses don't say which addresses have mempool entries,
   so one batched `get_balance` **and** one batched `listunspent` over every used address
   (≤ `MAX_SEED_OUTPUTS` = 100 000 entries) find those with **mempool activity** — a non-zero
   `unconfirmed` bucket, a height-0 coin, or a stored coin no longer listed (being spent) — and
   only those, unless this catch-up already fetched them, get their history fetched (batched,
   verified against the walk's status) for their mempool entries (D31); then the overlay and the
   pending transactions are computed (below).

A second open with nothing changed therefore asks for **no history and no transaction** but
those of the addresses with mempool activity (and their pending txs) — tested by request counts,
per address.

### Processing addresses

`Worker::refresh`, in chunks of 100:

1. **Fetch and verify.** Batched `get_history`; each history must hash (`provider::status_of`) to
   the status the node announced. Limited chunks are no larger than the per-minute ceiling, and
   `count_fetches` waits until the sliding window has room for the whole chunk instead of failing
   a legitimate burst. On a mismatch — activity can land between a notification and our fetch —
   re-read the current status (`subscribe_scripthashes`, which re-subscribing just answers) and
   the history, up to `STATUS_RETRIES = 3` times; still wrong → error "node misbehaving" → Offline.
2. Record newly used addresses under their wallet (`record_addresses`; a second owner is the
   `AddressConflict` error naming both wallets).
3. `sync::apply_histories` ([below](#apply_histories)): the correction rules and the new
   statuses in ONE SQL transaction.
4. Update the mempool map (per address, its history's entries at height ≤ 0) and the chain
   cursors (last used index). Step 3's commit already told the engine — under the DB lock — every
   txid the round saw confirmed (see [Pending transactions](#pending-transactions-d31)). The
   address statuses are read **once** per catch-up and updated in memory as each chunk commits:
   an extension pass does not reload the whole table.
5. **Gap-window extension**: for each chain, subscribe further addresses until `gap_limit`
   unused ones follow the last used one (window end `last_used + gap + 1`, in steps of ≤ 100,
   through `advance_index` so `MAX_ADDRESS_INDEX` is an error). Newly subscribed addresses that
   are already used are processed in the same way (loop).

### The live loop

- `wait_notification(poll = 1 s)` — between waits the engine checks its commands, so a Stop is
  seen within a second when idle (during a call, the call's own deadline bounds the delay).
- On a notification it **coalesces** for `coalesce = 1 s`: the last status per scripthash, the
  last tip. A new tip updates the tip (and `version`); statuses of watched scripthashes go
  through [processing](#processing-addresses) (unknown scripthashes are ignored), then the
  pending overlay is recomputed. A burst beyond the history-fetch ceiling is paced, not an
  error: coalescing leaves one queued status per watched address, `refresh` retains the surplus
  in its work set until the sliding window has room, and that set cannot exceed the
  `MAX_SUBSCRIPTIONS`-bounded watched set. The phase stays Live while this work waits; Stop
  interrupts the wait, and a rescan's fresh catch-up covers work not yet processed.
- After 60 s without traffic, `server.ping`.
- A queue overflow (`take_overflow`) ends the loop for a **full re-check** (another catch-up on
  the same connection; at most `MAX_RECHECKS_PER_MINUTE = 3`). A Rescan ends it too.

### Pending overlay

`Pending`. Mempool txs never enter the store (D18). For the addresses in the mempool set
**only**, two batched calls:

- `get_balance` → Electrum's `unconfirmed` bucket, summed per wallet id (checked), non-zero only
  → `amounts` (the balance semantics stay Electrum's: confirmed + signed pending);
- `listunspent` (D30) → per address, every outpoint the node still lists as unspent (`unspent`),
  and each entry at height 0 becomes a **pending UTXO row**
  (`PendingUtxo { wallet_id, chain, index, address, txid, vout, value }`). `listunspent` omits
  outputs a mempool tx spends, so a **stored** coin at such an address that is *not* listed is
  being spent: `Pending::is_spending(address, txid, vout)`. No DB read needed. Bounded: more than
  `MAX_OVERLAY_OUTPUTS = 10 000` outputs → "node misbehaving"; answer counts must match the
  addresses.

Exposed by `GET /api/live` (amounts per wallet only) and, while Live, by `/api/portfolio/stored`
through `portfolio::portfolio_from_stored` (each wallet's `unconfirmed`, UTXO confirmations
`tip − height + 1`, pending rows with `confirmations: Some(0)` — not counted as confirmed — and
`spending: true` on stored coins being spent, which stay in the confirmed balance). Cleared when
the engine leaves Live. When a block confirms pending transactions, their store commit drops the
matching pending coins and subtracts each confirmed transaction's net effect from the wallet
amounts in the same DB → live-state critical section. Transactions still pending and unrelated
wallets keep their amounts. If a confirmed transaction has an unresolved input, or a confirmed
coin has no pending transaction to recompute from, only the involved wallets' amounts are omitted
until the overlay update immediately after recomputes them.

### Pending transactions (D31)

`Worker::pending_transactions` + `wallet/pending_tx.rs`. In memory only — never in the store (D18/D27).

- **Detection.** The mempool map holds, per watched address whose last fetched history has
  entries at height ≤ 0, those entries (`0` = parents confirmed, `-1` = spends an unconfirmed
  tx). Live, every status change refetches the history (a status covers the mempool entries
  too). At catch-up, the seed above refetches exactly the addresses with mempool activity. The
  set of pending txids is the union, **minus any txid already stored** (an address whose
  notification lags a block must not resurrect a mined tx).
- **Assembly.** New txids are fetched in one batch (`sync::fetch_txs`, each **verified** to hash
  to its txid) and kept parsed in the worker (`pending_raw`, with `first_seen`) — across
  reconnects too, pruned to the current set at every update. Their spent coins go through the
  store pipeline's resolver: the store, then the tracked pending txs in memory (so a child
  resolves through its pending parent without a fetch), then one batch of distinct parents.
  `pending_tx::depths` counts each tx's depth in an unconfirmed chain; past Bitcoin Core's
  ancestor limit (`MAX_UNCONFIRMED_DEPTH` = 25) a tx's coins are not resolved (values, fee,
  owners unknown) — no node may report such a chain. Each update re-tags every tx against the
  engine's **full watched set** (`Watch::owners`: every subscribed address with its wallet and
  chain, fresh gap-window addresses included, not only `addresses`) and classifies it with
  `wallet/classify.rs`. An unresolved coin has neither a value nor an owner: a coin of yours always
  resolves (a stored or pending tx of yours created it), so the classifier never meets an owned
  input without a value. Fields: `txid, height, first_seen, replaceable
  (tx.is_explicitly_rbf()), vsize, fee` (the tx's fee whoever paid it; `None` if any value is
  unknown) and the tagged rows.
- **Lifecycle.** Published with the overlay in one state update; `pending_version` moves only
  when the list changes (the page reloads on it). **Confirmation is atomic:**
  `sync::apply_histories` calls the engine's `Committed` hook right after its SQL commit,
  **still holding the DB lock**; `LiveState::commit` drops every txid the round saw confirmed
  (and their pending coins) and records the store change — ONE version, with
  `store_version == pending_version`. The HTTP handlers read the pending snapshot inside their DB
  read (DB lock first, state lock second — the engine's order), so they can never see a tx both
  stored and pending, nor in neither. Eviction and replace-by-fee change the addresses'
  statuses: the refetched histories no longer list the old txid (it goes), a replacement is a
  new txid (it comes). Offline, Failed, or not Live: `pending_available: false` — never an empty
  list pretending nothing is pending.
- **Bounds** (a node exceeding them is misbehaving): `MAX_PENDING_TXS` = 1 000 pending txids,
  `MAX_PENDING_BYTES` = 8 MiB of tracked txs (serialized), `MAX_PENDING_INPUTS` = 10 000 inputs
  to resolve per update — on top of the client's 16 MiB per line.
- *Known gap:* a stored tx a reorg sends back to the mempool is deleted at its commit and listed
  pending at the overlay update right after — a moment "in neither" on that rare path only.

### Rescan

`POST /rescan`, D30: `Command::Rescan` → before the next catch-up the engine clears every
stored status (`store::clear_statuses`) and sets `refetch` → the catch-up then processes every
used address, with `apply_histories(…, refetch = true, …)`: every confirmed tx of those
histories is fetched and **stored again** (D43), its tx and input rows rewritten in place (an
upsert in `store::insert_record`; outputs and labels untouched) — which is how rows stored
before schema v9 get their version, locktime, sequence and low-R. `refetch` stays set across a
reconnect until a catch-up completes — and across an engine restart: `clear_statuses` writes
the `meta` row `rescan_refetch` in the same transaction, `Engine::start` reads it, and the
completed catch-up deletes it (D44), so a rescan cut short by Lock, auto-lock or a config save
still stores every remaining tx again →
`store_version` moves (the page reloads everything) → every waiting `reply` gets `Ok(())` (or
the error, if it failed; a Rescan during Offline cuts the backoff short and reconnects at once —
once: a rescan answered with a connect error is no longer pending, so the next attempt waits
out the backoff instead of looping, D44).
The HTTP handler drops its receiver: the answer is the pill. A `Failed` engine waits for exactly
this command to try again (the pill's **Restart**). A rescan asked during a catch-up runs right
after it, before the waiting rescans are answered. With a Lightning node, the same request
calls `Lightning::rescan`: a fresh poll task first forgets the stored Lightning history
(payments, invoices and channel transactions), then fetches it again (D46,
[Lightning payments](#lightning-payments-d46)).

### Errors, logs and known limits

**Errors never panic outward.** Any error ends the connection: a counts-only log line
(`live: offline — retrying in N s`; the error text itself, which may name a txid, goes only to
the signed-in page via `/api/live` and its events), phase
`Offline { retry_at, retry_unix, error }` (the connection's `last_contact` is kept), the pending
overlay cleared, then the backoff wait (commands still checked every second). The whole engine
runs inside `std::panic::catch_unwind`: a panic becomes `Failed { error }` instead of a dead
thread.

**Logs are counts only:**

| Line | When |
|---|---|
| `live: caught up — N address(es) watched, M processed` | every finished catch-up |
| `live: N address(es) changed` | the live loop processed changes |
| `live: rescan from scratch` | a rescan starts |
| `live: notification queue overflowed; re-checking every address` | a queue overflow |
| `live: offline — retrying in N s` | any error |
| `live: engine failed (internal error); Restart (a rescan) restarts it` | a caught panic |
| `live: the previous connection is still waiting on the node; it will close by itself and can't write anything` | a stop that timed out (from `main`): the old engine is detached, its write gate shut |
| `locked after inactivity` | auto-lock (from `main`) |
| `session: refused GET /api/live (401: …)` | a request to a session route without this session's cookie **and** page key (from `server::gate::require_session`, D51): the route's pattern only — a page left open after Lock says it once or twice |

**Known limits.** A connect (proxy + Tor circuit) can take up to ~130 s and isn't interruptible,
so a Stop during it detaches the thread (the write gate holds). A block replaced by another at
the *same* height that still contains our tx leaves the status — and so the stored `block_time`
— unchanged (seconds to minutes off; a rescan doesn't change it either, since the status is
equal).

The engine's bounds are in [Limits and caps](#limits-and-caps).

---

## The store pipeline (`chain/sync.rs`)

Latency, not bandwidth or CPU, dominates on Tor: every request is a multi-hop round-trip. So
everything is built around `ElectrumClient::call_batch`, which **pipelines** N JSON-RPC requests
(writes all, then reads replies matched by `id`, returned in request order) — N requests for
about one round-trip.

### The correction rules

`sync::plan`, pure, unit-tested — for one address, given its history from the node, the stored
height of each of its txids that is stored, and every stored tx touching it
(`store::txs_touching`, the one definition of "touches"):

| The history says | The store has | Action |
|---|---|---|
| confirmed (height > 0) | not stored | **insert** — fetched, verified, complete (D18) |
| confirmed at height *h* | stored at another height | **move** — `height` and `block_time` (fetched like for new txs) |
| — (absent, or at height ≤ 0) | stored and touching the address | **delete** the tx with its outputs and inputs (reorged out, or back in the mempool) |
| height ≤ 0 (mempool) | — | nothing stored; the address joins the pending overlay |

Children vanish from history the same way (they can't be confirmed without their parent) and
are deleted when their addresses are processed — usually in the same round, since a child
spending our coin touches the same address. A tx that any address of the same round still sees
confirmed is never deleted (a node answering two addresses at slightly different tips must not
make us drop a live tx).

### `apply_histories`

Per round of up to 100 addresses:

1. **READ + PLAN** — under a short DB lock: one `stored_heights` over the round's **distinct**
   txids (a payout touching many addresses repeats the same ids in each history), then per
   address `txs_touching` and `plan`. Merge (dedupe) across the round. More than
   `MAX_NEW_TXS = 100_000` inserts → error.
2. **FETCH** — all node I/O before any write, pipelined in chunks of 100: raw txs
   (`transactions_hex`), each **verified** (`parse_verified_tx`: it must hash to the requested
   txid), parsed and retained chunk by chunk so one chunk's raw hex is dropped before the next is
   read; block times for the distinct heights of inserts and moves (`block_times`, the whole set
   retried up to 3×); the value/address of every spent outpoint (`resolve_spent_outputs`: the
   store first, up to `SPENT_OUTPUTS_MAX` = 500 outpoints per lock and query, then a parent in
   the same batch, else one batched fetch of the missing parents, verified the same way). Verified histories (including status retries), new transactions,
   parents and block times charge the round's one `ReplyBudget`; exceeding it fails the round
   before any write. `build_record` (pure) assembles each new tx: fee = Σinputs −
   Σoutputs (all sums `checked_*`, values `i64::try_from`), refusing a non-coinbase tx whose
   outputs exceed its inputs instead of storing a negative fee; all outputs, all inputs (an
   unresolved input is an error, not a panic), `vsize`, and the raw facts of schema v9 (D43):
   `version`, `locktime`, each input's `sequence` and `low_r` (`privacy::fingerprint::low_r`,
   by the spent coin's script type, parsed with the `bitcoin` crate). With `refetch` (a rescan)
   the plan runs against an empty "stored" map, so every confirmed tx is an insert.
3. **WRITE** — `store::apply_changes` in **ONE SQL transaction** through the write gate:
   inserts, moves, deletes (with their rows), and every processed address's new status (or the
   removal of its row if its history is empty). So a status is never saved without the store
   changes it stands for; an error anywhere leaves the old statuses, and the next catch-up redoes
   the round. Right after the commit, still under the DB lock, the `Committed` hook tells the
   engine what was confirmed (D31).

### Node limits (`chain/provider.rs`)

- Each reply line ≤ 16 MiB (`Read::take` in `read_capped_line`).
- Aggregate replies also have a per-operation byte and item budget (`ReplyBudget`). Raw line
  bytes are charged **before** `serde_json` parses the line. A result array then charges its
  number of top-level entries (an empty array charges one), and any other result charges one,
  **before** the value enters the reply map. Thus `listunspent` and history entries count, not
  just RPC envelopes. An excess fails the whole operation with a byte/item reason; no partial
  result is returned, and the live engine follows its usual Offline/reconnect backoff.
- A standalone batch allows 256 MiB / 3,000,000 items (`BATCH_REPLY_BYTES` /
  `BATCH_REPLY_ITEMS`). One 100-address catch-up round allows 256 MiB / 3,000,000 items
  (`CATCH_UP_REPLY_BYTES` / `CATCH_UP_REPLY_ITEMS`), shared by its verified histories and any
  retries, new transactions, missing parents and block times. The largest L round of the large-history measurement (§ Measuring) contains
  38,000 history entries, 38,000 wallet transactions, 100 foreign parents and at most 380 block
  times. One pending seed or refresh allows 64 MiB / 750,000 items (`PENDING_REPLY_BYTES` /
  `PENDING_REPLY_ITEMS`), shared by balances, listunspent, any histories, pending transactions
  and all their parents. Each item ceiling is derived from its byte ceiling and the smallest
  honest history entry (~90 bytes), rounded up: honest-shaped replies reach the byte budget first,
  so no round admitted by `MAX_NEW_TXS` is refused merely by its item count. B-Radar keeps the
  256 MiB catch-up byte ceiling even though 100,000 new transactions with two foreign parents
  each, at about 1 KiB of hex apiece, charge about 300,000 KiB (293 MiB) before histories and
  block times. Such a round fails loudly and stays failed on retry, an intentional choice of
  bounded memory over avoiding that lockout. The measurement's L catch-up completes within the budgets.
- JSON results are consumed by value. Per-address replies are decoded one pipelined chunk at a
  time, and transaction fetch drops each chunk's raw hex before requesting the next, so all raw
  hex does not coexist with every parsed transaction. Txid and status-hash verification is
  unchanged.
- Each call / batch chunk must finish within `CALL_DEADLINE = 120 s` — `DeadlineStream` checks
  the deadline before every socket read/write and shrinks the socket timeout to the time left,
  so a 1-byte-per-59-s trickle can't stall it. Per-op socket timeouts (60 s read, 30 s write)
  remain as a secondary guard.
- At most `MAX_SKIPPED_LINES = 1000` unrelated lines per call/chunk (notifications don't count:
  they are routed, below); batches go out in chunks of `BATCH_CHUNK = 100`.
- Connecting: TCP to the proxy ≤ 10 s, then the whole SOCKS5 handshake (incl. Tor's circuit
  build) ≤ 120 s.

### Notification routing and statuses (`chain/provider.rs`, D24c)

Every line read on the connection is classified (`classify`, pure):

| Line | Goes to |
|---|---|
| has a numeric `id` | the call waiting for that id (a reply nobody waits for counts toward the skip cap) |
| `method` = `blockchain.headers.subscribe` with `params[0].height`, or `blockchain.scripthash.subscribe` with exactly `[scripthash, status]` (64-hex or `null`) | the notification queue (`VecDeque`, ≤ `NOTIFICATION_QUEUE` = 10 000; when full, the **overflow flag** is raised instead — never a silent drop) |
| anything else (unknown method, malformed params) | the skip cap |

`wait_notification(timeout)` pops the queue, or waits for a line with its **own** timeout: it
sets the stream's deadline to `now + timeout` and calls `BufReader::fill_buf` — which returns as
soon as one byte is there, or times out having consumed nothing — and only then reads the whole
line under the normal per-call deadline. So an idle timeout can never cut a line in half (a
`read_line` interrupted mid-line would lose the bytes it had read).

**The status** (`status_of`) follows the Electrum protocol's definition: for the history items
in the order the protocol lists them — confirmed ones in blockchain order, then the mempool ones
— write each as `tx_hash:height:` (the height of the block, or `0` for a mempool tx whose inputs
are all confirmed, `-1` for one spending an unconfirmed output), concatenate, take SHA-256,
lowercase hex; an empty history has no status (`null`). We hash the history **exactly as
`get_history` listed it**, so whatever order the server uses, a history that doesn't match the
announced status is caught. Pinned by a test against vectors computed with `shasum`, not by the
function itself.

---

## The gap walk (`chain/gap_walk.rs`, D24)

Every "which addresses of this chain are used?" question goes through ONE function,
`gap_walk::walk(derive, probe, gap_limit, batch)`:

1. derive the next window of `batch` addresses locally (`derive(index)`);
2. ask the **probe** about the whole window in one call — it returns, per address and in order,
   `AddressUse::Unused` or `AddressUse::Used(payload)`; any other count is an error;
3. a used address resets the gap counter and is kept with its index and payload; an unused one
   bumps the counter; `gap_limit` in a row end the walk. The counter **carries across windows**,
   and addresses a window probed past the end of the gap are ignored — so the result never
   depends on `batch` (tested against batch sizes 1…1000);
4. the window end goes through `advance_index` (checked add + cap): needing index
   `MAX_ADDRESS_INDEX = 100_000` is an **error**, never a silent stop. A gap limit or batch of 0
   is an error too.

| Caller | Probe | Payload | Window |
|---|---|---|---|
| live engine catch-up (D27) | `ElectrumClient::subscribe_scripthashes` (batched `scripthash.subscribe`: status + subscription) | `()` — the probe keeps every status itself, unused addresses included | 100 = 1 round-trip |

The probe is a generic `FnMut(&[A]) -> Result<Vec<AddressUse<T>>, _>`, so it can hold a
connection or a DB borrow (the engine's also checks its commands per window), and both the
address type `A` and the payload type are the caller's — the engine walks `(index, Address)`
pairs so its probe knows each address's index.

---

## Live updates to the page (`GET /api/events`, D30)

The page has no Sync or Refresh button: the server pushes the engine's state and the page
decides what to reload. Rationale: [D30](adr/0030-live-updates-sse.md).

### Engine side

Every change to `LiveState` goes through one function (`update_state`): apply the change; if the
`version` moved, publish the new `LiveView` on the engine's `tokio::sync::watch::Sender` — under
the same lock, so readers see versions in order.

- A `watch` keeps **only the latest value**: a slow reader never builds a queue on the server,
  it just skips to the newest state.
- The sender lives inside `LiveState` as an `Option`; `Engine::stop`/`Drop` take it out, which
  **closes the channel** (readers learn the engine is gone) and means an engine that outlives
  its Stop can never publish again.

What the view carries beyond D27's:

| Field | Meaning |
|---|---|
| `store_version` | The `version` at the last store write — new txs, moved or deleted rows, the end of a rescan. |
| `pending_version` | The `version` at the last change of the pending transactions (D31). |
| `progress` | `Walking { checked }` during the walk, `Processing { done, total }` while processing changed addresses; `None` outside a catch-up. |
| `last_contact` | Unix time of the node's last message; refreshed **silently** — no version bump, or it would publish every second — and carried by the next change, e.g. going Offline. |
| `retry_at` | Unix time of the next attempt while Offline. |

### HTTP side (`server::events::events`)

Session check (401), then a `StreamSlot`: one atomic `fetch_update` per counter — global (≤ 8)
and per session (≤ 4) — refused with 429 without taking anything; given back by `Drop` however
the stream ends (client gone, session ended). The response is `Sse::new(stream)` where the
stream is `futures_util::stream::unfold` over an `EventStream` that owns everything (the slot,
the session's `alive` receiver, the engine's `watch::Receiver`, its timing marks) — so a client
that disconnects drops it all at once. `EventStream::next_event`:

1. The first call sends the current view at once.
2. Then `tokio::select!` (`biased`, the session's end first) over:
   - `alive.changed()` — an error = the `alive` sender was dropped = the session ended →
     `event: locked`, then `None` ends the body;
   - `live.changed()` — a new view → wait out the rest of the 500 ms window since the last state
     event (still watching `alive`), then send whatever is latest: a burst becomes one event;
   - the engine's channel closing — a config save replaced the engine → look the session's
     engine up again every 200 ms, as long as the session is the same token, and send the new
     engine's view;
   - `sleep_until(last emit + 15 s)` → a `: heartbeat` comment (keeps proxies from timing out
     and surfaces a dead client).
3. Events: `event: state`, `id: <version>`, `retry: 3000`, `data: <LiveView JSON>` — the same
   fields as `/api/live`, nothing about addresses or coins. `locked` is `event: locked` /
   `data: locked`.

The stream never touches `last_activity` (D28). The CSP is unchanged: `EventSource` to our own
origin is covered by `connect-src 'self'`; the request carries the `SameSite=Strict` cookie like
any same-origin GET.

### Page side (`app.js`)

- `connectEvents()` opens `new EventSource("/api/events?k=<page key>")` — the one request that
  carries the page key in its query (D44); every other request goes through `api()`, which adds
  the `X-BT-Key` header.
- On `state`: `planReload(prev, next)` (pure) — the stored portfolio when the tip, pending
  amounts or `store_version` changed, or the engine entered or left Live (the server adds the
  live overlay only while Live, so other phase changes don't change it — they only redraw the
  pending notes); on a store or pending-tx change (`store_version`, `pending_version`, or
  entering/leaving Live) the chart (store only) and the transaction lists; progress or
  `last_contact` alone change only the pill.
- **One portfolio request at a time** (`loadPortfolio`, D47). The first state event of a page
  shares the load the page sent as it opened (both ask for "now"); any later caller — a change,
  a label save, a config save — marks the request in flight and gets exactly one more after it,
  so its data is never older than its change. Startup fetches the portfolio once.
- **Only the view on screen is rendered** (D47). `refresh(...views)` re-renders the shown view
  (`shownView`: the tab, or the coin-history view) and adds the others to `S.dirty`;
  `onTabShown` renders a marked view when it is shown (`renderIfStale`). `renderAll` — a new
  portfolio, the unit, *Hide amounts* — goes through it, so a nudge on Overview no longer
  rebuilds thousands of hidden coin rows, and a toggle made on one tab is right on the next.
  Coins and Privacy take their notes from `/api/privacy`: when those are stale the tab renders
  once they arrive (immediately as well only the first time, so it isn't empty), not twice.
  Showing a view (unhiding it, then rendering it) happens in one task, so a stale view is never
  painted.
- The list **never jumps**: if more than one page is loaded or a row is open (`txListBusy()`), a
  banner "New transactions · Show" appears instead (Show = reload).
- Every reconnection after the first sets `reloadAll`, so the first state it delivers triggers
  exactly one full reload.
- On `locked` → forget the page key, `/`. On an error the page asks `GET /api/live`: 401 → the
  same; otherwise it lets the
  browser retry (every 3 s, the `retry:` field), or opens a new `EventSource` if the browser gave
  up.
- **The pill** is `pillModel(view, now, down)` (pure): text per phase — *Connecting to your
  node…*, *Catching up · walking N addresses…* / *· done / total addresses*, *Live · block N*,
  *Offline — retrying in 30 s · last seen block N, 12 min ago* (*retrying now* once the
  countdown is over), *Sync stopped — [Restart]*
  (`POST /rescan`), *Sync paused — your wallets need more than 20,000 addresses* (amber, from
  `address_limit`; `renderCeiling` shows the reason and what helps in Settings → Wallets, D47),
  the D29 message — with the last error as the `title`, a tone (the dot's
  colour) and a pulse that `prefers-reduced-motion` turns off; an `aria-live="polite"` region;
  the offline countdown and "ago" are re-rendered every second in 10-second steps (so the live
  region isn't chatty). `asOfText` adds "as of block N · last contact X ago" under the total
  while offline or stopped.
- All server text reaches the DOM through `textContent`, `title` or `esc()`.
- Unlock and Lock use `fetch`, not a plain form post: under `Referrer-Policy: no-referrer` a
  navigational form POST carries `Origin: null`, which the Origin guard (correctly) refuses.

---

## The page (`index.html` + `/app.js` + `/app.css`, D32)

### Files and delivery

`index.html` is a slim shell (markup only); the dashboard's logic is `src/web/app/` and its styles
`src/web/app.css`, served at `/app.js` and `/app.css`; `setup.html` and `unlock.html` load
`/setup.js` / `/unlock.js` and the shared `/auth.css`. All five are compiled into the binary
(`include_str!` in the `ASSETS` table of `server/assets.rs`, one `GET` route each) — the app still ships
as one file and loads nothing from elsewhere. Splitting them out is what lets the CSP say
`script-src 'self'; style-src 'self'` instead of `'unsafe-inline'`.

Consequences the code follows:

- no inline `<script>` or `<style>`, no `on…=` handler attributes and no `style="…"` attributes
  in any served HTML **or in markup that `app.js` builds**;
- events are wired with `addEventListener` (delegated on list containers, since rows are
  re-rendered);
- dynamic geometry uses SVG attributes (the wallet share bars are `<rect width="…">`) or CSSOM
  (`el.style.left = …` for the chart tooltip — the CSP governs `style` *attributes* and
  `setAttribute('style', …)`, not CSSOM property writes);
- the receive QR is fetched through `api()` and shown as a `blob:` object URL of the answer
  (`img-src blob:`, D51 — see [the request rule](#the-request-rule-d51)); the select arrow is a
  `data:` SVG (`img-src data:`, unchanged).

`server::tests::assets::assets_are_served_with_their_type_and_the_strict_csp` asserts the CSP, the asset
types and headers, and greps the pages and assets for inline code and external URLs.

### Navigation (D32, D58)

Hash routing, no server router: `#overview`, `#activity`, `#coins`, `#privacy`, `#lightning`
(the five tabs of the nav), and `#receive` and `#settings`, opened from the top bar's Receive
button and Settings gear. A route can carry one parameter, checked by `parseHash` like every
input: `#activity?tx=<txid>`, `#coins?wallet=<id>` (a wallet you don't have shows every coin)
and `#coins/history/<txid>:<vout>`. A hash change moves focus to the view's `<h1>`; the link of
the view shown carries `aria-current="page"`. The total lives on Overview only, so the Receive
view never shows a balance.

### Settings (D32, D58)

Five sections behind the gear: Wallets · Node · Privacy · Security · Data. Each saves on its
own to the unchanged `POST /config`, with the server's current config and only that section's
fields changed (`sectionPayload`), so a save never touches another section. **The passphrase is
asked when Save is pressed**: an inline confirm under the form (`openAsk`: one sentence saying
what will be saved, the passphrase field, Save and Cancel), emptied after every attempt and
never stored; the server checks it on every save as before. A save that forgets wallets says so
inside that confirm (with the counts of `/api/labels/forget-preview`). The labels export asks
the same way. Every Remove (a wallet, in its editor; the Lightning node) sits in a danger area
at the bottom and asks inline. The Node section shows each connection as a summary line once it
is set up, its form behind *Change*.

### Structure of `app.js`

One IIFE, strict mode; a `window.BT` object exposes pure helpers for the JavaScriptCore checks.

The source is in parts, `src/web/app/*.js`, joined at compile time in the order
`src/web/app/parts.txt` lists them (`APP_JS` in `server/assets.rs`, D56): the browser gets one
file, and a part uses the names of the parts before it. Which part holds what:
[code-map](code-map.md#srcweb--what-the-browser-gets-compiled-in).

What each function does is the comment above it, in its part. Four rules hold across every
part:

- **Amounts reach the page only through `amt()` / `amtText()`** (`format.js`): satcomma BTC or
  grouped sats, a fee always in sats (`feeText`), received green and sent in the normal text
  colour — never red, which is kept for errors (`app.css`).
- **Hide amounts has two masks only**: `MASK` for anything that is or reveals an amount (fee
  rates and chart ticks included), `LABEL_MASK_TEXT` for labels (`format.js`).
- **Every server string goes through `esc()` or `textContent`**, and every event is wired with
  `addEventListener` in `wire.js` (the CSP allows no inline code; `head.js`).
- **A list that can grow folds through one helper** (D58, `format.js`): `foldMore` shows the
  first N items of a list already in order of importance and a *Show N more …* button for the
  rest; `foldRuns` keeps an ordered list in its order (a transaction's inputs and outputs, a
  group card's chain of coins) and folds each run of unimportant items in place behind a gap
  row (count, places, total); while a run is open a second gap row after its last item closes it
  from below. They are real buttons (`aria-expanded`, `aria-controls`) over items rendered with
  `hidden`; the open folds are kept in `S.fold`, so a re-render keeps them, and `toggleFold`
  re-renders the view and returns focus to the button (the gap's top row). Amounts in a fold go
  through `amt()` like any other. Already paged lists (Activity, Lightning payments) keep *Load
  more*.

The page never decides what a wallet *is*: type labels, the multisig flag and the first receive
address come from the server (`config::wallet_kind`, `Wallet::first_address`).

---

## The transaction history view (`/api/transactions`, D25)

Rationale: [D25](adr/0025-transaction-history-view.md), [D31](adr/0031-pending-transactions.md), [D32](adr/0032-tabbed-dashboard.md).

**Pagination by cursor.** Order: `height DESC, txid DESC` (txid breaks ties between txs of the
same block). A page's `next_cursor` is `height:txid` of its last item; `before=<cursor>` returns
the txs strictly after it — the row-value comparison `(t.height, t.txid) < (?, ?)`. With no
cursor the bound is `(i64::MAX, '')`, above every real row. Unlike an offset, a cursor can't
produce duplicates or gaps when the engine stores new txs between two "Load more" clicks
(tested). The server fetches `limit + 1` rows: the extra one only says a next page exists, so the
last page has `next_cursor: null` and no empty page follows.

**The type filter (D32).** A tx's type comes from the classifier, not from SQL, so a page with
`type=` reads candidates in batches of at least `FILTER_BATCH` (100) — the same page query, from
the cursor — classifies each and keeps the matches, until it holds `limit + 1` matches or the
history ends. The cursor is still the last **listed** tx: every candidate between it and the
next match failed the filter, so the next page skips nothing and repeats nothing (tested with
sparse matches across several batches and every page size). Cost grows with how far back the
matches lie, bounded by the history; without a filter nothing changes. The first page's pending
list goes through the same `TypeFilter::matches`. A label search `q` (D34) does **not** scan the
history ([Labels](#labels-d34)): its txids come from one stored-id intersection
(`store::stored_heights`) and only those candidates are read, in the list's order and under the
cursor, wallet and type rules; one that matched no label is an empty page at once (D47).

**Bounded cost, in two steps.**

1. *The page* — one query walks `idx_txs_height_txid` backwards from the cursor and keeps each
   tx that touches an owned address of the selected wallet (or of any wallet), by the same three
   paths as `store`'s "touches": an output paying it, an input whose stored `address` is it, or
   (an input row whose `address` is NULL) the stored output an input spends. `LIMIT limit + 1`. A test
   pins the plan: the index is used and there is no sort step. The batch's txs are then read with
   their inputs and outputs in three statements (`transactions::load_txs`), not three per
   transaction; the rows stay in the page's candidate cache for its label count (below).
2. *The rows* — for only those txids: the tx row, its inputs and its outputs, each
   `LEFT JOIN addresses` for the owner. An input's value/address is
   `COALESCE(inputs.value/address, spent stored output's value/address)`, so an input row
   lacking them is resolved through the outpoint link; still NULL = unknown — the page says
   *Unknown coin*, never a zero; a value with a NULL address is a non-standard script.

**Classification is pure** (`classify::classify`): SQL hands over tagged inputs and outputs, the
function returns the type, the per-wallet nets (Σ owned outputs − Σ owned inputs, per wallet;
all-wallets = their sum), the fee (shown only with an owned input), `fee_shared` (an owned input
**and** an external one) and the change flags — **one rule** (`classify::is_change`, D25/D44): a
coin is change when it is on your change chain (`CHANGE_CHAIN` = 1) **and** the tx that made it
spends coins of yours. An output: chain 1 in this tx, which spends your coins; an input: the coin
it spends was such a coin (`InputView::from_your_spend`: the indexed `with_spends_yours!`
expression for one transaction, or derived from the owners the whole-history loader already read;
for pending txs `pending_tx::mark_coin_parents`). The Coins view's *Change* tag is the same
rule (`Utxo.change`). The type is computed once per tx from the whole tx;
the filter only picks which net is reported (`net_for`). Rules and their rationale:
[D25](adr/0025-transaction-history-view.md).

**Input checks** (`transactions::parse_list_query`, `parse_txid`): `limit` all digits, 1..=200;
cursor `height:txid` with the height all digits fitting `u32` and the txid 64 lowercase hex;
`wallet` exactly one of the current config's ids; `type` one of three words; the detail's txid
64 lowercase hex. Nothing is clamped or defaulted silently. The handler takes the query as
`Result<Query<_>, QueryRejection>` so the session check runs first (401 before any 400).

**Pending transactions (D31).** The handler takes the engine's `PendingReader` before the
blocking read and calls `snapshot()` **inside** it, under the DB lock, right after the page
query: the page and the pending rows are one consistent view (see the live engine's
[Pending transactions](#pending-transactions-d31)). Only the first page (no `before`) carries
`pending_available` and, when available, `pending` — summaries from `pending_tx::summaries` (the
wallet filter keeps the txs involving that wallet, with its net; newest `first_seen` first). The
cursor still walks stored txs only. The detail route looks in the store first, then in the
snapshot (`pending: true`; an input's `value`/`address`/`owner` `null` where unresolved).

**UTXO → transaction.** The portfolio carries each coin's `txid`/`vout` (a pending row's from
`listunspent`'s `tx_hash`/`tx_pos`, checked to be a canonical txid and a `u32`) and each wallet's
`id` (for the filter). The Coins view links every coin — pending ones too — to
`#activity?tx=<txid>`, which fetches that detail directly (stored, else pending), so it works
whether or not the list page holding it was ever loaded.

**Frontend.** `app.js` builds each row as a `<button aria-expanded aria-controls>` over a lazily
filled detail region (keyboard: Tab + Enter/Space, visible focus ring), fetches a row's detail on
first expand and caches it, keeps expanded rows open across re-renders (BTC/sats toggle), drops
stale responses after a filter change (a generation counter), and reloads the list when the
event stream says the store changed, `pending_version` moved, or the engine entered or left Live
— or shows the "New transactions · Show" banner instead if the reader loaded more pages or opened
a row (D30). Every server string goes through `esc()` or `textContent`. No link to any external
URL (D25). Pending txs (D31) are a **Pending** group on top of the Activity list, dated by
`first_seen`, reusing the row and detail components, with a callout on Overview; when
`pending_available` is false, the page looks at the engine's phase: Offline or Failed → the
single line *"Pending transactions unavailable while offline."*;
Connecting or Catching up → *"Checking pending transactions…"* in Activity and no callout on
Overview (they are being checked, not unavailable).

### The merged feed (D58)

Rationale: [D58](adr/0058-ux-ui-redesign.md).
`wallet::feed` puts the on-chain list above and the Lightning list ([the list](#the-list-in-the-activity-feed))
into one page, without changing either.

```mermaid
flowchart LR
  C["before = o:120:ab…|l:1763120800:p:3"] -- "FeedCursor::parse" --> O["transactions::list<br/>after (120, ab…), limit"]
  C --> L["lightning::store::list<br/>after (1763120800, p, 3), limit"]
  O -- "≤ limit, newest first" --> M["merge (Peekable × 2)<br/>by time, keep limit"]
  L -- "≤ limit, newest first" --> M
  M --> P["items"]
  M -- "last item taken of each source" --> N["next_cursor = o:…|l:…"]
```

- **Each source keeps its own order and its own exact cursor**: on-chain `(height, txid)`,
  Lightning `(time, kind, index)`. A page reads up to `limit` items from each (plus one: is
  there more?) after its own position, merges them newest first by time — an on-chain item by
  its block time (one without keeps its place in its list), a Lightning item by its time; at the
  same second, on-chain first — and keeps `limit` (`feed::merge`, two `Peekable` iterators).
  What a page takes from each source is a prefix of that source's page, so each source's next
  position is its last item taken (`feed::assemble`). A page costs O(page): two bounded reads,
  a merge of at most `2 × limit` items.
- **The cursor** (`FeedCursor`) carries one position per source: `o:<height:txid>|l:<time:kind:index>`.
  A part is **left out** when its source is finished (or not listed) and **empty** (`o:`) when it
  hasn't started; no part at all means no next page (`next_cursor: null`). Parsed strictly
  (≤ `MAX_CURSOR_LEN` = 160 bytes, `o:` before `l:`, each part by its own parser), **400**
  otherwise. A source that gave nothing to a page yet (all its items older) moves to just above
  the newest item it read (`onchain_ceiling` `(h + 1, 000…0)`, `ln_ceiling`), so a later page
  can't slip in something stored meanwhile.
- **No duplicates, no gaps** whatever the live engine stores between two loads (tested at every
  page size, with new items stored before each page): a source never reads before its own
  cursor, and what is stored meanwhile is newer than either position — it shows on a reload
  (the *New transactions* banner), not on *Load more*. **One honest limit:** on-chain items keep
  their source's order, by **height**. Two blocks whose times are out of order (consensus allows
  a block's time to be earlier than its parent's, within limits; rare) can put a Lightning item
  slightly out of time between them — never lost, never twice (tested).
- **Filters.** `type=received|sent|internal` maps to Lightning received / sent / to yourself
  (`feed::ln_filter`). A **wallet** filter lists on-chain only (Lightning is the node's, not a
  wallet's). A **label search** `q` lists on-chain only too: memos aren't labels, and searching
  them would cost a scan of every stored memo per page (measured: ~20 ms at the 100,000-invoice
  cap in a release build, ~60 ms in debug) — a page would no longer be O(page). Failed payments
  only with `failed=1`.
- **The first page** adds the on-chain pending txs (when on-chain is listed, D31) and the
  **unpaid invoices** (`waiting`, when Lightning is listed), read under the same DB lock.

**Frontend (D58).** Activity's *All · On-chain · Lightning* filter (`#act-source`, shown with a
node; in the hash as `#activity?source=lightning`, plain `#activity` = All) is `S.tx.source`.
A Lightning row (`lnTxRowHTML`) uses the transaction row grid without a detail to open; its
amount follows the BTC/sats switch (`msatText`: BigInt, the leftover msat as three more decimals)
while its fee stays in sats. The Pending group lists the unpaid invoices with their expiry
(`waitingRowHTML`); *N failed Lightning payments · show* sends `failed=1`. Overview's *Recent
activity* is the feed's first five; a change of `/api/lightning`'s history counts or latest
movements reloads the feed like a store change does.

**Fee rate (D26).** The server returns facts — `fee`, `vsize` (and in the detail `tx_fee`); the
page computes `fee / vsize` and prints it with one decimal (`12.4 sat/vB`). In a row the rate
sits under the fee and follows the fee's rule (shown only with an owned input); the detail's fee
line shows `tx_fee`, the size in vB and the rate whenever known, received txs included. A `null`
vsize reads *rate unknown* in a row, and the detail's rate *unknown*.

## Privacy findings (`privacy/`, D37)

Rationale: [D37](adr/0037-privacy-metrics-design.md)
and its threshold choices in [D39](adr/0039-privacy-thresholds.md).

**What and where.** Every transaction detail (stored or pending) carries `privacy`: what a chain
observer could learn from that transaction. Computed **on request** in the detail's own blocking
DB task, from the rows the detail already loaded; nothing is stored, nothing is sent anywhere,
no network request is made.

```mermaid
flowchart LR
  db[("history.db")] -- "detail rows<br/>(transactions::detail)" --> rows["InputView / OutputView"]
  pend["pending txs<br/>(engine snapshot)"] -.-> rows
  rows -- "borrowed" --> view["TxView&lt;'a&gt;"]
  db -- "COUNT per owned address<br/>(idx_outputs_address)" --> ix["HistoryIndex"]
  pend -. "receives in the mempool" .-> ix
  cfg["Config: descriptors,<br/>dust_threshold_sats"] --> ix
  cfg --> st["Settings"]
  view --> an["analyze — HEURISTICS<br/>pure fns"]
  ix --> an
  st --> an
  an -- "Vec&lt;Finding&gt; → JSON<br/>kind + data + level" --> page["app.js writes the sentences"]
```

1. `privacy::TxView::new(&inputs, &outputs)` borrows the detail's rows: each coin's `n`
   (vin/vout), value (`None` = unknown), address, `ScriptType` (from the address: p2pkh, p2sh,
   p2wpkh, p2wsh, p2tr, unknown) and owner (wallet id, chain). No string is copied.
2. `privacy::history::load_index` reads (under the DB lock) and `index_from` builds the
   `HistoryIndex` **before** any rule runs: for each
   distinct owned address in the tx, `SELECT COUNT(*) FROM outputs WHERE address = ?` (indexed)
   plus the outputs paying it among the engine's pending txs (never stored, so nothing counts
   twice); and each configured wallet whose descriptor stands out (`WalletScript`: multisig,
   nested SegWit).
3. `privacy::analyze` runs every function of `HEURISTICS`, drops `merged_coins` when a
   `consolidation` was found (the replacement rule), and sorts by level, most serious first
   (stable: within a level, in list order).
4. Each `Finding` serializes flat: `{"kind": "address_reuse", "address": …, "times": 3,
   "level": "exposed", "outputs": [1], "inputs": []}` — `outputs`/`inputs` are vout/vin. The
   page words it (`FINDINGS` in `app.js`): sentence, *Why? · What you can do*, the coins it
   points at.

**The rules** (each `fn` in `privacy/heuristics.rs` documents its own):

| Finding | Level | Fires when |
|---|---|---|
| `address_reuse` `{address, times}` | Exposed | An owned address in the tx (input or output) has received more than one coin (stored + pending). One per address. |
| `merged_coins` `{count, wallets}` | Caution; Exposed if ≥ 2 wallets | ≥ 2 owned inputs. Not for a coinjoin. |
| `consolidation` `{count}` | Caution | ≥ 3 owned inputs and exactly one output, owned. Replaces `merged_coins`. |
| `change_identifiable` `{reasons}` | Caution | A spend with an owned input, one real change (the one owned output, or the one on chain 1) and an external output, where the observer's heuristics — script type, round payment (multiple of 10,000 sats), unnecessary input (an output below the smallest input, with ≥ 2 inputs), reused address — pick at least once and **only** the real change. A wrong pick → nothing. Not for a coinjoin. |
| `kyc_merge` `{kyc, non_kyc}` | Exposed | Owned inputs include a coin of KYC origin and one of non-KYC origin (label tags, D40). Not for a coinjoin. |
| `dust` `{value}` | Caution | An owned output below `dust_threshold_sats` in a non-coinbase tx with no owned input. One per coin. |
| `coinjoin_mixed` `{coinjoin, equal_outputs}` | Note | A coinjoin shape (Whirlpool: 5 × 5 at 100,000 / 1,000,000 / 5,000,000 / 50,000,000 sats; WabiSabi: ≥ 50 inputs and outputs, ≥ 5 values repeated ≥ 3 times; generic: ≥ 3 equal outputs, as many inputs, one of them yours) and an owned output among the mixed values. One per value. |
| `toxic_change` `{coinjoin}` | Caution | Owned outputs of a coinjoin that aren't mixed. |
| `script_fingerprint` `{script}` | Note | Owned inputs from a multisig or `sh(wpkh)` wallet (from its descriptor). One per script kind. |
| `wallet_fingerprint` `{traits}` | Note | A spend of yours (owned input, not a coinbase or coinjoin) whose v9 details are stored: its traits, unknown ones left out (D43, [Wallet fingerprint](#wallet-fingerprint-privacyfingerprintrs-d43)). |

`change_identifiable`'s fifth observer heuristic, `position` (D43): every wallet spending in the
tx has a change habit (`HistoryIndex::change_side`, first or last) and they agree → that output.
Its habit comes from the whole history, so `history::load_index` also reads it (`load` once).

**Unknowns never make a finding.** A rule that needs a value or address the app doesn't have
(an unresolved pending input, a coin not stored, an output without an address) abstains.

**Cost.** O(inputs + outputs) per heuristic, plus one indexed count per distinct owned address
of the tx and one pass over the pending txs in memory (≤ `MAX_PENDING_TXS`). No new cap: the
detail is one tx, already bounded by what the store and the engine accept.

**Frontend.** `privacyHTML(d)` renders the section after the inputs and outputs, the most
serious first (`byLevel`, a stable sort) — three shown, the rest behind *Show N more notes*: per finding a
badge (`pv-note` muted outline, `pv-caution` amber outline, `pv-exposed` amber filled — `--pending`,
never `--bad`), the sentence (numbers through `fmtNum`, amounts through `amt()` so *Hide amounts*
masks them, names through `esc()`), *input #k · output #k* (places in the lists, from 1; the
coins are marked in the lists too, `markedCoins`), and a `<details>` *Why? · What you can do*.
Inputs and outputs (`ioListHTML`) all show up to six rows; beyond, the marked ones, yours and
the largest stay in their on-chain order and the runs between them fold in place (`foldRuns`).
An unknown kind or level renders nothing; no finding reads *No privacy notes for this
transaction.* Settings → Privacy edits `dust_threshold_sats` through `sectionPayload`, like the
other sections.

---

## Coin privacy (`privacy/`, D40)

Rationale: [D40](adr/0040-per-coin-privacy.md).

**What and where.** `GET /api/privacy` gives every **unspent coin** (stored, and created by a
pending tx while the engine is Live) its privacy: the notes, their highest level, the other
unspent coins of its group, its origin — in its `coins`, beside the Privacy tab's `groups` and
`advice` ([The Privacy tab](#the-privacy-tab-privacy-d41)). Only Coins and Privacy fetch it — the
portfolio and the live updates never wait for it. Computed **on request**, nothing persisted, no
network request.

```mermaid
flowchart LR
  db[("history.db")] -- "load: every txid, input, output<br/>(3 one-pass queries)" --> rows["StoredRows"]
  db -- "labels::store::index" --> lab["LabelIndex"]
  pend["pending txs<br/>(engine snapshot)"] --> views
  rows -- "borrowed" --> views["views → Vec&lt;HistoryTx&lt;'a&gt;&gt;"]
  views --> cix["coins_index: receives,<br/>origins (#kyc / #nokyc),<br/>wallet default origins, scripts"]
  lab --> cix
  cfg["config<br/>(Wallet.origin)"] --> cix
  views --> graph["graph::build<br/>union-find + peel chains<br/>+ why (links kept)"]
  cix --> graph
  graph --> coins["coins::analyze_with<br/>notes · level · linked · origin"]
  cix --> coins
  graph --> groups["groups::build<br/>letters · order · links"]
  cix --> groups
  coins --> advice["advice::advice"]
  groups --> advice
  views --> cs["change_sides: focused pass<br/>(change places only)"]
  cs -- "change habits" --> cix
  views --> fp["fingerprint::profiles<br/>traits counted · change place<br/>· switch (D43), once"]
  fp --> advice
  fp -- "wallets" --> ep
  coins -- "{coins, groups, advice, wallets} JSON" --> ep["GET /api/privacy"]
  groups --> ep
  advice --> ep
  ep --> page["app.js: Coins (column, notes, filters)<br/>and the Privacy tab"]
```

1. Under the DB lock (only for the reads): `history::load` reads **every** stored tx — its
   inputs (with the value, address and owner of the coin each spends) and outputs (with owner),
   in primary-key order — plus the labels and the engine's pending snapshot (taken under the
   same lock, so a tx confirming meanwhile is never missed; one in both is taken once). The
   store holds only txs that touch your addresses (D21), so this is your history.
2. The lock is released. `history::views` **borrows** the stored rows and the pending txs into
   `HistoryTx { txid, pending, height, view }` — no string copied. `coins_index` counts each address's
   receives (stored + pending, from those rows — no query), reads the origin each of your coins'
   labels give it (`LabelIndex::tagged_origin`: `None` without a tag) and takes the wallets'
   default origins from the config (wallet id → origin). Its change habits come from
   `fingerprint::change_sides`, a focused pass that counts only where each wallet's change sits.
   The full `fingerprint::profiles` runs **once** per report, for the `wallets` it shows; the
   change habits are read from those profiles (`change_sides_of`), not aggregated a second time.
3. `graph::build` interns your addresses (`HashMap<&'a str, usize>`, borrowing from the rows)
   and unions them in a `UnionFind`:

   | Link | When |
   |---|---|
   | Merged inputs | Your inputs in one tx — **not** in a coinjoin (`detect_coinjoin`). |
   | Identifiable change | Your inputs + your change, only when `change_identifiable` fires. Its `txid → vout` is kept for peel chains. |
   | Toxic change | A coinjoin's unmixed outputs of yours (`coinjoin`'s `toxic_change`) + your inputs of that coinjoin. |
   | Sweep | A spend whose single output is yours: inputs + that output. |

   A coinjoin's mixed outputs are reached by no rule. Then the groups are frozen (`find` for every
   node) and peel chains measured: per tx with identifiable change, 1 + the longest chain among
   the txs whose identifiable change it spends (an explicit stack, no recursion).
4. `coins::analyze_with`, per unspent coin: the per-transaction findings of its creating tx (`analyze`, once
   per tx) that point at its output — `address_reuse`, `dust`, `change_identifiable`,
   `toxic_change`, `coinjoin_mixed`; `peel_chain {length}` (Caution) from `PEEL_CHAIN_MIN` = 3;
   `kyc_link {kyc_coins}` when its group holds a coin of KYC origin (spent or not) — Exposed if
   the coin is non-KYC, Caution if unknown, none if KYC; sorted most serious first.

```json
{"coins": [{"txid": "…", "vout": 1, "level": "caution",
            "notes": [{"kind": "change_identifiable", "reasons": ["round_payment"], "level": "caution"},
                      {"kind": "peel_chain", "length": 3, "level": "caution"},
                      {"kind": "kyc_link", "kyc_coins": 2, "level": "caution"}],
            "linked": ["…:0", "…:0"], "origin": "unknown", "origin_default": false,
            "kyc_linked": true}]}
// a coin whose origin a label tag decided also has "origin_from": "coin" | "address" | "transaction"
```

`level` is `null` without notes; `origin` is `kyc` · `non_kyc` · `unknown`; `origin_default` =
it is the wallet's default (the page adds *(wallet default)*); `origin_from` = whose label's tag
decided it (absent when none did; D44 — the label editor shows *Effective origin: KYC — from its
transaction's label*, since its Origin selector edits only the label being edited); `kyc_linked` = the group holds a
KYC coin (this one included) — the page's *Linked to KYC* filter.

**Origin tags.** `labels::origin_tag`: the words `#kyc` / `#nokyc` (split on whitespace, ASCII
case-insensitive; both = unknown). `LabelIndex::tagged_origin`: the coin's own label, then its
address's, then its tx's — the first label carrying a tag decides (`tagged_origin_from` also says
which, `OriginFrom`). `HistoryIndex::coin_origin`
adds the last step: no tag → the owning wallet's default (`Wallet.origin`, Settings → Wallets) →
else unknown; a tag always wins, a both-tags label (unknown) included. Every user of an origin
goes through it: the KYC link note, `kyc_linked`, and the detail's `history::load_index`, which reads
the origins of the coins a tx spends for the Activity finding `kyc_merge {kyc, non_kyc}`
(Exposed: both origins among your inputs; not in a coinjoin). The default lives in the vault's
config, not in `labels`: BIP329 has no record type for a whole wallet (`xpub` names one key —
not a multisig), so a labels export doesn't carry it; the `vault.age` backup does.

**Cost.** Three queries, each one pass over its table in key order (the `inputs` row joins the
spent output by primary key and its owner by `addresses`' primary key): O(inputs + outputs)
rows, then O((inputs + outputs) · α) in memory for the union-find and one `analyze` per tx that
created an unspent coin. For a personal wallet (thousands of txs) that is milliseconds; the DB
lock is held only for the reads, so the live engine waits no longer than for any other read.
No cap: the history is already bounded by what the store holds.

**Frontend.** `loadPrivacy` runs when Coins (or Privacy) is shown and the data is stale (it
goes stale on every portfolio load, i.e. every engine change and every label save); both tabs
read the one result in `S.privacy`. The table has seven columns (Amount · Label · Wallet · Age ·
Status · Privacy · a chevron) and no links: `pvCell` shows the highest level's chip (the Activity
classes, amber, never red) or a muted *No notes*. **The row opens the coin** (D58): a click
anywhere on it (not on a control or selected text), or its last cell's `<button aria-expanded
aria-controls>` (the keyboard's way in: Enter, Space), opens `coinDetailHTML` in a row below —
the whole address, the path, the origin (with *Set origin: KYC* where it is offered), when it
was received, *Group B · linked with N other coins* (the Privacy tab's letter, from the report's
`groups`) → `S.coins.group` (a visible, clearable filter), the notes through the Activity
renderer (`findingHTML(…, places = false)`; the coin's own value feeds the change sentence,
through `amt()` so *Hide amounts* masks it; three shown, the rest folded), then *Add label* (a
button) · *View transaction* · *Show history* (links). It opens before the privacy data
arrives, with the facts it has. One coin is open at a time (`S.coins.open`); the focus stays on
its button. Each coin is its own `<tbody>`, so the first 25 show and the rest fold together with
their open rows (`foldMore`). `pvKeeps` applies the Privacy filter
(`caution`, `exposed`, `kyc`; without data a filter keeps nothing). The panel is `position:
sticky` so it stays in view in the horizontally scrolling table at phone width (`.cdetail`). The label
editors carry an Origin `<select>`: `withOrigin` rewrites the tag word in the field, `originOf`
follows typing — the same rule as the server.

---

## The Privacy tab (`privacy/`, D41)

Rationale: [D41](adr/0041-privacy-tab.md).

**What and where.** The Privacy tab shows your coins as **groups an observer could link**, the
reason between every two coins of a group, and **what you can do**. It reads the same
`GET /api/privacy` as Coins: `privacy::report` builds the graph and the unspent set **once** and
lends them to the three parts — `coins::analyze_with` (the per-coin notes above),
`groups::build` and `advice::advice`. `groups::build` returns a `GroupAnalysis`: advice reads its
one-direction close-in-time pairs, then `GroupAnalysis::emit` fills the two directed views in the
report's groups. Computed on request, nothing persisted, no network request; store reads stay in
`history.rs`.

**Why two addresses are linked.** The graph keeps one `Link { kind, txid }` per union that
joined two sets — a spanning forest, so two addresses of a group have exactly one path of links
between them (`Graph::path`; the rules are in `privacy/graph.rs`'s header). The links borrow
their txid from the rows; `groups::build` turns the ones it shows into owned `LinkStep`s, so the
report can leave the closure that owns the rows.

| `kind` | Kept when | Between |
|---|---|---|
| `spent_together` | your inputs in one tx (not a coinjoin) | your first input and each other one |
| `change` | `change_identifiable` fires | your first input and the change |
| `single_output` | a spend whose single output is yours | your first input and that output |
| `toxic_change` | a coinjoin with your unmixed change | your first input, your other inputs and the change |
| `same_address` | never kept — nodes *are* addresses | written between two coins at one address |

**Groups.** Every unspent coin is in one group: the unspent coins of one set of the graph (a coin
without an address is alone). For each group:

- **order** — a depth-first walk (preorder) of its tree from the address of its oldest coin,
  links in the order they were found; the coins at one address listed together, oldest first.
  Neighbours in a tree walk are close, so the path between two listed coins is short, and coins at
  one address are always next to each other (which the *same address* advice relies on);
- **links** — `links[i]` explains `coins[i]` and `coins[i + 1]`: `[same_address]`, or the tree's
  path between their addresses, in order;
- **`kyc` / `non_kyc`** — the group holds a coin of that origin, **spent or not** (the same origin
  the notes use, `HistoryIndex::origin`);
- **`kyc_spent_only` / `non_kyc_spent_only`** — that origin comes **only** from spent coins: none
  of the listed (unspent) coins has it. Each listed coin carries its origin (`Member::origin`),
  and `members.iter().any(…)` asks whether one of them is KYC (non-KYC); a coin without an
  address is its own set, so never "spent only";
- **letter** — groups of two coins or more are named `A`, `B`, … `Z`, `AA`, `AB`… (bijective base
  26, `groups::letter`) in the order of their **oldest coin**: the key `(pending, height, txid,
  vout)` — a tuple, so its derived `Ord` compares field by field (`false < true`: confirmed
  first). **Not by value**, which would give away the ranking with *Hide amounts* on. Single
  coins come after the named groups, unnamed (`letter: null`).

**Advice** (`advice.rs`) — a pure function of the groups and the coins' notes, returning data
(`AdviceKind`, tagged JSON) that the page words:

| `kind` | Level | When | Data |
|---|---|---|---|
| `never_mix` | Exposed | you hold a set tied to a KYC coin (`kyc`) **and** a set whose unspent coins are all non-KYC (and not `kyc`) | `kyc`: one named group — or every single KYC coin together; `non_kyc`: every all-non-KYC set |
| `keep_apart` | Caution | a **named** group tied to a KYC coin or holding an Exposed coin, not already a `never_mix` KYC side | `group` |
| `freeze_dust` | Caution | unspent coins with a dust note | `coins` |
| `change_with_mixed` | Caution | coinjoin change **and** mixed outputs | `change`, `mixed` |
| `mixed_together` | Caution | two mixed outputs or more | `coins` |
| `same_address` | Note | coins at one address (a run joined by `same_address`) | `group`, `coins` |

Groups are indexes into `groups`, coins `txid:vout` in the groups' order. The rules push in the
order above, then `sort_by_key(|a| Reverse(a.level))` — a **stable** sort over the derived `Ord`
of `Level` — puts the most serious first and keeps that order within a level.

```json
{"coins": [ … ],
 "groups": [{"letter": "A", "coins": ["…:1", "…:0"],
             "links": [[{"kind": "change", "txid": "…"}, {"kind": "spent_together", "txid": "…"}]],
             "kyc": true, "non_kyc": false, "kyc_spent_only": true, "non_kyc_spent_only": false},
            {"letter": null, "coins": ["…:0"], "links": [], "kyc": false, "non_kyc": true,
             "kyc_spent_only": false, "non_kyc_spent_only": false}],
 "advice": [{"kind": "never_mix", "kyc": [0], "non_kyc": [1], "level": "exposed"}]}
```

**Cost.** On top of the coin analysis: the links are kept during the unions (O(addresses)); per
group one tree walk, rooted once (parent, depth and the link to the parent), and per pair of
listed coins two lifts to the deepest common ancestor — O(the path's length), not a search over
the group for every pair. The
close-in-time sweep is bounded as described below; its advice is linear in the retained pairs and
the other advice is linear in the coins.

**Frontend.** `#privacy` (between Coins and Receive) renders `privacyTabHTML()` from
`S.privacy` and the portfolio's rows (amount, label, address — joined by `txid:vout`), in the
order Summary → What you can do → the evidence (groups, fingerprint) → Your Lightning node
(D58). **Each finding is said once**, in What you can do; the evidence cards hold facts and end
with *Advice: ↑ 1 · ↑ 5* buttons (`adviceIndex` numbers the items and maps each to the groups and
wallets it is about, `backLinksHTML` writes the links; the focus moves to the item's title).

- **Summary** — `summaryText` (coins per level and groups in sentences, never a score), and
  `levelBarHTML`: a thin stacked SVG bar (rect
  geometry as attributes — the CSP forbids `style`), weighed by value, or **counted** when
  *Hide amounts* is on (and it says so), with a key and an `aria-label`. A group tying KYC and
  non-KYC coins is said by the advice that names it (`mixedIn`: never mix for its KYC side, keep
  apart for its group; `mixLines` starts that item with `mixSentence`); only a mix no advice
  names keeps an Exposed line here.
- **Group cards** — `groupCardHTML` per named group, a *Not linked* card for the rest. A row is
  a `<button aria-expanded aria-controls>`: the origin dot (fill per origin — blue KYC, striped
  lilac non-KYC, hatched unknown — **plus its letter K / N / ?**; the origin only), label,
  origin word, short address, amount with a thin value bar, level chip; clicking it opens the
  coin's notes through `coinNotesHTML`. A card keeps its five most important coins in their
  place in the chain and folds the rest in place (`foldRuns`); *Not linked* shows five
  (`foldMore`). A card whose KYC coin is spent says so (`spentOriginText`) — unless the group is
  a KYC + non-KYC mix an advice item already says. Between two rows,
  `linkStepsHTML` writes a **short** line from the server's steps: `linkPlan` drops a step seen
  before (same kind, same tx), merges consecutive steps of one tx (*spent together with its
  change*), then groups consecutive transactions of the same kinds into one phrase (*coinjoin
  change through 4 coinjoins*); more than three phrases become the first, *via N more
  transactions*, the last. A single-tx phrase names its tx (*spent into one coin (87dc…8e1f)*);
  when any tx isn't named, a `<button aria-expanded aria-controls>` *Show all N transactions*
  opens an `<ol>` with one line per tx. Every txid is checked against `TXID` and links to
  `#activity?tx=…`. Which lists are open is kept in `S.privacy.links` (by `clk-<letter>-<i>`),
  so a re-render keeps them, and focus returns to the button.
- **What you can do** — `ADVICE` holds one entry per kind (title, text, an optional `detail`,
  the coins shown as chips, *Why?*, *What you can do*), numbered and ranked by level (the
  server's order), five shown and the rest folded. *group A* is a button that focuses its card,
  a coin chip a button that shows its row (opening its fold, `S.privacy.reveal`), *Fingerprint:
  Savings* a button to that wallet's card. *Don't spend separated groups close together* lists
  each pair with its blocks, transactions and count (`closeHTML`, from the groups'
  `close_in_time`); *Your change is always the last output* says in how many spends. When the
  close-in-time sweep stops at a bound, the report carries `close_in_time_truncated: true` and the
  tab says *Close-in-time analysis reached its limit, so the pairs and counts shown may be
  incomplete.* The field is absent from a complete report. An unknown kind or level renders nothing.
- **Hide amounts** — amounts masked, value bars dropped, labels masked; addresses and origin
  dots stay, so a coin can still be told apart; the bar counts coins.
- Colour tokens in `app.css`: `--origin-kyc`, `--origin-non` (+ `--origin-non-line`),
  `--origin-unk` (+ line), `--lv-caution`, `--lv-note`, and `--gain` (teal, kept for showing
  privacy gained). The app is dark only; each bar shade is ≥ 3:1 on `--bg` and `--panel`, the
  dots' letters ≥ 4.5:1 on their fill. No `--bad`: amber for levels, never red.

---

## Wallet fingerprint (`privacy/fingerprint.rs`, D43)

Rationale: [D43](adr/0043-wallet-fingerprinting.md).

**Where the data comes from.** Schema v9's four columns are filled **whenever a tx is stored**,
from the decoded `bitcoin::Transaction`: `sync::build_record` (the only production store path:
catch-up, live rounds, rescans — all through `apply_histories` → `store::apply_changes` →
`insert_record`) and, for the pending txs held in memory, `pending_tx::assemble` (which also
keeps the tip it was assembled at, for the locktime). `low_r` is read per input by
`fingerprint::low_r(&TxIn, ScriptType)` — the spent coin's type says where the signatures are;
each is parsed by `bitcoin::ecdsa::Signature::from_slice` and is low when
`serialize_compact()[0] < 0x80`. No fill-in: a row from before v9 stays `NULL` (unknown) until
a **rescan from scratch** stores every tx again ([Rescan](#rescan)).

```mermaid
flowchart LR
  node["node: raw tx<br/>(verified against its txid)"] --> br["sync::build_record<br/>version · locktime<br/>sequence · low_r"]
  node -. "mempool" .-> asm["pending_tx::assemble<br/>(+ the tip)"]
  br --> db[("history.db v9<br/>txs · inputs")]
  db -- "history::load / transactions::detail" --> view["TxView + TxMeta<br/>(borrowed)"]
  asm -.-> view
  view --> tr["traits → wallet_fingerprint<br/>(a Note per spend)"]
  view --> pr["profiles → per wallet<br/>counts · change place · switch"]
  pr -- "change_sides" --> ix["HistoryIndex"]
  ix --> ci["change_identifiable<br/>reason: position"]
  pr --> adv["advice: change_position"]
```

**Traits** (`traits(view)`, `None` when the tx isn't a spend of yours or has no stored
version): `version` (`v1` / `v2` / `v3` / `other`), `locktime` (`zero` · `at_height` — a height
at most `ANTI_FEE_SNIPING_WINDOW` = 100 below `TxMeta::height`, the confirming block or the tip
while pending · `other_height` · `time` ≥ `LOCK_TIME_THRESHOLD`; a height with nothing to compare
to is unknown), `rbf` (an input's `nSequence` < `0xfffffffe`) and `sequence` (`final` /
`no_rbf` / `rbf` / `other` / `mixed`, over every input; unknown if one is missing),
`inputs_order` / `outputs_order` (BIP69: previous txid as shown — the reversed hash bytes, which
is how the store keeps it, so the text compares — then vout; value, then `scriptPubKey` bytes,
rebuilt from the address only to break a tie; `not_applicable` below two), `low_r` (over your
inputs with a known value). Unknown traits are skipped in the JSON:

```json
{"kind": "wallet_fingerprint", "level": "note", "outputs": [], "inputs": [],
 "traits": {"version": "v2", "locktime": "at_height", "rbf": true, "sequence": "rbf",
            "inputs_order": "not_applicable", "outputs_order": "unsorted", "low_r": true}}
```

**Per wallet** (`profiles(txs)` over the whole history, stored and pending; a spend from two
wallets counts for each), in `GET /api/privacy`'s `wallets`:

```json
{"wallet": "3r0wrtd9", "spends": 12, "missing": 0,
 "first_time": 1600000000, "last_time": 1700000000, "version": {"v2": 12},
 "locktime": {"at_height": 12}, "sequence": {"rbf": 12}, "rbf": {"yes": 12, "of": 12},
 "sorted": {"yes": 0, "of": 12},
 "low_r": {"yes": 12, "of": 12}, "change": {"last": 9},
 "notes": [{"kind": "change_position", "position": "last", "spends": 9, "level": "caution"},
           {"kind": "fingerprint_changed", "level": "note", "txid": "…", "height": 120,
            "time": 1700000000, "from": {"version": "v1", "locktime": "at_height", "sequence": "rbf"},
            "to": {"version": "v2", "locktime": "at_height", "sequence": "rbf"}}]}
```

- `first_time` / `last_time`: the block time (unix seconds) of the **earliest** and **latest
  confirmed** spend counted in `spends` — a spend with no details stored counts too, and a
  pending spend has no block time, so it leaves the span alone. Both are absent while the
  wallet has no confirmed spend. Two comparisons per spend over the history already loaded: no
  read, no allocation. The card prints them as *Sep 2020 – Nov 2026* (`fmtMonthShort`), one
  month when both fall in it.

- `change`: for spends where `heuristics::real_change` is that wallet's output — first, middle
  or last. One place only and ≥ `CHANGE_POSITION_MIN_SPENDS` = 5 → the `change_position`
  **Caution**, the `{"kind": "change_position", "wallet", "position", "level": "caution"}`
  advice, and the habit in `HistoryIndex` (`change_sides`), where `by_position` picks that
  output (first / last; a middle habit only in a spend with exactly three outputs, where the
  middle is one output — D44) — graded like every change heuristic: only when every pick is
  the real change.
- `fingerprint_changed` (**Note**): the spends with a known *style* (version, locktime kind,
  sequence style), oldest first, form exactly two runs, each ≥ `SWITCH_MIN_SPENDS` = 2; the
  first spend of the second run dates it.
- `missing`: spends without v9 details — the card says a rescan fetches them.
- No wallet software is named anywhere (a test checks the JSON).

**Frontend.** `FINDINGS.wallet_fingerprint` (`traitsText` writes "Version 2 · locktime at the
block height · RBF on · outputs not sorted · short signatures" — the RBF word is the sequence
style's (`SEQUENCE_WORDS`: *every input final (RBF off)*, *RBF off (locktime on)*, *RBF on*,
*unusual sequence numbers*, *mixed sequence numbers*), with a bare *RBF on/off* only for the
last two, D44), `change_position`,
`fingerprint_changed`, `CHANGE_REASONS.position`, `ADVICE.change_position`; the Privacy tab's
*Evidence — your wallets' fingerprint* (`fingerprintsHTML`: a `gcard fpcard` per wallet in
config order, its header *12 spends · Sep 2020 – Nov 2026* — the count, then the months its
confirmed spends span (`fmtMonthShort`), one month when both fall in it, the count alone while
none is confirmed; dates are not amounts, so *Hide amounts* leaves them —, the counts as
`.fp-traits` chips — the sequence styles among them, except *RBF
on*, which the RBF line counts; the traits a finding is about first, the others folded
(`findingTraits`) —, its notes with `findingHTML`, except a change habit the advice already says,
then *Advice: ↑ k*). Counts only, so *Hide amounts*
changes nothing there except the one fee rate it names (D52, masked like every rate); no level
colour on a count, no red.

## What published chain analysis adds (`privacy/`, D52)

Rationale: [D52](adr/0052-chain-analysis-rules.md).
Six rules from published chain analysis, computed from what `history.db` v13 already holds — no
new request, no schema change. Each sits where the data it needs already is:

| Rule | Where | Reads | Output |
|---|---|---|---|
| Exchange-type payout | `heuristics::exchange_payout` (in `HEURISTICS`) | one `TxView` | `FindingKind::ExchangePayout {payees, types}`, Note, at your outputs; coins inherit it (`coins::about_the_coin`) |
| Stricter generic coinjoin | `heuristics::join_shaped`, called by `detect_coinjoin`'s generic branch | one `TxView` | fewer `Generic` coinjoins |
| Whole-number fee rate | `fingerprint::whole_fee_rate`, `traits` | `TxMeta.fee`, `TxMeta.vsize` | traits `whole_fee_rate` / `fee_rate`; profile `whole_fee_rate`, `same_fee_rate` |
| Stricter peel chains | `graph::build`, `peel_lengths` (`Built`, `LockKind`, `Peel`) | `TxMeta`, input sequences, `HistoryTx.fee/vsize` | `peel_chain` length; `PeelChain.whole_fee_rates` |
| Close in time | `groups::{close_in_time, sweep}` (end of `groups::build`) | confirmed spends' heights, the graph | one-direction `ClosePair`; emitted `Group.close_in_time`; advice `CloseInTime` |
| Oldest coins first | `selection::oldest_first` (called by `fingerprint::profiles`) | the whole history | profile `oldest_first` |

- **Whole fee rate, in integers.** `n = (fee + vsize/2) / vsize` (the nearest whole number), whole
  when `20·|fee − n·vsize| ≤ vsize` and `n ≥ 1` (`checked_*`: no overflow, no float). `TxMeta`
  carries `fee` and `vsize` (the stored tx fee, or the pending one's; the detail fills them from
  `tx_fee` and `vsize`); a zero or missing size → unknown.
- **`join_shaped`** — all of: no output address twice, none equal to an input's (unknown
  addresses never count); no output with no address **and** value 0 (the store's stand-in for
  `OP_RETURN`); `n_in·5 ≥ n_out` and `n_out·5 ≥ n_in`; `2·(distinct input values + unknown input
  values + distinct output values) ≤ n_in + n_out`.
- **Peel links.** `peel_lengths` keeps, per payment with identifiable change, a `Built` (version
  as `TxVersion`, locktime as `LockKind` zero / height / time, `SequenceStyle` over every
  input) and whether its own rate is whole. A parent counts only if `Built::same_as` — every
  setting known on both sides equal (`Option::zip` → `is_none_or`). The longest parent wins
  (`Peel` orders by length, then all-whole); `whole` = own rate whole ∧ the parent chain's.
  `build` doesn't enter a payment into `change` when its identifiable change pays one of its own
  input addresses — the graph's links still record the change, the chain doesn't pass.
- **Close in time.** `groups::build` keeps each card's graph set (`SetKey`) through the sort,
  then `close_in_time` collects `(height, card, txid)` for every confirmed, non-coinjoin spend of
  a card's set (one per card and tx), sorts them, and for each looks back while the gap is ≤
  `CLOSE_IN_TIME_BLOCKS` = 6. A `BTreeMap<(card, card), Pair>` counts the pairs and keeps the
  closest, stopping at `MAX_CLOSE_IN_TIME_COMPARISONS` or `MAX_CLOSE_IN_TIME_PAIRS`. The resulting
  `ClosePair` borrows its txids and appears once, lower card first. `advice::advice` reads those
  pairs directly; `GroupAnalysis::emit` then creates each card's directed `CloseInTime`, its own
  spend first. `ClosePair::level` is Caution when `kyc_against_non_kyc` (one card `kyc`, the other
  `non_kyc && !kyc`), so `advice::advice` emits one `CloseInTime {pairs, kyc}` (Caution when `kyc`,
  else Note). A bound that stops the sweep sets `close_in_time_truncated`; partial counts are never
  presented as complete.
- **Oldest first — one pass.** Coins: every confirmed owned output, `outpoint → (wallet, age)`
  with `Age = (height, txid, vout)`; `spent_at`: the height of the confirmed tx spending it.
  Events: `Arrive` at `height + 1`, `Leave` at the spending height (a coin gone by the block
  after its own is skipped), `Check` for each confirmed own spend with ≥ 3 coins of one wallet.
  Sorted by `(block, Event)` — the derived order puts `Arrive`/`Leave` before `Check` within a
  block; a `BTreeSet<Age>` per wallet holds what is available. A check: empty set → no answer; a
  chosen coin not in `coins` → no answer; else oldest first unless a chosen coin is younger
  than an available one (`younger_than`: the set's first element in an earlier block, or an
  earlier output of the **same** tx — a `range` query; other coins of one block are a tie).
  **O((coins + inputs) · log coins)**. Pending spends are not checked (no block).

```mermaid
flowchart LR
  txs["HistoryTx[] (borrowed rows)"] --> ev["events: Arrive c+1 · Leave x · Check h"]
  ev --> sort["sort by (block, kind)"]
  sort --> walk["walk: BTreeSet&lt;Age&gt; per wallet"]
  walk --> out["(txid, wallet) → bool"]
  out --> prof["profiles: oldest_first Share"]
```

**Frontend.** `FINDINGS.exchange_payout`; `setOriginButton(txid, c)` (only for an unknown
origin, not while hidden, a valid txid) → `data-set-origin` → `setOriginKyc(txid)`: `S.edit =
{kind: "tx", ref, preset: "kyc"}` and `#activity?tx=…`; `editorHTML` applies the preset with
`withOrigin` (when it fits 255 characters) and offers *Remove label* only for a label that
exists; `showTxFocus` focuses the field. Nothing is posted until Save. `traitsText` adds
*whole-number fee rate (N sat/vB)* (`rateWord`: masked when hidden); `fpLinesHTML` the shares
and *the same whole number each time*, *oldest coins first N of M spends with 3+ inputs*;
`FINDINGS.peel_chain` its whole-rate sentence; `ADVICE.close_in_time` with one `closeHTML` line
per pair (each pair once, as the advice lists it); the Coins filter `payout`. Styles `.pv-act`,
`.adv-pairs` (no level colour beyond the badge, no red).

## Change found by its next spend (`privacy/next_spend.rs`, D53)

Rationale: [D53](adr/0053-next-spend-change.md).

The published *findNext2* rule (Kappos et al. 2022), applied as an observer would to a spend `S`
of yours. An output **qualifies** when it is spent (1), its address type is in the sender's
cluster — `S`'s input addresses and every address ever spent with them, a union-find over every
non-coinjoin tx of the history (2) —, its spender has `S`'s settings: version, RBF, locktime
kind, SegWit (3), that spender's inputs were only ever spent together with each other (4), and
it sits at the wallet's change position when it has that habit (5). **Exactly one** qualifying
output is the observer's change; the reason `ChangeReason::NextSpend` fires only when that one
output **is** your change (D39).

- **Your change** — all five decided from the store: its spend and every co-spend of your
  addresses are in your history. Unknown (a setting not stored, a foreign input) → *doesn't
  qualify*.
- **A payment** — 2 and 5 are local; 1 and 3 come from the stored answer; 4 is taken as
  satisfied (asking it would need more queries). No answer, an error, a busy address → *may
  qualify* → no finding. Unknown is never *doesn't qualify*.
- **No question unless it can matter**: a payment is only asked about when your change already
  qualifies and the payment passes 2 and 5. Coinjoins, self-transfers, single-output spends,
  pending spends and spends whose settings aren't stored are skipped.

```mermaid
flowchart LR
  H["history.db: txs + next_spends"] --> A["assess (pure)"]
  A -- "picks, unchecked" --> I["HistoryIndex.next_spends"] --> F["change_identifiable: NextSpend"]
  A -- "asks (live engine only)" --> Q["get_history(payee) → ≤ 8 txs at/after S's block"]
  Q -- "verified by txid; spender's 4 settings only" --> W["save → next_spends (write gate)"]
```

**The checks (`chain/live/next_spend_step.rs`).** `Worker::next_spend_step`, called only in a **quiet moment of the
live loop** (a poll with no notification), so never during a catch-up, never blocking the pill,
the page or a Lock, and on the engine's one connection (no new host or connection type). Each
call: the setting on? the hourly budget (`Timing::max_next_spend_checks` =
`MAX_CHECKS_PER_HOUR`, a sliding window kept across reconnects) not used up? Then, if nothing is
queued, work out the queue (`assess_history` over the stored rows and answers at the tip —
after every catch-up and at each new tip; the DB lock held only for the reads); pop **one** ask;
`get_history` of the payee address (counted in the per-minute history bound like every other);
more than `MAX_HISTORY` entries → `unknown_busy`; else fetch at most `MAX_CANDIDATES` txs of that
history at or after `S`'s block (`sync::fetch_txs`, each verified against its txid) and find the
one spending the payment outpoint — keeping only its id, block and four settings. An error reply
(`provider::ServerError`) → `error`; any other failure ends the session like every failed call.
The answer is saved through the write gate; when the queue empties the store version is bumped
(the page reloads its findings). **Spread:** at most one history and one batch of ≤ 8 txs per
poll (1 s), at most 100 checks an hour — far below the 600 histories a minute bound (D27/D47).
**Re-checks:** *not spent* and errors after `RECHECK_BLOCKS`, a spender with fewer than
`FINAL_CONFIRMATIONS` (a mempool one included); busy never. Logs: counts only.

**What your Electrum server learns.** The addresses you paid — which it already sees as outputs
of your own transactions — looked up by the app, at most 100 an hour, over Tor. With the setting
off, nothing is asked; the answers already stored are kept and still used.

**API.** `GET /api/privacy` gains `next_spend: {checking, unchecked}`; the reason
`next_spend` joins `change_identifiable`'s `reasons` everywhere it appears (Activity detail, coin
notes, groups, a coin's history, advice). **Frontend:** `CHANGE_REASONS.next_spend`;
`nextSpendLineHTML` (the Summary's quiet line: *N of your payments haven't been checked yet …*
or *Checking … is off*); Settings → Privacy `p-next`, sent with every section's save
(`sectionPayload`) so only Privacy changes it. A fingerprint trait counted 0 of N isn't listed.

## A coin's history (`privacy/provenance.rs`, D42)

Rationale: [D42](adr/0042-coin-history.md), revised by [D58](adr/0058-ux-ui-redesign.md) (a tree).

**What and where.** `GET /api/privacy/history?coin=<txid>:<vout>` gives the history of **one coin
of yours**, held or spent, stored or pending: the transactions of yours it came through, newest
first, back through every coin of yours each one spent to where it came from outside. The handler (`server::routes::privacy::coin_history`) reads the
same rows as `GET /api/privacy` (`load_privacy_rows`: `history::load`, the labels and the
pending snapshot under the DB lock), then runs `provenance::history` after the lock is released.
Computed on request, nothing persisted, no network request; store reads stay in `history.rs`.

```mermaid
flowchart LR
  ref["?coin=txid:vout"] --> parse["parse_coin<br/>64 lowercase hex : u32<br/>(else 400)"]
  parse --> rows["load_privacy_rows<br/>(under the DB lock)"]
  rows --> views["history::views<br/>+ coins_index"]
  views --> walk["provenance::history"]
  walk --> graph["graph::build<br/>(peel chains)"]
  walk --> loop["worklist (VecDeque), breadth first:<br/>each coin spent → its step (largest_first)<br/>seen: txid → index · ≤ MAX_STEPS in all"]
  loop --> step["Ctx::step<br/>kind_of · analyze → added<br/>gained · held_change"]
  step --> arena["Vec&lt;Step&gt; + parents indexes<br/>end per leaf"]
  arena --> json["CoinHistory JSON<br/>(404 when not yours)"]
```

**The walk** (D58, revising D42). Start at the tx that created the coin: build its step and put
it on a **worklist** (a `VecDeque` of arena indexes, each with the coins of yours that step
spent, largest first). Each turn takes the **front** entry and, for each of its coins, finds
the step that created it: a step already in the arena (the map `seen`: txid → index) is only
pointed at; a new one is built (`Ctx::step`), pushed onto the arena and onto the **back** of
the worklist. Its index goes into the spending step's `parents`. Front out, back in = breadth
first, level by level, largest coin first — so when the cap is reached the steps left out are
always the oldest of their branches. No recursion; the worklist never holds more entries than
the arena.

- **Every coin spent is followed**, each its own branch, in `largest_first` order: by value; a
  tie goes to the oldest (the lower block of its creating tx; pending or unknown counts as
  newest), then the smaller `txid:vout` — a sort over the key `(value, Reverse(height),
  Reverse((txid, vout)))`, reversed. The first is the input with `role: history`.
- **A step reached twice** (two branches sharing an earlier tx) is **one** entry, its index in
  both `parents`; it follows the coin it was first reached by. Two coins of one tx spent in one
  step give that step one parent.
- **The cap**: `MAX_STEPS` = 50 entries in the arena, all branches together.
- **Each leaf carries its end** (`Step::end`; `null` = every coin of yours it spent is in
  `parents`):

| `end` | When |
|---|---|
| `outside` | the step spent no coin of yours: its coins came from outside |
| `channel` | the step brought the coin out of a channel of your node (D48): the branch stops |
| `older_not_shown` | at least one coin it spent wasn't traced: 50 steps were already in the arena (a step can have parents **and** this end, when the cap fell among its coins) |
| `unknown` | a coin it spent isn't in the history (never seen in practice) |

- **The arena.** Every step is one entry of `Vec<Step>`; links are indexes (`parents`). Step 0
  is the coin's creating tx. A step is built **before** it is linked, so no borrow of the
  vector is held while it grows, and a shared step needs no second owner. The JSON is a flat
  list the page walks by `parents`. Invariants (the module docs): `steps.len() ≤ MAX_STEPS`,
  each txid once, every index in range, same input → same order.

**A step** (`Step`): txid, pending, height, block `time`, `fee`, `vsize` (`HistoryTx` now carries
the last three, read by `history::load` with the height), the tx's own `label`, the `coin` it made
that the history follows, and:

| Field | From |
|---|---|
| `kind` (tagged: `received` · `payment_with_change` · `spent_together {count}` · `consolidation {count}` · `to_yourself` · `coinjoin {coinjoin, equal_outputs}`) | `kind_of`: `detect_coinjoin` first (the per-transaction rule), then your inputs (0 = received) and whether every output is yours |
| `inputs` / `outputs` (`StepCoin { n, value, address, role, coin, origin, label }`) | the rows; `role` = `history` · `also_spent` · `followed` · `yours` · `external`; for your coins their `txid:vout`, effective origin and inherited label |
| `added` (`CoinNote`s, most serious first) | `analyze` on that tx (the per-transaction rules): the findings pointing at the followed output, plus `merged_coins`, `kyc_merge` and `script_fingerprint` (about the whole spend); a `peel_chain` at the coin (`coins::peel_note`); a coinjoin's `coinjoin_mixed` is left out — it is the gain |
| `gained` (`"mixed"` or null) | a `coinjoin_mixed` finding on the followed output |
| `held_change` | a coinjoin's `toxic_change` outputs other than the followed one, still unspent (`coins::unspent`) |

The coin itself (`ThisCoin`): value, address, wallet, origin (+ `origin_default`), inherited
label, `spent` (by a stored tx, or a pending tx spending a pending coin — as on Coins), `pending`.

```json
{"coin": {"txid": "ab9d…", "vout": 1, "value": 7000, "address": "bc1q…", "wallet": "3r0wrtd9",
          "origin": "unknown", "origin_default": false, "label": null, "spent": false, "pending": true},
 "steps": [
  {"txid": "ab9d…", "pending": true, "height": null, "time": null, "fee": 1000, "vsize": 113,
   "kind": "payment_with_change", "label": null, "coin": "ab9d…:1",
   "inputs": [{"n": 0, "value": 18000, "address": "bc1q…", "role": "history",
               "coin": "4561…:1", "origin": "unknown", "label": null}],
   "outputs": [{"n": 0, "value": 10000, "address": "bc1q…", "role": "external", "coin": null, "origin": null, "label": null},
               {"n": 1, "value": 7000, "address": "bc1q…", "role": "followed", "coin": "ab9d…:1", "origin": "unknown", "label": null}],
   "added": [{"kind": "change_identifiable", "reasons": ["round_payment"], "level": "caution"},
             {"kind": "peel_chain", "length": 3, "level": "caution"}],
   "gained": null, "held_change": [], "parents": [1], "end": null},
  {"kind": "spent_together", "count": 2, "parents": [2, 3], "end": null, "…": "…"},
  {"kind": "payment_with_change", "parents": [4], "end": null, "…": "…"},
  {"kind": "received", "parents": [], "end": "outside", "…": "…"},
  {"kind": "received", "parents": [], "end": "outside", "…": "…"}]}
```

**The page.** `#coins/history/<txid>:<vout>` (or `#privacy/…`): `parseHash` checks the
reference (`coinRef`: the server's rule); `showView` keeps the opening tab `aria-current` and
shows `view-history`; `showHistory` → `loadCoinHistory` (a generation counter drops a stale
answer; 404 and 400 have their own messages) and `loadPrivacy` (the coin's notes now come from
the shared report). `historyHTML` writes everything:
- `historyReach` lists the steps reachable from step 0 by `parents` (breadth first, guarded
  against a loop or a bad index, at most 50) for `historySummary`: how many transactions and
  branches, how often privacy was lost (a step that added a Caution or Exposed note) and gained.
- `STEP_KINDS` holds each kind's icon, word, detail and title.
- `treeHTML` draws the tree: `column(start, …)` writes one straight timeline (`<ol class="tl">`)
  from a step down to a leaf or a fork; at a fork (`forkColumns`: one column per parent, with
  the coins of yours it traces and their total, plus a column for the coins not traced when
  `end` says so) it writes a `.fork` of `.branch` columns, each another `column`. A step drawn
  already (the `drawn` map) is not drawn again: a small card *Same step as in Coin k: title*
  (`data-goto`) points to it. Branch names: 1, 2 … at the first fork, 2a, 2b … under it
  (`branchName`); each branch's first card has its tag *Coin k of n · amount (· the largest)*.
- `stepCardHTML`, `thisCoinHTML` and `endHTML` render the parts; `addedHTML` reuses
  `FINDINGS`' sentences, the notes folded after the top two (`foldMore`, the long-lists rule);
  the date sits in the card; the dot on the rail is amber (`t-loss`), teal (`t-gain`) or
  orange (`t-this`); `stepLevel` gives the **level chip** (`.st-lvl`, shown only in the
  overview).
- **Layout** (CSS, every length of the tree in `em` — `rem` doesn't follow the zoom in
  WebKit): branch columns are `19em` wide (three fit the page), the tree is `max-content` wide
  inside `#tree-scroll`, which scrolls sideways; its right edge fades (a mask) until the class
  `at-end` is toggled on scroll (`treeEdge`, a capturing `scroll` listener). Each column draws
  its stretch of the fork's bar (`::after`) and its drop to the first card (`::before`).
- **Zoom**: `S.hist.zoom` (0.3…1), applied after each render through CSSOM
  (`#hist-tree.style.zoom`, which the CSP allows — never a `style` attribute). −/+ step through
  `ZOOM_STEPS`; *Fit the whole tree* = `fitZoom(width at 100 %, area width)`. A coin's first
  render opens fitted when the tree is wider than the area. Below 75 % the tree gets the class
  `overview` (kind, date, title and level chip only); its cards get `tabindex="0"` and
  `data-zoomin`, and a click or Enter calls `setZoom(1, i)`, which redraws at 100 % and brings
  that card into the middle with the focus. A redraw keeps the sideways scroll.

Step details are `<button aria-expanded aria-controls>`, kept open across re-renders in
`S.hist.open`. Every txid is checked against `TXID` and every coin reference against
`coinRef` before it becomes a link. Amounts go through `amt()` and labels through
`histLabel` (masked when hidden). Teal `--gain` is used only for *Gained*.

---

## The portfolio: stored + the live overlay

| | Engine **Live** | Engine not Live (connecting, catching up, offline, failed) |
|---|---|---|
| Source | `store::current_utxos` → `portfolio::portfolio_from_stored(…, Some(overlay))` | the same, with `None` |
| Network | None for the request (the overlay is in memory) | None |
| Confirmations | `Some(tip − height + 1)` | `None` → "confirmed" |
| Pending coins | Rows with `confirmations: Some(0)` → "pending" (View tx opens the pending detail) | — |
| Coins being spent | `spending: true` → "spending" (still confirmed sats) | — |
| Pending totals | The overlay's `amounts` per wallet (Electrum's `unconfirmed`) | 0 |
| Labels | each coin's shown label (`coin_inherited`, D34) | the same |

The page loads it at open (D17) and again whenever an event says the phase, tip, pending amounts
or the store changed. While not Live the page labels it "as of block N · last contact X ago".
Each request reads the stored UTXOs, the label index and the pending overlay while holding the DB
lock, taking the live-state lock second (the engine's commit order). It releases both locks before
the pure portfolio fold, so a request sees a confirmation wholly in the stored rows or wholly
still pending, never on both sides.

---

## Labels (D34)

Your words on transactions, coins and addresses — stored in `history.db` (schema **v8**), shown
with inheritance, searchable, exported and imported as BIP329. Rationale:
[D34](adr/0034-labels-bip329.md).

**Storage.** `labels (type, ref, label, origin, spendable, wallet_id)`, primary key
`(type, ref)`; `ref` canonical per type (`labels::normalize_ref`: lowercase txid, `txid:index`,
standard mainnet address, xpub). `label` NULL = a row that only carries an imported `spendable`.
`wallet_id` = the owning wallet of an `addr` label (needed for an address not used yet, which
`addresses` doesn't list). Nothing derived is stored: inheritance happens at read time
(`LabelIndex`, loaded per request).

**Lifecycle.** A rescan and a reorg never touch the table. `store::forget_wallets` deletes the
forgotten wallets' labels in its own transaction (`LabelPurge`: their coins', inputs' and
addresses' labels while their `addresses` rows still exist, then the labels of the txs that went,
then every `xpub` label for a key no remaining wallet has). A label of a pending tx the store
doesn't hold yet is never purged by a wallet removal. `store::forget_preview` runs the same steps
in a rolled-back transaction: the Settings confirmation's exact counts.

**What is "yours"** (`labels::store::Ownership::tie`):

| Type | Kept when | Editable on the page |
|---|---|---|
| `tx` | stored, or pending while Live | yes |
| `output` | a stored output paying one of your addresses, or a pending output of yours | yes (coins; an input row edits the coin it spends) |
| `input` | a stored input spending a coin of yours | no — round-tripped from an import to the next export |
| `addr` | recorded in `addresses`, or derived up to the gap window of its chain (`receive::max_index` — what Receive can show). Only the indexes `addresses` doesn't list are derived — the unused ones below the last used, and the window — about `gap_limit` per chain, not one per address ever used (D47) | yes |
| `xpub` | a key of a configured descriptor | no — round-tripped |
| `pubkey`, `spscan` | never (can't be checked) | no |

**Display.** Coin = own → address → transaction (`coin_inherited`; Coins). Detail rows = own →
address (`coin`; the tx label is at the top). Activity row title = tx label → distinct labels of
your non-change outputs' addresses, joined (`row`, `inherited: true`). The page escapes every
label (`esc`), isolates it in `<bdi>`, strips bidi controls again (defence in depth), puts it in
attributes only escaped and never in a URL; *Hide amounts* masks it (`••••` + sr-only "label
hidden") and hides every editor. Every editor — Activity details, Coins, Receive — has the
counter, **Save label**, **Cancel**, and **Remove label** when a label exists; a button says
**Add label** when the thing has no own label (an inherited one doesn't count), else **Edit
label**. Receive never shows the saved text outside the opened editor (that screen faces the
payer).

**Search** (`q`): `labels::fold` = Unicode lowercase. Activity: `matching_txids` builds the
candidate set from the matching labels (tx labels; output labels → their txid; address labels →
the txids paying that address), `transactions::list` pages through it like a type filter
(batches, skipping non-candidates before loading them — and reading each staying batch's rows in
bulk), `count_matching` gives the first page's `match_count`, reusing the rows that page already
loaded (at most `LOAD_TXS_MAX`) and reading the rest in chunks of that size; pending rows are
filtered by `LabelIndex::tx_matches`. Coins:
`GET /api/labels/coins?q=` → the outpoints whose shown label matches.

### Label routes

All session-gated; POSTs behind the Origin guard; `DefaultBodyLimit` 16 KiB except the import.

| Route | Does |
|-------|------|
| `GET /api/labels` | `{ total, transactions, coins, addresses }` (rows with a label). |
| `POST /api/labels` `{type, ref, label}` | Set/remove one label; **400** type not `tx`/`output`/`addr` or bad ref; **404** not yours; one transaction; counts as activity; no passphrase. Answers `{ label }` (`null` = removed). |
| `GET /api/labels/coins?q=` | `{ matches: ["txid:vout", …] }` — stored coins, and pending ones while Live. |
| `GET /api/labels/forget-preview?wallet=<id>` | `{ transactions, labels }` that removing that wallet would delete (dry run). **400** no or unknown wallet. |
| `POST /api/labels/export` `{passphrase, format: age\|jsonl}` | **400** for any other format. KDF slot: the passphrase must open the vault (**403**, throttled 1 s; **429** busy) → every row as BIP329 JSONL with the optional fields we know (`tx`: `height` only with ≥ 6 confirmations and only while Live, `time`, `fee`, `value` = net; `addr`: `keypath`, `heights`; `output`/`input`: `value`, `height`, `time`, `keypath`; `origin` = the stored one, else the owning wallet's abbreviated descriptor) → for `age`, encrypted to the same passphrase with age's scrypt recipient at 2^18. Built in a `Zeroizing` buffer, sent as the body: `Content-Type: application/octet-stream` (age) or `application/jsonl; charset=utf-8`, `Content-Disposition: attachment; filename="bradar-labels-YYYY-MM-DD.jsonl[.age]"`, `Cache-Control: no-store`. Nothing on disk. **409** if there are no labels. |
| `POST /api/labels/import` (body = the file, ≤ 10 MiB → **413**) | Plain or age (by its header; passphrase in `x-labels-passphrase`, percent-encoded UTF-8; **400** if missing). Age: KDF slot, scrypt work factor capped at 2^18 (`set_max_work_factor`, checked before any scrypt work → **400**), wrong passphrase **403** (throttled), plaintext ≤ 10 MiB. Then `bip329::parse` (**400** with the line), `plan_import` (tie + compare: new / replace (old → new, first 50) / details (spendable or origin) / unchanged / ignored / shortened) and the rows to write go into the session as the one `PendingImport` (a fresh 64-hex token, 10 min). Nothing is written. |
| `POST /api/labels/import/confirm` `{token}` | KDF slot (**429** if busy — the import stays) → constant-time token check, taken out of the session (single use) together with the session's config and DB → **410** if older than 10 min, **404** if unknown → `labels::store::import`: **ownership checked again** (`Ownership::tie`, against the DB and that config, inside the same SQL transaction as the writes) — only what is still yours is written → `{ imported, dropped }`. |
| `POST /api/labels/import/cancel` `{token}` | Drops it. **204**. |

```mermaid
sequenceDiagram
  participant P as Page, Settings - Data
  participant H as server/routes/labels.rs
  participant K as KDF slot
  participant S as Session memory
  participant D as history.db
  Note over P,D: Export
  P->>H: POST /api/labels/export — passphrase + format (age or jsonl)
  H->>K: take the slot (429 if busy)
  H->>H: verify the passphrase against vault.age (403 after 1 s)
  H->>D: labels::store::export — BIP329 JSONL in a Zeroizing buffer
  H->>H: format age — encrypt to the passphrase, scrypt 2^18
  H-->>P: the file as an attachment, no-store (409 if no labels)
  Note over P,D: Import, step 1 — preview, nothing written
  P->>H: POST /api/labels/import — body = the file, at most 10 MiB
  opt the file starts with the age header
    H->>K: take the slot
    H->>H: decrypt with x-labels-passphrase, work factor at most 2^18
  end
  H->>H: bip329::parse — strict, at most 100 000 lines, sanitized
  H->>D: plan_import — tie each record to your wallets, compare
  H->>S: keep the rows as the one PendingImport, fresh token, 10 min
  H-->>P: preview — new, replace, details, unchanged, ignored, shortened
  Note over P,D: Import, step 2 — confirm or cancel
  alt confirm
    P->>H: POST /api/labels/import/confirm — the token
    H->>K: take the slot (429 if busy) — no config save in between
    H->>S: take it out, with the config in force — single use (404 unknown, 410 expired)
    H->>D: labels::store::import — ONE SQL transaction, ownership checked again inside it
    H-->>P: imported and dropped counts
  else cancel
    P->>H: POST /api/labels/import/cancel — the token
    H->>S: drop it
    H-->>P: 204
  end
```

**Threats and answers.**

| Threat | Answer |
|---|---|
| Hostile import files | Size, line and plaintext caps; strict JSON per line; per-type ref validation; labels sanitized (no controls, no line breaks, no bidi overrides/isolates or invisible characters, ≤ 255 `char`s); only provably-yours records kept, so a file can't fill the DB with strangers' data; a capped scrypt work factor and the single KDF slot, so an `.age` file can't burn CPU or RAM. |
| Injection on the page | Escaping + `<bdi>` + the strict CSP. |
| Pending imports | One per session, in memory, gone at Lock/auto-lock (with `Unlocked`) and at a config save, single-use, expiring. |
| A stale import (previewed, then a wallet removed, then confirmed) | Two defences: a successful config save drops the waiting import; and the confirm checks every record against the DB and config of that moment, inside its write transaction, so a removed wallet's labels — already purged — can't come back (they would never be purged again). The confirm and a config save share the KDF slot, so they can't interleave. |
| Exports | Passphrase-gated and encrypted by default; a plain export only by explicit choice, with a warning; never cached, never written server-side. |
| Leaks | Labels are never sent to the Electrum node (the live engine never reads the table) and never logged. |

---

## Lightning (D45)

Read-only access to **your own LND**, over Tor: the node, its channels and their balances —
and your payments and invoices ([Lightning payments](#lightning-payments-d46)). The app never
sends, pays, opens or closes anything. The channel and balance snapshot lives in memory; the
node's settings are in the vault, and its payments, invoices and channel transactions are stored
encrypted in `history.db` (payments and invoices v10, memo index v11, channel transactions v12).

```mermaid
flowchart LR
  subgraph session["Unlocked session (server/)"]
    U["Unlocked.lightning: Lightning"]
    H[("Hub<br/>snapshot + version<br/>(generation = write gate)")]
  end
  U -- owns --> H
  U -- "start · apply (a save) · drop = abort" --> P["poll::&lt;N: LightningNode&gt;<br/>tokio task"]
  P -- "update(generation, …)" --> H
  H -- "watch&lt;u64&gt;" --> E["GET /api/events<br/>event: lightning"]
  H -- "view()" --> A["GET /api/lightning"]
  P -- "info · balance · channels ·<br/>pending · closed" --> L["Lnd (lnd.rs)"]
  L -- "spawn_blocking: SOCKS5 by name" --> T["Tor proxy"]
  L -- "tokio-rustls (tls.rs) → hyper http1 GET<br/>Grpc-Metadata-macaroon" --> T
  T ==> N["Your LND REST<br/>v3 .onion"]
```

### The macaroon check

`lightning/macaroon.rs::check` runs when a macaroon is saved (and again when a task starts).
It decodes the binary v2 format (`0x02`, a header section with the identifier, caveat
sections, the 32-byte signature) and LND's identifier (`0x03` + protobuf `MacaroonId { nonce,
storageId, repeated Op { entity, repeated actions } }`) — reading every length against what is
left, varints of at most 10 bytes, at most 64 caveats / ops / actions, at most 4 KiB, refusing
unknown fields, fields out of order and trailing bytes. No signature is checked: only the node
holds the root key. The rule:

| Permission | Result |
|---|---|
| `uri:` + one of `CALLS` (`GetInfo`, `ListChannels`, `PendingChannels`, `ClosedChannels`, `ChannelBalance`, `ListPayments`, `ListInvoices`, `WalletKit.ListAccounts`) | allowed |
| any other `uri:` action, any other entity (`info:read`, `offchain:read`, `macaroon:generate`, …) | **refused** (`TooBroad`, naming up to four) |
| none of the calls, or no `GetInfo` | **refused** (`NoGetInfo`) |
| a third-party caveat | **refused** (needs a discharge the app can't get) |
| first-party caveats (`time-before`, `ipaddr`, …) | accepted, unread: they only restrict |

A refusal's text ends with the bake command. A subset is accepted: the task doesn't make the
calls it doesn't allow, and their features carry an `Unavailable` reason.

### Transport and TLS

- **Path.** `Lnd::connect`: TCP to the Tor proxy + SOCKS5 `CONNECT <onion>:<port>` by name
  (`chain/socks5.rs`, blocking — on the blocking pool, with a 10 s proxy-connect limit) →
  `set_nonblocking` → `tokio::net::TcpStream::from_std` → `tokio_rustls::TlsConnector` → hyper 1
  `client::conn::http1::handshake` (its connection future driven by a spawned task, aborted
  when the connection drops). No HTTP is parsed by hand. One absolute deadline covers TCP, SOCKS,
  TLS and HTTP setup: `DeadlineStream` gives each blocking read/write the smaller of its 60 s
  per-operation limit and the time left, so the blocking pool's work ends at the deadline even
  when the async caller has gone away; the async TLS and HTTP handshakes use the same deadline.
- **Requests.** `GET` of an `Endpoint` only: `/v1/getinfo`, `/v1/channels?peer_alias_lookup=true`,
  `/v1/channels/pending`, `/v1/channels/closed`, `/v1/balance/channels`, the paged
  `/v1/payments?include_incomplete=true&index_offset=N&max_payments=M[&reversed=true]` and
  `/v1/invoices?index_offset=N&num_max_invoices=M[&reversed=true]`, and `/v2/wallet/accounts`
  (asked only when you choose to watch the node's on-chain wallet). Every request carries `Host`,
  `Accept: application/json` and `Grpc-Metadata-macaroon: <hex>` (marked sensitive). Each
  request — connect included — is bounded by `REQUEST_TIMEOUT` (90 s); the body by
  `http_body_util::Limited` (2 MiB).
- **One connection per fetch.** The connection is taken out of its slot for a request and put
  back only after a complete exchange (an error simply drops it); one idle > 30 s, or closed by
  the node, is replaced. So a fetch's GETs share one Tor stream, and each minute's fetch
  starts a fresh one.
- **TLS** (`tls.rs`): the `ring` provider only, TLS 1.3 and 1.2 (LND's certificate is ECDSA
  P-256), ALPN `http/1.1`. `NodeVerifier::verify_server_cert` accepts the server name only if it
  is the configured `.onion`; then a **pinned** certificate must equal the presented one byte
  for byte (else `PIN_MISMATCH`, shown as such), and **without a pin** any well-formed
  certificate is accepted — the onion address is the hash of the service's key, so Tor already
  authenticated the node. `verify_tls12_signature` / `verify_tls13_signature` are rustls' own
  with the provider's algorithms: the handshake proves the server holds the certificate's key
  (tested with a fake node that presents a certificate but signs with another key).
- **Errors.** LND answers errors as `{code, message}` with HTTP 500: *permission denied* →
  `Denied` (that feature unavailable; for `GetInfo`, refused); *verification failed*, *root key*,
  *macaroon*, 401/403 → `Refused`; anything else → `Invalid` (≤ 200 characters of the node's
  text). Tor, TLS and timeouts → `Unreachable`. 64-bit numbers arrive as JSON strings (a plain
  number is accepted too; negative or fractional → the answer is refused).

### The task and the snapshot

- **One `Hub` per session** holds the `LightningView` and a `watch::Sender<u64>` of its
  version. `Lightning::start` (at unlock) and `Lightning::apply` (after a save that changed the
  node or the Tor proxy) `reset` it — a new **generation** — and spawn `poll` for an `Lnd`;
  `update(generation, …)` drops a write from an older generation, so an aborted task that was
  mid-publish can't bring old data back. A version moves only when something other than
  `last_contact` changed.
- **`poll`** (generic over `N: LightningNode`): `GetInfo` first. `Lnd::info` accepts exactly
  `chains[0].network = "mainnet"`; a missing, empty or other value is `Invalid`, ending the round
  before any balance/channel call, `store::bind_node` or history sync. Then each allowed call runs
  in turn; success → `connected` (or `syncing` while `synced_to_chain` is false), next fetch in
  60 s; unreachable or an unsupported network → `offline` with `retry_at`, backoff 15 s → 5 min,
  the last data kept; refused by the node → `refused`, retried after 10 min.
- **The page** (`app.js`): `loadLightning()` at start, on `event: lightning`, after a
  reconnection and after a Lightning save; `lightningHTML` / `lightningCardHTML` /
  `lnStatusModel` are pure. The Overview total is on-chain + `balance.local`.
- **Lock** drops the session's `Lightning`: its generation moves on, queued history writes become
  stale and the poll task is aborted. The snapshot and its DB handle are freed once any step already
  inside its DB closure finishes; that one step may commit, but no later step starts.

---

## Lightning payments (D46)

Your node's payments and invoices, copied into `history.db` by the poll task and listed in the
Activity feed (D58). Rationale: [D46](adr/0046-lightning-payments.md).

```mermaid
flowchart LR
  P["Poll::run (tokio task)"] -- "fetch_all: GetInfo + channels" --> L["Lnd"]
  P -- "history::sync(node, allowed, db, pubkey)" --> S["sync"]
  S -- "payments / invoices (PageRequest)" --> L
  L -- "checked Vec&lt;Payment&gt; / Vec&lt;Invoice&gt;" --> S
  S -- "check_page → HistoryDb::run" --> G{"generation<br/>still current?<br/>(under the DB lock)"}
  G -- yes --> D[("history.db<br/>ln_payments · ln_invoices")]
  G -- "no: a save, a rescan, Lock" --> X["dropped"]
  D -- "summary · latest 3" --> H[("Hub → LightningView")]
  D -- "lightning::store::list" --> A["GET /api/transactions (the feed, D58)"]
```

### The fetch: paging as LND documents it

LND's REST `ListPayments` / `ListInvoices`: `index_offset` is **exclusive**; a forward page lists
the entries after it in **ascending** index order (`payment_index`, `add_index`); `reversed=true`
lists the entries before it (offset 0 = from the newest), the answer still ascending; a page
shorter than asked means nothing further that way. The app relies on exactly this and checks
every page (`history::check_page`): indexes unique, at most the size asked, all past the offset
in the asked direction. A page that isn't is refused — nothing of it stored, the list marked
unavailable — since a node that pages otherwise can't be paged safely. `include_incomplete=true`
makes in-flight and failed payments part of the list.

Per round and per kind (payments, then invoices), if the macaroon allows the call:

```mermaid
flowchart TD
  B["bind_node(pubkey): another node's rows → deleted"] --> E{"rows stored,<br/>or older ones done?"}
  E -- "no (first sync)" --> O
  E -- yes --> N["① newer: offset = highest idx, forwards,<br/>until a short page"]
  N --> O{"older done?"}
  O -- no --> R["② older: offset = lowest idx (0 = newest), reversed,<br/>until a short page (done) or MAX_ROWS (capped)"]
  O -- yes --> C
  R --> C{"invoices, and highest<br/>stored row canceled?"}
  C -- yes --> T["③ canceled top: one reversed page, ≤ 25 entries,<br/>ending at the highest stored invoice"]
  C -- no --> U
  T --> U["④ unfinished: in-flight payments, open invoices at any expiry —<br/>from the lowest, jumping finished stretches, ≤ 5 pages, rotating"]
  U --> V["summary + latest 3 → the view"]
```

- ③ applies to invoices only, while the highest stored row is canceled: one reversed page of at
  most `CANCELED_TOP_PAGE` (25) entries, whose exclusive offset is that index + 1, so the page
  includes the top. Deleted indexes do not occupy the page, so a deleted canceled run longer than
  25 still leaves the remaining and reused top in it. Up to 25 replacement invoices between rounds
  are covered; a larger burst can leave older reused indexes undiscovered. LND deletes only
  canceled invoices, and native SQLite can reuse the highest deleted `add_index`; a settled or open
  stored top therefore needs no extra request. A reused index with a different payment hash
  replaces the whole stored row through the ordinary upsert. This page follows the same paging
  checks and reread row-cap rules, and does not change `cancel_absent`'s absence proof.
- ④ rereads every non-terminal entry, including expired open invoices (`ACCEPTED` hold invoices
  are stored as open), from the lowest unfinished index for at most `REREAD_PAGES` (5) pages a
  round. The saved offset rotates through larger sets, and each page keeps the same page-size
  bounds. LND's `SETTLED` or `CANCELED` makes an invoice terminal. An open invoice the node no
  longer lists also counts as canceled when a checked reread page proves it absent: a full page
  covers the range from the first unfinished index through its last returned index; a short or
  empty page covers every stored open invoice from that first index onward. The page's upsert and
  these cancellations share one DB step. A reread can include fresh indexes (created between
  passes, or a native-SQL invoice ID reused after deletion): `store` accepts them while the kind
  has room. At `MAX_ROWS` it still updates known rows, but ignores each additional fresh index,
  logs `history full`, and marks the summary capped; it does not delete a stored row to make room.
  Expiry filters only the Activity feed's `waiting` presentation.
- ① + ② take at most `CATCH_UP_PAGES` (5) pages a round; when more is left, the next round
  comes after `Timing::catch_up` (2 s) instead of a minute, and the view says
  `history.loading` with the counts so far. A Lock interrupts nothing that matters: the next
  session continues from what is stored.
- Starting with ② (from the newest) means a history above `MAX_ROWS` keeps its **newest**
  100,000 rows; ① then adds new ones and the lowest indexes go (`lightning::store::store`'s cap).
- A page answered over 2 MiB (`NodeError::TooLarge`) is asked again at half the size, down to
  `PAGE_MIN` (25); the smaller size stays for the task's life.
- **Every value checked** in `lnd.rs` through `history`'s rules — index 1..2^53, hash 64 hex
  (invoices: base64 of 32 bytes), destination 66 hex `02`/`03`, amounts ≤ 21 M BTC in msat (the
  JSON reader takes only unsigned integers), times from 2009 to a day ahead, expiry cut to ten
  years, memo cleaned (controls and bidi marks → spaces) and cut to 1,024 bytes on a character
  boundary. One bad value refuses the whole page. Preimages and payment requests aren't fields
  of the raw structs: they are never read out of the JSON. Unknown statuses read as unfinished
  (re-read).
- **Errors.** Unreachable / refused ends the round like any fetch (offline / refused); denied,
  unreadable or a DB failure marks that list in `unavailable` and the other goes on.

### The store: one node at a time

- Rows are keyed `(node_pubkey, idx)`; `meta.ln_node` names the node. `bind_node` runs first
  each round: a different `GetInfo` pubkey behind the configured address deletes every row, in
  one transaction with naming the new one (`secure_delete` on; VACUUM best effort).
- **Removing the node** (a save with no `lightning`): `access::save_config` writes the vault
  first, then `lightning::store::forget` — D44's order; a failed purge is logged and finished by
  `lightning::store::reconcile` at the next unlock (no node configured → no rows).
- **The write gate reaches the DB.** `HistoryDb::run` takes the DB lock, then checks the task's
  generation against the hub. A config save calls `Lightning::suspend` (generation + 1) before
  its vault write; a rescan and dropping `Lightning` (Lock, session replacement) advance it too. A step
  still queued therefore finds itself stale and never writes. The one step that already passed the
  check may finish after teardown. Within one session, config-save and rescan purges take that same
  DB lock, so the running commit is ordered before the purge; Lock or session replacement may
  return while it finishes, with no subsequent step and its DB/hub clones released when it ends.
- **Rescan from scratch** starts a fresh task whose first step is `forget`; it then fetches
  everything again (② from offset 0).

### The list (in the Activity feed)

| Row | From | Rule |
|---|---|---|
| `sent` | `ln_payments` | not to yourself; `failed` only with `failed=1` |
| `self` (to yourself) | `ln_payments` | one of your invoices has its hash — one row, your invoice's memo, its fee |
| `received` | `ln_invoices` | `settled`, and no non-failed payment of yours has its hash |

Newest first by `(time, kind, idx)` — a payment's time is `created`, an invoice's `settled`; at
the same second a payment comes first. Each table is walked along its own index up to
`limit + 1` rows from the cursor's bound (after a payment row `(T, p, I)`: payments below
`(T, I)`, invoices below `(T, +∞)`; after an invoice row `(T, i, I)`: payments below `(T, 0)`,
invoices below `(T, I)`), and the two are merged: a page is O(page). `failed_count` counts the
failed payments in the filter; `waiting` lists open, unexpired, non-keysend invoices (≤ 50).
`lightning::store::latest` (the Overview card's three rows) reads the same rows with the failed
count skipped — it never shows that number, and counting every failed payment each sync round
was pure cost (D59).
`lightning::store::list` is the Lightning part of the Activity feed (`GET /api/transactions`,
[the merged feed](#the-merged-feed-d58)), which carries this cursor as its `l:` part, adds
`waiting` and the missing calls (`ln_missing`) on its first page, and maps its type filter to
this one. The Lightning tab keeps a *Payments* card that links there.

## Watching the node's wallet (D48)

Settings → Wallets → *Watch the node's on-chain wallet* (shown once a Lightning node is set): a one-time, confirmed import.

```mermaid
sequenceDiagram
  participant P as Page (Settings → Wallets)
  participant M as server/
  participant L as Lnd (over Tor)
  participant A as lightning::accounts
  P->>M: GET /api/lightning/accounts (the button)
  M->>M: macaroon allows ListAccounts? (else {missing})
  M->>L: GET /v2/wallet/accounts
  L-->>M: accounts (keys, types, paths, counts) — each value checked
  M->>A: propose(accounts, config, last_used from the store)
  A-->>P: per account: descriptors, watched_by, gap warnings
  P->>M: POST /config (passphrase; wallets in force + the ticked ones)
  Note over M: the normal config save: validate, vault, engine restart
```

- **One operation at a time.** `AppState::ln_accounts` has one permit. After the route acquires it,
  a spawned operation task owns it through the LND read and the store-backed proposal; dropping
  the browser's handler only detaches that task's `JoinHandle`, so the permit is released when the
  work itself finishes. A concurrent request gets 429.
- **The REST mapping relied on.** LND's `walletrpc.WalletKit.ListAccounts` is served by its REST
  proxy as `GET /v2/wallet/accounts` (`walletkit.yaml`); the answer is `{accounts: [{name,
  address_type, extended_public_key, master_key_fingerprint, derivation_path,
  external_key_count, internal_key_count, watch_only}]}` (`walletkit.proto`), `bytes` as base64,
  `uint32` as numbers (strings read too), enums by name (numbers read too).
- **Key conversion** (`mainnet_xpub`): `bitcoin::base58::decode_check` (checksum), 78 bytes,
  the version among xpub/ypub/zpub/Ypub/Zpub (mainnet) — tpub/upub/vpub/Upub/Vpub refused as
  another network — swapped for xpub's, `Xpub::decode` (the key itself checked). No crypto here.
- **Descriptors** by `address_type`: `WITNESS_PUBKEY_HASH` → `wpkh(K/<0;1>/*)`,
  `NESTED_WITNESS_PUBKEY_HASH` → `sh(wpkh(K/<0;1>/*))`, `TAPROOT_PUBKEY` → `tr(K/<0;1>/*)`,
  `HYBRID_NESTED_WITNESS_PUBKEY_HASH` (np2wkh receive, p2wkh change, as `walletkit.proto`
  documents) → `sh(wpkh(K/0/*))` + `wpkh(K/1/*)`, only when the node derived an address in it.
  `K` carries `[fingerprint/path]` only when LND gives a non-zero fingerprint and the path has
  the key's depth and last step. An empty key (the imported single keys) or an unknown type is
  skipped, said.
- **Already watched**: an existing wallet's chain (`Wallet::chains`) derives the same first
  address — same key and script type, whatever origin either has.
- **The markers (D49)**: every proposed wallet carries `source: node`, the hybrid change wallet
  also `chain: change`. An already-watched wallet without them gets a `mark` (`mark_for`): its
  id, `source: node`, and `chain: change` when it is a single-path wallet of the node's change
  chain. The page shows *already watched — mark as the node's wallet* with a tick; saving sets
  the fields on that wallet (descriptor and id unchanged) through `POST /config`.
- **The gap warning**: a walk with gap limit `G` reaches index `L + G` (`L` = the last used
  index the store knows on an already-watched chain, else none: index `G − 1`); the node's `N`
  derived addresses need `G ≥ N − (L + 1)`. A larger number is shown with the account, and the
  largest as `gap_needed`.
- Wallets added this way are config wallets marked as the node's (Receive leaves them out);
  removing the node keeps them. The hybrid change wallet's addresses are recorded as chain 1
  (its marker), so its coins are change.

## Channel transactions (D48)

- **Filled from what the poll already reads**: `lightning::channels::from_node` over this round's
  `ListChannels` (channel point → *open*), `PendingChannels` (*open*; `closing_txid` of waiting
  and force closes → *close*) and `ClosedChannels` (*open*; `closing_tx_hash` → *close*;
  `resolutions[].sweep_txid` → *sweep*). Checked (txid 64 hex, `txid:vout`, peer 66 hex,
  capacity ≤ 21 M BTC) or left out; `bind_node` then `store` (upsert) through the write gate,
  before `history::sync` — also with a macaroon that reads no payments.
- **Activity** (`transactions::channel_of` → `lightning::channels::tag_of`): a tx's own row (open,
  then close, then sweep), else a sweep when an input spends a close's output (a force close
  pays a script that isn't yours, so the close itself isn't stored; its sweep is). Rows,
  pending rows (`pending_tx::summaries` takes the tags, read under the same lock) and the detail
  carry `channel: {role, channel_point, peer, capacity}`. The amounts are the classifier's. The
  type filter (`TypeFilter::matches_tagged`): open = sent, close and sweep = received. The page
  writes *Channel open* / *Channel close* / *Channel close · swept*, the peer's alias from the
  Lightning view (escaped) or its short key, the capacity as an amount.
- **A coin's history** (`provenance::history(.., channels, ..)` with `lightning::channels::index`): a
  step spending a channel point, or a close's output, is `from_channel` and the walk ends with
  `End::Channel`; a step that funded a channel is `channel_open` (the coin is its change) and
  the walk goes on.
- **The unified total** is unchanged: a funding output pays the channel's 2-of-2 script, never an
  address of yours, so it is never a coin (tested).
- The privacy notes of channel coins (D50) are in [Lightning privacy](#lightning-privacy-privacylightningrs-d50).

## Lightning privacy (`privacy/lightning.rs`, D50)

What your node shows an observer — a mirror like the rest of the privacy module: Note · Caution ·
Exposed, no score, pure functions, the page writes the sentences. **No new macaroon permission
and no new request**: everything comes from what the poll already reads and the store keeps.

```mermaid
flowchart LR
  GI["GetInfo uris"] -- "AddressKind::of_uri<br/>(std::net, D29's onion rule)" --> AC["AddressCounts<br/>(kinds only, in the view)"]
  LC["ListChannels / PendingChannels<br/>private · commitment_type"] -- "from_node → store (learn, spread)" --> CT[("ln_channel_txs<br/>public · taproot (v13)")]
  LI["ListInvoices route_hints"] -- "count" --> IV[("ln_invoices.route_hints (v13)")]
  AC & CT & IV --> F["history::lightning_facts<br/>(+ funding txs' owned inputs → origins)"]
  F --> NF["node_findings · advice"]
  CT --> CN["coin_notes → merged into each coin's notes<br/>(Coins, groups, a coin's history)"]
  NF --> R["GET /api/privacy · lightning"]
  NF --> C["GET /api/lightning · privacy_findings"]
```

The channel store spreads `public` and `taproot` with one set-based update: it groups each node's
rows by channel point and writes only a row whose `NULL` can learn a value. Duplicate rows within
one poll round first coalesce each fact independently, including a known `false`. The v15 index on
(`node_pubkey`, `channel_point`) serves the aggregate and the update. Rows whose facts remain
unknown are not rewritten, and rows a channel list no longer names stay as history.

| Finding | When | Level |
|---|---|---|
| `ln_clearnet_address` (node) | an announced uri is an IPv4 or IPv6 address | Exposed |
| `ln_hybrid` (node) | an onion **and** a clearnet IP (always with the one above) | Caution |
| `ln_leaf_node` (node) | exactly one open channel, or ≥ 1 and all private (`ListChannels` read) | Caution |
| `ln_invoice_hints` (node) | invoices you issued (keysend left out) carried route hints: count, newest | Caution |
| `ln_kyc_link` (node) | a public (or unknown → *maybe public*) channel whose funding tx spent a coin of yours of KYC origin (D40: a label tag, else the wallet's default) | Caution |
| `ln_public_funding` (coin) | the coin is the change of a public / maybe-public channel's funding, or came out of such a channel's close or a sweep of it | Caution |
| `ln_channel_close` (coin) | the coin came out of a **classic** channel's close: the funding output's script type as the close's input shows it (P2WSH classic, P2TR Taproot), else what the node said; unknown → nothing | Note |

An onion-only node is not a finding: `LightningReport.announced` lets the page say it is fine.
The funding tx's own merge stays the common-input-ownership finding (Activity's sentence says
*to open a Lightning channel*). "From a channel" follows the coin history's rule (D48): a tx
spending a channel point, a close's output (a sweep), or a recorded close. The funding change is
any coin of yours a funding tx created (the funding output is never yours) — no second change
rule. Advice (`ln_fund_non_kyc`, `ln_onion_only` (Exposed), `ln_private_or_taproot` (Note when
only a classic close calls for it), `ln_fund_one_group` (a funding spent ≥ 2 of your coins),
`ln_keep_change_apart`) appears only when a finding or a note makes it relevant.

Bounded: the report path reads the channel index (a few rows per channel), one pass over the
node's invoices and one indexed input query per funding tx; `GET /api/lightning` does the same
without the history, so its count never scans the history. Only kinds and counts of the node's
addresses ever leave `lnd.rs`: the uris themselves are dropped as they are parsed.

---


## Limits and caps

Every bound in one place. Values are the production ones unless a row names the screenshot
tooling; tests shrink the engine's `Timing`.
A node that exceeds a node-facing bound is treated as **misbehaving**: the engine disconnects,
goes Offline and backs off.

| Constant | Value | Defined in | Why |
|---|---|---|---|
| `ACCEPT_ERROR_BACKOFF` | 1 s | `server/mod.rs` | Delay after a non-connection accept error (for example file-descriptor exhaustion), matching axum's listener policy. Connection refused/aborted/reset is skipped immediately; every accept error path drops the connection permit and keeps the server running. |
| `MAX_CONNECTIONS` / `HEADER_READ_TIMEOUT` / `BODY_IDLE_TIMEOUT` | 64 connections / 10 s / 30 s | `server/mod.rs` | Accepted TCP connections; hyper's header-read deadline; each request-body frame's idle deadline. Eight event streams plus the large-history measurement's 16-request stress wave fit with >2× headroom. Loopback headers and bodies (≤10 MiB) normally arrive immediately; the event stream has no response deadline. |
| `DEFAULT_PORT` | 3000 | `cli.rs` | The dashboard's port unless `--port` says otherwise; the IP is always 127.0.0.1. |
| `MIN_PASSPHRASE_CHARS` | 12 | `storage/access.rs` | A floor for new passphrases (setup, change). |
| `MAX_VAULT_BYTES` | 1 MiB ciphertext and plaintext | `storage/vault.rs` | Refused from metadata before a file is read, with a take bound against growth and the same bound on age's plaintext reader. Fifty 4,096-byte descriptors need about 200 KiB; the rest of the config and age overhead fit with ample margin. |
| `MAX_REMOTE_ERROR_BYTES` | 4 KiB + `…` when cut | `chain/provider.rs` | Remote diagnostic text retained by Electrum errors and the live engine or published to `/api/live` and SSE; ordinary errors are a short line. Truncation backs up to a UTF-8 boundary. |
| `VAULT_WORK_FACTOR` / `VAULT_MAX_WORK_FACTOR` | 2^18 / 2^22 (save 2^10 under `cfg(test)`) | `storage/vault.rs` | Every vault save's scrypt cost, pinned (D44: never calibrated from a timing sample); the most a vault may ask at unlock — 16× the pinned cost, so every vault an earlier calibrating version wrote still opens. |
| `MAX_WALLETS` / `MAX_DESCRIPTOR_LEN` | 50 / 4 096 bytes | `wallet/config.rs` | Bounds the work `Config::validate` does (D44); 4 096 ≈ 8× the longest multisig test vector (~500 characters). |
| `CONFIG_BODY_LIMIT` | 256 KiB | `server/mod.rs` | `/setup` and `/config` bodies (50 × 4 KiB fits). |
| `MAX_HISTORY_WORK` | 4 concurrent jobs | `server/blocking.rs` | Whole-history privacy, coin history, transaction detail, portfolio and label-import-preview jobs; extras wait before entering the blocking pool. The measurement's L privacy request grew RSS by 325.5 MiB at C4 and 474.1 MiB at C16 (p95 7.48 / 20.02 s), so four preserves the normal multi-tab wave while bounding excess copies. |
| `FAILED_PASSPHRASE_DELAY` | 1 s | `server/blocking.rs` | The KDF slot stays closed after a wrong passphrase: ~1 guess per 2 s. |
| `GAP_LIMIT` | 20 | `wallet/config.rs` | Default gap limit (BIP44). |
| `MAX_GAP_LIMIT` | 1 000 | `wallet/config.rs` | A typo can't turn a walk into a near-endless one. |
| `OVERLAP_CHECK_DEPTH` | 20 | `wallet/config.rs` | Indices per chain checked for two wallets sharing an address. |
| `AUTO_LOCK_MINUTES` / `MAX_AUTO_LOCK_MINUTES` | 15 / 720 | `wallet/config.rs` | Idle auto-lock default and ceiling (D28); 1 is the floor. |
| `MAX_MACAROON_BYTES` (`MAX_MACAROON_HEX`) | 4 096 bytes (8 192 hex) | `lightning/macaroon.rs` (`wallet/config.rs`) | An eight-call macaroon is ~330 bytes; refuses absurd input before decoding (D45). |
| `MAX_CAVEATS` / `MAX_OPS` / `MAX_ACTIONS` | 64 each | `lightning/macaroon.rs` | Bounds the decoder's loops and allocations. |
| `MAX_CERT_BYTES` / `MAX_CERT_PEM` | 8 192 / 16 384 bytes | `lightning/tls.rs` | LND's certificate is ~700 bytes. |
| `MAX_ACCOUNTS` / `MAX_NAME_CHARS` / `MAX_KEY_CHARS` | 64 / 64 / 120 | `lightning/accounts.rs` | One `ListAccounts` answer (a node has a handful of accounts); an account's name is cleaned and cut; an extended key is 111 characters, so longer key text is unreadable. |
| `MAX_PATH_CHARS` / `MAX_NODE_MESSAGE` | 64 / 200 | `lightning/lnd.rs` | An account's derivation path as text (e.g. `m/84'/0'/0'`); node error text kept for the page, the rest dropped. |
| `MAX_RESPONSE_BYTES` | 2 MiB | `lightning/lnd.rs` | Each answer of the node (`http_body_util::Limited`). |
| `REQUEST_TIMEOUT` | 90 s | `lightning/lnd.rs` | One Lightning request, connect included (Tor answers take 3–9 s, a new circuit longer). Also the absolute wall-clock deadline enforced inside TCP/SOCKS/TLS/HTTP setup. |
| `PROXY_CONNECT_TIMEOUT` / `SOCKS_IO_TIMEOUT` | 10 s / 60 s | `lightning/lnd.rs` | Secondary connection-setup guards: all TCP candidates share the smaller of 10 s and the time left; each SOCKS read/write gets the smaller of 60 s and the time left. |
| `IDLE_REUSE` | 30 s | `lightning/lnd.rs` | A connection idle longer is not reused. |
| `PAGE_MAX` / `PAGE_MIN` | 500 / 25 entries | `lightning/history.rs` | A page of payments or invoices; halved while an answer is over 2 MiB (D46). |
| `CATCH_UP_PAGES` / `REREAD_PAGES` | 5 / 5 per kind and round | `lightning/history.rs` | Bounds a round's requests over Tor; the rest comes in the next rounds. |
| `CANCELED_TOP_PAGE` | 25 invoices per canceled-top round | `lightning/history.rs` | One reversed top page while the highest stored invoice is canceled. Deleted indexes do not consume entries, so any deleted run length fits; up to 25 replacements between rounds are covered. Bounds repeated reads and upserts when an expired invoice leaves a canceled top. |
| `MAX_ROWS` | 100 000 per kind | `lightning/history.rs` | Stored payments / invoices; the newest are kept. Rereads fill remaining room; at the cap they update known rows, log and ignore fresh ones, and mark the history capped. |
| `MAX_MEMO_BYTES` | 1 024 bytes | `lightning/history.rs` | An invoice's memo as stored (cut on a character boundary). |
| `MAX_MSAT` / `MAX_INDEX` / `MIN_TIME` | 21 M BTC in msat / 2^53 / 2009-01-03 | `lightning/history.rs` | Values out of these ranges refuse the page. |
| `lightning::store::MAX_WAITING` | 50 | `lightning/store.rs` | The waiting (unpaid) invoices listed. |
| `Timing` (Lightning) | refresh 60 s · catch-up 2 s · offline 15 s → 5 min · refused 10 min | `lightning/mod.rs` | The poll loop's pace (tests shrink it). |
| `DUST_THRESHOLD_SATS` / `MAX_DUST_THRESHOLD_SATS` | 1 000 / 100 000 sats | `wallet/config.rs` | Possible-dust threshold of the privacy findings (D37): default and ceiling; 1 is the floor. |
| `ROUND_SATS` | 10 000 sats | `privacy/heuristics.rs` | A "round" payment amount (0.0001 BTC multiples), D39. |
| `WHIRLPOOL_POOLS` | 100 000 · 1 000 000 · 5 000 000 · 50 000 000 sats | `privacy/heuristics.rs` | Whirlpool's pool denominations (5 inputs × 5 outputs), D39. |
| `WABISABI_MIN_COINS` | 50 (+ ≥ 5 values repeated ≥ 3 ×) | `privacy/heuristics.rs` | A WabiSabi round's minimum size, D39. |
| `COINJOIN_MIN_EQUAL` | 3 | `privacy/heuristics.rs` | Equal outputs (with as many inputs) for a generic coinjoin, D39. |
| `MAX_CLOSE_IN_TIME_COMPARISONS` / `MAX_CLOSE_IN_TIME_PAIRS` | 12 000 000 comparisons / 32 000 unordered pairs per privacy report | `privacy/groups.rs` | Bounds the six-block sweep and its output (at most two directed views per pair). The large-history measurement's honest fixture needs 11 796 375 comparisons and 31 125 pairs, so it is complete; a larger same-window history gets the rest of its report plus `close_in_time_truncated: true`. |
| `PEEL_CHAIN_MIN` | 3 payments | `privacy/coins.rs` | The shortest peel chain worth a coin note (Caution), D40. |
| `MAX_STEPS` | 50 steps | `privacy/provenance.rs` | The longest main line a coin's history shows; older steps are left out and the page says so, D42. |
| `MAX_HISTORY` / `MAX_CANDIDATES` | 50 / 8 | `privacy/next_spend.rs` | The next-spend checks (D53): a payment address whose history is longer is *busy* (most likely an exchange or service), recorded and never asked again; at most 8 candidate txs are fetched per payment output, and a spender not among them is *busy* too. |
| `MAX_CHECKS_PER_HOUR` / `RECHECK_BLOCKS` / `FINAL_CONFIRMATIONS` | 100 checks an hour / 144 blocks / 6 confirmations | `privacy/next_spend.rs` | Payment outputs checked per unlocked session (a first catch-up and its re-checks share the budget); an answer *not spent* or an error is asked again once the chain has grown 144 blocks (about a day); a spender with fewer than 6 confirmations is asked again (a reorg could move or replace it), at 6 or more it is final. |
| `ONION_V3_LEN` | 56 | `wallet/config.rs` | Base32 characters of a v3 onion label (D29). |
| `AUTO_LOCK_CHECK` | 30 s | `server/session.rs` | How often the auto-lock task looks. |
| `ACTIVITY_GRACE` | 60 s | `server/session.rs` | The page reports activity at most once a minute. |
| `ENGINE_STOP_WAIT` | 5 s | `server/session.rs` | Lock / config save wait this long for the engine, then detach. |
| `MAX_STREAMS_PER_SESSION` / `MAX_STREAMS` | 4 / 8 | `server/events.rs` | Open event streams (a few tabs), then 429. |
| `SSE_TIMING` | coalesce 500 ms · heartbeat 15 s · resubscribe 200 ms | `server/events.rs` | ≤ 1 event per window; a dead client is noticed; a restarted engine is found. |
| `SSE_RETRY` | 3 000 ms | `server/events.rs` | The browser's reconnect delay (`retry:`). |
| `MAX_ADDRESS_INDEX` | 100 000 | `wallet/derivation.rs` | No walk or receive index goes past it; reaching it is an error, never a silent stop. |
| `MAX_RESPONSE_BYTES` | 16 MiB | `chain/provider.rs` | Per reply line: a hostile peer can't exhaust memory. |
| `READ_TIMEOUT` / `WRITE_TIMEOUT` | 60 s / 30 s | `chain/provider.rs` | Per socket op, the secondary guard. |
| `CALL_DEADLINE` | 120 s | `chain/provider.rs` | Per call or batch chunk, checked before every read/write. |
| `PROXY_CONNECT_TIMEOUT` / `HANDSHAKE_DEADLINE` | 10 s / 120 s | `chain/provider.rs` | TCP to the proxy; the whole SOCKS5 handshake incl. the Tor circuit. |
| `MAX_SKIPPED_LINES` | 1 000 | `chain/provider.rs` | Unrelated lines per call before giving up. |
| `NOTIFICATION_QUEUE` | 10 000 | `chain/provider.rs` | Queued notifications; when full, the overflow flag → a full re-check. |
| `BATCH_CHUNK` / `WALK_WINDOW` | 100 / 100 | `chain/provider.rs` | Requests per pipelined chunk; addresses per walk window (one round-trip). |
| `BATCH_REPLY_BYTES` / `BATCH_REPLY_ITEMS` | 256 MiB / 3 000 000 | `chain/provider.rs` | Aggregate raw bytes / top-level entries or replies in one standalone batch, charged before parsing/retention. The item ceiling is 256 MiB / ~90 bytes per smallest history entry, rounded up, so honest-shaped replies hit bytes first. |
| `CATCH_UP_REPLY_BYTES` / `CATCH_UP_REPLY_ITEMS` | 256 MiB / 3 000 000 | `chain/provider.rs` | One 100-address round: verified histories and retries, new txs, parents and block times share the budget. Items use the same ~90-byte derivation, so every `MAX_NEW_TXS`-admitted round hits bytes before items. B-Radar keeps 256 MiB although 100,000 new txs with two foreign parents each at ~1 KiB of hex apiece charge ~293 MiB before histories/block times: that round stays failed, choosing bounded memory over avoiding lockout. |
| `PENDING_REPLY_BYTES` / `PENDING_REPLY_ITEMS` | 64 MiB / 750 000 | `chain/provider.rs` | One pending seed/refresh: balances, listunspent, histories, pending txs and every fetched parent share the budget. Items are 64 MiB / ~90 bytes per smallest history entry, rounded up, so honest-shaped replies hit bytes first. |
| `STATUS_RETRIES` | 3 | `chain/live.rs` | A history that doesn't hash to its status, re-read this often, then "misbehaving". |
| `MAX_HISTORY_FETCHES_PER_MINUTE` | 600 (sliding window) | `chain/live.rs` | Hard ceiling on the live loop and overflow re-checks (not the session's first catch-up or a rescan, which the walk bounds). Surplus changed addresses are deduplicated and deferred in a work set bounded by `MAX_SUBSCRIPTIONS`; waiting does not go Offline or change phase. |
| `MAX_SUBSCRIPTIONS` | 20 000 | `chain/live.rs` | Watched addresses, catch-up and gap extension: used addresses plus the unused ones walked past each chain's last used (19,000 used over 10 chains fit, one more doesn't). Reaching it stops the engine in `too_many_addresses` — no retries; the pill and Settings → Wallets say so (D47). |
| `MAX_RECHECKS_PER_MINUTE` | 3 | `chain/live.rs` | Overflow re-checks in the live loop. |
| `MAX_OVERLAY_OUTPUTS` | 10 000 | `chain/live.rs` | `listunspent` entries at addresses with mempool activity, per overlay update. |
| `MAX_SEED_OUTPUTS` | 100 000 | `chain/live.rs` | `listunspent` entries over every used address, the catch-up's seed (D31). |
| `MAX_PENDING_TXS` / `MAX_PENDING_BYTES` / `MAX_PENDING_INPUTS` | 1 000 / 8 MiB / 10 000 | `chain/live.rs` | Pending txs tracked; their serialized size; inputs to resolve per update (D31). |
| `Timing::default()` | poll 1 s · coalesce 1 s · ping after 60 s · backoff 5 s → 300 s (±20 % jitter) | `chain/live.rs` | Stop seen within ~1 s idle; notification bursts become one round; reconnects back off. |
| `MAX_UNCONFIRMED_DEPTH` | 25 | `wallet/pending_tx.rs` | Bitcoin Core's ancestor limit: deeper coins stay unresolved. |
| `BLOCK_TIME_RETRIES` | 3 | `chain/sync.rs` | The whole block-time batch is retried, then the round fails (D18). |
| `MAX_NEW_TXS` | 100 000 | `chain/sync.rs` | New txs one round takes on. |
| `DEFAULT_LIMIT` / `MAX_LIMIT` | 50 / 200 | `wallet/transactions.rs` | The Activity feed's page size (each source reads at most this many, D58). |
| `feed::MAX_CURSOR_LEN` | 160 bytes | `wallet/feed.rs` | The feed's cursor text (D58). |
| `FILTER_BATCH` | 100 | `wallet/transactions.rs` | Candidates read per batch under a type filter. |
| `LOAD_TXS_MAX` | 500 txids per query (8 under `cfg(test)`) | `wallet/transactions.rs` | Placeholders per `load_txs` bulk load: three statements per chunk instead of three per transaction. An ordinary page loads at most `MAX_LIMIT + 1` = 201 txs, so one chunk covers it; 500 bound values stay well below SQLite's limit. `matched_page` reads its candidates in chunks of `limit + 1` (one row past the page) and its cache holds at most `LOAD_TXS_MAX` txs; `count_matching` loads the rest in chunks of that size, so memory stays O(chunk), not O(matches). |
| `QR_MODULE_PX` | 8 | `wallet/receive.rs` | Intrinsic pixels per QR module (the page scales it). |
| `MAX_LABEL_CHARS` / `MAX_QUERY_CHARS` | 255 / 255 | `labels/mod.rs` | Unicode scalar values per label and per search. |
| `MAX_IMPORT_BYTES` | 10 MiB (10 × 1024 × 1024) | `labels/bip329.rs` | Import body and decrypted plaintext. |
| `MAX_IMPORT_LINES` | 100 000 | `labels/bip329.rs` | Lines per import, blank ones included. |
| `MAX_ORIGIN_LEN` | 512 bytes | `labels/bip329.rs` | A longer `origin` is dropped (the label is still imported). |
| `SMALL_BODY_LIMIT` | 16 KiB | `server/routes/labels.rs` | The small label POSTs, `/api/wallet-id`, `/unlock`, `/passphrase`. |
| `IMPORT_TTL` | 10 min | `server/routes/labels.rs` | A previewed import waits this long for its confirm. |
| `EXPORT_WORK_FACTOR` / `MAX_IMPORT_WORK_FACTOR` | 2^18 / 2^18 (export 2^10 under `cfg(test)`) | `server/routes/labels.rs` | Export encryption cost (`age -p`'s default); the most an `.age` import may ask. |
| `MAX_REPLACEMENTS_SHOWN` | 50 | `server/routes/labels.rs` | "old → new" lines in a preview (counts stay complete). |
| `KEY_BYTES` | 32 | `storage/db_key.rs` | The DB key: 256 bits. |
| `CACHE_KIB` | 65 536 (64 MiB) | `storage/store.rs` | SQLite's page cache per connection (D47): decrypted pages kept while unlocked, so whole-history queries don't decrypt the same pages again; filled only as pages are read, freed at Lock. |
| `SPENT_OUTPUTS_MAX` | 500 outpoints per query | `storage/store.rs` | One batched spent-output lookup: 1,000 bound values, keeping one statement's text small while a 10,000-input round is 20 queries instead of 10,000. A longer round is chunked, so this is not a limit on a catch-up. |
| `FORMAT` | 2 | `storage/vault.rs` | The vault format this app writes. |
| axum default body limit | 2 MiB | axum | Every route without its own limit (only bodiless ones are left). |
| Screenshot `PIXEL_TOLERANCE` | 8 000 pixels | `tools/screenshots.sh` | The largest clock-only residual in the final two-run comparisons was 6 201 pixels; the threshold leaves 29% headroom. A dimension change always installs, and `SHOTS_FORCE` names intentional smaller changes. |
| Screenshot `LOCK_WAIT` | 1 800 s | `tools/screenshots.sh` | How long a second capture waits for the first before it stops and names the holder. Two measured capture phases took 283 s and 400 s; 1 800 s leaves 4.5× headroom over the longer. `SHOTS_LOCK_WAIT` shortens it only to test the timeout. |
| Screenshot `MAX_FILE_BYTES` / `MAX_PIXELS` | 16 MiB / 10 000 000 pixels | `tools/pngdiff.py` | Bounds local PNG reads and decoded allocations. The largest current image is under 1 MiB and 780×6 690 (5 218 200 pixels), so the pixel bound leaves room for a page almost twice as tall. |

---

## Security model

Threat model: a single user on their own machine; adversaries are the network, other machines on
the LAN, malicious web pages in the same browser, **other web servers on this machine that the
browser visits** (they receive the session cookie — not the page key, D44), local processes
that send requests without a session, a hostile or broken Electrum peer, and anyone who obtains
the data files.

**Assumption: a single-user machine.** Another account on the same computer is not in the
model: while Tor isn't running it could listen on the Tor proxy's port (an unprivileged one) and
see which onion you use and every query, or answer them with fake histories; while the app
isn't running it could listen on the dashboard's port and show a look-alike unlock page that
collects the passphrase (useless without the 0700 data folder, but still a credential). Run the
app on an account and a machine that only you use.

### The request rule (D51)

**Every request from a page to a gated route goes through `api()`** (`app.js`), which adds the
page key header (`X-BT-Key`). The one exception is the event stream: `EventSource` can't send
headers, so `/api/events` alone takes the key as `?k=` (`EVENTS_PATH`). Anything else that makes
the browser fetch by itself — an `<img src>`, a link, a form, a bare `fetch`, `new Image` —
sends the cookie but not the key, and gets a **401**. That is how the Receive QR code broke
after D44, unnoticed: the page harness answered from fixtures without a gate, the Rust tests send
the header themselves, and the screenshots were taken with the broken image. An image the
server makes is therefore fetched through `api()`, its `Content-Type` checked
(`image/svg+xml`), and shown from `URL.createObjectURL` of the answer; the object URL is revoked
when it is replaced, when Receive is left and at Lock, and a late answer (Next address clicked
fast, a wallet switched) is revoked and dropped — the image is only ever the shown address's.

**`img-src blob:` is safe.** It is the only CSP change: `script-src`, `style-src` and
`connect-src` are untouched. An SVG loaded by `<img>` runs no script and fetches nothing (the
browser renders it as a static image, external references ignored), and the blob is our own
server's answer to our own `api()` request — no other origin can mint a `blob:` URL this page
can load.

Four guards keep the rule:

| Guard | What it checks | Blind spots |
|---|---|---|
| Page harness (`tests/page/page_test.js`) | Its DOM stand-in records every `src`/`href` the page sets (property, attribute or `innerHTML` markup), every `new Image` and `EventSource` URL, and every `fetch` without `X-BT-Key`; the last check of the run fails if any went to a gated route (`/api/…` other than the event stream with `?k=`, `/config`, `/passphrase`, `/rescan`) — over every tab and page the harness drives. A self-test proves the recorder notices each way. | Only the paths the harness drives; CSS `url()` isn't recorded (the static check covers it). |
| Static check (`server::tests::assets::pages_reach_gated_routes_only_through_api`) | Over `app.js` (part by part: a finding names the part and its line), `unlock.js`, `setup.js`, the three HTML pages and both stylesheets, comments blanked: a gated URL appears only right after `api(` and a quote, or as the event stream's `?k=` line; a bare `fetch(` only in `api()` itself or to the pre-unlock routes `/unlock` and `/setup` (ungated: no key exists yet); no `new Image(`; and every route of the gated router — read from the sources of `server/` (the one file that holds it; a `.route(` anywhere else fails) and compared both ways with `GATED_ROUTES` — is fetched through `api()` somewhere, or is the event stream. Fails naming the file, the line and the rule. | It reads text, it doesn't run it: a URL glued from pieces, or a URL that came from an `api(` literal and is later handed to an `<img>`; a `//` comment is told apart by the character before it. |
| Screenshot run (`tools/capture.js`, `tools/screenshots.sh`) | Before every shot, the real WebKit page: any `<img>` on screen that is `complete` with `naturalWidth` 0 fails the run, naming it, and a clock check formats the demo anchor and reads its local getters, so a page not in UTC fails naming the shot; after each capture, any `session: refused …` line in the app's log fails it. | Only the screens it shoots. |
| Gate test (`every_session_route_needs_the_cookie_and_the_page_key`) | Every gated route, `/api/receive/qr` named explicitly, refuses nothing / the cookie alone / the key alone / a previous key; and the QR route refuses exactly what an `<img src>` sends (this session's cookie, no key). | — |

### Threats and mitigations

| Threat | Mitigation | Where |
|--------|------------|-------|
| Other machines reaching the dashboard. | **Loopback bind** `127.0.0.1:<port>` (D14; `--port` changes only the port). | `main` |
| DNS-rebinding pages in the user's browser. | **Host guard** — exactly `127.0.0.1`, `localhost` or `[::1]` **with the bound port** (missing Host or port, other port → 403). | `server::gate::guard_host`, `Loopback` |
| Cross-site requests acting on the session or clobbering the vault. | **Session cookie** `HttpOnly` + `SameSite=Strict`; `/setup` refuses to overwrite a vault. | `main` |
| Another local web server (any port of 127.0.0.1) receiving the session cookie and replaying it from a plain client — reading every descriptor, rewriting labels; another app's `session` cookie overwriting ours. | **Two credentials** (D44) — every session route needs the cookie **and** the page key (`X-BT-Key`, kept in this origin's `localStorage`, never in a cookie), checked by one layer before any handler; the cookie is named `bt_session_<port>`. The page sends it through `api()` only — never in a URL but the event stream's (see [the request rule](#the-request-rule-d51)). | `server::gate::Creds`, `require_session`, `app.js` `api()` |
| A local process holding sockets open with partial requests, opening enough of them to exhaust server memory and tasks, or aborting a connection at accept. | **Connection and read bounds** — ≤64 accepted connections; headers must finish within 10 s; every request-body frame has a 30 s idle deadline. Queued connections start only when a slot frees; a timed-out or malformed connection ends its own task. Accept errors never end the server: refused/aborted/reset is skipped, other errors log only their `ErrorKind` and retry after 1 s. `/api/events` has no response deadline. | `server::serve`, `server::accept_error_action`, `server::body_idle_deadline`, hyper HTTP/1 |
| A local process with no session stalling the server or filling memory (setup's validation on a runtime worker; 10 MiB bodies buffered before the session check). | **Cheap refusals first** (D44) — setup answers 409 on an existing vault before parsing, then holds the KDF slot throughout blocking-pool validation and creation (a concurrent setup gets 429); ≤ 50 wallets and ≤ 4 096-byte descriptors; session routes refuse before reading a body; 256 KiB for `/setup` and `/config`. | `server::session::setup`, `require_session`, `Config::validate` |
| A vault written cheaper to guess (scrypt cost calibrated on a busy or slow machine, or a debug build); a correct passphrase reported wrong when the calibration at unlock runs slow. | **Pinned scrypt cost** (D44) — every save at 2^18, every load accepts up to 2^22 (a fixed ceiling); above it a 409 of its own, never "wrong passphrase". | `vault::encrypt`, `vault::decrypt`, `access::HEAVY_VAULT_MSG` |
| Two instances on one data folder: two engines writing one `history.db`, one instance's vault save silently undoing the other's. | **One instance per data folder** (D44) — an exclusive `flock` on `<data-dir>/.lock` (0600), taken before the vault or the DB is touched and held for the process's life (released by the OS however it ends). | `paths::lock_data_dir`, `main` |
| Other sites (or a `null`-origin sandbox) posting to setup/unlock/rescan/config/logout/labels. | **Origin guard (CSRF)** — non-GET/HEAD needs an exact loopback `Origin`; `/logout` needs a session. | `server::gate::guard_origin`, `logout` |
| Injected markup running script or restyling the page (XSS defence in depth: even an escaping bug can't execute), clickjacking, external loads/exfiltration, MIME sniffing, balances in the disk cache. | **Security headers** — CSP `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'` (D32: **no `'unsafe-inline'`** — before, `script-src`/`style-src` were `'unsafe-inline'`), `X-Frame-Options: DENY`, `nosniff`, `no-referrer`, `Cache-Control: no-store` — on every response, assets and the QR code included. | `server::gate::security_headers`, `ASSETS` |
| Parallel authenticated whole-history requests multiplying DB snapshots, analysis memory and blocking-pool latency. | **Whole-history work slots** — at most four privacy, coin-history, transaction-detail, portfolio or label-import-preview jobs run; extras queue asynchronously before entering the blocking pool. Four leaves the measurement's normal C4 wave unqueued; the permit stays with work even if its client disconnects. Small DB reads do not queue behind these jobs. | `server::blocking::run_history`, the named handlers |
| CPU exhaustion by request floods; fast online passphrase guessing; weak new passphrases. | **KDF single-flight + throttle** — one scrypt job at a time (429), +1 s after a wrong passphrase (unlock, save config, change passphrase, labels export and `.age` import); minimum 12-char passphrase at setup and when changing it. | `main` (`kdf_permit`, `run_blocking`, `throttle`), `access::check_new_passphrase` |
| Offline brute force of `history.db` via SQLCipher's cheaper KDF; the key leaking to the browser. | **Key hierarchy** — `history.db` keyed by a random 256-bit raw key held only in the vault (no PBKDF2; never in `AppState`, `Config` or `/api/config`); passphrase change re-encrypts only the vault. | `access`, `db_key`, `vault` (D23) |
| Data from another version damaged by an open this app can't do safely — an old schema migrated half-way, a newer one written without knowing its columns, an old-format vault rewritten. | **Refusal guard** (D38) — an existing `history.db` opens only at schema 8 up to the latest; the version is read through a read-only connection first; an old-format vault, a stored config with a non-mainnet descriptor key or breaking D29 and an orphan `history.db` at setup are refused too — every refusal a 409 that says what to do, with the files byte-identical (tested by hash, size, mode and time). | `store::check_version`, `SchemaRefusal`, `vault::OldFormat`, `access::open` / `create` |
| Racing setups; a half-created vault; a truncated vault after a crash. | **Atomic setup + atomic vault write.** | `access::create`, `vault::write_atomic` |
| Unscannable descriptors and absurd gap limits reaching the vault. | **Config validation** (400). | `Config::validate` |
| A clearnet host reached through a Tor **exit node** that can read and alter the plain-text Electrum traffic (addresses, balances, fake histories); a proxy elsewhere on the LAN seeing — and carrying in clear over the LAN — which server we use and every query. | **Onion-only Electrum host + loopback-only Tor proxy** (D29) — the host must be a v3 onion (56 base32 chars + `.onion`, lowercased) with Electrum port 1–65535; the proxy `127.0.0.1` / `localhost` / `[::1]` with a port; checked at setup and config save (400), on the stored config at unlock (409, D38), and again before the engine connects (a breach panics into `Failed`, nothing sent). At connect time, `socks5::connect_proxy` skips non-loopback resolution answers and refuses a response with no loopback address before any TCP connection; Electrum and LND both use it. | `config::normalize_onion`, `check_tor_proxy`, `Config::check_connection`, `access::open`, `live::Worker::run`, `socks5::connect_proxy` |
| Timing side channel on the session token (and the import token). | **Constant-time token compare** (`subtle`). | `server::gate::token_eq` |
| Decrypted history in process memory while unlocked. | **Bounded to the session** — the DB's page cache (64 MiB at most, D47) holds decrypted pages, as the app's own structures hold the data they read; both exist only while unlocked: the connection — and its cache — closes at Lock, auto-lock and a new unlock. SQLCipher's `cipher_memory_security` setting is unchanged. Nothing decrypted is written to disk (the journal holds encrypted pages). | `store::finish_open`, `server::session::lock_session` |
| Secrets lingering in our heap after use (best effort: upstream serde/HTTP buffers and copies inside `age`/`toml`/SQLCipher are out of reach). | **Zeroized secrets** — passphrases wrapped in `Zeroizing` on arrival (both of `/passphrase`'s, the export's, the import header's), passed on as `&str`; the DB key, its hex, the `PRAGMA key` SQL, the vault plaintext and label exports/imports in `Zeroizing` buffers. | `main` (setup, unlock, save_config, change_passphrase), `server::routes::labels`, `db_key`, `vault`, `store` |
| A local oversized vault file or encrypted payload exhausting memory before the passphrase or format can be checked. | **Vault read bound** — ciphertext and decrypted plaintext are each ≤1 MiB; metadata refuses an oversized file before reading, a take bound covers a file growing during the read, and age's plaintext reader is bounded too. | `storage::vault::load`, `storage::vault::decrypt` |
| Stolen, backed-up or synced files. | **Encryption at rest** — `age` vault + SQLCipher DB, `0600`. | `vault`, `store` |
| Other local users reading the files; a vault scattered across launch folders. | **Private data directory** — fixed per-user dir, `0700` (tightened if loose), never the launch folder. | `paths` (D22) |
| A removed wallet's history (and labels) lingering in the file or its free pages; labels lost to a vault write that failed after the purge. | **Real erasure on wallet removal** — `secure_delete` on every open, purge in one transaction after the passphrase check **and the vault write** (D44: a failed write deletes nothing), then `VACUUM` (best effort); self-heal at unlock. | `access::save_config`, `store::forget_wallets`, `ownership::reconcile` (D21) |
| Coins counted twice or attributed to the wrong wallet. | **One owner per address** — duplicate/overlap validation, `AddressConflict` at discovery. | `Config::validate`, `store::record_addresses` (D21) |
| Third-party leaks (an explorer or a QR service learning your addresses); XSS from node- or user-supplied strings (wallet names, error texts, labels). | **Self-contained frontend** — same-origin script/style files only (no inline code, handlers or `style` attributes: events via `addEventListener`, dynamic geometry via SVG attributes or CSSOM), no external requests and no links to external sites (no block explorers, D25), the receive QR drawn server-side; server and user text rendered via `textContent`/`esc()`. | `app.js`, `setup.js`, `unlock.js`, `*.html`; asserted by `assets_are_served_with_their_type_and_the_strict_csp` |
| Payments to addresses a sync (or a restored wallet) would never find; the QR endpoint used to render arbitrary data. | **Receive addresses within the gap limit** (D32) — never hands out an address past last used + `gap_limit`; strict `wallet`/`index` checks; the QR encodes only a server-derived address. | `receive`, `server::routes::receive::receive_pick` |
| Shoulder-surfing; showing your balance to a payer. | **Hide amounts** (D32) — one switch masks every amount (and label) on every tab; Receive never shows a balance. | `app.js` |
| Malformed or oversized requests; SQL injection; a request making one page cost the whole history. | **Strict read-API input checks** — txid 64 lowercase hex, cursor `height:txid`, `limit` 1..=200, wallet id from the config, `type` one of three words, receive `index` digits ≤ 100 000, label search ≤ 255 chars, all → 400; bound parameters only; pages bounded by `LIMIT`. | `transactions` (D25), `receive`, `labels` |
| Network observers linking you to your addresses. | **Tor-only node access**, to a v3 onion only (D29). | `provider`, `config` |
| A hostile peer exhausting memory with a huge/unterminated line or retaining an enormous diagnostic in live state and every event it publishes. | **Bounded reads and diagnostics** — each reply capped at 16 MiB via `Read::take`; remote error text keeps at most 4 KiB on a UTF-8 boundary before retention, `/api/live` or SSE. | `provider::read_capped_line`, `provider::truncate_remote_error`, `live::Worker::run`, `LiveState::view` |
| A stalled circuit or a trickling peer hanging sync forever. | **Deadlines** — 120 s per call/chunk (checked before every read/write), 60 s/30 s socket timeouts, bounded proxy connect + SOCKS5 handshake. | `provider::DeadlineStream`, `socks5` |
| A peer making us read, fetch or walk without end. | **Hostile-server caps** — ≤ 1000 unrelated lines per call, batches of 100, ≤ 100 000 new txs per round, address walks ≤ index 100 000. | `provider`, `sync`, `derivation::advance_index` |
| A node flooding us with notifications, announcing endless changes, or lying about histories. | **Live-engine bounds** (D27) — bounded notification queue with an overflow flag (never a silent drop), ≤ 600 history fetches/min, ≤ 20 000 watched addresses, ≤ 3 overflow re-checks/min, every history checked against its announced status (3 retries, then "misbehaving"), pending caps (D31), reconnect backoff 5 s → 5 min with jitter. | `provider`, `live` |
| A config save cut short — a dropped request (the browser closed mid-save) or a failure half-way — leaving the session (config, engine, waiting labels import) out of step with the vault and the DB. | **Uncancellable config save** — the whole sequence runs in a spawned task that owns the KDF permit, the request only awaits it; the config in force is always the vault's; an unknown outcome (a panic) locks the session; a Lock meanwhile is never undone (`Arc::ptr_eq`). | `server::routes::config::save_config`, `ConfigSave::commit`, `supervise_save` |
| A slow or stuck engine writing after a Lock or during a purge; a detached engine still fetching (and holding the keyed DB open) long after a Lock; a panic killing the thread or hanging a response. | **Engine write gate + bounded stop** — every engine write checks the stop flag under the DB lock; the Electrum client checks the same flag between replies and chunks (D44), so a batch ends within one reply; Lock/auto-lock/config save wait ≤ 5 s, then detach; panics caught → `Failed`. | `live`, `provider::ElectrumClient::with_stop` |
| An unlocked dashboard left open on an unattended machine. | **Idle auto-lock** (D28) — after 1..=720 min (default 15) without human activity (GETs and event streams never count), exactly the Lock path. | `server::session::auto_lock_tick`, `app.js` heartbeat |
| A page (or many tabs) holding unbounded connections or memory; a slow reader making the server queue events; a stream outliving a Lock; coin or address data leaking through a push channel. | **Event-stream bounds** (D30) — session-gated; ≤ 4 streams per session and ≤ 8 in all (429; a slot is given back the moment a client goes); ≤ 1 event per 500 ms; a `watch` channel (latest value only — no per-client queue); the stream ends deterministically when the session ends (its `alive` signal is dropped); payload = the `/api/live` view only. | `server::events::events`, `StreamSlot`, `EventStream`, `live::update_state` |
| A server planting fabricated transactions/values, or crashing us with odd data. | **Untrusted-data checks** — every fetched tx must hash to its txid (new txs, parents, pending txs); checked sums and conversions; no indexing panics. | `sync::parse_verified_tx`, `build_record` |
| Half-stored txs, or a status saved without its changes (progress lost or faked) after an error. | **Atomic writes** — each engine round (inserts, moves, deletes, statuses) is one transaction. | `store::apply_changes` |
| Repeated clicks multiplying full re-checks over Tor; a rescan while offline reconnecting in a tight loop. | **Single-flight rescan** (409) — one unanswered rescan at a time; a rescan answered with a connect error is no longer pending, so the backoff applies (D44). | `live::Engine::rescan`, `live::Worker::run` |
| Trojan-Source / injected markup in labels, a hostile file exhausting CPU/RAM or flooding the DB, a stale or replayed import, a readable copy of your labels on disk, labels on screen, an xpub in a shared export. | **Labels** (D34) — sanitized on every write; only provably-yours records; imports bounded (10 MiB, 100 000 lines, strict JSON, scrypt ≤ 2^18 in the KDF slot) and two-step (single-use, expiring, in-session token); exports passphrase-gated, age-encrypted by default, `attachment` + `no-store`, never on disk; an export's `origin` carries no key and fails closed to the script type (D44); escaped + `<bdi>` on the page; masked with *Hide amounts*, the import preview included. | `labels`, `bip329`, `labels::store`, `server::routes::labels`, `app.js` |
| Privacy findings revealing your coins to someone else; a finding that gets you wrong. | **Local, on-request findings** (D37, D40 for the coins, D41 for the groups and advice) — computed in the detail request (or the privacy request) from the local store and the config, never persisted, never logged, no network request; shown only to the session; amounts masked by *Hide amounts*; a rule that would need an unknown value abstains, and change is reported only when the observer's guess would be right. | `privacy`, `server::routes::activity::transaction_detail`, `app.js` |
| Holdings leaking via terminal scrollback or captured logs. | **Count-only logs** (see [the log lines](#errors-logs-and-known-limits)). | `sync`, `live`, `main` |
| One panicking thread wedging every later request. | **Poison-tolerant locking.** | `util::locked` |
| A Lightning macaroon that can spend, create invoices or read the node's wallet, sitting in the vault; an Umbrel `lndconnect` link handing the app the admin macaroon. | **The macaroon check** (D45, D46) — only `uri:` permissions for the eight reads (D48: + `ListAccounts`, public account keys only) (a subset with `GetInfo`); admin, read-only, entity-level, extra calls and third-party caveats refused with the bake command. The `lndconnect` link is parsed in the page: its macaroon is never read or sent, the field is cleared. | `lightning/macaroon.rs`, `app.js` |
| A node (or something in front of it) answering hostile payment data — a negative or absurd amount, bad hex, an impossible time, a huge memo, pages that repeat or skip — or a removed node's rows surviving. | **Checked pages, one node, a gated DB** (D46) — every value through `history`'s rules and every page through the paging contract, all or nothing; memos cleaned, capped and escaped by the page; rows keyed by the node, purged on another pubkey, on removal (after the vault write) and at unlock if no node; the task's generation checked under the DB lock. Never stored: preimages, payment requests. | `lightning/history.rs`, `lightning/lnd.rs`, `lightning/store.rs` |
| A malformed or hostile macaroon crashing or hanging the decoder. | **Bounds-checked decoding** — every length checked before use, varints ≤ 10 bytes, caps on size and counts, no panicking index; tested with every truncation and single-byte mutations. | `lightning/macaroon.rs` |
| Someone between the app and the node (a man in the middle on the Lightning link). | **Onion only + TLS** — the node's host must be a v3 onion (the address authenticates the service); a pinned certificate must match byte for byte; handshake signatures always verified. | `lightning/tls.rs`, `wallet/config.rs` |
| The macaroon or certificate leaking to the page (or a log). | **Never sent back** — `GET /api/config` shows only the allowed calls and whether a certificate is pinned; `GET /api/lightning` carries no secret; a save keeps them when absent. Held in `Zeroizing`; the header value marked sensitive. | `server/routes/config.rs`, `wallet/config.rs`, `lightning/lnd.rs` |
| A hostile or broken node answering huge, endless or odd data; the app writing anything to it. | **GET only, eight paths** (an enum), bodies ≤ 2 MiB, 90 s per request, strict number decoding, node text ≤ 200 characters. Channel and balance snapshots stay in memory; checked payments, invoices and channel transactions are stored encrypted in `history.db`. | `lightning/lnd.rs` |
| A Lightning task outliving its session or a config change and publishing stale data. | **Abort + generation gate** — the task is aborted on Lock and on a change; a write from an older generation is dropped. | `lightning/mod.rs` |
| The next-spend checks (D53) telling a server more than it knows, hammering it, or outliving a Lock. | **Your own server only, through the engine's connection over Tor**; only the addresses you paid (already in your own transactions) are looked up; at most one history and ≤ 8 txs per quiet poll, 100 checks an hour, the per-minute history bound shared; each fetched tx verified against its txid, only its settings kept; the stop flag and the write gate; the setting off → no request. | `live::Worker::next_spend_step`, `privacy::next_spend` |
| Memory-safety bugs in our own code. | **No `unsafe`.** | `Cargo.toml` `[lints.rust]` |
| Stolen keys. | **Watch-only** (D1) — there are no keys to steal. | whole design |

### Dependencies (`cargo audit`)

Every dependency change is checked with `cargo audit` (the RustSec advisory DB), which must exit
0. It is its own command, not one of `tools/gates.sh`'s gates: run it on a dependency change and
before a release. An advisory is fixed by an upgrade where one exists; one that can't be fixed and doesn't
reach this app is accepted in `.cargo/audit.toml`, each with its reason there. Accepted now —
all three come in through `age` 0.12.1, its newest release, and are rechecked when `age` updates.
The Lightning client's dependencies (D45: `hyper` client, `hyper-util`, `http-body-util`,
`rustls` with the `ring` provider, `tokio-rustls`; `rcgen` for tests) added none, and neither
did D46's (`base64` 0.22, already in the tree through `age`; rusqlite's `fallible_uint` feature):

| Advisory | Crate | Why it doesn't reach us |
|---|---|---|
| RUSTSEC-2026-0387 — timing variability in constant-time operations | `crypto-bigint` 0.5.5, via `age` → `p256` / `hpke` | It is the arithmetic of age's plugin and P-256 recipients. The app uses age's **scrypt passphrase mode only** (the vault, the labels export and import): only an scrypt identity ever unwraps a file key, so no P-256 secret is ever used. |
| RUSTSEC-2026-0374 — unmaintained (no vulnerability) | `basic-toml` 0.1.10, via `age` → `i18n-embed-fl` | A proc-macro reading age's translation config at **compile time**: it never runs in the app and never sees its data. |
| RUSTSEC-2026-0620 — arithmetic bug in the AVX-512 scalar multiplication backend | `curve25519-dalek` 4.1.3, via `age` → `x25519-dalek` | It is the arithmetic of age's X25519 recipients. The app uses age's **scrypt passphrase mode only**, so no X25519 key is ever generated or used. The fix is `curve25519-dalek` ≥ 5.1.0, which `age` 0.12.1 does not accept. |

### Out of scope

By design: protection while unlocked from someone using the same browser or user account (the
idle auto-lock narrows that window; it can't close it), from another user account on the same
machine (see the single-user assumption above), and from a malicious Electrum server you
configured yourself (it sees your addresses — which is why it must be your own).

---

## Testing

**All the gates at once:** `tools/gates.sh` runs `cargo fmt --check`, `cargo clippy
--all-targets -- -D warnings`, `cargo test`, the page harness, the test count
(`cargo test -- --list`) and `cargo doc --no-deps` with no warnings, in that order, and prints one line per gate (passed / failed and its
count); a failing gate prints its output, and the script exits non-zero. `--shots` also runs
`tools/screenshots.sh`. It uses the caller's `$CARGO_TARGET_DIR` and `$TMPDIR` (else the repo's
`tmp/test-tmp`) and binds no port.

The count gate prints how many tests `cargo test -- --list` has; `cargo test` runs all of them
offline except one ignored (the writer of the on-disk fixture, kept to show how it was made). Besides unit tests per module:

**Where tests live** ([D54](adr/0054-test-file-layout.md)): never inline in a production file, but in a file beside
the module (`foo.rs` → `foo/tests.rs`); the files per area and the shared fixtures
(`Config::for_tests`, `start_demo`, `history_fixture`, `node_session`) are in
[code-map](code-map.md). In the table below a module stands for its tests file, and "`server`
tests" for `src/server/tests/`.

**Debug builds optimize the dependencies** (`[profile.dev.package."*"] opt-level = 3` in
`Cargo.toml`, D47): the work at unlock — age's scrypt at 2^18, SQLCipher's C code and its
OpenSSL, secp256k1, rustls — is all in dependencies: unoptimized, a debug unlock took 18.8 s; now
0.35 s, as in release. Our own crate stays a plain debug build, so an edit rebuilds as fast as
before (under a second for a small change); only a clean build is slower (about 1.5 min instead
of 45 s on an M4). `cargo run --release` stays the way to run
the app.

| Area | What is tested | Where |
|---|---|---|
| Fake Electrum node | the SOCKS5 + JSON-RPC test double itself, over real transactions | `testing/fake_electrum.rs` |
| End to end over the fake | catch-up builds the stored graph; `/api/transactions` handlers | `chain/sync.rs`, `chain/live.rs`, `server` tests |
| The live engine | catch-up, notifications, reorgs, hostile nodes, bounds, Stop, panics, pending txs | `chain/live.rs` tests |
| The HTTP layer | session gate, every 400/404, Lock, auto-lock, config-save restart, a config save cancelled, failing or locked mid-way, rescan, the event stream, the real router, `/api/wallet-id`, a stale labels import after a wallet removal | `server` tests |
| The page logic | the real `app.js` under JavaScriptCore with a DOM stand-in | `tests/page/` (`page_test.js`, `harness.js`, `sections/`) |
| Change found by its next spend (D53) | each of the five conditions true and false for your change and a payment; exactly one / two / none; unknown, busy and error answers; the position habit; coinjoins, self-transfers, single outputs, pending and unknown settings skipped; re-checks (a day, a spender below 6 confirmations, a mempool spender, no tip); the order of the questions; the reason through `change_identifiable`; the table's round trip; on the fake Electrum, counting every request: only what can matter is asked (a change not spent → none), each state stored, a busy address and the 8-candidate cap, the hourly budget, the setting off → zero, an error reply kept on the same connection, a mempool spender confirming and moving in a reorg, Lock, a rescan, a vanished spend, the purge; the page (sentence, quiet line, setting, Hide amounts, no red, the 0-of-N trait hidden) | `privacy/next_spend_tests.rs`, `chain/live/next_spend_tests.rs`, `tests/page/page_test.js` |
| Lightning privacy (D50) | every node finding firing and not (clearnet v4/v6, hybrid, onion only, nothing announced, leaf node edge cases, invoice hints, KYC funding by publicity); each coin note (public / maybe public / private funding change, a batch open, a close read from the chain — P2WSH classic, P2TR Taproot — or from the node, a sweep); the notes merged into the report (levels, order) and a coin's history; the advice and its levels; the JSON; the facts from a real store (KYC through a coin, address and tx label and a wallet default; hints; publicity); the uri kinds (malformed → other); commitment types by name and number; channel facts learnt and kept after the close; `invoice_hints`; a rescan refilling route hints; migration v13 and the v9 fixture; both endpoints with and without a node, gated, no address leaked; the page (section, notes, link, Hide amounts, escaping, no red) | `privacy/lightning_tests.rs`, `lightning/mod.rs`, `lightning/lnd.rs`, `lightning/channels.rs`, `lightning/store.rs`, `storage/store.rs`, `server` tests, `tests/page/page_test.js` |
| The node's wallet (D48) | the eight-call macaroon, seven- and five-call ones still valid; SLIP-132 keys → the same xpub (the BIP84 spec's zpub), test-network keys refused, garbage unreadable; each account type's descriptor, the origin rule, the hybrid account as two valid wallets only when used, already watched by address, the gap warning (with and without a known last used index); `ListAccounts` through the real client (the path, base64 fingerprint, hostile values); the endpoint end to end (asked only on request, nothing saved, the normal save adds the ticked wallets, removing the node keeps them, a seven-call macaroon says what's missing); channel txs from the lists (hostile values left out), upserts, tags and sweeps by spend, the txid index (`EXPLAIN QUERY PLAN`), the poll storing them, the purge; Activity tags, the filter by direction, the detail, the funding output never a coin; history steps; end to end over the fake Electrum chain and the fake LND behind one proxy (open, cooperative close, sweep, a pending open); migration v12 and the v9 fixture | `lightning/*.rs`, `lightning/channels.rs`, `wallet/transactions.rs`, `privacy/provenance_tests.rs`, `storage/store.rs`, `server` tests |
| Lightning payments (D46) | the seven-call and five-call macaroons, an extra call refused; the value rules and the paging contract; the real client against the fake LND's ledger (the documented query strings, base64 hashes, the destination, hostile values refusing the page, a 5,000-byte memo cut, a page over 2 MiB asked again smaller); the sync with an in-memory node (the first sync backwards across rounds, `loading`, new entries forwards, in flight → succeeded and open → settled, the row cap keeping the newest, a node that pages otherwise refused, a stale task can't write, another pubkey purges, a fresh task forgets and refetches); `lightning::store` (upserts, the cap, bind / forget / reconcile, the classification, cursor paging over both kinds at every size, strict parsing); the API end to end (filters, failed, cursors, waiting, 400s, the page key), removal after the vault write and reconcile, a rescan refetching; the page fixture's shape | `lightning/*.rs`, `lightning/store.rs`, `storage/access.rs`, `server` tests |
| Lightning (D45) | the macaroon check (exact list, subset, no `GetInfo`, admin, read-only, entity-level, extra `uri:`, third-party and first-party caveats, malformed shapes, oversized, every truncation and byte mutations); the verifier (onion only, pin byte-equal); the client against the fake LND (SOCKS by name, one connection for five GETs, the macaroon header, GET only, a pin that matches or not, **a certificate without its key fails the handshake**, denied vs refused, every non-mainnet or missing network refused before another request or node binding, 3 MiB refused, a silent node timed out); the poll loop with an in-memory `LightningNode` (offline and back, a subset skipping calls, refused, the generation gate); the config route (save, the secrets never in `GET /api/config` or `/api/lightning`, a Wallets-only or port-only save keeping them byte for byte, admin refused with nothing changed, remove), `event: lightning`, the page fixture's shape | `lightning/*.rs`, `server` tests |
| Multisig | Bitcoin Core v31.2.0 vectors through the app's real paths | `testing/multisig_vectors.rs` + `wallet/config/tests.rs`, `server/tests/receive.rs` |
| Which data opens (D38) | an old or newer `history.db`, an old-format or mid-migration vault, a stored config with a non-mainnet descriptor key or breaking D29, an orphan `history.db` at setup — each refused with its message and every file unchanged (SHA-256, size, mode, mtime); a v8 DB with a current vault opens | `storage/access.rs`, `storage/store.rs`, `storage/vault.rs` tests |
| The on-disk format | a schema-v9 `history.db` written by an older build (rusqlite 0.40.2, SQLCipher 4.14.0) opens with the normal open path and every row reads back — addresses with and without a status, two txs, their outputs and inputs, an emoji label, the pending-rescan mark; SQLCipher's major version is 4 | `storage/store/fixture_tests.rs` |
| The receive QR | decoded with an independent reader | `wallet/receive.rs` tests |
| Coin privacy (D40) | the union-find (merges, union by size, path compression of a 10,000-deep chain); each linking rule (merged inputs, identifiable change only when right, sweep), no link across a coinjoin (no merged inputs, mixed outputs alone, toxic change linked); peel chains of 2 (nothing) and 3 (Caution); origin tags (whole word, any case, both = unknown) and their inheritance coin → address → tx; KYC links Exposed / Caution / none; the KYC + non-KYC merge finding (not in a coinjoin, not with an unknown origin); unknowns never a note; the unspent set; the JSON; the pipeline from a real store with a pending tx; end to end over the fake (gate, change, tags through the label route, the merge in its detail, a pending peel chain) | `privacy/coin_tests.rs`, `privacy/graph.rs`, `labels/mod.rs`, `server` tests |
| The Privacy tab (D41) | each link kind kept with its txid, one link per union (a spanning forest), the path between two coins in order, same address; letters A…Z, AA… by the oldest coin (block, then outpoint; pending last; never value; stable across loads); a group's origins over spent coins too; every advice rule firing and not firing (no *never mix* between two non-KYC groups, nor for unknown or mixed-origin ones; *keep apart* only for named groups not already never-mixed; dust, coinjoin change, mixed coins, same-address runs), the order by level (stable), the JSON of the report and of every advice kind, an empty history; end to end over the fake (`GET /api/privacy`: group A's coins, oldest first, its links' txids, *keep apart*) | `privacy/report_tests.rs`, `server` tests |
| Wallet fingerprint (D43) | each version; locktime 0 / within 100 below the height / outside / above / time / no height; sequence styles and RBF; BIP69 against BIP69's own vectors (inputs of 0a6a357e…, outputs and same-txid inputs of 28204cad…), the reversed-byte-order detail, a value tie by script, not applicable; low-R true / false from rust-bitcoin's public P2WPKH test tx, P2PKH, P2SH-P2WPKH, P2WSH / P2SH multisig, Taproot / unknown / unparseable → unknown; received, coinjoin and pre-v9 rows → no note; the change-position Caution at 5 (not 4, not when it moved), the reason only on the real change; the switch (two runs of ≥ 2, not back and forth); profile counts, report and advice JSON; no software names; v8 → v9 on a real file, a rescan re-storing pre-v9 rows (fake node), the detail's traits end to end | `privacy/fingerprint_tests.rs`, `storage/store.rs`, `storage/access.rs`, `chain/live.rs`, `server` tests |
| A coin's history (D42) | the main line follows the largest coin (tie: oldest, pending newest, then outpoint), side branches listed with their one step and never followed, the stop outside with origin and label, generic and Whirlpool coinjoins (gained, held change, toxic change), the cap at 50 and a 10,000-step chain (no stack overflow), spent and pending coins, not yours or unknown, each step's notes from its own tx (reuse on the funding, change on the payment, merged + KYC merge on the spend, peel chain from 3), the step kinds, the strict reference, the JSON; end to end over the fake (`GET /api/privacy/history`: kinds, pending steps, the branch, 401 · 400 · 404) | `privacy/provenance_tests.rs`, `server` tests |
| Privacy findings (D37) | every heuristic positive and negative on hand-built views (Whirlpool 5 × 5, WabiSabi-like, JoinMarket-like, a batch with 3 equal outputs, change heuristics pointing at the wrong output, unknown values), the replacement and ordering rules, the JSON shape, the `HistoryIndex` from a real store; end to end over the fake (a merged spend, dust, reuse, a Whirlpool-shaped join, stored and pending) | `privacy/tests.rs`, `server` tests |

<details>
<summary>The fake Electrum node — what it plays and which switches it has</summary>

- **Fake Electrum node** (`src/testing/fake_electrum.rs`, `cfg(test)` — never in the release binary).
  `FakeElectrum::start(chain)` listens on `127.0.0.1:0` and plays both hops: the **SOCKS5
  proxy** (no-auth, `CONNECT` by DOMAINNAME only — an IP target is refused, so tests prove the
  onion name goes to the proxy unresolved) and the **Electrum server** behind it
  (newline-delimited JSON-RPC, pipelined batches); it accepts any onion name, and test configs
  use `FAKE_ONION`, a syntactically valid v3 name (D29). Its data is a `FakeChain` of **real**
  transactions built with the `bitcoin` crate for the public BIP84 test xpub (funding txs spend
  foreign coinbase parents, so sync must fetch them; `demo_chain()` adds a spend with change, a
  gap and a mempool coin); `get_history`, `get_balance`, `listunspent`, `transaction.get` (hex
  hashing to its txid), `block.header` (valid 80-byte headers stamped `block_time(h)`) and
  `headers.subscribe` all derive from it. Hostile switches: `substitute(asked, served)` and
  `trickle(delay)`.
- **A live fake** (D27). The chain can change while clients are connected — `pay(address, sats)`
  (a mempool tx, signalling RBF like every mempool tx the fake builds), `pay_many(address, sats,
  n)` (in one change), `spend_coin(address)` (a mempool tx spending a coin there, D30),
  `send_coin(from, to)` (the same, to any address: unconfirmed chains, D31), `send_from(inputs,
  outputs)` (a tx from parts: an address's next coin or a fresh foreign coin in, an address or a
  foreign payee out — merged spends and coinjoins, D37), `replace(txid)`
  (RBF: same coins, the first output paying `FEE` less — a new txid; the old tx and its
  descendants leave), `mine()`, `move_tx(txid, height)` / `reorg_last_block()` (re-mined
  elsewhere), `remove_tx(txid)` / `orphan_last_block()` (a tx and every descendant vanish) — and
  each subscriber is pushed the `headers.subscribe` / `scripthash.subscribe` notifications it is
  owed, exactly once per change. Statuses use the protocol rule with the fake's **own**
  implementation (`fake_status`, mempool heights 0 / -1), so a bug in the app's `status_of`
  can't cancel itself out. Hostile modes: `lie_about(scripthash)`, `chatter(n)` (notifications
  before subscribe replies, to overflow a queue), `flood(scripthash, n)` (one burst), `notify`;
  `drop_clients()`; `requests_of(method)`, `requests_for(method, param)`, `clients()` for
  assertions.
- **Round trips** (`FakeElectrum::round_trips`): when the server is about to answer the last
  request it has received and nothing else is waiting on the socket, it marks itself idle; the
  next request to arrive starts a new round trip (decided before replying, so it can't race the
  client). A pipelined chunk is one round trip; N sequential calls are N. The SOCKS5 handshake
  isn't counted.

</details>

<details>
<summary>End-to-end tests over the fake, and the live engine's tests</summary>

- **End-to-end tests over the fake** (client → SOCKS5 → JSON-RPC): the engine's catch-up builds
  the expected stored graph — fees, every `vsize` equal to the served tx's, `current_utxos`,
  `balance_over_time`; real-shaped P2WPKH / P2TR / P2PKH spends store 110 / 111 / 192 vB; after unlocking
  (the engine catches up), the `/api/transactions` handlers return exactly the demo chain's
  confirmed txs (all wallets, per wallet, paged by 2) and the spend's detail with its change
  (`server` tests, which also cover the session gate, every 400 and the 404).
- **The live engine** (`chain/live.rs` tests, fast `Timing`): catch-up stores the chain and saves
  statuses; a **second open with nothing changed fetches no history** but those of the addresses
  with mempool activity (request counts, D31); a payment is pending only (not stored, version
  grows), then stored on `mine` with the pending cleared and the tip followed; a reorg moving a
  tx updates its row (height + block time); a vanished tx is deleted with its child and the
  emptied addresses' rows; the gap window grows to exactly last-used + 20; a reconnect fetches
  only the changed address (and, D31, the one with mempool activity); a lying node gets exactly
  1 + 3 history fetches, then Offline with nothing stored; a burst of 500 notifications costs ≤ 2
  fetches; more fetches than the per-minute bound → Offline; a queue overflow → exactly one full
  re-check; Stop ends the thread within ~1 s and closes the connection; a panic → `Failed`, and a
  Rescan restarts it; a rescan re-reads every address but fetches no tx; a rescan while offline
  reports the error; a substituted tx or a trickling node → Offline with nothing stored; a closed
  write gate writes nothing.
- **D30 in `chain/live.rs`:** the catch-up's progress log is exactly walking 0/100/200/300/400 then
  processing 0/6, 6/6; views are published on the watch channel and Stop closes it;
  `last_contact` is set once Live and kept (with `retry_at` and the tip) when Offline; `pay` → a
  pending row + amount, `spend_coin` → a `spending` mark (amount negative), `mine` → both cleared
  and the txs stored (store version moves), a reorg still corrects; the portfolio fold shows the
  row and the mark; a second rescan is refused until the first is answered; a config breaking D29
  never contacts the node (`Failed` before any request; a rescan fails the same way).
- **D31 in `chain/live.rs`:** `pay` → a pending **Received** tx with its net, the tx fee (through the
  fetched parent), vsize, RBF, height 0, `pending_version` moved, nothing stored; `spend_coin` →
  **Sent** with its fee; a payment to receive 15 (never used, not in `addresses`) → yours; a
  two-tx unconfirmed chain → both listed, the child at -1 resolved through its parent in memory
  (the parent fetched once); `mine` → a checker thread doing what the HTTP layer does (DB lock,
  then the snapshot) never sees a tx in both places or in neither, and `store_version` /
  `pending_version` move; `replace` → old txid gone, new one listed with the higher fee;
  `remove_tx` (eviction) → gone; a 27-tx chain → depth ≤ 25 resolved, deeper unknown without
  error; 1 001 pending txs → Offline, unavailable; a reopen refetches exactly receive 4's and 5's
  histories (per-address request counts) and rebuilds both pending txs. Pure (`wallet/pending_tx.rs`):
  an unresolved external input never breaks a tx; spending an owned coin is Sent with change; the
  wallet filter and order; depths saturate. In the `server` tests: the first page's `pending` /
  `pending_available`, the wallet filter, no fields on later pages, the pending detail, and
  offline → `pending_available: false` with no list and a 404.
- **Pure units:** the correction rules (`sync::plan`), `needs_processing`, backoff, version
  bumps; the status hash against `shasum` vectors; line classification, interleaved replies,
  queue overflow, the idle wait (`chain/provider.rs`).

</details>

<details>
<summary>The HTTP layer, the event stream and the real router</summary>

- **In the `server` tests:** Lock and auto-lock (fake clock) stop the engine promptly; a config save
  restarts it with the config in force (also after a wrong passphrase); `/api/activity` resets
  the idle timer and GETs (and an event stream) don't; `POST /rescan` → 202 and the rescan runs,
  a second → 409 (engine stuck on a trickling node), no engine → 409.
- **The event stream** (handler-level, short timings): 401 without a session; first event at
  once (`id` = version, `retry: 3000`, every field present); 20 version bumps → exactly one event
  after the coalescing window, carrying the latest version; a real `pay` on the fake reaches the
  stream; heartbeats on silence; 4 streams per session then 429, a dropped one frees its slot,
  the global 8 on `StreamSlot`; Lock, logout and a new unlock each send `locked` and end the
  stream; an open stream is not activity and auto-lock (fake clock) ends it; a config-save
  restart keeps the stream, following the new engine.
- **The real router** on a free port: `GET /api/portfolio` and `POST /sync` → 404;
  `POST /rescan` 403 without Origin, 401 without session, 202; `/api/events` over real HTTP:
  `text/event-stream`, the unchanged CSP, the first `event: state`.
- **Config (D29):** v3 onions accepted (uppercase normalized), v2 / IPs / hostnames / one-short /
  non-base32 / with port refused; proxies on loopback with a port accepted, missing or 0 or 65536
  ports, LAN IPs, hostnames, `127.0.0.2`, bare `::1` refused.

</details>

**The page logic** has no browser in CI: `tests/page/page_test.js` runs the real `/app.js` (the
parts of `src/web/app/` joined in `parts.txt`'s order, the text the server sends) under macOS
JavaScriptCore with a small DOM stand-in, its `fetch` and `EventSource` answering with
responses captured from a fake-node run of the real binary (`tests/page/fixtures`, public
BIP84 test data only). `page_test.js` is the entry point; `harness.js` holds the DOM stand-in,
the browser globals, the fixtures, `boot()` and the check helpers, and `sections/NN-<area>.js`
the checks, by area. It evaluates the harness and the sections in order as one function body, so
a name a section sets is there for the next:

```sh
osascript -l JavaScript tests/page/page_test.js "$PWD"   # exit 0 = all checks passed
```

It covers routing (hash → tab, focus to the tab's `h1`, `aria-current`, one event stream), Hide
amounts (no amount left in any rendered view), the unit preference (persisted; working when
`localStorage` throws), the pending callout's states, the server-side filters, row expansion and
the detail's *yours (Wallet, chain/index)*, the Coins table, Receive (groups of four, copy
strings, Next, the multisig warning and its compare-more-than-one-address advice, the 409 text),
per-section settings saves (only that section's fields change; the forget-wallet confirmation
first, decided by wallet id), escaping of hostile wallet names and error texts, a blocked 403
told from a wrong passphrase, the pending wording per phase, the pill's *retrying now*, the
Coins search error and Add/Edit label, the Receive editor's counter and Remove label, the two
Hide-amounts masks and the import confirm's dropped count, and the privacy findings (every kind's
sentence, the level classes, no red, masked amounts, the empty state, an unknown kind ignored,
Settings → Privacy) and the coins' privacy (fetched on Coins only, the column and its badges,
no red, notes by badge and by row, the linked-coins filter and its clearing, the Privacy filter,
masked amounts, the empty and error states, the origin rules and the Origin selector's round
trip on Coins and Receive, *Group A · linked with…*) and the Privacy tab (the tab and its
route, one request, the summary's sentences, the bar by value and — amounts hidden — by count,
group cards, link lines and their Activity links, the *Not linked* card, the KYC + non-KYC tag,
origin letters, the advice items and their collapsibles, every advice kind, a coin's notes from
its row, masking, the empty and error states, no red, no roadmap words); its fixture
`privacy.json` is hand-built over the portfolio fixture's coins, in the shape the Rust tests pin. On an error it prints the checks done
so far, then the error. Not a browser: layout and the CSP
itself are checked by the Rust router test and a manual WebKit look.

**Multisig vectors from Bitcoin Core** (D35). `tests/vectors/multisig_core.json` holds, verbatim
with the commands that produced it, what Bitcoin Core v31.2.0 printed (`getdescriptorinfo`
checksum, `deriveaddresses [0,4]`) for five 2-of-3 descriptors over child keys of the public
BIP84 test xpub: `wsh(sortedmulti)`, `wsh(multi)` in the orders A,B,C and C,A,B,
`sh(wsh(sortedmulti))`, `tr(I, multi_a)`. `testing/multisig_vectors.rs` embeds it with `include_str!` (no
network, no run-time path). Checked against it: miniscript's checksums and `descriptor_address`
(`multisig_vectors`); `Config::validate` with and without `#checksum`, a changed checksum
refused, `wallet_kind`, `Wallet::first_address`, the multipath split into receive (= the vectors)
and change, and the overlap check refusing `multi` + `sortedmulti` over the same keys (`config`);
`GET /api/receive` at 0..4 and `GET /api/config`'s `kind` / `multisig` / `first_address`
(`server/tests/receive.rs` for both, `server/tests/config.rs` for the view). Key order:
`multi` with reordered keys differs at every index; `sortedmulti` gives Core's addresses for all
six key orders; `multi` and `sortedmulti` coincide at indexes 1 and 2
only — why one matching address proves nothing. Re-run the file's commands on any Bitcoin Core
node to regenerate it; never edit it by hand.

**The receive QR code** is decoded in `receive::tests` with an independent reader (`rqrr`,
dev-only) from the served SVG's own path data — the payload must be exactly the uppercase BIP21
URI.

**Temp files**: every test that creates a DB, vault or data dir holds a `util::TempPath` guard
whose `Drop` removes it (recursively, or with SQLite's `-journal`/`-wal`/`-shm` sidecars) — also
when the test panics.

### Screenshots

`tools/screenshots.sh` (macOS) captures every image for `docs/images/` from the real app, run
against the fake node (`examples/fake_electrum`) with the public BIP84 test keys only; the
pages are driven and captured by `tools/capture.js` (WKWebView via JXA), then downscaled with
`sips`. New and meaningfully changed images are installed; the rest stay untouched. Its guarantees:

- **Scratch in the repo's `tmp/`, never `/tmp` or `$TMPDIR`** (a reboot empties those): the
  script creates a fresh folder with `mktemp -d "<repo>/tmp/shots.XXXXXX"`, resolves it with
  `pwd -P`, and refuses to go on unless `tmp/` is the repo's own folder (not a link elsewhere)
  and the scratch path matches `<repo>/tmp/shots.??????`. The app's `--data-dir` is inside it,
  and the default data directories are refused by name.
- **Its own build dir**: `$CARGO_TARGET_DIR`, else `tmp/target-shots` — never `target/`, so it
  never rebuilds the binary a running copy of the app was started from.
- **Ports**: fixed 47610 (app), 47611 (fake Electrum) and 47612 (fake LND). `APP_PORT` may be set
  only to 47610; any other value is refused, so the Settings images do not depend on the runner.
  Because the trio is fixed, captures from every worktree queue on one lock in the main checkout's
  `tmp/` (`screenshots.lock`, beside the git common dir): builds still run in parallel, and a
  second capture prints the holder's PID and worktree and waits for the first (up to `LOCK_WAIT`,
  1800 s) instead of failing on an occupied port. A lock whose PID is not a running
  `screenshots.sh` is stale and is taken over; so is one with no PID file older than the wait
  limit. Once the lock is held, an occupied canonical port still fails at once, because something
  else is on the trio. The fake LND (`examples/fake_lnd`) is reached through the fake node's proxy
  (its `forward 8080 127.0.0.1:<port>` command), so the app's one Tor proxy setting reaches both.
- **Channel transactions** (D48): the script builds an open, a cooperative close and a sweep on
  the fake chain, reads their txids back from the app, and starts the fake LND with a JSON file
  of answers (`fake_lnd <port> <cert> <answers.json>`) whose channel points are those txids — so
  Activity, the coin history and the import dialog show real tags over made-up data.
- **Deterministic fake data**: the fake chain uses fixed block times, and the standalone fake LND
  anchors its demo payments and invoices at 2026-11-29 00:00:00 UTC (`Ledger::demo_at`). Repeated
  runs show the same transaction ids, block heights and Lightning dates. After Live, the scenario
  uses the page's `BT.route` test hook to re-read recent activity and waits for both pending
  transactions to render before any Overview shot. `addr`/`chg` refuse an index
  already handed out in the run, so two plans can't pay one address by accident.
- **UTC, not the machine's timezone**: the page shows times in the browser's timezone, which is
  right for its user, but an image must not depend on where it was captured (`TZ=UTC` does not
  reach WKWebView, which follows the system timezone). `capture.js` injects a `WKUserScript` at
  document start, before any page script runs: it makes `Date`'s local getters report the UTC
  values and pins every `toLocale…` formatter to `timeZone: "UTC"`, so the demo ledger's midnight
  anchor is 12:00 AM in every image. Before every shot the page formats that anchor and reads its
  local getters; anything but UTC fails the run, naming the shot.
- **The right state, the whole element**: a shot of a short-lived state (the Offline and
  Catching-up pills) carries its condition, checked just before and just after the snapshot;
  an image taken while the state changed is thrown away and retaken, bounded by the shot's
  timeout, so a wrong state is never saved. The Offline plan waits for its *a few seconds* countdown,
  keeping the clipped pill's text and width stable. A clipped shot grows the window immediately before
  every snapshot until the whole element fits.
- **Output**: `docs/images/`, or `SHOTS_OUT` for a trial run: a folder under the repo's `tmp/`,
  checked by its path before it is created and again once resolved (`pwd -P`); any other path
  is refused, so a trial never rewrites `docs/images/`. `tools/pngdiff.py` (Python's standard
  library, no package) compares each downscaled capture with the installed PNG. Only a new image,
  a dimension change, more than `PIXEL_TOLERANCE` differing RGB pixels, or a filename in the
  space-separated `SHOTS_FORCE` list is copied into place; the other installed files keep their
  bytes and modification times. The summary lists installed filenames and every kept difference
  with its pixel count. Fresh kept-different captures are copied to `tmp/shots-review/`, replaced
  only after a fully successful run, so whoever reviews the run can inspect changes the tolerance
  did not install, and then deletes that folder. The comparison fails closed on an unsupported or
  malformed PNG.
- **Cleanup**: a `trap` on `EXIT` (and `INT`/`TERM`) stops the app and both fakes, deletes the
  scratch folder — only when its path still matches the pattern — and reports a port left
  listening as a failure.

### Dev end-to-end with the real binary

No Tor, no node, never your real data:

```sh
cargo run --example fake_electrum -- 39050        # prints tor_proxy + two test descriptors
/path/to/target/debug/bradar --data-dir /tmp/bt/data --port 39123   # a scratch data dir
```

In setup enter `tor_proxy = 127.0.0.1:39050`, the printed v3 `….onion` name, any port, and the
printed descriptors — or drive it with `curl`. Non-GET requests need
`-H 'Origin: http://127.0.0.1:39123'`. `POST /setup` (JSON) and `POST /unlock` (form) each set
the session cookie and return the page key as `.key` in their JSON response. Save the cookie with
`curl -c cookies.txt …` and the response as `session.json`, then send both credentials:

```sh
BT_KEY=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["key"])' < session.json)
curl -b cookies.txt -H "X-BT-Key: $BT_KEY" http://127.0.0.1:39123/api/live
curl -N -b cookies.txt "http://127.0.0.1:39123/api/events?k=$BT_KEY"
```

Every gated route needs the session cookie and `X-BT-Key`; only the event stream takes the key
as `?k=` instead, because `EventSource` cannot send the header. The routes are `GET /api/live`,
`curl -N … /api/events`, `POST /rescan`, `GET /api/portfolio/stored`, `GET /api/history`,
`GET /api/transactions[?wallet=…&type=…&limit=…&before=…]`, `GET /api/transactions/<txid>`,
`GET /api/receive?wallet=…[&index=…]`, `GET /api/receive/qr?wallet=…[&index=…]`, `GET /app.js`,
`POST /api/activity`, `POST /logout`.

The example reads commands on stdin to change its chain while the app watches: `pay <address>
<sats>`, `spend <address>`, `tx <inputs> <outputs>` (comma-separated; `ext:<sats>` = someone
else's coin or payee), `replace <txid>`, `block`, `reorg`, `orphan`, `drop`, `clients`,
`tip`, `address <chain> <index>`, `count <method>` (e.g. pipe `tail -f cmds.txt` into it and
append lines). **Always** pass a scratch `--data-dir` and a port other than your real
dashboard's, so the run can't touch your real vault or history.

---

## Measuring

`examples/measure_large.rs` is the opt-in, measurement-only counterpart of the tests. It compiles
the production modules into an example, replacing only `util::locked` with a timing guard; the app
binary and its behaviour are unchanged. Everything is synthetic: the public BIP84 test xpub,
made-up Lightning keys and hashes, loopback fakes, and fresh SQLCipher DBs under `$TMPDIR`. The
scratch directories are deleted on drop; port 3000 and the real data directory are never used.

```sh
mkdir -p tmp/test-tmp
CARGO_TARGET_DIR="$PWD/tmp/target-measure" TMPDIR="$PWD/tmp/test-tmp" \
  cargo run --release --example measure_large -- S   # or M, or L
```

Use one process per tier and save standard output. `sync-only` runs the catch-up and Lightning
backfill at all three concurrencies and skips HTTP. `http-only` performs the one-session catch-up
and backfill needed to prepare the DB, then measures only the HTTP workloads. The default runs
both parts. A run prints self-describing `RESULT` rows, one `FIXTURE` row and, for the HTTP
session, one `DBROWS` row.

### Honest histories

`testing/large_fixtures.rs` has no clock, random number generator, filesystem or network input.
Every tier therefore has byte-for-byte stable transaction ids and Lightning JSON across runs.

| Tier | Wallet txs | Independent groups | Spends per group | Payments and invoices (each) | Closed channels |
|---|---:|---:|---:|---:|---:|
| S | 1,000 | 10 | 99 | 2,000 | 300 |
| M | 9,500 | 50 | 189 | 10,000 | 300 |
| L | 95,000 | 250 | 379 | 40,000 | 300 |

A group is one funded coin followed by a confirmed peel chain whose change returns to that
group's address. Groups never spend one another's coins, so their privacy graph components stay
separate. Spend rounds are seven blocks apart and every group spends in the same round: each
round therefore puts all 10/50/250 groups in one six-block privacy window. The foreign coinbase
parents of the initial funding transactions are served by Electrum but are not counted as wallet
transactions. Lightning timestamps describe a long-lived node; the last payment is still in
flight, and every 997th payment/invoice is failed/canceled. Closed channels have unique channel
points and close txids; every tenth has a sweep resolution. Every 997th wallet tx receives a
`measurement-mark-N` label so the `q` workload has real sparse matches.

### Workloads and meaning of the columns

Catch-up and backfill concurrency means **independent sessions with independent DBs**, not a
second rescan of one session. Each session contributes one latency. C1 is the single-user sync
measurement. C4/C16 are stress measurements: their catch-ups share one `FakeElectrum`, whose
connection threads serialise on one `Mutex<Node>`, so fake lock and CPU contention is included in
those wall times. The HTTP workloads use one app session and the real router, session cookie and
`X-BT-Key`, with one uncounted warm-up on a newly unlocked SQLCipher connection, then two waves at
each of 1, 4 and 16 concurrent requests. Large response bodies are counted and discarded rather
than retained. The endpoints are `/api/privacy`, `/api/privacy/history?coin=…`,
`/api/transactions/{txid}`, `/api/transactions` (with no query and with `q=measurement-mark`),
`/api/portfolio/stored` and `/api/history`.

- **p50 / p95:** nearest-rank percentiles of request latency in milliseconds. The one-session
  catch-up/backfill rows have one sample; HTTP has `2 × concurrency` samples per row.
- **Start / sampled peak / growth RSS:** start is the whole-process RSS read when the workload's
  sampler resets; peak is the highest whole-process RSS seen by the 50 ms `ps` sampler, in MiB;
  growth is `max(0, peak − start)`. Start and peak include the fixture, fakes, HTTP client and
  server. Growth is the workload's sampled contribution, not an OS high-water mark or a measure of
  memory retained by the fixture.
- **DB wait / hold:** exact aggregate total and maximum across every `Mutex<Connection>` guard
  in the workload. Wait ends when the guard is acquired; hold ends after it is released. The
  counters also print the number of critical sections. Concurrent sync sessions have independent
  mutexes; HTTP sessions share one. HTTP rows include any steady-state background poll.
- **RPC:** Electrum and LND request-count deltas over the whole workload, read from the fakes.
- **Backfill pacing:** production waits `Timing::catch_up` (2 s) between rounds that have more to
  fetch. At `PAGE_MAX` 500 and `CATCH_UP_PAGES` 5, each kind advances at most 2,500 entries per
  round, so S/M/L need 1/4/16 rounds and roughly 0/8/32 s of each backfill latency is deliberate
  pacing. Assess backfill work as **wall time minus pacing**, leaving the pacing itself unchanged.
- **SQL:** `DBROWS` cheaply counts stored txs, inputs, outputs, payments, invoices, channel txs
  and labels as a scale sanity check. Per-request statement and row-read counters are omitted:
  the enabled rusqlite features have no safe trace hook, and adding one would change the
  dependency configuration, outside a measurement-only change.

The runner is bounded without imposing a production wallet cap: `CONCURRENCIES` is exactly
1/4/16, `WAVES` is 2, a stuck sync fails after `SYNC_DEADLINE` (30 min), HTTP readiness after
`HTTP_READY_DEADLINE` (10 min), and teardown allows `ENGINE_STOP_WAIT` (130 s: the 120 s Electrum
call deadline plus margin). Only small readiness/unlock bodies are retained, capped by
`MAX_SMALL_BODY` (1 MiB); measured response bytes are streamed and counted. These are measurement
limits, not reasons to reject an honest larger wallet.

---

## The retired Refresh (D30)

The page's former **Refresh** and **Sync history** buttons are gone: the live engine keeps
everything Refresh showed up to date (with the pending coins in its overlay), and
`POST /rescan` replaces Sync. `GET /api/portfolio` and `POST /sync` answer **404**
(`server/tests/gate.rs` checks it). What was removed, and why: [D30](adr/0030-live-updates-sse.md).

---

## Where to look next

- [`adr/README.md`](adr/README.md) — the decision records, with an index of each entry's status. The ones
  behind this document: [D14](adr/0014-loopback-bind.md) loopback; [D15](adr/0015-encrypted-vault.md) the vault;
  [D16](adr/0016-encrypted-history-store.md)–[D18](adr/0018-complete-final-transactions.md) the history store, store-first view and
  completeness invariant; [D19](adr/0019-sync-engine-target.md) the first sync-engine target (revised by D27);
  [D20](adr/0020-own-socks5-client.md) the own SOCKS5 client; [D21](adr/0021-wallet-identity.md) wallet
  identity/ownership; [D22](adr/0022-data-directory.md) the data directory; [D23](adr/0023-db-key-vault.md) the
  key hierarchy; [D24](adr/0024-gap-walk.md) the shared gap walk and why there is no high-water
  mark; [D25](adr/0025-transaction-history-view.md) the transaction history view (classification, cursor
  pagination, no explorer links); [D26](adr/0026-fee-rate.md) the fee rate (stored vsize, the
  rate computed client-side); [D27](adr/0027-live-engine.md) the
  live engine (status-driven correction instead of a deep-confirmation tier);
  [D28](adr/0028-idle-auto-lock.md) the idle auto-lock; [D29](adr/0029-onion-only-tor-proxy.md) the onion-only host and
  loopback-only proxy; [D30](adr/0030-live-updates-sse.md) live updates (SSE, the status pill, the pending
  overlay's coins, Refresh/Sync retired); [D31](adr/0031-pending-transactions.md) pending transactions (memory
  only, the atomic hand-over to the store); [D32](adr/0032-tabbed-dashboard.md) the tabbed dashboard (Bitcoin
  Design Guide alignment, the CSP without `'unsafe-inline'`, server-side QR, receive addresses
  capped at the gap limit, stateless next-address); [D33](adr/0033-inputs-fill-in.md) the truthful input labels; [D34](adr/0034-labels-bip329.md) labels
  (BIP329, inheritance, encrypted export, two-step import); [D35](adr/0035-multisig-vectors.md) multisig
  verified against Bitcoin Core vectors; [D36](adr/0036-documentation-redesign.md) this document's shape;
  [D38](adr/0038-pre-release-compatibility.md) which data opens (the pre-release compatibility policy); [D47](adr/0047-performance-unlock-and-page.md) performance (crash recovery at unlock, the page cache, v11, rendering only what's shown, the address ceiling). [D48](adr/0048-lightning-node-wallet.md) the node's on-chain wallet and its channel transactions (the confirmed import, v12); [D50](adr/0050-lightning-privacy.md) what your node shows an observer (v13).
- [`code-map.md`](code-map.md) — every file, its key items, where to start for a change.
- [`CONTRIBUTING.md`](../CONTRIBUTING.md) — the rules every change follows (security, tests,
  docs, gates).
