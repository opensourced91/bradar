# D45 — Lightning, reading the node: your own LND, read-only, over Tor — a macaroon for exactly five calls, the onion as authentication, in memory only
Status: Accepted · Date: 2026-11-16 · Revised by D46 · Supersedes —

## Context

Lightning support starts with what a watch-only tracker can do safely: **read** your own LND — the node, its
channels and their balances — next to your on-chain wallets. Nothing is sent, paid, opened or
closed. Payments and invoices, the node's on-chain wallet and Lightning privacy came later (D46,
D48, D50).
Designed 2026-11-16, built 2026-11-17.

## Decision

- **A macaroon for exactly five calls.** The app reads `GetInfo`, `ListChannels`,
  `PendingChannels`, `ClosedChannels` and `ChannelBalance` — and accepts only a macaroon whose
  permissions are those calls as `uri:` permissions (a subset is fine if it allows `GetInfo`;
  a missing call shows as "your macaroon doesn't allow …" on its section). Refused, with the
  reason and the bake command: the admin macaroon (it can spend), the generic read-only one (it
  reads invoices, payments and on-chain addresses), entity-level permissions (`offchain:read`),
  any extra `uri:`, a third-party caveat. First-party caveats (an expiry, an IP lock) only
  restrict, so they are accepted. Bake command: `lncli bakemacaroon --save_to
  btc_tracker.macaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels
  uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels
  uri:/lnrpc.Lightning/ChannelBalance` (Umbrel: inside `docker exec -it lightning_lnd_1`).
- **Decoding without crypto.** `lightning/macaroon.rs` reads the binary v2 format and LND's
  identifier (version 3 + protobuf `MacaroonId`) with a bounds-checked reader: no slice can
  panic, varints ≤ 10 bytes, counts capped, ≤ 4 KiB, unknown fields and trailing bytes refused.
  Only the node can check the signature; we only read what the token declares, which is enough
  to refuse one that is too powerful to keep. A forged declaration gains nothing.
- **`GetInfo` is required.** A subset without it is refused: the state (reachable, in sync,
  block) comes from it. A node that denies it is treated as a refused macaroon.
- **Transport.** A tokio task per session: SOCKS5 through our own `socks5.rs` (blocking, in
  `spawn_blocking`; by name, so DNS stays in Tor) → `tokio::net::TcpStream::from_std` →
  `tokio-rustls` → hyper 1 `client::conn::http1` (no hand-written HTTP). GET only, on an
  `Endpoint` enum of five paths; the macaroon in `Grpc-Metadata-macaroon`; bodies ≤ 2 MiB
  (`http_body_util::Limited`); 90 s per request, connect included; the five GETs of one fetch
  share one keep-alive connection (a connection idle > 30 s is not reused). The node's host must
  be a v3 `.onion` (D29's rule) and is reached through the config's Tor proxy.
- **TLS: the onion authenticates the node.** rustls with the `ring` provider (no aws-lc), TLS
  1.2 + 1.3. A pinned certificate (from an `lndconnect` link or `tls.cert`) must match byte for
  byte; without one, any certificate is accepted — **for the configured `.onion` only**, whose
  address is itself the hash of the service's key. LND's self-signed certificate never names the
  onion, so a hostname check can't work. Either way the handshake signatures are verified with
  the provider's algorithms: a presented certificate proves its key. No pin = no expiry check
  either (pinning is identity, not a CA chain).
- **Secrets never go back to the page.** The vault's config gains `lightning: { onion, port,
  macaroon (hex, Zeroizing), cert (DER hex, optional) }` (absent in older vaults: serde default,
  D38). `GET /api/config` says only how many calls the macaroon allows and whether a
  certificate is pinned. So a config save **keeps** the stored macaroon and certificate unless
  the Lightning section sends new ones; every other section leaves `lightning` out (= keep);
  *Remove Lightning node* sends `remove`. The `lndconnect://` link is parsed **in the page**:
  host, port and certificate are used, its `macaroon=` (on Umbrel: the admin one) is never read
  or sent, and the input is cleared at once.
