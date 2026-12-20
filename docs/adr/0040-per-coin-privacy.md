# D40 — Per-coin privacy: notes, links an observer would make, origin tags in labels, an endpoint of its own
Status: Accepted · Date: 2026-11-11 · Revised by D41, D52, D67 · Supersedes —

## Context

D37's per-coin view was decided on 2026-11-11. It builds on the per-transaction findings
(D39) and adds the per-coin view.

## Decision

- **Unit = the address.** Coins at one address are already linked by reuse, so the graph's nodes
  are your addresses; a union-find (written here, ~40 lines, no dependency) merges them.
- **The links an observer would make, graded against the truth** — reusing the per-transaction detection
  functions, never a second copy of a rule: your inputs in one tx (CIOH) **except in a coinjoin**;
  your inputs + your change **only when `change_identifiable` fires** (the observer would pick the
  right output); a coinjoin's toxic change + your inputs of it; a spend whose single output is
  yours (sweep, small consolidation) + its inputs. Mixed coinjoin outputs are never linked. Links
  are transitive, through spent coins too.
- **Per-coin notes**, for each unspent coin (pending ones included): the per-transaction findings of its
  creating tx that point at its output (address reuse, dust, change identifiable, toxic change,
  coinjoin mixed); **peel chain** — consecutive payments linked by identifiable change ending in
  this coin, with D52's stricter link rule (see Amendments) — **Caution from 3 payments**: one is
  already the change note, two happen in any ordinary use; **KYC link** — **Exposed** for a coin of
  non-KYC origin whose group holds a KYC coin (spent or not), **Caution** for one of unknown
  origin, nothing for a KYC coin. Coin level = the most serious note; plus the other unspent coins
  of its group and its origin.
- **Origin tags**: the words `#kyc` and `#nokyc` in a label — whole word (whitespace-separated),
  ASCII case-insensitive; nothing else counts (`#kycx`, `x#kyc` don't). Plain label text, so
  BIP329-compatible: they survive an export and other wallets keep them. **Inherited** in the
  order labels are shown — coin, then address, then transaction — where the **first label carrying
  a tag decides**: an untagged coin label doesn't hide its transaction's `#kyc` (hiding it would
  silently under-report). A label carrying **both** tags is **unknown** and still decides (a
  contradiction is not a reason to look further). Unknown is never guessed: it yields at most a
  Caution. The label editors get an Origin selector that writes the word.
- **A new Activity finding**: a tx spending KYC and non-KYC coins of yours together → Exposed
  (`kyc_merge`), not for a coinjoin. The detail's `HistoryIndex` now carries the origins of the
  coins a tx spends.
- **An endpoint of its own, not the portfolio.** `GET /api/privacy` (D41 replaced
  `GET /api/privacy/coins`; same rules, plus the groups and the advice), fetched by Coins and
  Privacy: `/api/portfolio/stored` is reloaded on every engine change and must stay instant; the
  per-coin analysis reads the whole history. **Computed on request, not persisted** (D37): three
  one-pass queries under the DB lock, the analysis after it is released; no cache to invalidate
  when a label or a block changes, nothing new to migrate or leak.
- **Out of scope (the Privacy tab, D41):** group names, a group diagram, "don't spend group A with B" advice, a
  Privacy tab.
- **Why.** A link is only shown when the observer would make it, using the same per-transaction
  detection; origin is read from labels so it survives an export; and the per-coin analysis has its own
  request so the portfolio stays instant.

## Alternatives considered

- **A second copy of a per-transaction detection rule.** Rejected: two copies can disagree; the coin view
  reuses the detection functions.
- **Persist the analysis.** Rejected: a cache would need invalidating on every label or block
  change, and there is nothing new to keep or leak.
- **Serve the coins from `/api/portfolio/stored`.** Rejected: that route is reloaded on every
  engine change and must stay instant, while the per-coin analysis reads the whole history.
- **Link mixed coinjoin outputs.** Rejected: they are the point of a coinjoin; only the toxic
  change and the user's inputs of it are linked.

## Consequences

The coin view is consistent with the transaction view because it reuses the same detection
functions, and every link is one an observer would make. Notes are derived from the stored graph
and computed on request, so there is no cache to invalidate when a label or a block changes.
Origin tags live in plain label text, so they survive a BIP329 export; a wallet's default origin
(the amendment below) fills the gap for coins with no tag, and the coin notes say when a default
was used. The KYC merge finding is Exposed and not raised for a coinjoin. The endpoint is separate from
the portfolio, at the cost of one more request when the Coins or Privacy view opens. The Privacy tab's
group names, diagram and advice are out of scope for this decision.

## Amendments

- **2026-11-11 — a wallet's default origin.** The inheritance gains a fourth, last step: coin →
  address → transaction → **the wallet's default origin** → unknown. A coin whose labels carry no
  tag takes its wallet's default (Settings → Wallets: Unknown · KYC · non-KYC) — every coin of
  that wallet, change included; an explicit tag always wins (`#nokyc` in a KYC wallet is
  non-KYC; a both-tags label is unknown and still decides). It feeds every use of an origin (the
  KYC link, `kyc_linked`, the *Linked to KYC* filter, `kyc_merge`), and the coin's notes say
  *Origin: KYC (wallet default)* (`origin_default` in the JSON). **Stored in the vault's config,
  not as a label:** `Wallet.origin: Option<Origin>`, a serde default and skipped when `None` — the
  compatible path D38 allows, so existing vaults load and are written unchanged. BIP329 has no
  record type for a whole wallet: its `xpub` type names one key, which doesn't describe a
  multisig, and another wallet couldn't read a "default" from it anyway. So a labels export
  doesn't carry it; the `vault.age` backup does. Saved through the existing config save
  (passphrase, `POST /config`), no new route. The heuristics stay pure: the history loader passes
  the defaults into the `HistoryIndex` as data. The rule *the first label carrying a tag decides*
  still holds.
- **2026-11-11 — D41 revised the endpoint.** `GET /api/privacy` replaces `GET /api/privacy/coins`
  with the same rules, plus the groups and the advice; Coins and Privacy read the same result from
  one computation, computed on request.
- **2026-11-19 — D52 made peel chains stricter.** A link must be **built the same way** as the one
  before: version, locktime kind (zero / a height / a time — D43's locktime with *at the height*
  and *another height* as one kind) and `nSequence` style. **Unknown settings never break a link**
  (rows from before schema v9: unknown is not a difference). A payment whose change goes back to
  one of its **own input addresses** is no link (the chain starts again after it). The note says
  when **every** payment of the chain paid a whole-number fee rate — *a sign of software paying
  automatically*, worded without names (an unknown rate is not whole). The Caution still starts at
  3 payments.
- **2026-12-19 — D67 adds named sources.** A tag can name its source (`#kyc:<name>`). A tagged
  transaction that spends your coins **and has an output that isn't yours** is a deposit, unless it
  is a coinjoin: it links the coins spent, and its change inherits the transaction's tag only when
  the transaction has exactly two outputs. This holds for plain `#kyc` and existing labels too. A
  tag on the coin or its address still decides, and a transaction that pays only yourself keeps the
  inheritance above.
