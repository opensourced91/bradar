# Design decisions

B-Radar's design decisions as architecture decision records (ADRs): one file per decision,
`NNNN-slug.md`. The numbers never change — `D44` is `0044-hardening.md` — so the `D#`
references in code, docs and commits stay valid.

Each ADR has one template:

```
# D44 — <title>
Status: Accepted · Date: <first decided> · Revised by D59 · Supersedes —
## Context
## Decision
## Alternatives considered
## Consequences
## Amendments
```

An ADR's body is fixed once accepted. A later change is a dated `## Amendments` entry; a
replacement is a new ADR that says `Supersedes Dn`, and the old one's status becomes
`Superseded by Dm`. New ADRs take the next free number.

Every ADR is public: decisions about how the repository is worked on use general terms a
contributor can apply, and what is not a property of B-Radar itself stays out. An ADR with nothing
general left keeps its file, status `Superseded`, with one neutral paragraph (D4).

## Index

| D# | Decision | Status |
|---|---|---|
| [D1](0001-watch-only-xpub-input.md) | Watch-only, xpub input, never private keys | revised by D12 |
| [D2](0002-language-rust.md) | Language: Rust | active |
| [D3](0003-bitcoin-crate.md) | Use the `bitcoin` crate (rust-bitcoin), v0.32.101 | active |
| [D4](0004-milestone-roadmap.md) | Milestone roadmap | superseded |
| [D5](0005-balance-data-source.md) | Balance data source: own node over Tor first; abstract behind a trait | revised by D24 |
| [D6](0006-public-test-vectors.md) | Develop against public test vectors, not the real xpub | active |
| [D7](0007-living-docs.md) | Maintain living docs + version control | revised by D63 |
| [D8](0008-private-config.md) | Connection/wallet config is private and external (never committed) | superseded by D15 |
| [D9](0009-solid-and-yagni.md) | SOLID *and* YAGNI guide the design, as co-equals (Rust-idiomatic) | revised by D24 |
| [D10](0010-electrumclient-name.md) | Name the type `ElectrumClient`, not `FulcrumClient` | active |
| [D11](0011-clippy-rustfmt-unsafe.md) | Adopt Clippy + rustfmt; forbid `unsafe` | active |
| [D12](0012-output-descriptors.md) | Output descriptors replace bare xpubs as the wallet input format | active |
| [D13](0013-bitcoin-only-scope.md) | Scope: a sovereign **Bitcoin** tool (on-chain + Lightning), not a multi-chain tracker | active |
| [D14](0014-loopback-bind.md) | Web dashboard binds to 127.0.0.1 (loopback) ONLY, never 0.0.0.0 | revised by D17, D30, D32 |
| [D15](0015-encrypted-vault.md) | Encrypted vault (passphrase) replaces `config.toml`; config entered in the UI | revised by D23 |
| [D16](0016-encrypted-history-store.md) | Persistent, encrypted transaction-history store + a "control" (enter/exit) model | revised by D23 |
| [D17](0017-store-first-dashboard.md) | Dashboard is store-first: render from `history.db`, then reconcile with a live scan | revised by D27, D30 |
| [D18](0018-complete-final-transactions.md) | History store holds only COMPLETE, FINAL transactions; fees computed at sync | revised by D26, D27, D33 |
| [D19](0019-sync-engine-target.md) | Sync-engine target: store-first dashboard + a live layer; store only *deeply* confirmed txs | revised by D27 |
| [D20](0020-own-socks5-client.md) | Own minimal SOCKS5 client instead of the `socks` crate | active |
| [D21](0021-wallet-identity.md) | Wallet identity = canonical descriptor checksum; ownership derived via `addresses`; removing a wallet forgets it | revised by D38, D44 |
| [D22](0022-data-directory.md) | Fixed per-user data directory (0700), `--data-dir` override, one-time move | revised by D38 |
| [D23](0023-db-key-vault.md) | Random DB key held in the vault; raw-key SQLCipher; automatic migration; passphrase change re-encrypts only the vault | revised by D38 |
| [D24](0024-gap-walk.md) | One generic gap walk with a pluggable batched probe; Refresh batched; no naive high-water mark | revised by D27, D30, D38 |
| [D25](0025-transaction-history-view.md) | Transaction history view: one type per tx, the amount per view; confirmed only; cursor pages; no third-party explorer links | revised by D31, D32, D44 |
| [D26](0026-fee-rate.md) | Fee rate: store vsize at sync; a capped, txid-verified fill-in for older txs; rate computed client-side | revised by D27, D38 |
| [D27](0027-live-engine.md) | The live engine: automatic sync while unlocked; store at 1 confirmation with status-driven correction (REVISES D19) | revised by D29, D30, D38 |
| [D28](0028-idle-auto-lock.md) | Idle auto-lock: default 15 min, 1–720, human activity only | revised by D30 |
| [D29](0029-onion-only-tor-proxy.md) | Electrum host: a v3 `.onion` only; Tor proxy: on this machine only | revised by D32, D38 |
| [D30](0030-live-updates-sse.md) | Live updates: Server-Sent Events, a status pill, the pending overlay's coins; Refresh and Sync retired (the page side of D27) | revised by D32 |
| [D31](0031-pending-transactions.md) | Pending transactions: tracked in memory by the live engine, handed to the store atomically; backend first, UI after the UX review (completing D27) | revised by D32 |
| [D32](0032-tabbed-dashboard.md) | Tabbed dashboard aligned with the Bitcoin Design Guide; CSP without `'unsafe-inline'`; server-side QR; receive addresses capped at the gap limit (UX review; the UI of D27's live layer) | revised by D35, D41, D42, D51, D58 |
| [D33](0033-inputs-fill-in.md) | Inputs stored before schema v2 are filled in by the catch-up (Pass 3b); the page says "Not loaded yet", never a zero | revised by D38 |
| [D34](0034-labels-bip329.md) | Labels: BIP329 records in `history.db` (v8), inherited for display, searchable, exported encrypted by default and imported in two steps | active |
| [D35](0035-multisig-vectors.md) | Multisig verified against Bitcoin Core v31.2.0 vectors, at five indexes, with public test keys only | active |
| [D36](0036-documentation-redesign.md) | Documentation redesign: an overview-first architecture with Mermaid diagrams, tables for routes, limits and threats, and an index of decisions | revised by D63 |
| [D37](0037-privacy-metrics-design.md) | Privacy metrics design: a mirror, not a judge — local heuristics graded against what you know, findings not a score | revised by D39, D43 |
| [D38](0038-pre-release-compatibility.md) | Pre-release compatibility: upgrade only from the previous version; refuse older data unchanged | active |
| [D39](0039-privacy-thresholds.md) | Per-transaction privacy thresholds and the rule for change: only when the observer would be right | revised by D52 |
| [D40](0040-per-coin-privacy.md) | Per-coin privacy: notes, links an observer would make, origin tags in labels, an endpoint of its own | revised by D41, D52, D67 |
| [D41](0041-privacy-tab.md) | Privacy tab: groups named by their oldest coin, why coins are linked, advice as data, one endpoint | revised by D52, D67 |
| [D42](0042-coin-history.md) | A coin's history: the largest coin as the main line, branches not followed, 50 steps, an arena | revised by D58 |
| [D43](0043-wallet-fingerprinting.md) | Wallet fingerprinting: own spends only, traits not names, schema v9 filled by a rescan, not a fill-in | revised by D44, D52 |
| [D44](0044-hardening.md) | Hardening: a second credential next to the cookie, one instance per data folder, a pinned vault cost, the vault written before the purge | active |
| [D45](0045-lightning-read-only-node.md) | Lightning, reading the node: your own LND, read-only, over Tor — a macaroon for exactly five calls, the onion as authentication, in memory only | revised by D46 |
| [D46](0046-lightning-payments.md) | Lightning payments and invoices, copied into history.db, checked page by page, one node at a time | revised by D48 |
| [D47](0047-performance-unlock-and-page.md) | Performance: crash recovery at unlock, a page cache, schema v11, render only what's shown, the address ceiling | active |
| [D48](0048-lightning-node-wallet.md) | The Lightning node's on-chain wallet watched by a confirmed import, channel opens and closes tagged on-chain | revised by D49, D50 |
| [D49](0049-node-wallets-marked.md) | Node wallets marked: kept out of Receive; a single-path change chain recorded as change | active |
| [D50](0050-lightning-privacy.md) | Lightning privacy: what your node shows an observer — schema v13 recorded while open, no new permission | active |
| [D51](0051-receive-qr-api.md) | The Receive QR code through `api()`: one rule for page requests to gated routes, four guards | active |
| [D52](0052-chain-analysis-rules.md) | What published chain analysis adds, from data already stored: six rules, no new request | active |
| [D53](0053-next-spend-change.md) | Change found by its next spend: your own server only, capped, cached, schema v14 | active |
| [D54](0054-test-file-layout.md) | Tests in a file beside their module, shared test fixtures, `AppError`'s constructors | active |
| [D55](0055-one-area-one-folder.md) | One area, one folder under `src/`; `main.rs` is startup, the HTTP layer is `server/` | active |
| [D56](0056-app-js-parts.md) | `/app.js` assembled from parts at compile time; page tests and the live engine in files by area | active |
| [D57](0057-one-home-per-explanation.md) | One home per explanation; `docs/code-map.md` and `tools/gates.sh` | revised by D63 |
| [D58](0058-ux-ui-redesign.md) | UX/UI redesign: five tabs and a Receive button, Settings in five, one Activity feed, a coin's history as a tree, long lists folded | active |
| [D59](0059-reliability.md) | Reliable when trusted infrastructure fails, stalls or grows large — not defended against a Byzantine node | active |
| [D60](0060-name-b-radar.md) | The name: B-Radar (`bradar`) | active |
| [D61](0061-change-loop-github.md) | The change loop on GitHub | superseded |
| [D62](0062-core-lightning-clnrest-rune.md) | Core Lightning: clnrest and a seven-method rune, one Lightning slot, forward-only history | active |
| [D63](0063-decisions-as-adrs.md) | Decisions as architecture decision records | active |
| [D64](0064-blocking-node-client.md) | A blocking node client, not async | revised by D27 |
| [D65](0065-continuous-integration.md) | Continuous integration on hosted runners | active |
| [D66](0066-visible-public-keys.md) | A coin's public key visibility: a separate fact, not a privacy level | active |
| [D67](0067-kyc-sources.md) | KYC sources: which source can link which of your coins | active |
| [D68](0068-github-release-builds.md) | GitHub builds the release downloads and prepares a draft | active |
