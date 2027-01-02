# D31 — Pending transactions: tracked in memory by the live engine, handed to the store atomically; backend first, UI after the UX review (completing D27)
Status: Accepted · Date: 2026-11-01 · Revised by D32 · Supersedes —

## Context

The history view listed confirmed txs only (D25); the mempool showed as amounts and coins (D30),
never as *transactions*.

## Decision

- **Memory only.** Pending txs never enter the store (D18's completeness invariant and D27's "the
  store mirrors the chain" stay exact). The engine holds them; offline, failed or not Live, the
  API says `pending_available: false` — never an empty list pretending nothing is pending.
- **Detection from what the engine already reads.** The mempool txids come from the histories it
  fetches (entries at height `0` / `-1`), per address. The gap: a reopen with unchanged statuses
  fetches no history, so still-pending txs were unseen. The catch-up already asks every used
  address's balance; it now asks `listunspent` too (one more batched call) and fetches the history
  of each address showing **mempool activity** (pending sats, a pending coin, a stored coin being
  spent) — and of no other.
- **Assembly reuses the store pipeline.** Fetch batched and verify each txid; resolve the spent
  coins with the same resolver (store → memory → one batch of distinct parents), the memory being
  the tracked pending txs; classify with the same pure `classify.rs`, tagged against the engine's
  **full watched set** (a payment to a fresh gap-window address is yours before `addresses` records
  it). An unresolved coin has neither value nor known ownership: a coin of yours always resolves
  (a stored or pending tx of yours created it), so an unknown external value can't break a tx. **Depth 25**
  (Bitcoin Core's ancestor limit): an output's value lives in the tx that creates it, so one level
  of parents always suffices; past depth 25 in an unconfirmed chain — which no honest node reports
  — the coins are left unresolved instead of trusting the chain further.
- **Atomic hand-over.** A tx that confirms must leave the pending list and enter the history in the
  same step — never both, never neither. `apply_histories` calls a hook right after its SQL commit,
  **still under the DB lock**, that drops the round's confirmed txids from the pending set and
  records the store change as ONE version; the HTTP handlers read the pending snapshot inside
  their DB read (lock order DB → state everywhere). The pending set also excludes any stored txid
  (an address whose notification lags a block). A new `pending_version` tells the page when to
  reload the list. Eviction and RBF need nothing special: the address's status changes, the
  refetched history no longer lists the txid, a replacement is a new txid.
- **Bounds**, a node exceeding them misbehaving as elsewhere: 1 000 pending txs, 8 MiB of them,
  10 000 inputs to resolve per update, 100 000 seed `listunspent` entries.
- **API.** The list's first page (no cursor) gains `pending` (newest first seen first; `type, nets,
  net, fee, fee_shared, vsize, first_seen, height, replaceable, wallets`; the wallet filter
  applies) and `pending_available`; the cursor still pages stored txs only, so pagination is
  unchanged. The detail route falls back to a pending tx (`pending: true`, `first_seen`,
  `replaceable`, `height`; unknown values `null`).
- **Trust, said plainly.** An unconfirmed tx has no proof-of-work behind it; it is "as reported by
  your node" until mined, may be replaced (RBF) or dropped. The user guide says so.
- **Why.** A pending transaction is useful activity before it is final, but it is not chain data:
  keeping it in memory preserves the store's exactness while still showing it next to stored txs.

## Alternatives considered

- **Re-read every history at open.** Rejected: what the status hashes exist to avoid.
- **Store mempool txids.** Rejected: D18's completeness invariant; pending txs are not final.
- **Return an empty list when the engine is not Live.** Rejected: it would pretend nothing is
  pending; the API says `pending_available: false` instead.

## Consequences

Pending transactions appear next to stored ones without weakening the store: a tx is either
pending or stored, never both, and the hand-over is one atomic step. The engine fetches histories
only for addresses with mempool activity, and every list is bounded. The cost is an in-memory set
that a restart rebuilds, and a known gap: a reorg sending a stored tx back to the mempool is listed
pending one update later. An unconfirmed tx is presented as the node reports it, not as final.

## Amendments

- **2026-11-01 — D32 built the UI.** The backend came first with a placeholder; the Activity tab
  now shows a Pending group and the Overview a pending callout, so the placeholder is gone.
- **2027-01-02 — unconfirmed chains resolve to Bitcoin Core's cluster limit.** Bitcoin Core 31
  removed the 25-transaction ancestor limit and limits mempool clusters to 64 transactions by
  default, so `MAX_UNCONFIRMED_DEPTH` is 64. Past that depth a pending tx still resolves every
  coin whose parent is already one of the tracked pending txs, without a request; any other
  unresolved input stays unknown. An unresolved input is not necessarily someone else's: it may
  be one of yours past the limit or a parent the node did not serve.
- **2027-01-02 — the seed remembers addresses that had mempool entries.** A coin received and
  spent again in the mempool leaves its address with no unconfirmed balance and no listed coin,
  so the catch-up seed skipped its history. The worker now keeps `mempool_seen` (the
  scripthashes with mempool entries at its last successful update) across reconnects and always
  seeds those addresses; both rows stay listed after a reconnect. The mark stays in memory, so
  the same two rows are still missing after Lock and unlock until a confirmation or a rescan —
  a known limit, since remembering it across sessions would need a schema change.
- **2027-01-02 — a pending update retries when the mempool moves under it.** A tx that an
  address history listed may be evicted or replaced before the transaction request; the server
  then answers with an error, which used to end the session (Offline, a backoff and a full
  catch-up). On `ServerError` only, the update now reads the histories of the addresses with
  mempool entries again and redoes itself, up to `STATUS_RETRIES` times; a tx listed but never
  served still fails as before. It does not subscribe again: a subscribe reply counts the
  current status as announced, so a later confirmation might not be notified and stored.
