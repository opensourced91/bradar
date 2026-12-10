# D43 — Wallet fingerprinting: own spends only, traits not names, schema v9 filled by a rescan, not a fill-in
Status: Accepted · Date: 2026-11-15 · Revised by D44, D52 · Supersedes —

## Context

D37's wallet fingerprinting, decided 2026-11-15. A spend carries the habits of the software that built it.
Reporting those habits lets a user compare wallets without guessing which product made a
transaction; the same traits also feed the change rules and the wallet profile in the Privacy tab.

## Decision

- **Only your own spends** (a transaction with at least one input of yours, not a coinbase, not
  a coinjoin) are read: a payment you receive carries its sender's fingerprint, and a coinjoin
  is built by its coordinator.
- **Traits per spend**, a **Note** in Activity's Privacy section: the **version** (1 / 2 / 3 /
  other); the **locktime** — 0, **at the block height** (a height at most **100 blocks** below
  the confirming block, or below the tip while pending: anti-fee-sniping, with room for Bitcoin
  Core's random lower height and a slow confirmation), another height, or a time; **RBF** (an
  input's `nSequence` below `0xfffffffe`, BIP125) and the sequence style (all `ffffffff` /
  `fffffffe` / `fffffffd` / one other value / mixed); **BIP69 order** of inputs (previous txid as
  shown — BIP69's "reversed byte-order" — then vout) and outputs (value, then `scriptPubKey`
  bytes), *not applicable* below two; **low-R** signatures of your ECDSA inputs (P2WPKH,
  P2SH-P2WPKH, P2PKH, P2WSH / P2SH multisig), parsed **with the `bitcoin` crate**
  (`ecdsa::Signature::from_slice`, strict DER) — no hand-rolled parsing; Taproot, an unknown
  script or an unparseable signature: unknown. Unknown traits are left out; none known → no note.
- **Per wallet** (the Privacy tab's *Your wallets' fingerprint*, `wallets` in
  `GET /api/privacy`): each trait counted over the wallet's spends, and where its change sits
  (first / middle / last, over spends with exactly one change of that wallet and an external
  output). A **Caution** when the change takes **the same place in every one of at least 5**
  spends with change (four could be chance — one in eight with two outputs); the same habit is
  then a **change reason** (`position`) for that wallet's spends, reported only when it picks the
  real change (D39's rule). A **Note** when the wallet's *style* (version, locktime kind,
  sequence style — the traits a software sets the same way every time) runs one way, then
  another, each for at least **2** spends, with the date and block of the switch; more than one
  switch is variation, not a switch. An advice item for the change position: the fix is in the
  signing wallet.
- **No wallet software names**, anywhere — the app reports traits, never a guess at a product: a
  guess would be wrong for some wallets, and would read like an accusation.
- **Schema v9**: `txs.version`, `txs.locktime`, `inputs.sequence` (INTEGER; a `u32` fits),
  `inputs.low_r` (0/1, NULL = unknown or not ECDSA). Filled **whenever a transaction is stored**,
  from the decoded transaction (the store path, and the pending transactions in memory). The
  baseline stays 8: the previous version's v8 is migrated to v9, older ones are refused as
  before (D38).
- **No fill-in code** (D38): rows stored before v9 stay NULL — unknown, no fingerprint. A
  **rescan from scratch** now fetches and stores **every** transaction of the processed
  histories again, rewriting its rows in place (an upsert; outputs and labels untouched), so
  running it once fills them. That is the rescan's general behaviour, not a path for old data:
  "from scratch" means fetching again. The Maintenance hint and the user guide say when to run
  it; the button is **Rescan from scratch**.
- **Pure code in `privacy/fingerprint.rs`**; store reads stay in `privacy/history.rs` and the
  detail loader. The detail's index now also reads the whole history once, for the wallets'
  change habits. Computed on request, nothing persisted, no network request. *(Decided
  2026-11-15.)*

## Alternatives considered

- **Name a likely wallet product.** Rejected: a guess would be wrong for some wallets, and would
  read like an accusation. The app reports traits only.
- **Parse signatures by hand.** Rejected in favour of the `bitcoin` crate's strict DER parser.
- **Fill old rows with a migration or a fill-in job.** Rejected by D38: rows stored before v9
  stay unknown; a rescan from scratch is the general way to fetch the history again.
- **Call a change position a habit from four spends.** Rejected: four could be chance (one in
  eight with two outputs); the threshold is five.

## Consequences

Old rows stay unknown until a rescan from scratch rewrites them; there is no silent fill-in and
no schema backfill. The per-wallet profile reads the whole history once when a transaction detail
is opened, and everything is computed on request. A change-position Caution appears only after
five spends with change, and its change reason is reported only when it picks the real change. No
wallet software is named anywhere. The traits are stored as the transaction is stored, so pending
transactions carry them too. **D44 revised this decision:** the sequence style is shown in a
spend's Note and counted per wallet; a change always in the middle is a change reason when the
spend has exactly three outputs; a rescan cut short resumes its refetch in the next engine. D52
later adds two traits: the whole-number fee rate and oldest coins first.

## Amendments

**2026-12-02 — a wallet's spend span.** The per-wallet profile also carries `first_time` /
`last_time` — the block times of the earliest and latest **confirmed** spend it counts (a spend
with no details stored included; a pending spend has no block time and leaves the span alone) — so
the card's header reads *16 spends · Sep 2020 – Nov 2026*, in month and year (one month when both
fall in it). Two comparisons per spend over the history already loaded, no new read, nothing to
bound. The span stays out of the change-position advice, out of per-year counts and charts, and
*Hide amounts* leaves it: dates are not amounts.
