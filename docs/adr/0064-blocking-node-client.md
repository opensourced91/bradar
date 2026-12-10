# D64 — A blocking node client, not async
Status: Accepted · Date: 2026-08 (recorded 2026-12-05) · Revised by D27 · Supersedes —

## Context

The HTTP server runs on tokio (axum), while `ElectrumClient` talks to one Electrum server over one
Tor connection with blocking I/O. The dashboard build had to choose how the async server calls the
blocking client: bridge to it, or rewrite the client as async.

## Decision

- **Keep `ElectrumClient` blocking**, and bridge to it from the async server with
  `tokio::task::spawn_blocking` (the error mapped to `String` inside the closure, so it is
  `Send`).
- **Why:** async buys I/O concurrency without threads, but the workload is one Tor connection
  doing sequential requests for one user, so there is no concurrency to exploit. `spawn_blocking`
  is the designed bridge and the simpler option: the proven blocking client stays unchanged and
  async stays in a thin adapter.

## Alternatives considered

- **Rewrite the client as async** (`tokio-socks` in place of the blocking SOCKS client, every I/O
  call `.await`ed, an async trait). Rejected: a rewrite whose async spreads through every caller,
  for a benefit the workload doesn't use.
- **Parallel queries for a faster scan.** Not needed now. If it ever is, threads
  (`spawn_blocking`, a pool or several connections) can do it without an async rewrite.

## Consequences

Short blocking work (one request batch, the KDF, a DB read) runs on tokio's blocking pool and
never stalls the async workers. The client's code stays simple synchronous Rust. A request on the
blocking pool can't be cancelled from the async side, so every blocking call needs its own
deadline.

## Amendments

**2026-11-01 — the live engine (D27).** The long-lived live engine kept the blocking client too,
on its own `std::thread` (not `spawn_blocking`, whose pool is for short jobs), with a command
channel and a shared state. Subscriptions didn't need async either: the idle wait is a short socket
timeout (`wait_notification`), so the thread still checks its commands every second.
