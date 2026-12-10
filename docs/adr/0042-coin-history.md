# D42 — A coin's history: the largest coin as the main line, branches not followed, 50 steps, an arena
Status: Accepted · Date: 2026-11-15 · Revised by D58 · Supersedes —

## Context

D37's Privacy tab, second part, decided 2026-11-15 from a mockup: the coin at the top right, steps going
down and to the left, the oldest at the bottom left. A coin's history is the chain of steps back
through your transactions; the page has to explain where a coin came from without turning a small
history into a diagram as large as the wallet.

## Decision

- **A page, "History of a coin"**, opened by *Show history* in a coin's notes on Coins and on a
  coin's row in a Privacy group card (`#coins/history/<txid>:<vout>`, `#privacy/…`; the opening
  tab stays current, a back link returns to it). A summary (how many transactions, how often
  privacy was lost and gained), then the coin and its steps **newest first**. Each step shows its
  kind, date (not a number), title, amounts, the notes it **added** (amber) and, for a
  coinjoin's mixed output, **Gained** (teal, the only use of `--gain`). Its details list coins in
  and out with their part, the fee and rate, and a link to Activity. The page ends with *From
  outside*. At phone width it is one column. *Hide amounts* masks every amount and label. No
  score, never red.
- **The main line follows the largest coin** a step spent (by value); a tie goes to the oldest
  (lower block; pending last), then to the smaller `txid:vout`. Following the largest keeps the
  main line on where most of the value came from, and the rule is deterministic.
- **Side branches are listed, never followed.** Each other coin of yours a step spent is shown
  with its one creating step (kind, label, origin, amount, notes added) and *Show its history*.
  Following every branch would turn a few steps into a tree as large as the wallet; one click
  opens any of them as its own history.
- **50 steps** on the main line at most, then *Older steps not shown* — enough for any real
  coin, bounded work per request.
- **Any coin, held or spent, pending included** — so a branch, or a coinjoin's change you still
  hold (a Caution with *Show its history* on the coinjoin step), opens its own history.
- **Notes per step reuse the per-transaction and per-coin findings**, no new heuristic: the findings of that tx
  pointing at the coin it made, those about the whole spend (merged coins, KYC + non-KYC merged,
  script fingerprint), and a peel chain at that coin. A coinjoin's *mixed* note becomes the
  `gained` marker (data). Step kinds come from the per-transaction coinjoin detection and from your inputs
  and outputs (received, payment with change, spent together, consolidation, to yourself), as a
  tagged enum the page reads from one table, so a new kind needs no redesign.
- **Endpoint** `GET /api/privacy/history?coin=<txid>:<vout>`: session-gated (401), strict
  reference (64 lowercase hex, `:`, a `u32` without sign or leading zero → else 400), not yours
  or not in the history → 404. Computed on request from the same rows as `GET /api/privacy`
  (`history::load` now also reads each tx's block time, fee and vsize). Nothing persisted, no
  network request.
- **Pure code in `privacy/provenance.rs`**: an **explicit loop** with a visited set, not
  recursion. The result is an **arena** (`Vec<Step>` with `prev` / `branches` indexes), not a
  tree of `Box`es: the walk keeps no borrow while it grows, and the JSON is a flat list.
  *(Decided 2026-11-15.)*
- **The staircase spans the column** *(2026-11-15, polish)*: the coin's card is flush with the
  right edge (`o8` = the column minus a card) and the oldest step flush with the left (`o0`),
  the end pill under it. A row moves left by at most half that room, so the connector always
  meets the card above; a long history (up to 50 steps) keeps the same diagonal with smaller
  steps, rows sharing one of the nine levels. Side branches no longer reserve room on every
  row: each goes beside its step on the side with space (left of a card in the right half,
  right of one in the left half), and below it when there is none.

## Alternatives considered

- **Follow every branch.** Rejected at the time: it would turn a few steps into a tree as large
  as the wallet. Each branch instead opens as its own history on one click. D58 later revised
  this decision to a tree, with sideways scroll and zoom.
- **Recursion.** Rejected in favour of an explicit loop with a visited set.
- **A tree of `Box`es.** Rejected in favour of an arena: the walk keeps no borrow while it grows,
  and the JSON stays a flat list.

## Consequences

The 50-step cap bounds the work per request, and a history longer than that says *Older steps not
shown*. A side branch is always one click from its own history instead of enlarging this one.
The arena keeps the walk free of borrows and makes the JSON flat, at the cost of index fields
(`prev` / `branches`) instead of pointers. The page has a single table for step kinds, so a new
kind needs no redesign. **D58 revised this decision:** every branch is followed (a tree, sideways
scroll and zoom); the 50-step cap counts every branch; the staircase layout is gone.