- **In memory only, nudged on the event stream.** At unlock a task fetches at once, then every
  60 s (offline: retry 15 s → 5 min; refused by the node: 10 min). Its snapshot lives in the
  session's hub — never on disk — and Lock drops it (the task is aborted). Every task carries
  the hub's generation: a config save that changes the node or the Tor proxy starts a new one,
  and a stale task's late publish is dropped. A change moves the snapshot's version and the
  event stream sends `event: lightning` (a nudge); the page reads `GET /api/lightning` (gated).
- **The page.** A **Lightning** tab after Coins (state, node, can send / can receive, channels
  with a local/remote bar, opening and closing, closed channels); on Overview the total becomes
  **on-chain + Lightning local** (outbound) with the split under it, and a Lightning card. No
  second header pill: the state lives on the tab and the card. Hide amounts masks every
  Lightning amount and the bars. Offline, syncing and refused are amber, never red.
- **The trait.** `LightningNode` is what the app needs from a node (five reads, `Send`
  futures); `Lnd` implements it; the poll loop is written against the trait and tested with an
  in-memory node, the client against a fake LND (local TLS + hyper with an `rcgen` certificate
  made at test time, behind a SOCKS stub). A second implementation (Core Lightning) would plug in
  without touching the loop.
- **New dependencies** (`cargo audit` exit 0, no new ignore): `hyper` (+`client`, `http1`;
  already in the tree via axum), `hyper-util`, `http-body-util`, `rustls` 0.23 (`ring`, `std`,
  `tls12`), `tokio-rustls` 0.26 (`ring`, `tls12`), `zeroize`'s `serde` feature; dev: `rcgen`
  0.14 (`ring`).

## Alternatives considered

- **Accept the admin macaroon.** Refused: it can spend.
- **Accept the generic read-only macaroon.** Refused: it reads invoices, payments and on-chain
  addresses.
- **Accept entity-level permissions such as `offchain:read`, an extra `uri:`, or a third-party
  caveat.** Refused: each grants more than the five reads. First-party caveats (an expiry, an IP
  lock) only restrict, so they are accepted.
- **Accept a subset without `GetInfo`.** Refused: the node's state (reachable, in sync, block)
  comes from it, and a node that denies it is treated as a refused macaroon.
- **Write HTTP by hand.** Rejected: the client uses hyper 1 `client::conn::http1`.
- **Check the certificate's hostname.** Impossible: LND's self-signed certificate never names the
  onion. A pinned certificate is compared byte for byte; otherwise the onion address itself is
  the authentication.
- **Keep the channel snapshot on disk.** Rejected: it lives in the session's hub and Lock drops
  it.

## Consequences

The macaroon can do no more than five reads, and a token that declares more is refused with the
reason and the command to bake a narrower one. LND's secrets stay in the vault and never return
to the page; a config save for another section keeps them. The channel snapshot is in memory
only, so it is lost at Lock and fetched again at the next unlock, and a stale task cannot publish
after a config change. Without a pinned certificate there is no expiry check, because pinning is
identity rather than a CA chain. The poll costs one fetch every 60 s, with longer retry pauses
when offline or refused. The `LightningNode` trait lets a second node implementation plug in
without touching the poll loop. **D46 revised this decision:** the allow list is seven calls (+
`ListPayments`, `ListInvoices`); payments and invoices are stored in `history.db` (v10) — the
channel snapshot stays in memory.

## Amendments

**2026-12-30 — the Overview total counts what you hold, reserve included.** The total's Lightning
part is `balance.owned`: what you hold in open channels, the channel reserve included, with
outgoing HTLCs left out. `balance.local` stays what you can send, so on Core Lightning the two
amounts differ by the reserve and, for a channel this node opened, the commitment fee; LND's
`owned` is its `local_balance` (the same as `local`), so LND's numbers do not change.
