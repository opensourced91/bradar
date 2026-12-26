# D39 — Per-transaction privacy thresholds and the rule for change: only when the observer would be right
Status: Accepted · Date: 2026-11-10 · Revised by D52 · Supersedes —

## Context

D37's per-transaction findings needed numbers and a few shape decisions the design left open.

## Decision

- **Change identifiable is reported only when the observer would guess right.** Four observer
  heuristics each pick one output or abstain — *script type* (the one output with the inputs' type,
  all types known), *round payment* (every other output a non-zero multiple of **10,000 sats**,
  0.0001 BTC), *unnecessary input* (Nick 2015's "optimal change", as in BlockSci: with ≥ 2 inputs,
  the one output below the smallest input) and *reused address* (the one output paying an input's
  address, or one of yours that received before). A finding needs at least one pick and **every**
  pick on the real change; a pick on another output means the observer would be wrong or unsure
  about you — nothing is said. Someone else's address reuse is unknown to the app, so it never
  counts.
- **Coinjoin shapes.** *Whirlpool*: exactly 5 inputs and 5 outputs of one pool denomination
  (100,000 / 1,000,000 / 5,000,000 / 50,000,000 sats). *WabiSabi*: **≥ 50** inputs and outputs with
  **≥ 5** values each repeated **≥ 3** times — real rounds have hundreds of coins split into
  standard denominations, while a batched withdrawal (many outputs, few inputs, one or two
  repeated values) and a small JoinMarket join stay out; an output counts as mixed when its value
  appears at least twice. *Generic*: **≥ 3** outputs of one value, at least as many inputs, one of
  them yours (two equal outputs happen by chance), with the published rule's extra conditions
  added by D52 (see Amendments). A coinjoin shape suppresses *merged coins* and *change
  identifiable* for that tx: its inputs come from many wallets by design.
- **Dust**: below the threshold (default 1,000 sats, 1–100,000, Settings → Privacy), only when none
  of the inputs is yours and the tx isn't a coinbase.
- **Script fingerprint** reads the wallet's **descriptor** (multisig under any script type,
  `sh(wpkh)`), never the address prefix. The wallets' script kinds travel in the `HistoryIndex`
  with the receive counts: everything a rule knows beyond the tx itself is gathered before any
  rule runs, so every rule stays a pure function.
- **Data, not words.** The JSON carries a kind, its data and the coins it points at; the page
  writes the sentences (one place for wording, nothing to translate or escape on the server). The
  coinjoin kind is the field `coinjoin` (`kind` is the tag).
- **Why.** A privacy finding is only useful if it is true: the app knows the real change, so it can
  withhold a claim whenever the observer would be wrong or unsure. The coinjoin shapes are sized
  to real rounds, not to any transaction with repeated outputs.

## Alternatives considered

- **Report change when only some of the observer's picks land on the change.** Rejected: a pick on
  another output means the observer would be wrong or unsure about you, so nothing is said.
- **Treat any transaction with two equal outputs as a coinjoin.** Rejected: two equal outputs
  happen by chance.
- **Read the script type from the address prefix.** Rejected: the parsed descriptor knows the
  wallet's script kind, and a prefix can be misleading.

## Consequences

A change finding appears only when every observer heuristic that picks an output picks the real
change, so the app never tells the user an observer would know something it wouldn't. The cost is
fewer findings than a looser rule would give. The WabiSabi shape is narrow enough to exclude a
batched withdrawal and a small JoinMarket join, while the generic branch covers smaller
equal-output joins. Dust, script fingerprint and the coinjoin kind read from data the app already
has, and the rules stay pure: the history index carries the wallet script kinds, and the page
writes the sentences from a kind and its data.

## Amendments

- **2026-11-19 — D52 made the generic *n equal outputs* branch stricter.** Every condition of the
  published rule must hold: no output address twice and none equal to an input's; no `OP_RETURN`
  output; inputs : outputs between 1:5 and 5:1; the distinct input values plus the distinct output
  values **at most half** of all inputs and outputs. Two choices follow from the store: it keeps no
  scripts, so an output with **no address and a value of 0** is taken as the `OP_RETURN`; an input
  of unknown value counts as one more distinct value (unknown never makes a coinjoin more likely).
  The rule's "at least 5 inputs and 5 outputs" is left out: D39's three equal outputs already admit
  smaller joins. Whirlpool and WabiSabi are unchanged. No existing test vector changed verdict (each
  generic join in the tests has one input value and few output values, distinct or no addresses);
  the new case — an exchange batch with 4 equal payouts among 20 outputs from 4 inputs, a coinjoin
  under the old rule — no longer is: its payout is noted and nothing is suppressed.
- **2026-12-25 — A coinjoin needs other people's inputs.** No coinjoin of any kind — Whirlpool,
  WabiSabi or generic — is recognised when every input is yours: a split of your own coins is a
  spend of yours, whatever its outputs look like, so merged coins, KYC merges, change, wallet
  fingerprint, deposits and close-in-time analysis see it.
- **2026-12-25 — A join of one denomination plus change is recognised by ownership; the rule is
  D52's (see its same-date amendment).**
- **2026-12-27 — The change of a move between your own wallets counts.** Moving part of a coin
  to another of your wallets produces the same transaction bytes as a payment to a stranger, so
  an observer can pick the change the same way. When every output is yours and there are at
  least two, the single output on the change chain is the real change for `change_identifiable`:
  the change is linked to your inputs and carries the same notes as a payment's change (the KYC
  link included). The other output — the coin that arrived in your other wallet — stays unlinked:
  an observer takes it for someone else's. `real_change` stays unchanged: the next-spend
  questions to your server and the change-position habit keep using it, so self-transfers still
  skip both; a single-output spend is still a sweep or consolidation, not a change.
