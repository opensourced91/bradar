# D66 — A coin's public key visibility: a separate fact, not a privacy level
Status: Accepted · Date: 2026-12-16 · Revised by — · Supersedes —

## Context

A public key visible on the blockchain is what an attack on elliptic-curve keys (Shor's
algorithm on secp256k1) would need; a key that appears only as a hash in the output is not
exposed that way. That is a fact about each unspent coin, not something an observer learns from
the way the user spends, and it should not be mixed with the privacy notes or change their
levels. B-Radar already loads the whole history (D40): the addresses that have been inputs and
the unspent coins at each address are enough to say whether a key is visible, and whether a
never-spent address with several unspent coins will reveal it on the next spend.

## Decision

- **A separate field per unspent coin.** `CoinPrivacy.key_visible: Option<KeyVisible>` is
  `null` or one reason: `"taproot"`, `"spent_from"` or `"revealed_by_next_spend"`. It is not a
  `FindingKind`, never part of `level` or `notes`, and does not change any privacy level or
  count.
- **The rules:**

  | Coin's script (`ScriptType`) | Key visible? | Reason |
  |---|---|---|
  | `P2tr` | yes, always: the output key is in the output itself | `taproot` |
  | `P2pkh`, `P2wpkh`, `P2sh`, `P2wsh` | yes if the address has been an input of any of your transactions (stored or pending: a spend reveals the key or script); otherwise no, only its hash | `spent_from` |
  | same, never spent from, and two or more of your unspent coins at that address | not yet: the first spend from it shows the key for the coins left there, unless they are spent together | `revealed_by_next_spend` |
  | `Unknown` (no address, e.g. bare `pk()`) | not shown: the app can't tell | `null` |

- **Computed from the history already loaded.** `analyze_with` makes one linear pass over the
  inputs for your addresses spent from (holding only your own addresses, borrowed from the
  rows) and counts your unspent coins per address from the unspent set. `HistoryIndex::receives`
  counts every received coin, spent or not, so it is not used for that count. Pure, no I/O, no
  new request to Electrum or LND, no schema change, no new cap (D59).
- **Coins and the Privacy tab.** On Coins a small neutral marker (not a privacy-level colour,
  not red) marks the coin; opening it shows one line with the reason and the explanation behind
  the existing *Why?* expansion. A single never-spent hashed address and an unknown type show no
  marker or line. The Privacy tab summary adds one sentence from the same `/api/privacy` data:
  *N coins (X BTC) have their public key visible on the blockchain*, counting only `taproot`
  and `spent_from` coins (amounts follow the unit and *Hide amounts* setting); a
  `revealed_by_next_spend` coin is on Coins, not in the total, and the sentence is absent when
  no coin has a visible key. Overview is unchanged.
- **Not advice, not a score.** No advice to move coins, no risk score, no date estimate. The
  name `revealed_by_next_spend` is a visibility rule and stays apart from the next-spend change
  rule (D53, `privacy/next_spend.rs`).
- **Out of scope.** Lightning channels and the node's on-chain wallet; a key derived by someone
  else from a shared xpub; what other people see during the mempool window while a spend is
  pending. The app cannot see those.

## Alternatives considered

- **A privacy finding, or a privacy level.** Rejected: it is not something an observer learns
  from the user's spending pattern, and making it a finding would change levels and counts and
  turn a fact into an alarm.
- **A risk score, or advice to move coins.** Rejected: it is a fact about the coin, and the
  app is a mirror, not a judge (D37).
- **A new Electrum or LND request.** Rejected: the history already has the inputs and outputs
  the rule needs; nothing new is asked of the node.
- **Using `HistoryIndex::receives` for the unspent count.** Rejected: it counts every owned coin
  ever received at the address, spent or not; the rule is about coins still unspent.
- **Persisting the fact.** Rejected: derived on request like the rest of the report (D40), no
  cache to invalidate and nothing new to migrate.

## Consequences

Every coin on Coins says whether its public key is visible and why, and the Privacy tab gives
one total for visible keys, without changing any privacy level or finding. The analysis stays a
single linear pass over the history already loaded. A coin at a never-spent address with one
other unspent coin is marked as revealed by the next spend; two coins at one address are already
linked as one group, so the marker adds the key fact beside it.

## Amendments

None.
