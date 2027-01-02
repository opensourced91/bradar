# Architecture: Lightning

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## Lightning (D45)

Read-only access to **your own Lightning node**, over Tor: the node, its channels and their
balances — and your payments and invoices ([Lightning payments](#lightning-payments-d46)). The app
never sends, pays, opens or closes anything. Which node implementation runs comes from the
config's `kind` (D62, `lightning/kind.rs::NodeKind`): `lnd` is the implementation in `lnd.rs` and
`macaroon.rs`, `cln` is Core Lightning (`cln.rs`) with its rune credential checked in `rune.rs`,
and everything outside those files uses the neutral seam. The channel and balance
snapshot lives in memory; the node's settings are in the vault; payments and invoices (Core
Lightning's grouped payment heads and parts in v16), and the channel transactions, are stored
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
  P -- "info · balance · channels ·<br/>pending · closed" --> L["node for the config's kind<br/>(kind.rs → lnd.rs / cln.rs)"]
  L -- "spawn_blocking: SOCKS5 by name" --> T["Tor proxy"]
  L -- "transport.rs: tokio-rustls (tls.rs) → hyper http1<br/>LND: GET + Grpc-Metadata-macaroon<br/>CLN: POST /v1/&lt;method&gt; + rune" --> T
  T ==> N["Your LND REST or Core Lightning clnrest<br/>v3 .onion"]
```

### The neutral seams (D62)

- **Node kind and credential kind** (`kind.rs`). The config has an optional `kind` that defaults
  to `lnd` and is left out for LND, so older vaults round-trip unchanged; the other kind is
  `cln`. `NodeKind` chooses the node: its `validate_credential` and `allowed` run the kind's own
  credential check (`macaroon.rs` for LND, `rune.rs` for Core Lightning), and its `spawn_poll`
  and `accounts` dispatch the poll task and the accounts read for that kind. `Call` names the
  app's reads
  (`Info`, `Channels`, `PendingChannels`, `ClosedChannels`, `Balance`, `Payments`, `Invoices`,
  `Accounts`); `Allowed` is what a checked credential allows, carrying its kind so the call names
  and error words (`credential_noun`, `call_label`, `renew_hint`) are the kind's own. LND's
  `Lnd` type and macaroon format stay in `lnd.rs` and `macaroon.rs`; Core Lightning's `Cln` type
  is in `cln.rs` and its rune check stays in `rune.rs`. There is no generic multi-node
  abstraction: one node is configured at a time, and each seam is a match on the kind. The config
  holds exactly one credential, the selected kind's (`LightningConfig`).
- **Graph sync is optional.** `NodeInfo::synced_to_graph` is `Option<bool>`: `None` means the node
  has no such state, never invented as `true`.
- **Balance directions.** `ChannelBalance.unsettled_local` is money in flight **out** (outgoing
  HTLCs, what you are sending) and `unsettled_remote` is **in** (incoming HTLCs, what is
  arriving), matching the page's *In flight: … out · … in*. Core Lightning maps
  `htlcs[].direction` `out` → `unsettled_local` and `in` → `unsettled_remote`. LND adds
  **incoming** HTLCs to its `unsettled_local_balance` and outgoing ones to its
  `unsettled_remote_balance` (`rpcserver.go`, `ChannelBalance`), so `lnd.rs` swaps them into the
  neutral fields: LND's names follow the balance side they add to, not the HTLC's direction.
- **History per backend.** `LightningNode::history_mode()` returns a `HistoryMode`:
  `backwards` says whether older pages can be read backwards; `absence_is_canceled` says whether
  an open invoice a checked reread proves absent is marked canceled; `absence_marks_deleted` says
  it becomes `deleted_unknown` instead (D62 choice 6); `grouped_payments` says payments arrive as
  parts grouped into heads with the persisted cursor (D62 choice 5). LND reports `backwards` and
  `absence_is_canceled`; Core Lightning reports `absence_marks_deleted` and `grouped_payments`.
  A backend that cannot page backwards starts at offset 0 and receives no reversed request.
- **Neutral shared wording.** `mod.rs`, `history.rs`, `tls.rs` and the routes speak of the
  credential, a call, an index and the node; the per-kind seam supplies LND's own names and words
  (TLS included: `lnd.rs::PIN_MISMATCH`, `cln.rs::PIN_MISMATCH`), so its messages stay the same.

### The credential check (LND)

`lightning/macaroon.rs::check` is the LND arm of the credential seam (D62): it runs through
`kind::NodeKind::validate_credential` when a macaroon is saved (and again when a task starts).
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

### The credential check (Core Lightning)

`lightning/rune.rs::check` is the Core Lightning arm of the credential seam (D62 §2): it runs
through `kind::NodeKind::validate_credential` when the config is validated (setup and config
save). A rune is URL-safe base64 of 32 bytes of authentication hash followed by the restriction text
(`&` restrictions, `|` alternatives, `\` escapes; conditions `! = / ^ $ ~ < > { } #`), parsed as
CLN's `ccan/rune/coding.c` does (a trailing `&` is consumed). The rule:

| Permission | Result |
|---|---|
| first restriction is the unique id `=<n>` — empty field name, its only alternative, `=`; a decimal number within signed 64-bit (an optional `-version` after it is CLN's split) | required, so the user can blacklist the rune; not a method permission |
| at least one later restriction whose **every** alternative is an exact `method=<one of the seven reads>` (`getinfo`, `listpeerchannels`, `listclosedchannels`, `listchainmoves`, `listsendpays`, `listinvoices`, `decode`) | required; without it **refused** (`NotRestricted`: an unrestricted rune, the `readonly` shortcut, a prefix/contains/not-equal method rule or a mixed alternative) |
| the effective allowed methods (all restrictions ANDed) include `getinfo` | required, else **refused** (`NoGetInfo`) |
| other syntactically valid restrictions (an expiry, a rate or peer lock, a not-equal or prefix method rule) | accepted: a `method` rule is evaluated against the seven reads, the rest are not interpreted, and being ANDed they only narrow permission |
| no unique id / a non-numeric one | **refused** (`NoUniqueId`, `BadUniqueId`) |
| not URL-safe base64, shorter than the 32-byte hash, invalid text or bad restriction syntax | **refused** (`Malformed`) |
| above `MAX_RUNE_BASE64` characters or `MAX_RUNE_BYTES` decoded bytes | **refused** (`TooLarge`) |

A refusal's text ends with the create command (`rune::CREATE_COMMAND`, D62 §2) and never echoes
the rune. The allowed methods map to the app's calls: `getinfo` → `Info`; `listpeerchannels` →
`Channels`, `PendingChannels` and `Balance`; `listclosedchannels` with `listchainmoves` →
`ClosedChannels`; `listsendpays` → `Payments`; `listinvoices` with `decode` → `Invoices`; the
on-chain wallet (`Accounts`) is never allowed because Core Lightning has no watch-only wallet
import (D62 §7). A subset that allows `getinfo` is accepted, and the missing calls say so.
Whether the rune allows `listchainmoves` is remembered separately (`rune::allows_chain_moves`):
when it doesn't, the client skips that call, so a closing channel stays listed without its
closing transaction or locked money, no refused request is sent, and `ClosedChannels` is
unavailable with its `listclosedchannels + listchainmoves` reason.

### Transport and TLS

- **Path.** `transport.rs::Transport::connect`: TCP to the Tor proxy + SOCKS5 `CONNECT <onion>:<port>` by name
  (`chain/socks5.rs`, blocking — on the blocking pool, with a 10 s proxy-connect limit) →
  `set_nonblocking` → `tokio::net::TcpStream::from_std` → `tokio_rustls::TlsConnector` → hyper 1
  `client::conn::http1::handshake` (its connection future driven by a spawned task, aborted
  when the connection drops). No HTTP is parsed by hand. One absolute deadline covers TCP, SOCKS,
  TLS and HTTP setup: `DeadlineStream` gives each blocking read/write the smaller of its 60 s
  per-operation limit and the time left, so the blocking pool's work ends at the deadline even
  when the async caller has gone away; the async TLS and HTTP handshakes use the same deadline.
- **Requests.** The shared transport sends only a kind's enumerated endpoints. **LND:** `GET`
  of `lnd.rs::Endpoint` — `/v1/getinfo`, `/v1/channels?peer_alias_lookup=true`,
  `/v1/channels/pending`, `/v1/channels/closed`, `/v1/balance/channels`, the paged
  `/v1/payments?include_incomplete=true&index_offset=N&max_payments=M[&reversed=true]` and
  `/v1/invoices?index_offset=N&num_max_invoices=M[&reversed=true]`, and `/v2/wallet/accounts`
  (asked only when you choose to watch the node's on-chain wallet) — each with `Host`,
  `Accept: application/json` and `Grpc-Metadata-macaroon: <hex>` (marked sensitive). **Core
  Lightning:** `POST` of `cln.rs::Endpoint` — `/v1/getinfo`, `/v1/listpeerchannels`,
  `/v1/listclosedchannels`, `/v1/listsendpays`, `/v1/listinvoices`, `/v1/decode`, and the
  forward-paged `/v1/listchainmoves` with the body
  `{"index":"created","start":N,"limit":M}` (each of `listsendpays` / `listinvoices` the same;
  `decode` carries `{"string":"<invoice>"}`) — each with `Host`, `Accept: application/json`,
  `Content-Type: application/json` and `rune: <rune>` (marked sensitive). No URL, method or RPC
  name supplied by the node or the page is forwarded. Each request — connect included — is
  bounded by `REQUEST_TIMEOUT` (90 s); the body by `http_body_util::Limited` (2 MiB).
- **One connection per fetch.** The connection is taken out of its slot for a request and put
  back only after a complete exchange (an error simply drops it); one idle > 30 s, or closed by
  the node, is replaced. So a fetch's requests share one Tor stream, and each minute's fetch
  starts a fresh one.
- **TLS** (`tls.rs`): the `ring` provider only, TLS 1.3 and 1.2 (LND's certificate is ECDSA
  P-256), ALPN `http/1.1`. `NodeVerifier::verify_server_cert` accepts the server name only if it
  is the configured `.onion`; then a **pinned** certificate must equal the presented one byte
  for byte (else the kind's own wording: `lnd.rs::PIN_MISMATCH` or `cln.rs::PIN_MISMATCH`,
  shown as such), and **without a pin** any well-formed certificate is accepted — the onion
  address is the hash of the service's key, so Tor already authenticated the node.
  `verify_tls12_signature` / `verify_tls13_signature` are rustls' own with the provider's
  algorithms: the handshake proves the server holds the certificate's key (tested with a fake
  node that presents a certificate but signs with another key).
- **Errors.** LND answers errors as `{code, message}` with HTTP 500: *permission denied* →
  `Denied` (that feature unavailable; for `GetInfo`, refused); *verification failed*, *root key*,
  *macaroon*, 401/403 → `Refused`; anything else → `Invalid` (≤ 200 characters of the node's
  text). clnrest answers errors as `{code, message}`: 401/403, or a message about the rune or
  authorization → `Refused`; anything else → `Invalid` (also ≤ 200 characters). Tor, TLS and
  timeouts → `Unreachable`. LND's 64-bit numbers arrive as JSON strings (a plain number is
  accepted too; negative or fractional → the answer is refused); Core Lightning's are JSON
  numbers.

### The Core Lightning client (`cln.rs`, D62)

- **The snapshot.** `info` requires `getinfo.network = "bitcoin"` (anything else is `Invalid`
  before any other call); `synced_to_chain` is true only when both `warning_bitcoind_sync` and
  `warning_lightningd_sync` are absent, `synced_to_graph` is `None`, and the announced addresses
  are counted by kind and dropped. `channels` reads `listpeerchannels`' `CHANNELD_NORMAL` and
  `CHANNELD_AWAITING_SPLICE` channels (`active = peer_connected`); `pending_channels` maps the opening, cooperative-closing,
  force-closing and unknown states (`unknown` keeps the node's state name, outside the open
  channels and balance sums). A `FUNDING_SPEND_SEEN` or `ONCHAIN` channel whose `state_changes`
  reached `CLOSINGD_COMPLETE` is an agreed cooperative close: it maps to `closing` with
  `limbo` 0, no maturity and `approximate` false when the `channel_close` move is unknown (no
  move yet, or a rune without `listchainmoves`) or its spending transaction equals
  `scratch_txid`; if the move names another spending transaction, a peer commitment confirmed
  and it stays `force_closing` with no locked money. One that stopped at `CLOSINGD_SIGEXCHANGE`
  and was then forced, or whose history is missing, stays `force_closing` (D62's amendment).
  `balance` sums open `spendable_msat` / `receivable_msat` as
  `local` / `remote`, on each open channel `owned` as `to_us_msat` less outgoing HTLCs (the
  offered HTLCs stay in `to_us_msat` until fulfilled; a channel without `to_us_msat` falls back to
  `spendable_msat`, never refusing the balance), the HTLCs by direction
  (`out` → `unsettled_local`, `in` → `unsettled_remote`) and opening channels' two sides when
  their amounts are present — a missing amount adds nothing rather than refusing it. The channel
  reserve and, when this node opened the channel, the commitment fee stay in `owned` while `local`
  (`spendable_msat`) leaves them out; LND's `owned` is its `local_balance`, which includes the
  reserve and leaves the commitment fee out. An opening entry without a funding point yet is skipped in the
  pending list and adds nothing to the balance until the funding point is known, so the Opening
  totals are the listed opening channels' sides. The field table is D62 §3. No peer alias is
  fetched (empty), `taproot` is `None`, and a closed channel's `time_locked` is 0 (D62's
  amendment: Core Lightning writes `delayed_to_us` only once spent). Closed channels carry
  `listclosedchannels`' `private`, so publicity is recorded even for a channel never seen open;
  `ClosedChannel.private` is `None` for LND (its closed list says neither).
- **One channel list a round.** `info`, the first call of a round, clears the kept
  `listpeerchannels` answer. `channels`, `pending_channels` and `balance` share that one read
  (the mutex is never held across the request), so the three features see one state and make
  one `listpeerchannels` request; a mapping error in one leaves the raw answer available to
  the others. The answer is kept until the next `info`.
- **Chain moves.** `listchainmoves` is read forwards (`start = offset + 1`, inclusive;
  `limit = PAGE_MAX`), at most `CHAIN_MOVE_PAGES` pages per snapshot call, keeping only the
  `channel_close` move per channel account and the sweep-tag moves (`to_wallet`, `htlc_timeout`,
  `htlc_fulfill`, `penalty`) keyed by their spent utxo; unrelated `wallet` / `external` events
  and unknown tags are dropped at once, never stored or logged. The read is made only when the
  rune allows `listchainmoves`: without it the client skips the request, so a closing channel
  stays listed with no closing transaction or locked money and no refused call is sent. The
  cursor (`seen`, the highest created index processed) stays in the client for the poll task's
  life, so each later call asks only for newer moves; the link needs nothing from block heights
  or page order, and unneeded spends are pruned only once the stream is caught up, so a link
  spanning pages or calls survives.
  Every closed channel is listed from `listclosedchannels`; when its `channel_close` move is
  missing, its close height and closing txid are unknown and it sorts last. The move gives its
  close height and closing txid, and sweeps: a direct sweep of a close output, plus one more step
  only from an `htlc_timeout` / `htlc_fulfill` transaction (D62's amendment).
- **Close cause.** `listclosedchannels`'s `close_cause` is a reason, not a close type (D62's
  amendment): `user` → `CLOSED_BY_YOU`, `remote` → `CLOSED_BY_PEER`, `protocol` →
  `CLOSED_AFTER_PROTOCOL_ERROR`, `onchain` → `CLOSED_ONCHAIN`, and `local` / `unknown` / anything
  newer → `CLOSED`; the page has words for each. `closer` is not used.
- **Locked money after our own force close (D62's amendment).** Our side closed a channel when
  the `channel_close` move's `spending_txid` equals the channel's `scratch_txid` AND its
  `state_changes` never reached `CLOSINGD_SIGEXCHANGE`; `closer` is not used. Then the locked
  amount is the channel's `to_us_msat` (sats, with `PendingChannel::approximate` set — fees and
  pending HTLCs aren't counted) and its unlock height is the `channel_close` move's `blockheight`
  plus `our_to_self_delay`; `blocks_til_maturity` is the blocks left from the last
  `getinfo.blockheight` (0 when the height has passed). Once a non-HTLC chain move (`to_wallet`
  or `penalty`) spends our closing transaction, the main output is swept, so no locked money is
  shown: `limbo` is 0, `blocks_til_maturity` is `None` and `approximate` is false. An HTLC-only
  spend or no recorded sweep leaves the locked money and wait shown. Any other case or a missing
  field shows no locked money: `limbo` is 0 and `blocks_til_maturity` is `None`, never a guess.
- **History.** `Cln::history_mode` is forward-only, never cancels on absence, marks a deleted
  open invoice `deleted_unknown` and groups payments (`backwards: false`,
  `absence_is_canceled: false`, `absence_marks_deleted: true`, `grouped_payments: true`).
  `payments` reads `listsendpays` forwards (`index=created`, `start = offset + 1`, inclusive) at
  most `PAGE_MAX` parts a page, mapping D62 §3/§5: `created_index`, `payment_hash`, `groupid`,
  exact `amount_msat` and `amount_sent_msat - amount_msat`, status (`complete` → succeeded,
  `failed` → failed, `pending`/unknown → in flight), `created_at`, `completed_at` and
  `destination` for complete parts. A raw `sendonion` entry without `amount_msat` (or
  `amount_sent_msat`) is skipped, never zero or partial; `payments_page` reports the raw page
  size and highest raw index (`PaymentPage`), so a page with a skipped entry still counts as
  full and the cursor advances past it; `store_cln_payments` also saves the skip in
  `meta.ln_cln_payments_inexact` in that page's transaction, and
  `HistorySummary.payments_inexact` reports it. `invoices` reads
  `listinvoices` forwards the same way, then calls `decode` once per entry whose created index is
  not already remembered (seeded from stored rows by `seed_invoice_metadata` and filled on first
  decode, at most `MAX_INVOICE_CACHE` = 100,000 entries; the lowest created index is dropped
  first when full) with its `bolt11` or `bolt12` string (at most `MAX_INVOICE_TEXT_BYTES` = 64
  KiB) in memory only: BOLT11 `created_at`
  and `routes`, BOLT12 `invoice_created_at` and `invoice_paths`; the encoded text and preimage are
  never retained. Status maps paid → settled (`paid_at`, `amount_received_msat`), unpaid → open,
  expired → canceled, unknown → open; an any-amount invoice stores 0. An invoice whose `label`
  has the `keysend` plugin's form (`keysend-<seconds>.<nanoseconds>`, nine nanosecond digits) is
  a keysend receipt: `keysend` is true, and its `description` (`keysend`, or `keysend: <text>`)
  becomes the sender's text in `memo` without the plugin's prefix, cleaned like any other memo
  (`None` when there is none). Spontaneous AMP receipts have no `listinvoices` entry and are
  unavailable. A reversed request is refused locally without a request.

### The task and the snapshot

- **One `Hub` per session** holds the `LightningView` and a `watch::Sender<u64>` of its
  version. `Lightning::start` (at unlock) and `Lightning::apply` (after a save that changed the
  node or the Tor proxy) `reset` it — a new **generation** — and spawn `poll` for the node its
  config's kind names (`kind.rs::NodeKind::spawn_poll`);
  `update(generation, …)` drops a write from an older generation, so an aborted task that was
  mid-publish can't bring old data back. A version moves only when something other than
  `last_contact` changed.
- **`poll`** (generic over `N: LightningNode`): the node's `info` first: LND accepts exactly
  `chains[0].network = "mainnet"`, Core Lightning `getinfo.network = "bitcoin"`; a missing, empty
  or other value is `Invalid`, ending the round before any balance/channel call,
  `store::bind_node` or history sync. Then each allowed call runs in turn, its channel
  transactions are stored, and the snapshot (node, balance, channels, pending, closed) is
  published before `history::sync`; `history` and `latest` keep the last sync's values (absent
  before the first). The sync then publishes the history summary, latest movements and the
  history-unavailable reasons (keeping snapshot reasons). Success → `connected` (or `syncing`
  while `synced_to_chain` is false), next fetch in 60 s; unreachable or an unsupported network →
  `offline` with `retry_at`, backoff 15 s → 5 min, the last data kept (the snapshot published in
  this round stays visible, and a failed sync never marks the history synced); refused by the
  node → `refused`, retried after 10 min. The snapshot update is generation-gated like the final
  one, so a stale task publishes neither.
- **The page** (`app.js`): `loadLightning()` at start, on `event: lightning`, after a
  reconnection and after a Lightning save; `lightningHTML` / `lightningCardHTML` /
  `lnStatusModel` are pure and follow the view's `kind` for kind-specific words (`Macaroon
  refused` for LND, `Rune refused` for Core Lightning). While a connected or syncing node has no
  history summary yet and neither history list is reported unavailable, the Lightning tab says
  *Loading your history from your node…*; once a summary exists its loading line adds the payment
  and invoice counts so far. `lnPaymentsLineHTML` shows every `unavailable` reason for `payments`
  and `invoices` under the payments line, each distinct text once, escaped, without changing the
  node's state or status line. When a history list is unavailable and Activity's own missing-call warning doesn't
  cover every stopped list, Activity adds one line linking to `#lightning`; its separate
  `payments_inexact` note is unchanged. Missing calls name the kind's own advice in Activity
  (`lncli bakemacaroon` or `lightning-cli createrune`); a missing call is explained once there.
  Settings → Node offers LND and Core Lightning; the form and its summary follow that kind
  (LND's lndconnect link, macaroon steps and `tls.cert`; Core Lightning's rune create command,
  rune field and `server.pem`). The unavailable on-chain wallet phrase is plain information,
  never a missing permission. The Overview total is on-chain + `balance.owned` (what you hold);
  `balance.local` stays what you can send. What each amount contains is in § The Core Lightning
  client; on Core Lightning the total's Lightning part and Can send can differ.
- **Lock** drops the session's `Lightning`: its generation moves on, queued history writes become
  stale and the poll task is aborted. The snapshot and its DB handle are freed once any step already
  inside its DB closure finishes; that one step may commit, but no later step starts.

---

## Lightning payments (D46)

Your node's payments and invoices, copied into `history.db` by the poll task and listed in the
Activity feed (D58). Rationale: [D46](../adr/0046-lightning-payments.md).

```mermaid
flowchart LR
  P["Poll::run (tokio task)"] -- "fetch_all: info + channels" --> L["node for the config's kind"]
  P -- "history::sync(node, allowed, db, pubkey)" --> S["sync"]
  S -- "payments / invoices (PageRequest)" --> L
  L -- "checked Vec&lt;Payment&gt; / Vec&lt;Invoice&gt;" --> S
  S -- "check_page → HistoryDb::run" --> G{"generation<br/>still current?<br/>(under the DB lock)"}
  G -- yes --> D[("history.db<br/>ln_payments · ln_invoices")]
  G -- "no: a save, a rescan, Lock" --> X["dropped"]
  D -- "summary · latest 3" --> H[("Hub → LightningView")]
  D -- "lightning::store::list" --> A["GET /api/transactions (the feed, D58)"]
```

### The fetch: paging

LND's REST `ListPayments` / `ListInvoices`: `index_offset` is **exclusive**; a forward page lists
the entries after it in **ascending** index order (`payment_index`, `add_index`); `reversed=true`
lists the entries before it (offset 0 = from the newest), the answer still ascending; a page
shorter than asked means nothing further that way. The app relies on exactly this and checks
every page (`history::check_page`): indexes unique, at most the size asked, all past the offset
in the asked direction. A page that isn't is refused — nothing of it stored, the list marked
unavailable — since a node that pages otherwise can't be paged safely. `include_incomplete=true`
makes in-flight and failed payments part of the list.

This is the LND backend's `HistoryMode` (`backwards: true`, `absence_is_canceled: true`,
`invoice_page_max: PAGE_MAX`); a backend that reports the first two false skips the matching
steps below (D62). Core Lightning reports
`backwards: false`, `absence_is_canceled: false`, `absence_marks_deleted: true`,
`grouped_payments: true` and `invoice_page_max: CLN_INVOICE_PAGE_MAX`: its payments follow the
grouped path below, its invoices use steps ⓪, ①
and ④ forward-only (from the highest stored index; ② and ③ never run), start at pages of 50
entries (halved to `PAGE_MIN` if an answer is over 2 MiB), and an open invoice a
checked reread proves absent becomes `deleted_unknown`, never `canceled`.

Per round and per kind (payments, then invoices), if the credential allows the call:

```mermaid
flowchart TD
  B["bind_node(pubkey): another node's rows → deleted"] --> E{"rows stored,<br/>or older ones done?"}
  E -- "no (first sync)" --> O
  E -- yes --> C["⓪ numbering check (first round, outage, hourly):<br/>proof → stop that list, say why, delete nothing"]
  C -- "no proof" --> N["① newer: offset = highest idx, forwards,<br/>until a short page"]
  N --> O{"older done?"}
  O -- no --> R["② older: offset = lowest idx (0 = newest), reversed,<br/>until a short page (done) or MAX_ROWS (capped)"]
  O -- yes --> C2{"invoices, and highest<br/>stored row canceled?"}
  R --> C2
  C2 -- yes --> T["③ canceled top: one reversed page, ≤ 25 entries,<br/>ending at the highest stored invoice"]
  C2 -- no --> U
  T --> U["④ unfinished: in-flight payments, open invoices at any expiry —<br/>from the lowest, jumping finished stretches, ≤ 5 pages, rotating"]
  U --> V["summary + latest 3 → the view"]
```

- ⓪ runs at each list's first round with stored rows, after an outage, and then once every
  `NUMBERING_ROUNDS` (60) rounds — an hour at the ordinary 60-second refresh. On a backend that
  pages backwards it anchors at the highest stored settled invoice or succeeded payment,
  preferring one with a non-empty hash (`store::highest_done`), or the stored top when there is
  none, and asks from anchor + 1 reversed for the newest entry at or below it (LND accepts a
  reversed offset past its last index, the same shape as step ③); on a forward-only backend it
  asks from offset 0 forward (the oldest). That one entry settles the check only when it
  matches where it was stored (an empty hash stored at the anchor matches an empty hash listed
  there), or nothing listed is at or below the stored top; otherwise it asks for up to
  `PAGE_MIN` (25) entries and that larger page decides. `store::same_numbering` /
  `store::same_cln_payments` return `Same`, `Changed`, `Unplaced` or `Unclear`: `Changed` is
  proof (a finished stored entry's hash at another index, or nothing listed where it was stored
  and something contradicting a finished stored row — on a backwards backend, another hash at
  the anchor or below it, and for LND invoices a non-empty page that doesn't list the settled
  anchor, because LND deletes only canceled invoices); `Unplaced` means the page neither matches
  nor contradicts, a listed entry is not where it was stored (or, on a backwards backend, is
  missing there), and a `succeeded` / `settled` row is stored. An empty invoice hash is listed
  but never a match, except that an empty hash where an empty hash is stored at the finished
  anchor matches; elsewhere a stored empty hash matches only itself and neither stops nor holds
  the list. On proof the list reports an `unavailable` reason (which says what a rescan deletes:
  the stored payments, invoices and channel transactions; entries the node doesn't list would
  then be gone) and none of ①–④ runs for it in that round: nothing stored is deleted, marked
  canceled or `deleted_unknown`, or fetched again by itself; the other list goes on. The stopped
  list keeps reporting the reason and makes no further requests until an outage or a fresh task
  (a rescan or Lock) resets the check. A deleted top or deleted old entries, holes, the KV
  numbering continuing, a SQLite reused top beside matching entries (or a reused canceled run
  anchored at a settled invoice), and Core Lightning deletions and autoclean are all accepted.
  An empty list is never reported as a change. While finished rows are stored, an empty invoice
  list or an `Unplaced` larger page holds the list: steps ②–④ wait (so `cancel_absent` /
  `deleted_absent` never run and open invoices stay open). Step ① runs for unanchored invoices
  and for payments so an honest node whose finished rows are gone can leave the hold, but it
  waits too for an LND invoice list anchored at a settled row, since an entry stored during the
  hold must not become the next check's top. When an anchored LND invoice list's page at or
  below the anchor is empty, the check asks for one entry forwards from the anchor: an entry
  above the missing settled invoice proves the change (LND deletes only canceled invoices) and
  none keeps the hold. An empty payment list is never held: absence cancels nothing, steps ②–④
  run, and the check runs again next round so an entry at or below the anchor is compared (one
  above the stored top is stored by step ①). A new entry or matching page normally lets the
  check decide. Limits: Core Lightning's grouped-payment check is skipped once the row cap
  evicted an entry or a skipped unamountable entry set `ln_cln_payments_inexact`, and Core
  Lightning's invoice check cannot prove a change against entries the row cap evicted (the
  oldest indexes are not stored to contradict); a node that restarts between two refreshes
  without the app seeing an outage is compared only at the next hourly check, so an open
  invoice can still be marked canceled or `deleted_unknown` before then. Rare LND states go
  unnoted without proof: two stay held with no message and new entries missing — an LND
  payment list whose stored copy is incomplete (beyond the row cap, or the first copy was
  interrupted), when the node was rebuilt or renumbered and its newest 25 entries are all new
  at numbers below the stored ones; and an LND invoice list where the anchor's number holds an
  entry without a hash and no other listed entry decides (LND 0.22 also returns an empty hash
  for an old hold invoice whose stored request it can no longer decode, so it isn't proof and
  isn't reported). Two more go unnoticed: an LND payment list whose rebuilt entries all sit
  between the anchor and the stored top (the page at or below the anchor is empty, step ①
  starts above them, and failed rows between are not reread), so those payments aren't shown;
  and an LND invoice list whose only settled rows are receipts without a hash where a
  different receipt without a hash at the anchor matches, so nothing is reported and a stored
  open invoice at a reused number can be replaced.
  Cost: 2 small requests (one per stored list) per start and per
  hour, usually one entry each (a few hundred bytes to a few KB; Core Lightning's invoice entry
  carries its invoice string, typically 0.3–7 KB); the anchored check often saves the
  25-entry page after a canceled or failed top. The 25-entry page only runs when the one entry
  doesn't settle it (for Core Lightning invoices typically ≤ 175 KB, bounded by
  `MAX_INVOICE_TEXT_BYTES` and the 2 MiB answer cap). In steady state that is 48 requests a
  day, roughly 0.05–0.3 MiB a day, against at least 2,880 ordinary polling requests a day.
  While a list is held (an empty invoice list, or `Unplaced`, with finished rows stored), its
  check runs every round: an empty invoice list adds one small request a round, and an anchored
  empty list whose anchor is missing adds a second one-entry forward request; an `Unplaced`
  list (payments or invoices) adds the one-entry and 25-entry pages (two requests, typically
  ≤ 175 KB for Core Lightning invoices, never reached for a forward-only capped list because
  that page is `Unclear`). An empty payment list also keeps its check every round (one small
  request a round) while steps ②–④ run normally. On Core Lightning, a check that reads invoices
  the decoder doesn't remember (oldest entries after the cache cap) decodes each one, a
  `decode` request each, like any reread.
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
  round. Each page asks at most the current page size and only through the last unfinished index
  within one page of the first plus one more entry (`last - first + 2`): one old open entry
  followed by newer entries costs a few entries, while open entries more than a page apart take
  separate small pages. The extra entry leaves the page short when the last unfinished index is
  the node's last entry, which lets a Core Lightning payment group compact at once. The saved
  offset rotates through larger sets, and each page keeps the same page-size bounds. LND's
  `SETTLED` or `CANCELED` makes an invoice terminal. An open invoice the node doesn't list also
  counts as canceled when a checked reread page proves it absent: a full page covers the range
  from the first unfinished index through its last returned index; a short or empty page covers
  every stored open invoice from that first index onward. Full and short are judged against the
  page's asked size. Payments are never inferred absent: an in-flight payment a checked page
  proves gone turns failed only when the same hash is stored under a higher index (a retry —
  LND removes a failed payment's old index when it retries it); without a newer try of the same
  hash it stays in flight. The page's upsert, these cancellations and that retry update share one
  DB step. A reread can include fresh indexes (created between passes, or a native-SQL invoice
  ID reused after deletion): `store` accepts them while the kind has room. At `MAX_ROWS` it
  still updates known rows, but ignores each additional fresh index, logs `history full`, and
  marks the summary capped; it does not delete a stored row to make room. Expiry filters only
  the Activity feed's `waiting` presentation.
- ① starts one index earlier (the highest stored payment index minus one) while the highest
  stored payment is failed. LND's native SQLite store deletes a failed payment before its retry
  and can give the retry that same index, so the ordinary newer offset would skip it; starting
  one earlier reads it in the same page, which replaces the row. This is still one newer page
  with at most one extra entry and no extra request; without a failed top the offset is the
  highest stored index. The trigger holds only while the newest stored payment is failed.
- ① + ② take at most `CATCH_UP_PAGES` (5) pages a round; when more is left, the next round
  comes after `Timing::catch_up` (2 s) instead of a minute, and the view says
  `history.loading` with the counts so far. A Lock interrupts nothing that matters: the next
  session continues from what is stored. The snapshot is published before this sync starts, so
  a new node's channels and balance show while the first pages are still coming; the history
  summary and latest movements are published only when `history::sync` returns. Core Lightning's
  invoice pages start at `CLN_INVOICE_PAGE_MAX` (50): a Lock loses at most the current page's 50
  decoded invoices instead of up to 500, and 5 pages a round still cover 250 new invoices.
- Starting with ② (from the newest) means a history above `MAX_ROWS` keeps its **newest**
  100,000 rows; ① then adds new ones and the lowest indexes go (`lightning::store::store`'s cap).
- A page answered over 2 MiB (`NodeError::TooLarge`) is asked again at half the size, down to
  `PAGE_MIN` (25); the smaller size stays for the task's life. A request already capped below
  the page size for a small reread halves only itself, down to one entry, and leaves the page
  size for other requests unchanged.
- **Every value checked** in `lnd.rs` through `history`'s rules — index 1..2^53, hash 64 hex
  (invoices: base64 of 32 bytes, or empty: LND writes `r_hash: ""` for a spontaneous AMP receipt
  and, from 0.22, for a hold invoice whose stored request it can no longer decode; empty is kept
  as empty, which no payment's 64-hex hash equals, and any other length or bad base64 is
  refused), destination 66 hex `02`/`03`, amounts ≤ 21 M BTC in msat (the
  JSON reader takes only unsigned integers), times from 2009 to a day ahead, expiry cut to ten
  years, memo cleaned (controls and bidi marks → spaces) and cut to 1,024 bytes on a character
  boundary. One bad value refuses the whole page. Preimages and payment requests aren't fields
  of the raw structs: they are never read out of the JSON. Unknown statuses read as unfinished
  (re-read).
- **Errors.** Unreachable / refused ends the round like any fetch (offline / refused); denied,
  unreadable or a DB failure marks that list in `unavailable` and the other goes on.

### Core Lightning's grouped payments (D62 choice 5)

`Cln::payments` reads `listsendpays` forwards only (`index=created`, `start = offset + 1`,
inclusive; never reversed), one entry per sendpay attempt or MPP part (D62 §3). The sync
(`history::sync_grouped_payments`) starts the newer pass from `meta.ln_cln_payments_seen` (a
fresh node starts at 0) and asks until a short page or `CATCH_UP_PAGES`; the older and
canceled-top steps never run. `store::store_cln_payments` groups parts by
`(node_pubkey, payment_hash, groupid)` into one `ln_payments` head per payment and keeps the open
group's parts in `ln_payment_parts` (primary key `(node_pubkey, payment_hash, groupid, idx)`):

- A head holds the earliest `created`, the group status (succeeded if any part is complete, else
  in flight — including an all-failed group until it is proven final), checked `amount_msat` and
  fee sums over **complete** parts once any part succeeded, or `amount_msat` as the checked sum
  of the **pending** parts while none has (retried failures add nothing; the fee stays 0 until a
  complete part), the earliest complete `settled` and the destination of the earliest complete
  part that names one. A group with no pending part (an all-failed group waiting for its seal or
  a failed head) has no known amount: the feed sends `amount_msat: null` and the page leaves the
  amount blank, never 0; a pending part of 0 msat stays a known 0. Each committed batch recomputes
  only its touched heads. `groupid` is CLN's full unsigned 64-bit id stored as decimal text (so
  it is exact); LND rows keep `groupid` NULL, `compacted` 0 and `sealed_upto` NULL.
- An open group keeps at most one failed part: later failed attempts are not stored and add no
  amount or fee; a stored in-flight part that later turns failed while another failed part is
  kept has its row deleted (never left pending, so the group can seal). `idx_ln_payments_hash`
  is `(node_pubkey, payment_hash, groupid)`, never hash alone, so two hashes that reuse a small
  group id (legacy `sendpay` / `pay` use 0) stay two payments. The head lookup
  (`store::cln_head`) orders by `+idx` so SQLite searches `idx_ln_payments_hash` for that
  `(node_pubkey, payment_hash, groupid)` instead of walking all of the node's stored payments
  through the `(node_pubkey, idx)` primary key; a query-plan test pins the index choice.
- The cursor is the highest created index ever processed, stored or not, written in the page's
  transaction and advanced with `max(cursor, page highest raw index)` — including entries a page
  skipped for lack of an exact amount; it never moves backwards. An entry at or below the cursor
  whose group has no stored head is ignored, so a reread page cannot resurrect an evicted group.
  The cursor and `ln_payment_parts` are purged with the node's other `ln_` rows.
- A group compacts when final with no pending part left. During catch-up a succeeded group
  compacts as soon as a newer page holds an entry created strictly after its earliest completion
  (`settled`)—xpay creates every part before one completes, so that proves all parts were read
  (D62's 2026-12-22 amendment). Otherwise compaction and an all-failed group's seal happen only
  after the newer pass reached a forward page shorter than asked; a reread page compacts only
  when that page itself is short, so a full reread page reaching fresh entries cannot compact a
  new MPP group on part of its parts. A succeeded group sets `compacted = 1` and deletes its
  parts; an all-failed group keeps status `failed`, sets `sealed_upto = ln_cln_payments_seen` at
  the seal and deletes its parts. A compacted succeeded group ignores later entries even above
  the cursor; a failed-sealed group ignores entries at or below `sealed_upto`. A retry part above
  the watermark is accepted, the head reopens as in flight or succeeded while keeping the old
  watermark (so folded indexes stay ignored), and a later seal moves the watermark on. The reread
  set is the non-compacted heads (in flight, or succeeded not yet compacted) and their pending
  part indexes, fetched forward from `next - 1` for ≤ `REREAD_PAGES` pages rotating. While the
  newer pass still has pages to fetch, the Core Lightning payments reread is skipped: the newer
  pages keep the groups first read during this catch-up fresh (pages are listed by created
  index), while an older open group waits until a short newer page reaches the end; a reread
  would fetch the pages just read again. Once a short newer page reaches the end, the reread
  runs from the saved offset as in ④.
- **Bounds** (`lightning/store.rs`, in [Limits and caps](security.md#limits-and-caps)):
  `CLN_PARTS_PER_GROUP = 4_096` live part rows per open group (pending and complete; one failed
  part separate). A wider group becomes a `not_stored` tombstone head (`compacted = 1`, no
  parts), never partial totals, and ignores later parts even above the cursor.
  `CLN_MAX_PART_ROWS = 100_000` rows across all open groups; at the cap the oldest all-failed
  group other than the group being stored is deleted whole (head and parts) so a tombstone does
  not take a `MAX_ROWS` place, and when there is none the oldest open group is tombstoned and its
  parts deleted. A `not_stored`
  head is filtered out of every list, count and summary and is never selected by
  `next_unfinished`; a part-cap deletion or tombstone marks the history capped. `MAX_ROWS`
  still bounds `ln_payments`: a new CLN group beyond it evicts the oldest head with no pending
  part, whatever its provisional status (succeeded, failed-sealed or provisional all-failed),
  entire; a group with a pending part is never evicted; while no head can be evicted (only
  heads with a pending part or tombstoned heads) the new group is not stored and the round logs
  `history full` and marks the history capped. Forward catch-up continues past the cap to a
  short page, so the newest groups remain whatever their result.
  Cost: the caps allow at most ~111 MB (heads ~69.3 MB + parts ~41.3 MB in plain SQLite;
  SQLCipher a little more), the ordinary resting 100,000-payment history ~69 MB because parts are
  gone once final; a page is at most 500 entries (~125 KB) and adds no node request for grouping.
  At an ordinary 1–10 payments a day, one head per payment is 365–3,650 rows a year, about
  0.25–2.5 MB a year (30 a day ~7.6 MB a year); a steady state with no new parts does no grouping
  or pruning work.
- **Skipped raw sendonion entries (D62 choice 4, 2026-12-22 amendment).** An entry without
  `amount_msat` or `amount_sent_msat` is skipped, never stored as zero or a partial amount;
  reading continues past it, the raw page size and highest raw index still decide short pages and
  advance the cursor past it (even when the whole page was skipped). The skip is saved in
  `meta.ln_cln_payments_inexact` in the page's transaction when the raw page count exceeds the
  kept rows, and `HistorySummary.payments_inexact` reports it: it survives a restart (when the
  skipped entry is never read again) and the `ln_` purge clears it with the history. Activity and
  the Lightning tab show *In this history, some payments have no exact amount and aren't listed.*
- **Deleted invoices (D62 choice 6).** `cancel_absent` never runs for CLN: `delinvoice` can delete
  an unpaid, paid or expired invoice, so absence never proves cancellation. A checked reread page
  proving an `open` row absent marks it `deleted_unknown` (`store::deleted_absent`), never
  `canceled`: Activity Pending (`waiting`) excludes it at once, `next_unfinished` stops visiting
  it, and the stored settled rows stay. An invoice the node reports `expired` still maps to
  `canceled`. In Activity's history (`Filter::All`) a `deleted_unknown` invoice is listed at its
  creation time as `kind: "invoice"`, `status: "deleted_unknown"`, with the amount it asked and
  its memo; the page shows *Deleted on the node · final state unknown*, with its own neutral note
  icon, muted and unsigned, never as canceled. The `Received` filter lists only settled invoices.
- **Invoice decode cost.** `Cln::invoices` reads `listinvoices` forwards in pages of at most
  `CLN_INVOICE_PAGE_MAX` = 50 entries (the sync halves it to `PAGE_MIN` if an answer is over
  2 MiB) and calls `decode` only for an entry whose created index is not yet remembered (BOLT11
  `created_at` / `routes`; BOLT12 `invoice_created_at` / `invoice_paths`), keeping only the
  creation time and hint count in memory; the encoded text is dropped after its call and
  limited to `MAX_INVOICE_TEXT_BYTES` = 64 KiB before sending. Remembered metadata (index →
  created time, hint count) is seeded from `history.db` rows when the task starts (and again
  after another node's rows are purged), filled on first decode, and bounded by
  `MAX_INVOICE_CACHE` = 100,000 entries (a few MB, dropped with the task); when full, the lowest
  created index is dropped first, matching the store's eviction of the oldest invoices. A
  steady-state reread of stored invoices issues no `decode` requests. Each round reads one
  `listinvoices` page for newer entries, and the unfinished reread reads at most
  `REREAD_PAGES` = 5 pages of ≤ 50 entries. Each reread page starts at the lowest open invoice
  after the rotation offset and asks only through the last open invoice within one page of 50
  entries plus one more entry (`last − first + 2`, capped at 50); each entry carries its invoice
  string (ordinarily 0.3–7 KB for BOLT11, bounded by `MAX_INVOICE_TEXT_BYTES` = 64 KiB, and a
  page over 2 MiB is halved to `PAGE_MIN` = 25, with a request capped below the page size
  halving only itself). Adjacent open invoices still share pages of up to 50 entries, so `N`
  adjacent open invoices need `P` = `ceil(N/50)` pages and are each checked every
  `floor(P/5) + 1` rounds (minutes); spaced open invoices take a small page for the open
  invoices within each 50-entry window, up to one page per open invoice when they are more than
  50 entries apart. For example, 10 open invoices scattered every 210 entries in a
  2,100-entry history need `P` = 10 pages and are each checked every 3 minutes; 105 open
  invoices every 20th entry need `P` = 35 and are checked every 8 minutes; 1,000 adjacent open
  invoices need `P` = 20 and are checked every 5 minutes. An isolated old open invoice asks for
  two entries (about 1–1.6 KB of entries) rather than a full 50-entry page (about 24–40 KB of
  entries). The trigger holds when at least one open invoice exists. In steady state a round
  reads one newer page plus the reread pages it uses: with no open invoices, one request a
  minute (1,440 requests a day); with one reread page, two a minute (2,880 a day); with 100
  adjacent open invoices (`P` = 2), three a minute (4,320 a day); while a rotation uses all five
  reread pages, at most six a minute (8,640 a day). A paid invoice can therefore show a few
  minutes later on a history with scattered or many open invoices.
  The first catch-up decodes each invoice it reads once (≤ 5 pages of 50 = 250 new invoices a
  round, at the 2 s catch-up pace; one per new invoice, plus at most one reread page reaching
  past the last new one); a new task decodes only invoices that are not stored yet. Each extra
  round repeats the whole snapshot (5 requests, one of them `listpeerchannels`, whose answer
  grows with the channel count) and adds the 2 s catch-up pause, so smaller pages cost more than
  the extra `listinvoices` requests alone. Each `decode` request carries an invoice
  string (ordinarily 0.3–7 KB for BOLT11) and answers with ~1–4 KB; an ordinary node with 1–10
  invoices a day decodes 1–10 requests a day (~1–10 KB of requests, a few KB of answers), and
  they fit one page of 50. `decode` needs the rune's `decode` method (`Call::Invoices` requires
  both `listinvoices` and `decode`).

### The store: one node at a time

- Rows are keyed `(node_pubkey, idx)`; `meta.ln_node` names the node. `bind_node` runs first
  each round: a different `GetInfo` pubkey behind the configured address deletes every row, in
  one transaction with naming the new one (`secure_delete` on; VACUUM best effort).
- **Removing the node** (a save with no `lightning`): `access::save_config` marks `lightning` in
  `meta.pending_forget` before writing the vault, then calls `lightning::store::forget` after —
  D44's order; a failed purge is logged, the mark stays, and `lightning::store::reconcile` at
  the next unlock deletes the rows only when the mark names `lightning`. Stored Lightning rows
  beside a vault with no node and no mark are refused unchanged by `access::check_listed` (428)
  from the listing `store::listing_at` reads through a read-only connection before any
  migration.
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
| `sent` | `ln_payments` | not to yourself; `failed` only with `failed=1`; `not_stored` never listed |
| `self` (to yourself) | `ln_payments` | one of your invoices has its hash, or its destination is your own node — one row, your invoice's memo when there is one, its fee |
| `received` | `ln_invoices` | `settled`, and no non-failed (or `not_stored`) payment of yours has its hash (a Core Lightning keysend receipt included) |
| `invoice` | `ln_invoices` | `deleted_unknown`, `Filter::All` only: at its created time, the amount it asked, status `deleted_unknown` |

A payment row's `amount_msat` is `null` when the node gives no amount rather than a real 0: a
Core Lightning group with no pending part (all failed, waiting for its seal or sealed). LND rows
keep the node's amount (failed and in-flight included), and a pending Core Lightning part of
0 msat stays a known 0. The page leaves a `null` amount blank.

Newest first by `(time, kind, idx)` — a payment's time is `created`, an invoice's `settled` (a
deleted invoice's `created`); at the same second a payment comes first. Each table is walked
along its own index up to `limit + 1` rows from the cursor's bound (after a payment row
`(T, p, I)`: payments below `(T, I)`, invoices below `(T, +∞)`; after an invoice row
`(T, i, I)`: payments below `(T, 0)`, invoices below `(T, I)`), and the two are merged: a page is
O(page). `failed_count` counts the failed payments in the filter; `waiting` lists open,
unexpired, non-keysend invoices (≤ 50) and therefore excludes `deleted_unknown` at once.
`lightning::store::latest` (the Overview card's three rows) reads the same rows with the failed
count skipped — it never shows that number, and counting every failed payment each sync round
was pure cost (D59).
`lightning::store::list` is the Lightning part of the Activity feed (`GET /api/transactions`,
[the merged feed](page.md#the-merged-feed-d58)), which carries this cursor as its `l:` part, adds
`waiting` and the missing calls (`ln_missing`) on its first page, and maps its type filter to
this one. Under Balance, the Lightning tab has the line *Payments and invoices → Activity* that
links there.

## Watching the node's wallet (D48)

Settings → Wallets → *Watch the node's on-chain wallet* is shown once a Lightning node is set: for LND a one-time, confirmed import; for Core Lightning it reports that the node's on-chain wallet is unavailable (D62 §7) — no descriptor is guessed, nothing is imported and no read-accounts button is shown.

```mermaid
sequenceDiagram
  participant P as Page (Settings → Wallets)
  participant M as server/
  participant L as node for the config's kind (over Tor)
  participant A as lightning::accounts
  P->>M: GET /api/lightning/accounts (the button)
  M->>M: credential allows Accounts? (else {missing}; Core Lightning always {missing: "unavailable on Core Lightning"})
  M->>L: GET /v2/wallet/accounts
  L-->>M: accounts (keys, types, paths, counts) — each value checked
  M->>A: propose(accounts, config, last_used from the store)
  A-->>P: per account: descriptors, watched_by, gap warnings
  P->>M: POST /config (passphrase; wallets in force + the ticked ones)
  Note over M: the normal config save: validate, vault, engine restart
```

- **Core Lightning: unavailable (D62 §7).** Core Lightning has no watch-only descriptor or xpub for its on-chain wallet, so `rune::check` never grants `Call::Accounts`. `GET /api/lightning/accounts` answers `{missing: "unavailable on Core Lightning", proposal: null}` without asking the node, and `GET /api/config` carries the same phrase in `missing` (which the page does not count as a missing call). The page shows it once as plain information, with the read button hidden — no macaroon warning or command and no substitute or guessed descriptor. Independently configured wallets stay when the Lightning node is removed.
- **One operation at a time.** `AppState::ln_accounts` has one permit. After the route acquires it,
  a spawned operation task owns it through the node read and the store-backed proposal; dropping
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
  `resolutions[].sweep_txid` → *sweep*). For Core Lightning the same function takes the channel
  lists mapped from D62 §3/§6: funding points → *open*; actual close txids from the
  `listchainmoves` `channel_close` move → *close*; a direct sweep plus one follow-up from an
  HTLC transaction (`htlc_timeout` / `htlc_fulfill`) → *sweep*; `listclosedchannels`' `private`
  → publicity. Unknown chain-move tags are not guessed and unrelated `wallet` / `external`
  events are dropped (never stored or logged). Checked (txid 64 hex, `txid:vout`, peer 66 hex,
  capacity ≤ 21 M BTC) or left out; `bind_node` then `store` (upsert) through the write gate,
  before `history::sync` — also with a credential that reads no payments.
- **Activity** (`transactions::channel_of` → `lightning::channels::tag_of`): a tx's own row (open,
  then close, then sweep), else a sweep when an input spends a close's output that isn't yours (a
  force close pays a script that isn't yours, so the close itself isn't stored; its sweep is). An
  output of a close that is yours — a cooperative close paying your wallet — is an ordinary coin,
  so spending it is a payment, not a sweep: no tag, and the type filter keeps it under *Sent*.
  Rows, pending rows (`pending_tx::summaries` takes the tags, read under the same lock) and the
  detail carry `channel: {role, channel_point, peer, capacity}`. The amounts are the classifier's.
  The type filter (`TypeFilter::matches_tagged`): open = sent, close and sweep = received. The page
  writes *Channel open* / *Channel close* / *Channel close · swept*, the peer's alias from the
  Lightning view (escaped) or its short key, the capacity as an amount.
- **A coin's history** (`provenance::history(.., channels, ..)` with `lightning::channels::index`): a
  step spending a channel point, or a close's output that isn't yours, is `from_channel` and the
  walk ends with `End::Channel`; a step that funded a channel is `channel_open` (the coin is its
  change) and the walk goes on, so a new channel funded with the coin of a cooperative close is a
  channel open whose change's history goes on through the close's coin.
- **The unified total** is unchanged: a funding output pays the channel's 2-of-2 script, never an
  address of yours, so it is never a coin (tested).
- The privacy notes of channel coins (D50) are in [Lightning privacy](#lightning-privacy-privacylightningrs-d50).

## Lightning privacy (`privacy/lightning.rs`, D50)

What your node shows an observer — a mirror like the rest of the privacy module: Note · Caution ·
Exposed, no score, pure functions, the page writes the sentences. **No new credential permission
and no new request**: everything comes from what the poll already reads and the store keeps.

```mermaid
flowchart LR
  GI["GetInfo uris"] -- "AddressKind::of_uri<br/>(std::net, D29's onion rule)" --> AC["AddressCounts<br/>(kinds only, in the view)"]
  LC["ListChannels / PendingChannels<br/>private · commitment_type<br/>CLN listclosedchannels private"] -- "from_node → store (learn, spread)" --> CT[("ln_channel_txs<br/>public · taproot (v13)")]
  LI["ListInvoices route_hints<br/>(LND and stored CLN invoices)"] -- "count" --> IV[("ln_invoices.route_hints (v13)")]
  AC & CT & IV --> F["history::lightning_facts<br/>(+ funding txs' owned inputs → origins)"]
  F --> NF["node_findings · unavailable · advice"]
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
| `ln_invoice_hints` (node) | invoices you issued (keysend receipts left out) carried route hints: count, newest | Caution |
| `ln_kyc_link` (node) | a public (or unknown → *maybe public*) channel whose funding tx spent a coin of yours of KYC origin (D40: a label tag, else the wallet's default) | Caution |
| `ln_public_funding` (coin) | the coin is the change of a public / maybe-public channel's funding, or came out of such a channel's close or a sweep of it | Caution |
| `ln_channel_close` (coin) | the coin came out of a **classic** channel's close: the funding output's script type as the close's input shows it (P2WSH classic, P2TR Taproot), else what the node said; unknown → nothing | Note |

An onion-only node is not a finding: `LightningReport.announced` lets the page say it is fine.
An address of kind `other` (a name, an old onion) is not a clearnet finding either, but the page
says how many it can't classify and that a name can lead to where the node runs, never that
nothing stands out. The funding tx's own merge stays the common-input-ownership finding (Activity's sentence says
*to open a Lightning channel*). "From a channel" follows the coin history's rule (D48): a tx
spending a channel point, a close's output that isn't yours (a sweep), or a recorded close. The
funding change is any coin of yours a funding tx created (the funding output is never yours) — no
second change rule. Advice (`ln_fund_non_kyc`, `ln_onion_only` (Exposed), `ln_private_or_taproot` (Note when
only a classic close calls for it), `ln_fund_one_group` (a funding spent ≥ 2 of your coins),
`ln_keep_change_apart`) appears only when a finding or a note makes it relevant.

Bounded: the report path reads the channel index (a few rows per channel), one pass over the
node's invoices and one indexed input query per funding tx; `GET /api/lightning` does the same
without the history, so its count never scans the history. Only kinds and counts of the node's
addresses ever leave the node client: the uris themselves are dropped as they are parsed.

**Core Lightning's missing or unknown sources.** `ln_clearnet_address`, `ln_hybrid`,
`ln_leaf_node`, `ln_invoice_hints` and `ln_kyc_link` all map from the CLN facts above
(announced-address counts, open-channel `private`, the stored invoices' `route_hints`, and
publicity on closed channels too). `Channel.taproot` stays `None` (CLN's `channel_type` has no
Taproot marker), so a close's classic-or-Taproot note uses D50's chain-first P2WSH / P2TR rule
and a coin whose script type is unknown says nothing; `ChannelCounts.taproot` is `None` instead
of `0` (the page says the node doesn't report it), never "unsupported" or definitely classic. If
a source is missing (a call the rune doesn't allow, a failed read, or before the node first
answers), `lightning_facts` records the finding in `NodeFacts.unavailable` with the reason;
`LightningReport.unavailable` sends it to the page, which lists *Not checked* once per finding
name instead of saying nothing stands out. A finding sourced from stored data (invoice hints,
KYC link) is never also listed as unavailable, and a finding with no data is never emitted as
"fine".
