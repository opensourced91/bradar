# D67 — KYC sources: which source can link which of your coins
Status: Accepted · Date: 2026-12-19 · Revised by — · Supersedes —

## Context

A coin's origin is KYC, non-KYC or unknown (D40). That says a coin is tied to the user's identity,
not **who** can make the tie. Someone who used two exchanges can't see what each of them could
link, or what they could link together. A payment **to** a source is not considered either: it
shows the source the coins that were spent.

This ADR is the design; it documents what will be built, not an existing implementation. The
examples use made-up names.

## Decision

### 1. A source is a name in the tag

- `#kyc:<name>` in a label, for example `#kyc:exchange-a`: a word of its own, like `#kyc`.
- A name has 1 to 32 characters: ASCII letters, digits, `-` and `_`. Case doesn't matter.
- Plain `#kyc` means **KYC, source not named**. `#nokyc` keeps its meaning and takes no name.
- A label can name several sources: each of them knows the coin. A plain `#kyc` next to a named
  one adds nothing.
- An invalid name (`#kyc:`, too long, another character) counts as plain `#kyc`, so a typing
  mistake never hides a link.
- D40's other rules stand: the first label that carries a tag decides (coin, then address, then
  transaction); with no tag in any of them, the wallet's default origin applies. KYC and non-KYC
  tags in one label give *unknown*.
- The label editor shows an optional **Source** field when KYC is chosen, suggests the names
  already used, and leaves the rest of the label as written.
- A wallet's default origin can name a source too: a new optional field beside `Wallet.origin` in
  the vault's config (the compatible path of D38).

### 2. What a source knows directly

| Case | How it is recognised | What the source knows |
|---|---|---|
| **Withdrawal** | a tagged transaction that spends none of your coins; or a tag on the coin, its address or its wallet | the coins it paid you |
| **Deposit** | a tagged transaction that spends your coins and has an output that isn't yours | the coins you spent |
| **Change of a deposit** | the deposit has exactly two outputs, and one is yours | that change |

- **A deposit is marked on the transaction's label.** An output that isn't yours can't carry a
  label, and doesn't need to.
- **A deposit with more outputs** doesn't show which one is change, so the transaction's tag alone
  doesn't mark it. The change is linked only when the existing change detection identifies it
  (§3). This narrows D40's inheritance for deposits, for plain `#kyc` too. A tag on the coin or
  its address still decides.
- A tagged transaction that pays only yourself is not a deposit: its coins inherit the tag as in
  D40.
- **A coinjoin is never a deposit:** its inputs are not counted, and its outputs inherit the tag as
  in D40.
- **Lightning is out of scope.**

### 3. Linked to a source

A source is **linked** to every coin of a group (D40, D41) in which it directly knows at least one
coin, spent or not. These are the groups behind *Linked to KYC*: no second set of rules.

- **One level.** If a source could work a coin out, the coin is linked. The text says *Linked to
  exchange-a*, never that the source knows: the app can't tell whether anyone did the analysis.
- The path of links between two coins (D41) explains why a coin is linked.
- *Close in time* (D52) stays a separate note and links nothing.
- Computed on request from the history already loaded, like the rest of the report. Nothing is
  stored, there is no schema change, and nothing new is asked of the node.

**All sources together** is the union of every source's coins, each counted once, *Source not
named* included. It is *Linked to KYC*, with deposits. It is worded as a worst case: *If all your
sources shared their data.*

### 4. The page

- **Privacy** gets a section, **Who knows what**, after *What you can do*: a row for all sources
  together, then one row per source, largest amount first. A row has the number of unspent coins,
  their amount, their share of the balance, and the dates of the first and last tagged withdrawal
  or deposit (no dates when only a wallet default names the source).
- **Hide amounts** removes amounts and shares and sorts the rows by name, since the order would
  give away the largest.
- **Show coins** opens Coins filtered to *Linked to exchange-a*. The *Linked to KYC* filter stays.
- **An opened coin** on Coins lists the sources it is linked to, with the reason for each.
- With no KYC origin at all (no tag and no wallet default), the section is one sentence on how to
  tag a coin or a deposit.

### 5. Findings and advice

- The KYC messages name the source when it is known. Their levels don't change.
- **New finding, Caution:** a transaction spends coins of two named sources together, so one can
  link coins that only the other knew. Not for a coinjoin. It is below the Exposed of mixing KYC
  and non-KYC coins because both sources already know the user.
- **New finding, Exposed:** a deposit to a named source spends coins marked non-KYC.
- **New advice, Caution:** *Keep each source's coins apart*, one item that lists the groups by
  source.
- None of the three is raised for an unnamed source: it could be the same one.

### 6. Compatibility

- Existing labels need no conversion, and an export and import keeps the names as plain text. The
  warning on an unencrypted export says that the file contains them.
- Version 0.1.0 doesn't recognise `#kyc:<name>`: it falls back to the coin's next label or its
  wallet's default, else *unknown*. The label itself is kept. The release notes say so.
- An older version reads a wallet with a named default as KYC, and drops the name if it saves the
  configuration.

### 7. Build order

Each step leaves `master` complete and usable:

1. the tag and the label editor's Source field;
2. deposits;
3. the sources of each coin, and the filter on Coins;
4. *Who knows what* on Privacy;
5. the findings and the advice;
6. a wallet's default source (any time after step 1).

## Alternatives considered

- **A table of sources in `history.db`.** Rejected: a schema change, and a BIP329 export wouldn't
  carry it.
- **A label on the output paid to the source.** Rejected: a new kind of label, when the
  transaction's label already says it.
- **Two levels, *knows* and *can work out*.** Rejected for a first version: what matters is that
  the coin can be tied to the user. It can be added later, as nothing is stored.
- **A probability per link.** Rejected: the numbers would be invented.
- **Combinations of chosen sources.** Rejected: five sources already have 26 combinations of two
  or more, and the union answers the main question.
- **A page per source, charts, a timeline.** Left out: Coins with a filter does the job.
- **A warning before a payment.** Not possible: the app only watches and builds no transaction.

## Consequences

- Tagging a deposit can make more coins *Linked to KYC*, which is correct: the source saw them. The
  user guide explains it.
- A change coin of an existing `#kyc` payment with three outputs or more is no longer KYC through
  that label alone.
- The result is only as complete as the user's tags; an untagged deposit stays invisible.
- Labels hold the names of the user's sources, so an unencrypted export reveals them.
- The added cost is measured on the large-wallet fixtures in step 3. No cap may hide a source or a
  coin (D59); a long list of sources folds like the other long lists.

## Amendments

- **2026-12-20 — the Source field edits one name.** When a label names two or more sources, the
  Source field shows them read-only and says to edit the label text. A coin linked to several
  sources gets them from its group, not from the label editor.
- **2026-12-20 — a source with no coins left keeps its row.** On the Privacy tab, a source
  linked only to coins you have already spent keeps its row: last, by name, marked *no coins
  left*, with the dates of its tagged withdrawals and deposits and no *Show coins*.
- **2026-12-21 — your node's channel openings are never deposits.** A transaction that funds a
  channel of your own node is not a deposit: its inputs are not counted as coins known to a
  source, and its transaction label keeps D40's inheritance (its owned outputs, the change
  included, take the tag).
