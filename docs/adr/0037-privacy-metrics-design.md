# D37 — Privacy metrics design: a mirror, not a judge — local heuristics graded against what you know, findings not a score
Status: Accepted · Date: 2026-11-03 · Revised by D39, D43 · Supersedes —

## Context

Privacy metrics had a list of features (classification, a per-coin score, a health summary) but no design.

## Decision

- **Goal.** Show what a chain observer could learn from your coins, and what to avoid when you
  spend them. A **mirror, not a judge**: it describes, it doesn't grade you. The app stays
  watch-only, so every piece of advice is something to apply in your signing wallet.
- **Threat model.** Main target: **chain analysis and public observers** (anyone reading the
  chain). Also **counterparties** — the payer or payee of a transaction, who see its other outputs.
  Already covered, not part of this decision: the **Electrum server** (your own node over Tor, D5/D29)
  and the **local device** (vault, encrypted history, auto-lock — D15, D16, D28).
- **Principles.**
  - **Local only**: computed from `history.db`; **no new network request**.
  - **Honest, probabilistic wording**: "an observer could conclude…", never "this is…".
  - **Graded against known truth**: unlike an outside observer, the app knows which output is
    really your change, so it can say whether a heuristic would guess right about you.
  - **No numeric score.** Findings with three levels — **Note**, **Caution**, **Exposed** — in
    amber, never red (the Bitcoin Design Guide keeps red for errors). A score would pretend to a
    precision the heuristics don't have and invite optimising a number.
  - **Computed on the fly**, never persisted: nothing new to keep, migrate or leak.
- **Data.** Already stored: inputs and outputs with values and addresses, fee, vsize, ownership and
  chain (receive/change), labels; the script type follows from the address. **Not stored**:
  `nVersion`, `nLockTime`, input `nSequence`, signatures — needed for wallet fingerprinting, so that
  waits for wallet fingerprinting and a schema change.
- **Per transaction.** Heuristics: **address reuse**; **merged coins**
  (common-input-ownership, CIOH); **change identifiable** — by a script-type mismatch, a round
  payment amount, an unnecessary input, a reused change address; **consolidation**; **dust**
  (default threshold 1,000 sats, configurable in Settings); **coinjoin detection** — Whirlpool's
  fixed pools, WabiSabi, and generic *n equal outputs* (which also covers JoinMarket); **script-type
  fingerprint** (multisig or nested scripts stand out — shown as a Note). UI: a **Privacy** section
  in the Activity transaction detail.
- **Per coin.** Each coin's level, its notes and what it is *linked with*; peel chains in
  your own history; **clusters** (union-find over CIOH + identifiable change); a Privacy column and
  filter on Coins; **origin tags** KYC / non-KYC carried as BIP329-compatible tags in labels (e.g.
  `#kyc`), so they survive an export.
- **A Privacy tab.** A summary, a cluster diagram, and advice such as "don't spend group
  A together with group B" and "keep the dust frozen".
- **Wallet fingerprinting.** Store `nVersion`, `nLockTime` and `nSequence` (a schema
  change). Older transactions are **not** filled in by a capped, txid-verified re-fetch: a rescan
  from scratch stores every transaction again (D43; D38 removed that kind of code).
- **Implementation.** The heuristics are **pure functions** in a `privacy/` module over the stored
  graph; the plumbing (routes, wiring) and the frontend consume them. No plan or decision wording
  appears in the UI.
- **Why.** The app knows more than an outside observer — in particular which output is really
  change — so it can grade a heuristic against the truth instead of guessing, and it can describe
  the risk without pretending to a score.

## Alternatives considered

- **A numeric score or grade.** Rejected: it would pretend to a precision the heuristics don't
  have and invite optimising a number.
- **Persisting findings.** Rejected: nothing new to keep, migrate or leak.
- **A remote or network analysis.** Rejected: it would add a request and break the local-only
  principle.

## Consequences

Findings describe what an observer could conclude, in three amber levels, and never rank the user
on a number. Everything is computed from the local store, so there is no new request and nothing
new to keep, migrate or leak. Grading against known change lets a finding be withheld when the
observer would be wrong or unsure. Wallet fingerprinting waits, because the needed
fields (`nVersion`, `nLockTime`, `nSequence`, signatures) are not stored; the steps after the
transaction view add per-coin notes, groups and a Privacy tab. The cost is that each view
recomputes its analysis, and the wording must stay probabilistic.

## Amendments

- **2026-11-10 — per transaction.** The concrete thresholds and shape rules are in D39; the heuristics are
  pure functions in `privacy/` over the stored graph.
- **2026-11-15 — D43 revised wallet fingerprinting.** Older transactions are not filled in by a capped re-fetch;
  a rescan from scratch stores every transaction again.
