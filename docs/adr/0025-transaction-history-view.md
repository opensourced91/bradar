# D25 — Transaction history view: one type per tx, the amount per view; confirmed only; cursor pages; no third-party explorer links
Status: Accepted · Date: 2026-11-01 · Revised by D31, D32, D44 · Supersedes —

## Context

The graph was stored (D16/D18) but not shown: users could see coins and a balance curve, not
*what happened*.

## Decision

- **Classification rules** (`classify.rs`, pure, unit-tested without a DB). An output is yours if
  its address is in `addresses`; an input is yours if it spends one of your outputs — known from
  `inputs.address`, or for pre-v2 rows from the stored output its outpoint names. Per-wallet net =
  Σ that wallet's outputs − Σ that wallet's coins spent; all-wallets net = their sum. Type:
  **Received** — no input is yours (including a coinbase to you); **To yourself** — inputs yours,
  every output yours, one wallet; **Between wallets** — the same with ≥ 2 wallets; inputs yours
  **and** some outputs external → **Sent** if the all-wallets net < 0, else **Received** (a payjoin
  can leave you better off). The fee is shown only with an input of yours, and marked **shared**
  when external inputs paid into it too. **Change** = an output on chain 1 in a tx spending your
  coins. An **input** is change when the coin it spends was change (chain 1 **and** made by a
  spend of yours), not merely on chain 1; the Coins view's *Change* tag uses the same rule (D44).
- **The type is per tx; the amount is per view.** The type is decided once, from the whole tx, and
  never depends on the wallet filter — otherwise one transfer would read "Sent" under one wallet
  and "Received" under the other, and the list would contradict itself. The filter only picks
  whose net is shown.
- **Confirmed only in the store**, as D18: the store holds confirmed transactions. The list's first
  page also carries the live engine's pending transactions from memory (D31); the cursor still
  pages stored txs only.
- **Cursor pagination** (`height:txid`, order height DESC, txid DESC, a `(height, txid)` index as
  schema v5), not offset: a sync between two pages can't cause duplicates or gaps, and a page costs
  O(page) — the page's txids are chosen first, then only those are aggregated. Strict input checks
  (400 for anything malformed, nothing clamped).
- **No third-party explorer links.** Opening a tx on a public block explorer tells that site (and
  the network path to it) which transactions are yours — the exact leak this app exists to avoid.
  The detail offers **Copy txid** instead.

## Alternatives considered

- **Per-wallet transaction types.** Rejected: they describe a wallet's ledger, not a transaction;
  one transfer would read "Sent" under one wallet and "Received" under the other, and the
  per-wallet amount already carries that.
- **Offset pagination.** Rejected: a sync between two pages can cause duplicates or gaps.
- **Links to a third-party block explorer.** Rejected: it tells the site which transactions are
  yours.

## Consequences

The list never contradicts itself: one type per transaction, with the wallet filter changing only
whose amount is shown. A page costs O(page), and a sync between pages cannot duplicate or skip a
row. No request leaves for a public explorer. The cost is a JOIN for ownership and a schema v5
index; pre-v2 rows rely on the outpoint link, and an old row's change classification follows D44's
stricter input rule. A link to the user's **own** explorer (for example a self-hosted mempool
instance next to their node), configured by them, remains a planned follow-up.

## Amendments

- **2026-11-01 — D31.** Pending transactions are listed on the first page, from memory, with
  `pending_available`; the store stays confirmed-only.
- **2026-11-01 — D32.** Rows gained a server-side type filter (`type=received|sent|internal`) and
  the tabbed layout.
- **2026-11-16 — D44.** The change rule applies to inputs too: an input is change when the coin it
  spends was change (chain 1 **and** made by a spend of yours), not merely on chain 1; the Coins
  view's *Change* tag uses the same rule.
