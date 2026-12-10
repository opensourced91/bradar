# D14 — Web dashboard binds to 127.0.0.1 (loopback) ONLY, never 0.0.0.0
Status: Accepted · Date: 2026-08 · Revised by D17, D30, D32 · Supersedes —

## Context

The dashboard is served by `axum`. Binding it to `0.0.0.0` would expose the whole financial dashboard to the LAN/internet.

## Decision

The dashboard must bind to loopback (`127.0.0.1`) so only the local machine can reach it — the web equivalent of watch-only. No auth is needed *because* nothing else can connect. Assets are self-contained (inline CSS/JS, no CDN) per artifact-CSP hygiene. The engine stays **blocking**; the async handler bridges via `tokio::task::spawn_blocking` (no async rewrite of `ElectrumClient`).

v1 is scan-on-load (the page waits on the Tor scan) + per-wallet balances + a UTXO table (it adds `blockchain.scripthash.listunspent` and tip height for confirmations). It is structured so a later background-scan-into-cache (shared state behind a `Mutex`) is an addition, not a rewrite.

## Alternatives considered

- Binding to `0.0.0.0` was rejected: it would expose the dashboard to the LAN/internet.
- Rewriting `ElectrumClient` as async was rejected: the engine stays blocking and the handler bridges with `tokio::task::spawn_blocking`.

## Consequences

Only the local machine can reach the dashboard, and no authentication is needed because nothing else can connect. The first version waits on the Tor scan before it can render, a cost the later store-first view (D17) and live engine (D27/D30) remove. The blocking engine needs no async rewrite, and the cache is a later addition.

D17, D30 and D32 revised the view: scan-on-load became the store-first view (D17) fed by the live engine (D27/D30); the inline CSS/JS moved to same-origin files so the CSP needs no `'unsafe-inline'` (D32). The loopback-only bind stands.
