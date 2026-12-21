# Architecture

How B-Radar is built — for going deeper or preparing to contribute. For *using* the app see
[`user-guide.md`](user-guide.md); for *why* each choice was made see the decision records
[`adr/README.md`](adr/README.md) (one file per decision, with an index of what still holds); for
where each thing is in the code see [`code-map.md`](code-map.md); for how to contribute see
[`CONTRIBUTING.md`](../CONTRIBUTING.md). A
module's own responsibilities and invariants are its `//!` header, an item's details its `///`
doc — run `cargo doc --no-deps --open`.

**North star:** a private, self-sovereign viewer for your Bitcoin — trust your own node, leak
nothing. Every component described here and in its parts is shaped by it.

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
    lnd["Your Lightning node<br/>LND REST or Core Lightning clnrest<br/>v3 .onion (optional)"]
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
  ln -- "TLS + HTTP/1.1 over SOCKS5,<br/>a credential for the reads" --> tor
  tor -.-> lnd
```

Each box border is a trust boundary. The **browser** is trusted only with what the session
cookie unlocks (the guards stop other sites and DNS-rebinding pages — see
[Security model](architecture/security.md#security-model)). The **process** holds the decrypted config and the keyed DB
connection only while unlocked. The **files** are useless without the passphrase. The
**Electrum server** is trusted for data (that's why it must be yours), but every transaction it
sends is verified against its txid and every history against its status hash. **Your Lightning
node** (LND or Core Lightning), if connected, is reached with a credential that can only make the
app's reads — an LND macaroon (D45, D46, D48; eight reads) or a Core Lightning rune with the seven
reads (D62); its channel snapshot stays in memory, and LND's payments, invoices and channel
transactions are stored encrypted.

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
this entry page and its parts are the overview of how the modules work together.

### Contents

- [HTTP routes and the session model](architecture/http.md) — the endpoints, the guards, the session model, the config save, the idle auto-lock, errors.
- [Data at rest](architecture/data.md) — the vault and `history.db`, the key hierarchy, the schema, wallet identity and ownership.
- [Sync](architecture/sync.md) — the live engine, the store pipeline, the gap walk, live updates to the page, the portfolio, the retired Refresh.
- [The page](architecture/page.md) — the page's files and delivery, navigation and settings, `app.js`, the transaction history view, labels.
- [Privacy](architecture/privacy.md) — findings, coin privacy, the Privacy tab, the wallet fingerprint, published chain analysis, change found by its next spend, a coin's history.
- [Lightning](architecture/lightning.md) — the node, payments, watching its wallet, channel transactions, lightning privacy.
- [Security](architecture/security.md) — the security model and its threats, the limits and caps.
- [Testing](architecture/testing.md) — testing, the screenshots, the dev end-to-end run, measuring.

---

## Module map

One line per file, with its key items, is [`code-map.md`](code-map.md); each module's
responsibilities and invariants are its `//!` header (`cargo doc --no-deps --open`).

---

## Where to look next

- [`adr/README.md`](adr/README.md) — the decision records, with an index of each entry's status. The ones
  behind the architecture: [D14](adr/0014-loopback-bind.md) loopback; [D15](adr/0015-encrypted-vault.md) the vault;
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
  verified against Bitcoin Core vectors; [D36](adr/0036-documentation-redesign.md) the architecture's shape;
  [D38](adr/0038-pre-release-compatibility.md) which data opens (the pre-release compatibility policy); [D47](adr/0047-performance-unlock-and-page.md) performance (crash recovery at unlock, the page cache, v11, rendering only what's shown, the address ceiling). [D48](adr/0048-lightning-node-wallet.md) the node's on-chain wallet and its channel transactions (the confirmed import, v12); [D50](adr/0050-lightning-privacy.md) what your node shows an observer (v13).
- [`code-map.md`](code-map.md) — every file, its key items, where to start for a change.
- [`CONTRIBUTING.md`](../CONTRIBUTING.md) — the rules every change follows (security, tests,
  docs, gates).
