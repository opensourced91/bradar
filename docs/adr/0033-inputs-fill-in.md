# D33 — Inputs stored before schema v2 are filled in by the catch-up (Pass 3b); the page says "Not loaded yet", never a zero
Status: Accepted · Date: 2026-11-01 · Revised by D38 · Supersedes —

## Context

Schema v2 added `inputs.value` and `inputs.address`, but rows stored before it kept both NULL. For
a coin of ours the API recovered them through the stored parent output (the `COALESCE` of D25), but
an **external** coin — someone else's input in a transaction that pays us — has no stored parent,
so the detail showed "no standard address" and an "unknown" amount *forever*: the engine never
re-reads a stored tx, and a rescan only clears statuses — it never rewrote a stored row either.
The label was wrong too: the data was simply never loaded. The original decision added a capped
fill-in for those rows; D38 removed that upgrade path (see Amendments).

## Decision

- **No fill-in.** Pass 3b (`fill_missing_inputs`, `INPUT_FILL_PER_CATCHUP`) is gone with D38: no
  stored input is left to fill, and data below the baseline is refused unchanged rather than
  repaired.
- **Fees stay as stored.** `txs.fee` was computed at sync from the values it resolved then (D18);
  nothing here recomputes it.
- **Ownership is free.** Ownership is derived through `addresses` (D21); `inputs.address` is one of
  the joined paths, so an address of ours in a stored input counts at once — tested.
- **Truthful labels.** An input of unknown value reads *Unknown coin — amount and address not
  stored*; a known value with no address reads *Non-standard script (no address)*; a pending tx's
  coin too deep to resolve (D31) reads *Unknown while pending*; a coinbase keeps *coinbase — newly
  mined coins*. An unknown value is never presented as zero.
- **Why.** A viewer must not invent a value or an address it does not have, and must not call missing
  data "unknown" forever when the truth is that it was never stored.

## Alternatives considered

- **A migration that fetches at open.** Rejected: network at unlock goes against D17.
- **Rewriting the whole tx through `apply_changes`.** Rejected: it would touch the fee, outputs and
  heights that are correct.
- **Leaving it to a rescan.** Rejected: a rescan doesn't rewrite stored txs, and it shouldn't have
  to.
- **An unbounded one-shot fill.** Rejected: a first catch-up could take very long.

## Consequences

Stored inputs that were never filled stay unknown, and the page says so instead of showing a zero
or an "unknown" that implies a failed lookup. Fees and ownership are untouched: a fee keeps the
value computed at sync, and an address of ours counts through the `addresses` JOIN. No request is
made to repair old rows; a database below the baseline is refused (D38) and is rebuilt by syncing
instead. The UI polish that shipped with the original change is recorded in Amendments.

## Amendments

- **2026-11-10 — D38 removed the capped fill-in.** The original Pass 3b (decided 2026-11-01) ran
  at every catch-up after the vsize fill-in ("Pass 3"): `sync::fill_missing_inputs` took up to
  `INPUT_FILL_PER_CATCHUP = 1 000` distinct **parents** of inputs with `value IS NULL` — newest
  spending tx first, coinbase inputs (all-zero `prev_txid`) never — and listed their incomplete
  inputs. A parent whose outputs were stored (our own coins) was read from the store; the rest were
  fetched in one pipelined batch, **each verified against its txid** (a substitute was an error).
  Each input took the parent's output at `prev_vout`: the value always, the address when the
  script had one (else NULL: a non-standard script). An index out of range was an error. Everything
  was written in ONE SQL transaction through the write gate, after every fetch succeeded;
  `UPDATE … WHERE value IS NULL` never overwrote, so it was idempotent. A failure wrote nothing,
  the catch-up failed like any other, and the next one retried. A fill bumped `store_version` (the
  page reloaded); the log said how many inputs were filled, counts only, only when there were
  some. The cap counted parents — a parent is what costs a fetch; several inputs of one parent cost
  one request. Placement was after the new txs and the vsize fill-in, so repairing old rows could
  never delay or fail what was new, and before the pending overlay, which doesn't read them. The
  label then read *Not loaded yet — filled in automatically after the next catch-up*; D38 changed
  it to *Unknown coin — amount and address not stored*, because the fill-in was an upgrade path
  for data no longer present.
- **2026-11-01 — UI polish shipped with the change.** Wallet cards below the chart, compact, at
  most four per row; chart ticks at 1/2/5 × 10ⁿ in the current unit and dates with the year when
  the range spans several years; fees always in sats (the rate masked with the amounts); the
  receive address in whole groups of four on one or two balanced lines; a neutral *Confirmed*
  badge (green stays for received amounts); a pending coin's age "—"; and no mention of future
  plans anywhere in the UI.
