# D24 — One generic gap walk with a pluggable batched probe; Refresh batched; no naive high-water mark
Status: Accepted · Date: 2026-11-01 · Revised by D27, D30, D38 · Supersedes —

## Context

Refresh (`scan_portfolio`) asked the node one question at a time — `get_history` per address, then
`get_balance` + `listunspent` per used address — about 3 Tor round-trips per used address (371 for
100 used receive + 10 used change addresses, gap 20; minutes over Tor). The gap-limit rule also
lived in three copies: sync discovery, Refresh, and the local backfill walk.

## Decision

- **One walk** (`gap_walk::walk(derive, probe, gap_limit, batch)`): the probe answers a whole
  window of addresses at once with `Unused` / `Used(payload)`; the gap counter carries across
  windows; `MAX_ADDRESS_INDEX` via the checked `advance_index` is an error.
- **Probes.** The walk carries arbitrary payloads, which lets the same loop serve each caller. The
  batched `get_history` probe (sync, payload = history) was the first; D27's **subscribe probe**
  (status + subscription in one batched call, payload = status hash) replaced it for the live
  engine. The "a stored output pays it" probe (backfill, one SQL query per window) is gone with
  D38. Today `Worker::catch_up` (`chain/live/catch_up.rs`) is the only caller of `gap_walk::walk`.
- **No naive high-water mark.** "Resume each walk from the last used index" looks like a free
  speed-up but is wrong: old addresses keep receiving (address reuse, a payer reusing an old
  invoice), old UTXOs get spent, and payments can land inside a gap below the mark. A correct
  incremental scan must query **the same address set** as the full walk; what it can skip is
  *re-reading unchanged answers* — which is the status-hash probe.
- **Status hashes as the incremental answer.** Electrum's `blockchain.scripthash.subscribe`
  returns a hash of each address's history (`null` if unused) and notifies on change. Stored per
  address, it lets a reconcile ask only "what changed?" over the same address set. It plugs in as
  a probe of the generic walk (payload = status hash); this was planned as D19's foundation and
  became D27's subscribe probe.
- **Notifications are routed, not dropped.** `call()` / `call_batch()` skip lines whose id isn't
  theirs up to `MAX_SKIPPED_LINES`. With subscriptions those lines are notifications that are
  needed: they must be routed to a notification queue instead of dropped, and the skip cap must
  then apply only to genuinely unknown messages (neither a pending reply nor a known notification
  method).
- **Testing.** An in-process fake Electrum node (SOCKS5 + JSON-RPC over real transactions, a
  round-trip counter) makes sync testable end to end, including hostile replies;
  `examples/fake_electrum.rs` serves it for real-binary runs.

## Alternatives considered

- **The naive high-water mark** — resume each walk from the last used index. Rejected: address
  reuse, spent old UTXOs and payments inside a gap below the mark make it miss coins.
- **Per-address `is_used` / `get_balance` / `list_unspent` calls, and the `BalanceProvider`
  trait (D5/D9).** Removed (YAGNI): one implementation and no consumer left. A provider trait
  comes back the day a second backend is real.
- **Three copies of the gap-limit rule.** Rejected: sync discovery, Refresh and the local backfill
  walk disagreed; one walk has one definition.

## Consequences

A whole batch costs one round-trip per window instead of one per address: the historical Refresh
case above went from 371 to 8 round-trips (measured against the fake node). One gap-limit rule
serves every caller, and a probe can carry whatever payload the caller needs. An incremental
reconcile is possible without missing reused or newly funded old addresses, at the cost of storing
a status per address and routing notifications. The walk is unit-tested once against a fake probe;
the fake node covers the end-to-end path.

## Amendments

- **2026-11-01 — D27 and D30.** The live engine's subscribe probe replaced the `get_history` probe.
  Refresh and its batched scan were retired: Refresh (`scan_portfolio`) had batched tip → walk all
  wallets/chains → ONE batched `get_balances` + ONE batched `list_unspents` over every wallet's
  used addresses → a pure, checked fold into the same `Portfolio`, and that 371 → 8 round-trip
  measurement belonged to it. The per-address methods and the `BalanceProvider` trait went with
  it.
- **2026-11-10 — D38.** The upgrade backfill and its local walk (in `storage/ownership.rs`) are
  gone; `Worker::catch_up` is the only caller of `gap_walk::walk`.
- **2026-12-25 — recorded addresses widen the watch.** The live engine's catch-up starts each
  chain's cursor at the highest used index the walk probed or the store recorded for that wallet
  and chain, and extends the gap window before processing and seeding the pending overlay.
  Addresses found once stay watched across reconnects, unlocks, rescans and lower gap limits,
  and the unused addresses in between are subscribed too. Discovery's gap limit is unchanged;
  a recorded address emptied by a reorg loses its row and stops widening the window.
