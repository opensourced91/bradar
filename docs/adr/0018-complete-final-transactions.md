# D18 — History store holds only COMPLETE, FINAL transactions; fees computed at sync
Status: Accepted · Date: 2026-09-09 · Revised by D26, D27, D33 · Supersedes —

## Context

The history DB (D16) needs a rule for what a stored row means. A partial row would force a backfill or reconciliation pass; a confirmed transaction with no `block_time` would break time-based views.

## Decision

The history DB (D16) never holds a partial row and never needs a backfill/reconciliation pass: a stored transaction carries **all** its information at write time. The principle: "if we store it in the DB, it's because we have all the info."

- **Completeness invariant**: if a tx row exists, it is complete and final. No provisional rows, no later "fill in the missing field" step, ever.
- **Only confirmed txs are stored**: `sync` skips `height <= 0` (mempool) txs entirely. A stored tx is therefore immutable, so the incremental `tx_exists` skip is sound and **no unconfirmed→confirmed update path is needed**. Pending/mempool activity surfaces only via the live scan; the stored history = *settled* events.
- **`block_time`: retry, then raise.** Replace the old `client.block_time(..).ok()` (which silently stored NULL and, being incremental, never retried) with: retry the header fetch N times; if it still fails, the node link is persistently broken → **stop the sync, keep the complete txs already stored** (each insert autocommits; incremental resume is cheap) **and return `Err`**. Never store a confirmed tx with NULL `block_time`. (The same fail-policy `transaction_hex` already follows via `?`.) Result: `block_time` is never NULL for stored rows.
- **`fee` computed at sync, at write time.** `fee = Σ(input prev-output values) − Σ(this tx's output values)`. A transaction does **not** carry its input amounts — only pointers `(prev_txid, prev_vout)` — so each input value is resolved from the **stored `outputs` table** when the parent is already tracked (the common case for the user's spends → **zero extra fetches**), and by **fetching the additional parent transaction(s)** from the node when an input's prev-output isn't stored (mixed-ownership inputs: coinjoin, co-signing, an imported coin). Coinbase txs (placeholder all-zero input) → `fee = 0/None`. The computed fee is written to `txs.fee` complete, so it is never backfilled.

## Alternatives considered

- Storing partial rows and filling in fields later was rejected: a stored row carries all its information at write time, so no backfill or reconciliation pass is needed.
- Storing mempool transactions was rejected: a stored transaction is final, so the incremental `tx_exists` skip is sound and no unconfirmed→confirmed update path is needed.
- The old `client.block_time(..).ok()` behaviour was rejected: it silently stored NULL and, on an incremental sync, never retried. A confirmed transaction must never be stored with NULL `block_time`.

## Consequences

Balances, UTXOs, fees and future provenance queries are derivable from stored data alone, and the `block_time IS NOT NULL` guard in `balance_over_time` becomes redundant. The cost is that a persistently missing header stops the sync (keeping complete rows already stored), and a fee for a mixed-ownership input needs extra parent fetches.

D26, D27 and D33 revised this: a stored row can now change — its height moves or it is deleted when the chain says so (D27), and two capped, verified fill-ins complete older rows (`vsize`, D26; input value/address, D33). "Complete" still holds for every row stored since v6; mempool txs still never enter the store.

## Amendments

**2026-11-01 — input values and addresses.** The deferred implementation nuance — whether to also persist a fetched foreign parent's prev-output row so a re-sync needn't refetch it (an optimization, not part of this decision) — was closed by schema v2, which stores each input's spent value and address. Rows stored before v2 are completed by the catch-up's input fill-in (D33) — a re-sync never rewrote stored txs.
