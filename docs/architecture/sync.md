# Architecture: Sync

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## The live engine (`chain/live.rs`, D27)

While the app is unlocked, the store keeps itself in sync — and mirrors the chain, reorgs
included — with no button: a catch-up at open, then incremental updates driven only by the
node's subscription notifications. Rationale: [D27](../adr/0027-live-engine.md), [D30](../adr/0030-live-updates-sse.md),
[D31](../adr/0031-pending-transactions.md).

### Lifecycle and threads

`server::gate::open_session` (after setup or unlock, and after `reconcile`) calls
`live::Engine::start(config, db)`: one `std::thread` named `live-engine`, owning ONE
`ElectrumClient`. The HTTP layer keeps the `Engine` handle in the session; they share:

| Shared thing | What it carries |
|---|---|
| `mpsc` **command channel** | `Command::Stop`, `Command::Rescan { reply }` — `reply` is an `mpsc::Sender<Result<(), String>>` the engine answers when the rescan is done. |
| `Arc<Mutex<LiveState>>` | Phase, tip, the checked block (`checked_tip`), the pending overlay and pending txs, `version`, `store_version`, `pending_version`, `progress`, `last_contact`, and the `watch::Sender<LiveView>` it publishes on (D30) — locked only through `util::locked` (poison-tolerant) and only briefly. |
| `Arc<AtomicBool>` **rescanning** | Set by `Engine::rescan` (compare-exchange, so a second request while one is unanswered gets `None` → 409), cleared when the engine answers the waiting rescans or when the command cannot be sent. |
| `Arc<AtomicBool>` **stop flag** | Set by `Engine::stop` / `Drop` together with the Stop command. Shared with the engine's `ElectrumClient` too (`with_stop`, D44): every call checks it between reply lines and before each pipelined chunk and then returns `provider::Stopped`, and block times aren't retried after it — so a long batch (a rescan's refetch, thousands of txs over Tor) ends within one reply after a Lock instead of running on detached. |
| a "done" channel | Its sender lives in the thread: when the thread ends — however it ends — the receiver disconnects. `Engine::stop(wait)` waits on it with `recv_timeout(5 s)` (std's `JoinHandle` has no timed join), joins if it ended, else **detaches** (returns `false`; the HTTP response never hangs). |

**The write gate** makes a detached engine harmless: every DB write the engine does
(`apply_changes`, `record_addresses`, `clear_statuses`) first takes
the DB lock, then checks the stop flag, and refuses (`Stopped`) once it is set. Since a Lock / a
config save sets the flag *before* touching the DB, no engine write can land after it.

### Phases: the state machine

The state machine is drawn in the header of [`src/chain/live.rs`](../../src/chain/live.rs) (its one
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
  E->>N: server.version("", "1.4")
  N-->>E: server version, protocol 1.4
  Note over N,P: Catch-up — at open, after a reconnect, after an overflow, as a rescan
  E->>N: blockchain.headers.subscribe
  N-->>E: tip
  loop every wallet and chain, windows of 100
    E->>N: batched blockchain.scripthash.subscribe
    N-->>E: one status per address (null = unused)
  end
  E->>N: batched subscribe, gap window from the highest probed or recorded used index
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
each window of the walk or the gap-window extension, then `Processing { done, total }` per
chunk; leaving `CatchingUp` clears it.

1. `server.version("", "1.4")` — the first message of every connection, sent once (at open or
   after a reconnect; a catch-up after an overflow or a rescan reuses the connection). Protocol
   1.6 (ElectrumX 1.19 and later) refuses a client that sends anything else, and a second
   `server.version`; the empty client name leaves no app name or version in the server's log,
   and protocol 1.4 keeps the `blockchain.scripthash.*` methods the client uses (1.7 replaces
   them). Then `subscribe_headers` → the tip.
2. For each wallet and chain: the shared gap walk (`gap_walk::walk`) with the **subscribe
   probe** — one batched `blockchain.scripthash.subscribe` per window of 100 addresses, which
   both subscribes and returns each status (`null` = unused). Every probed address is now
   watched (`scripthash → wallet id, chain, index`), unused ones in the window included. The
   chain's cursor starts at the higher of the walk's probed used indices and the highest index
   the store recorded for that wallet and chain, and `Worker::extend` fills its gap window
   **before** processing and the pending seed: `gap_limit` unused addresses follow that cursor,
   subscribing the unused addresses in between too (Receive hands out the lowest unused one).
   An address found in an earlier session therefore stays watched across reconnects, unlocks,
   rescans and lower gap limits even when its status is unchanged; a recorded address emptied
   by a reorg loses its address row when processed, so later catch-ups no longer start their
   window from it. The gap limit's meaning for discovery (the walk) is unchanged.
3. Process only the addresses that need it (`needs_processing`, pure): the node's status
   differs from the stored one; or the stored one is `NULL` (never processed); or the address is
   recorded but its status is now `null` (its txs vanished).
4. Seed the pending overlay: unchanged statuses don't say which addresses have mempool entries,
   so one batched `get_balance` **and** one batched `listunspent` over every used address
   (≤ `MAX_SEED_OUTPUTS` = 100 000 entries) find those with **mempool activity** — a non-zero
   `unconfirmed` bucket, a height-0 coin, or a stored coin no longer listed (being spent) — and
   the addresses that had mempool entries at the last update in this session (`mempool_seen`,
   kept across reconnects); those, unless this catch-up already fetched them, get their history
   fetched (batched, verified against the walk's status) for their mempool entries (D31); then
   the overlay and the pending transactions are computed (below).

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
   are already used are processed in the same way (loop). The catch-up extends once before its
   first chunk and the pending seed (above); this loop keeps the window full as chunks move used
   addresses.

### The live loop

- `wait_notification(poll = 1 s)` — between waits the engine checks its commands, so a Stop is
  seen within a second when idle (during a call, the call's own deadline bounds the delay).
- On a notification it **coalesces** for `coalesce = 1 s`: the last status per scripthash, the
  last tip. A new tip updates the tip (and `version`) and starts the settle time (`block_settle`
  = 30 s), and a quiet moment after it names the tip as the checked block (a node may send the
  changed statuses after the header); statuses of watched scripthashes go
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
  too). At catch-up, the seed above refetches exactly the addresses with mempool activity,
  including those that had mempool entries at the last update in this session. The set of
  pending txids is the union, **minus any txid already stored** (an address whose notification
  lags a block must not resurrect a mined tx).
- **Assembly.** New txids are fetched in one batch (`sync::fetch_txs`, each **verified** to hash
  to its txid) and kept parsed in the worker (`pending_raw`, with `first_seen`) — across
  reconnects too, pruned to the current set at every update. Their spent coins go through the
  store pipeline's resolver: the store, then the tracked pending txs in memory (so a child
  resolves through its pending parent without a fetch), then one batch of distinct parents.
  `pending_tx::depths` counts each tx's depth in an unconfirmed chain; up to Bitcoin Core's
  default cluster limit (`MAX_UNCONFIRMED_DEPTH` = 64) a tx's spent coins resolve that way. Past
  it, a coin whose parent is already one of the tracked pending txs still resolves from memory
  with no request; any other unresolved coin stays unknown (value, fee, owner). Each update
  re-tags every tx against the engine's **full watched set** (`Watch::owners`: every subscribed
  address with its wallet and chain, fresh gap-window addresses included, not only `addresses`)
  and classifies it with `wallet/classify.rs`. An unresolved input has neither a value nor an
  owner, whether it is someone else's or one of yours the resolver could not reach; the
  classifier treats it as not yours and never meets an owned input without a value. Fields:
  `txid, height, first_seen, replaceable (tx.is_explicitly_rbf()), vsize, fee` (the tx's fee
  whoever paid it; `None` if any value is unknown) and the tagged rows.
- **Lifecycle.** Published with the overlay in one state update; `pending_version` moves only
  when the list changes (the page reloads on it). **Confirmation is atomic:**
  `sync::apply_histories` calls the engine's `Committed` hook right after its SQL commit,
  **still holding the DB lock**; `LiveState::commit` drops every txid the round saw confirmed
  (and their pending coins) and records the store change — ONE version, with
  `store_version == pending_version`. The HTTP handlers read the pending snapshot inside their DB
  read (DB lock first, state lock second — the engine's order), so they can never see a tx both
  stored and pending, nor in neither. Eviction and replace-by-fee change the addresses'
  statuses: the refetched histories no longer list the old txid (it goes), a replacement is a
  new txid (it comes). If the mempool drops or replaces a listed tx before it is fetched (the
  server answers `ServerError`), the update reads the histories of the addresses with mempool
  entries again and retries, up to `STATUS_RETRIES` times, without subscribing again (a new
  subscribe reply would count the change as already announced); still failing — a tx listed but
  never served — ends the session as before. Offline, Failed, or not Live: `pending_available:
  false` — never an empty list pretending nothing is pending.
- **Bounds** (a node exceeding them is misbehaving): `MAX_PENDING_TXS` = 1 000 pending txids,
  `MAX_PENDING_BYTES` = 8 MiB of tracked txs (serialized), `MAX_PENDING_INPUTS` = 10 000 inputs
  to resolve per update — on top of the client's 16 MiB per line.
- *Known gap (reorg):* a stored tx a reorg sends back to the mempool is deleted at its commit
  and listed pending at the overlay update right after — a moment "in neither" on that rare path
  only.
- *Known gap (Lock and unlock):* a coin received and spent again in the mempool leaves no
  balance change at its address; the seed still reads that address's history across reconnects
  (`mempool_seen`), but a new session after Lock and unlock has no memory of it, so both rows
  stay missing until either transaction confirms or a rescan. Remembering them across sessions
  would need a stored mark (a schema change).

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
[Lightning payments](lightning.md#lightning-payments-d46)).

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
| `locked after inactivity` | auto-lock (from `server::session::auto_lock_tick`, run by the 30 s task and by `server::gate::require_session`) |
| `session: refused GET /api/live (401: …)` | a request to a session route without this session's cookie **and** page key (from `server::gate::require_session`, D51): the route's pattern only — a page left open after Lock says it once or twice |

**Known limits.** A connect (proxy + Tor circuit) can take up to ~130 s and isn't interruptible,
so a Stop during it detaches the thread (the write gate holds). A block replaced by another at
the *same* height that still contains our tx leaves the status — and so the stored `block_time`
— unchanged (seconds to minutes off) until a rescan from scratch, which fetches every
transaction and block time again.

The engine's bounds are in [Limits and caps](security.md#limits-and-caps).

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
pairs so its probe knows each address's index. The live engine's watch extends past the walk's
gap from the highest used index (probed or recorded): see **Catch-up** above.

---

## Live updates to the page (`GET /api/events`, D30)

The page has no Sync or Refresh button: the server pushes the engine's state and the page
decides what to reload. Rationale: [D30](../adr/0030-live-updates-sse.md).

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
| `checked_tip` | The block up to which the store was last completely checked: the tip a catch-up ended well at, or while Live a new block's tip only once `block_settle` (30 s: ElectrumX sends the header first, then computes and sends the changed statuses within 30 s) has passed since its header and a quiet moment has no notification queued, every changed address announced before then stored; cleared when a rescan from scratch begins, kept while Offline, `None` after an unlock or a restart. The total's age uses it, never `tip`. |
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
- **One request at a time** (`oneAtATime`, D47). The portfolio, the chart (`/api/history`),
  Overview's recent rows and the transaction opened from a link use it: a call while one runs
  marks it and gets exactly one more after its answer, so the data shown is never older than its
  change. For the portfolio, the first state event of a page shares the load the page sent as it
  opened (both ask for "now"); startup fetches the portfolio once.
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
- On `locked` → forget this page's key if it is still the stored one, `/`. On an error the page
  asks `GET /api/live`: 401 → the same; otherwise it lets the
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
  the same last error is also printed as text under the pending line on Overview
  (`pendingCallout`) and under the Electrum server's state in Settings → Node (`#c-reason`),
  since the pill can't be focused; the offline countdown and "ago" are re-rendered every second:
  the countdown in 10-second steps (`fmtIn`), and "ago" as *a few seconds ago* under 10 s, then
  in 10-second steps under a minute, before minutes (so the live region isn't chatty; the same
  `fmtAgo` serves the Lightning status line). `asOfText` puts the total's age under it: while
  histories are being read, *still reading your history · this total can still change*; offline
  or stopped, *as of block N · last contact X ago* when `checked_tip` is known (the block up to
  which the store was completely checked — never the node's newer `tip`), else *from the history
  stored here · not fully checked with your node yet*; nothing otherwise.
- All server text reaches the DOM through `textContent`, `title` or `esc()`.
- Unlock and Lock use `fetch`, not a plain form post: under `Referrer-Policy: no-referrer` a
  navigational form POST carries `Origin: null`, which the Origin guard (correctly) refuses.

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
or the store changed. Under the total `asOfText` gives its age: while histories are read,
*still reading your history · this total can still change*; offline or stopped, *as of block N ·
last contact X ago* once `checked_tip` is known (the block up to which the store was completely
checked), else *from the history stored here · not fully checked with your node yet*.
Each request reads the stored UTXOs, the label index and the pending overlay while holding the DB
lock, taking the live-state lock second (the engine's commit order). It releases both locks before
the pure portfolio fold, so a request sees a confirmation wholly in the stored rows or wholly
still pending, never on both sides.

---

## The retired Refresh (D30)

The page's former **Refresh** and **Sync history** buttons are gone: the live engine keeps
everything Refresh showed up to date (with the pending coins in its overlay), and
`POST /rescan` replaces Sync. `GET /api/portfolio` and `POST /sync` answer **404**
(`server/tests/gate.rs` checks it). What was removed, and why: [D30](../adr/0030-live-updates-sse.md).
