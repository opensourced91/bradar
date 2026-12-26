# D27 — The live engine: automatic sync while unlocked; store at 1 confirmation with status-driven correction (REVISES D19)
Status: Accepted · Date: 2026-11-01 · Revised by D29, D30, D38 · Supersedes —

## Context

Syncing was a button: nothing new appeared until the user pressed *Sync history*, pending coins
showed only after *Refresh*, and the store held any tx with `height > 0` with no way to notice a
reorg. D19 planned a live layer that stores only *deeply* confirmed txs (≥ 6) behind a per-height
block-hash window. This decision covers the server side; the page side followed in D30 and D31.

## Decision

- **An engine per unlocked session** (`live.rs`): a dedicated `std::thread` started after
  unlock/setup (after `reconcile`), owning ONE long-lived Electrum connection; commands over a
  channel (`Stop`, `Rescan { reply }`); a shared, poison-tolerant `LiveState` (phase `Connecting |
  CatchingUp | Live { tip } | Offline { retry_at, error } | Failed`, tip, pending per wallet, a
  `version` bumped on every change, monotonic across restarts). D29 added a sixth phase,
  `Misconfigured`; D38 removed it — a stored config that breaks D29 is refused at unlock instead.
  Why a thread and not a task: the client is blocking by design; a long-lived blocking loop
  belongs on its own thread, not on tokio's blocking pool.
- **Catch-up, then notifications.** At open and after every reconnect: `headers.subscribe`; the
  shared gap walk with a **subscribe probe** (D24b — status + subscription in one batched call);
  process only addresses whose status differs from the stored one (`NULL` = always); the vsize
  fill-in (removed by D38). Then only notifications drive work: coalesced per scripthash over
  ~1 s; gap windows extended as addresses become used; `server.ping` after 60 s idle; a
  notification-queue overflow → a full re-check. Notifications are routed, not skipped (D24c).
- **Status hashes, verified.** Electrum's status (sha256 over `tx_hash:height:` per history item
  in protocol order; `null` = no history) is implemented by us and every fetched history must hash
  to the announced status — a few bounded retries (activity can land between notification and
  fetch), then "node misbehaving" → reconnect with backoff. A status is saved (schema **v7**,
  `addresses.status`) only together with the store changes it stands for, in ONE SQL transaction —
  so an interrupted catch-up keeps exactly the progress it made, and a second open with nothing
  changed fetches no history at all.
- **The store mirrors the chain — REVISES D19.** Txs are stored at **1 confirmation**; processing
  an address applies three rules: a confirmed tx not stored is stored (the existing complete,
  txid-verified pipeline — D18's completeness invariant holds); a stored tx at another height is
  **moved** (height + block time); a stored tx touching the address that is no longer confirmed in
  its history is **deleted** with its rows (its children vanish the same way). **No
  deep-confirmation tier, no header table:** status notifications already reveal reorgs — a reorg
  changes the history, hence the status, of every address it touches — and the stored statuses
  reveal them after a reconnect too (the catch-up compares every status). D19's tier would have
  hidden every coin for ~1 h and needed a second mechanism (hash per height, walk-back) for what
  statuses already tell. D18's "a stored tx never changes" becomes "a stored tx is complete and
  matches the chain"; the cost is that height/time of a stored row can change (and a row can go) —
  which is the truth.
- **Pending stays in memory.** Mempool txs never enter the store (D18). An in-memory overlay —
  batched `get_balance` over addresses with mempool entries (seeded at catch-up over every used
  address, since an unchanged status says nothing about the mempool) — gives pending sats per
  wallet, shown while Live in `/api/live` and `/api/portfolio/stored` (which also gets real
  confirmation counts from the tip).
- **Bounds and failure.** ≤ 600 history fetches/min in the live loop, ≤ 20 000 watched addresses,
  a 10 000-notification queue, ≤ 3 overflow re-checks/min; reconnect backoff 5 s → 5 min with
  jitter, reset after a successful catch-up. Errors → counts-only log + `Offline` + reconnect; the
  loop runs under `catch_unwind` → `Failed`, restarted by a Rescan. Stop is seen within a second
  when idle; Lock/auto-lock/config save wait ≤ 5 s, then detach — safe because every engine write
  passes a **write gate** (the stop flag, checked under the DB lock).
- **Integration.** Lock/logout/auto-lock stop the engine; a config save stops it, runs the existing
  verify → save the vault → purge order (D44 writes the vault before the purge), and restarts it
  with the config in force; changing the passphrase doesn't touch it. The network single-flight
  slot was retired by D30 with Refresh and `POST /sync`; a rescan is single-flighted inside
  `Engine::rescan`.
- **What follows.** D30: push to the page (SSE) + a status pill, remove Sync/Refresh, retire
  `scan.rs`. D31: pending transactions in the history view.
- **Why.** A long-lived connection and per-address statuses make the store follow the chain while
  the app is unlocked, without polling every address and without a deep-confirmation delay.

## Alternatives considered

- **D19's deep-confirmation tier** (store only txs at ≥ 6 confirmations, behind a per-height
  block-hash window). Rejected: it would hide every coin for ~1 h and need a second mechanism for
  what statuses already reveal.
- **A tokio task instead of a dedicated thread.** Rejected: the client is blocking by design; a
  long-lived blocking loop would occupy tokio's blocking pool.
- **Keep syncing on a button.** Rejected: nothing new appears until the user presses it, and a
  reorg goes unnoticed.

## Consequences

The store follows the chain while the app is unlocked, and a reorg is corrected at the next status
change or catch-up. Transactions appear at 1 confirmation instead of 6, and the height or presence
of a stored row can change — that is the chain's truth. The cost is a status per address (schema
v7), a long-lived connection with bounded reads, and an in-memory pending overlay. A connect (≤
~130 s over Tor) can't be interrupted, so a Stop during it detaches the thread (the gate holds); a
block replaced by another at the same height that still contains the tx keeps the old `block_time`
(the status is unchanged). A store write is always behind the write gate, so a detached engine
cannot write after a stop.

## Amendments

- **2026-11-01 — D29 and D30.** D29 added the sixth phase `Misconfigured`; D38 later removed it (a
  stored config that breaks D29 is refused at unlock). The first bridge was `POST /sync` =
  *rescan from scratch* (clear the statuses, full catch-up through the engine, wait with a time
  limit); Refresh (`scan.rs`) kept its own short-lived connection. D30 retired both, along with the
  network single-flight slot (its only users); a rescan is single-flighted inside
  `Engine::rescan`.
- **2026-12-26.** Every connection now waits for the `server.version` reply before catch-up
  (protocol 1.6), so a connect can take up to ~250 s over Tor instead of ~130 s.
