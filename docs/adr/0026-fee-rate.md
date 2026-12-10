# D26 — Fee rate: store vsize at sync; a capped, txid-verified fill-in for older txs; rate computed client-side
Status: Accepted · Date: 2026-11-01 · Revised by D27, D38 · Supersedes —

## Context

A fee in sats says little on its own: miners rank by **fee rate** (sats per virtual byte), so a
fee can only be judged against the tx's size. The size wasn't stored.

## Decision

- **Store vsize at sync.** In Pass 2 the parsed `bitcoin::Transaction` is in hand, so `tx.vsize()`
  (weight / 4, rounded up — BIP141's virtual size, which gives witness data its discount) goes into
  a `txs.vsize` column (schema **v6**) as part of the same atomic per-tx insert. Stored, not
  recomputed per request: the list would otherwise need the raw tx (which is not kept) or a node
  round-trip per row.
- **The rate is computed client-side.** The API returns facts — `fee`, `vsize` (`null` until
  known) and in the detail `tx_fee`; the page divides and formats (`12.4 sat/vB`, one decimal). No
  float or rounding policy in the API; a `null` reads "rate unknown" (D38).
- **Where it shows.** In a row, under the fee and under the **same rule as the fee** (D25: only
  when an input is yours) — the row is about what you paid. In the detail, the fee, vsize and rate
  are shown **whenever known**, received txs included: there they describe the sender's choice,
  which is useful (how urgent they were) and leaks nothing (it is public chain data). Hence the
  detail's extra `tx_fee` field, the fee whoever paid it, next to the row-rule `fee`.
- **Why.** Storing vsize once at sync gives every row a rate without another request or the raw
  transaction, while keeping the arithmetic and its presentation in one place.

## Alternatives considered

- **Re-fetch older transactions at unlock or migration.** Rejected: network at open goes against
  D17.
- **Derive vsize from stored rows.** Rejected: scripts and witnesses are not stored.
- **An unbounded one-shot fill.** Rejected: a first sync after an upgrade could take very long on a
  big history.
- **Compute the rate in the API.** Rejected: a float or rounding policy would live on the server;
  the page divides and formats from the facts.

## Consequences

Every transaction stored from schema v6 on has its vsize, so a row's rate needs no extra request.
Received transactions can show the sender's rate in the detail, which is public chain data. Rows
stored before v6 have `vsize` NULL and read "rate unknown" (D38); they are no longer filled in.
The fill-in's cap used to bound the extra Tor traffic of one sync (see Amendments), and the
client-side division keeps the API free of a rounding policy.

## Amendments

- **2026-11-01 — D27.** The fill-in ran at every catch-up of the live engine; the cap and the
  verification were unchanged. (The Sync button was later retired by D30.)
- **2026-11-10 — D38 removed the fill-in for older txs.** `fill_missing_vsizes` and
  `VSIZE_FILL_PER_SYNC` are gone; vsize stored at sync and the client-side rate stand, and a
  `null` vsize reads "rate unknown". D38 removed it as an upgrade path for rows no longer present,
  and a refusal keeps old data byte-identical. The removed step worked like this: rows stored
  before v6 had `vsize` NULL; after Pass 2, each sync re-fetched up to
  `VSIZE_FILL_PER_SYNC = 1 000` of them (newest first) through the existing batched
  `transactions_hex`, **verified each against its txid** (a substitute was refused like any fetched
  tx — the size had to come from the real tx), and wrote all sizes in one SQL transaction, only
  where still NULL (idempotent). Fetch-then-write
  meant a failure aborted the sync with nothing of the step written, and what Pass 2 stored stayed
  (D18). It ran *after* new txs so it could never cost them; the cap bounded the extra Tor traffic
  of one sync, and a long history completed over a few syncs.
