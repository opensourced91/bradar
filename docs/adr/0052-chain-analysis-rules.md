# D52 — What published chain analysis adds, from data already stored: six rules, no new request
Status: Accepted · Date: 2026-11-19 · Supersedes —

## Context

Decided 2026-11-19. Six of seven items were reviewed against an open-source analysis tool's
published rules; the seventh — change found by its next spend — needs queries to your own
Electrum and a schema change, and became D53.

## Decision

- **The frame is unchanged (D37).** A mirror, not a judge: Note · Caution · Exposed, no score,
  amber never red, *an observer can / would*. Pure functions, data in and data out; the page
  writes every sentence. **No new request, no schema change, no new dependency**: everything is
  computed from what `history.db` v13 already holds. **No software names**, anywhere — traits
  only (D43). A trait that matches one well-known default adds no Note
  either: **none**.
- **Close in time (groups).** Two separate groups (D41) whose coins were spent in transactions
  at most `CLOSE_IN_TIME_BLOCKS` = 6 blocks apart (about an hour) — a finding on **both** cards
  naming the other group and the two transactions, the closest pair and how many pairs were that
  close; one finding per pair of groups. **Caution** when one group is tied to a KYC coin and the
  other holds only non-KYC ones (D40's origins, wallet defaults included), **Note** otherwise.
  Pending spends don't count (no block yet), nor coinjoins (the coordinator sets the timing, the
  inputs are many people's). Advice *Don't spend separated groups close together*, only when it
  happened. One sweep over the spends in block order, a 6-block window.
- **Whole-number fee rate (a trait).** fee / vsize within **0.05** of a whole number, 1 or more —
  tested in integers (`20·|fee − n·vsize| ≤ vsize`: 5.05 is whole, 5.06 isn't, no float).
  `TxMeta` gains the fee and the size; missing → unknown, never *not whole*. In the spend's Note
  (*whole-number fee rate (N sat/vB)*, masked with the amounts like every rate), counted on the
  wallet card, which names the rate when it is the same in every spend, from 3 spends on.
- **Exchange-type payout (a coin note).** A transaction paying you, spending none of your coins,
  with **more than 20** outputs of **2+ address types** (not a coinjoin) → a **Note** on the
  transaction and on each coin of yours it made (inherited like other coin notes, and in a coin's
  history). **The suggested origin is a one-click action, never automatic:** while the coin's
  origin is unknown, the note offers *Set origin: KYC*, which opens the existing label editor of
  **that transaction** in Activity with Origin preset to KYC; nothing is saved until Save (a
  normal label save — removed or changed like any other). Not offered when a tag or the wallet's
  default already sets an origin, nor while amounts are hidden (labels can't be edited then). The
  Coins filter gains *Looks like an exchange payout*.
- **Stricter generic coinjoin rule.** Only the generic *n equal outputs* branch; Whirlpool and
  WabiSabi unchanged. Every condition of the published rule (the tool's documentation quotes it
  from an open-source block explorer's code) must hold: no output address twice and none equal
  to an input's; no `OP_RETURN` output; inputs : outputs between 1:5 and 5:1; the distinct input
  values plus the distinct output values **at most half** of all inputs and outputs (the exact
  rule; "equal outputs at most half" paraphrases it). Two choices: the store keeps no scripts,
  so an output with **no address and a value of 0** is taken as the `OP_RETURN`; an input of
  unknown value counts as one more distinct value (unknown never makes a coinjoin more likely).
  The rule's "at least 5 inputs and 5 outputs" is left out: D39's three equal outputs already
  admit smaller joins. **No existing test vector changed verdict** (each generic join in the
  tests has one input value and few output values, distinct or no addresses); the new case — an
  exchange batch with 4 equal payouts among 20 outputs from 4 inputs, a coinjoin under the old
  rule — no longer is: its payout is noted and nothing is suppressed.
- **Stricter peel chains.** A link must be **built the same way** as the one before: version,
  locktime kind (zero / a height / a time — D43's locktime with *at the height* and *another
  height* as one kind) and `nSequence` style. **Unknown settings never break a link** (rows from
  before schema v9: unknown is not a difference). A payment whose change goes back to one of its
  **own input addresses** is no link (the chain starts again after it). The note says when
  **every** payment of the chain paid a whole-number fee rate — *a sign of software paying
  automatically*, worded without names (an unknown rate is not whole). The fake node's confirmed
  spends (final inputs) and mempool spends (RBF) differ, so the end-to-end chain of D40's test now
  breaks at that change — the rule working as intended.
- **Oldest coins first (a trait).** A spend with 3+ inputs of one wallet took its oldest coins
  first when every coin chosen is older than every coin of that wallet **available and not
  chosen** at its block: confirmed before it, not spent by a confirmed tx up to that block (a coin
  another tx of the same block spent was most likely already promised). Ties: coins of one block
  in different txs are unordered — never against the habit; two outputs of one tx by index.
  Unknown (no answer), not false: nothing available but not chosen, a chosen coin not in the
  history, or a pending spend. On the wallet card as *N of M spends with 3+ inputs* — evidence
  only across several spends. **One pass**: every coin is two events (available from block
  `c + 1`, gone from block `x`), every spend a check; sorted by block, a `BTreeSet` per wallet
  ordered by age — **O((coins + inputs) · log coins)**, never a per-spend rescan. Not in the
  per-spend Note: a spend's view doesn't carry the history it needs (the wallet card does).
- **API.** Same endpoints, new kinds and fields only: `exchange_payout {payees, types}`,
  `peel_chain.whole_fee_rates`, traits `whole_fee_rate` / `fee_rate`, a group's
  `close_in_time: [{group, txid, other_txid, blocks, times, level}]`, the advice
  `close_in_time {pairs, kyc}`, a profile's `whole_fee_rate`, `same_fee_rate`, `oldest_first`.
- Tests per rule (positive, negative, each boundary: 6 vs 7 blocks, 0.05 vs 0.06, 20 vs 21
  outputs, 1 vs 2 address types, 5:1 vs 6:1, ties, unknown settings, KYC against non-KYC), one
  end-to-end test over the fake Electrum chain for a finding of each kind, the page harness
  (sentences, the action opens the editor preset and saves nothing, filters, Hide amounts,
  escaping, no red, no software names); screenshots of the new findings from the fake chain.
  `cargo audit` exit 0. *(Decided and built 2026-11-19.)*

## Alternatives considered

- **The "middle path": a Note when a trait matches one well-known default.** Closed: none.
- **Name a wallet product when a trait matches its default.** Rejected: no software names,
  anywhere — traits only (D43).
- **Set the suggested origin automatically.** Rejected: the one-click action opens the label
  editor with Origin preset, and nothing is saved until Save.
- **Keep the published rule's "at least 5 inputs and 5 outputs" condition.** Left out: D39's
  three equal outputs already admit smaller joins.
- **Put oldest-coins-first in the per-spend Note.** Rejected: a spend's view doesn't carry the
  history it needs; the wallet card does.

## Consequences

The rules add no request, no schema change and no dependency; everything is computed from
`history.db` v13. Close-in-time findings link two groups on both cards, whole-number fee rates
are counted per wallet from three spends, exchange-type payouts offer a one-click origin that
saves nothing by itself, the generic coinjoin rule is stricter while Whirlpool and WabiSabi are
unchanged, peel chains require the same construction and unknown settings never break a link, and
oldest-coins-first is one pass with a `BTreeSet`. No existing test vector changed verdict; the
exchange batch case that the old rule called a coinjoin now has its payout noted, and D40's
end-to-end chain breaks at the mempool change, as the stricter rule intends. The new findings,
filters and sentences were checked in the page harness and captured from the fake chain.

## Amendments

- **2026-12-25 — A coinjoin needs other people's inputs.** No coinjoin of any kind — Whirlpool,
  WabiSabi or generic — is recognised when every input is yours: a split of your own coins is a
  spend of yours, whatever its outputs look like, so merged coins, KYC merges, change, wallet
  fingerprint, deposits and close-in-time analysis see it.
- **2026-12-25 — A join of one denomination plus change is recognised by ownership.** The
  generic branch also accepts a transaction with inputs of yours and of someone else, at least
  three equal outputs of one value of which one is yours and at least two are not, at least as
  many inputs as equal outputs, equal outputs at least half of all outputs, and D52's address,
  `OP_RETURN` and ratio conditions; D52's distinct-values shape stays accepted. Ownership keeps
  an ordinary payment — which never spends your coin with a stranger's — out, while without it
  ordinary exchange payouts are called coinjoins. The price: a PayJoin that pays three equal
  amounts (one to yourself) fits the rule. Limits: Wasabi 1.1 with several levels, small
  WabiSabi rounds, a join of which you watch only the receiving wallet, and an exchange payout
  from several inputs of one value are not distinguished.
- **2026-12-25 — The generic branch runs the cheap tests first.** The 1:5 to 5:1 ratio is
  checked before the value shapes and the address test; addresses are hashed in a `HashSet`,
  so a large payout stays linear in its inputs and outputs instead of comparing every address
  with every other.
