# D41 — Privacy tab: groups named by their oldest coin, why coins are linked, advice as data, one endpoint
Status: Accepted · Date: 2026-11-11 · Revised by D52, D67 · Supersedes —

## Context

D37's Privacy tab, first part, decided 2026-11-11 from a mockup: coins as rows in group cards, the
reason written between two coins. A coin's history (its steps back through your transactions) is
a later run. The privacy work is a mirror, not a judge: findings carry a level and never a
score, and amber is used, never red (D37).

## Decision

- **A Privacy tab** between Coins and Receive (`#privacy`): a **summary in sentences** — coins per
  level, how many groups an observer could link and how many coins are linked to no other, an
  Exposed line for each group mixing KYC and non-KYC coins, and a thin stacked bar of your
  balance by level; **group cards** (coins as rows, the reason on the line between two coins,
  each tx a link to its Activity detail; a *Not linked* card for single coins); **What you can
  do**. Still **no score** and amber, never red (D37).
- **Why coins are linked.** The graph keeps, for every union that joined two sets, its kind
  (*spent together*, *change*, *single-output spend*, *toxic change*) and txid; *same address* is
  written between two coins at one address. The kept links are a spanning forest, so between two
  coins of a group there is exactly one explanation: the path through the tree. A card lists its
  coins in a walk of that tree from the oldest coin — neighbours stay close, and coins at one
  address sit together.
- **Letters A, B, C… by the age of each group's oldest coin** — lowest block first, pending last,
  ties broken by the coin's `txid:vout`; then `AA`, `AB`… Recomputed on every load (a new coin
  can change them; the page says letters follow the oldest coin). **Not by value**: with *Hide
  amounts* on, the letters would still give the ranking away. Groups need two coins or more;
  single coins are unnamed, in the *Not linked* card. Coins uses the same letters: *Group B ·
  linked with N other coins*.
- **Advice rules** (data from a pure `advice(groups, coins)`, sorted by level; the page writes
  every sentence):
  - **Never spend A with B** (Exposed) — only between a set tied to a KYC coin (spent or not) and
    a set whose coins are **all** non-KYC. Never for two non-KYC groups, an unknown group, or one
    mixing non-KYC and unknown coins. One item per named KYC group, plus **one** for all the
    single KYC coins together, each listing every all-non-KYC set — so the list stays short when
    a wallet's default origin tags many single coins.
  - **Keep group C apart from your other coins** (Caution) — the rule: a **named** group (two
    coins or more) that **holds a KYC coin** (spent or not) **or an Exposed coin**, unless a
    *never spend* item already names it. Such a group is already tied to your identity, or
    already linked with near certainty; whatever is spent with it joins that. A single coin isn't
    told (its own notes say it), nor a group with nothing serious.
  - **Keep the dust frozen** (Caution) — your unspent coins with a dust note.
  - **Don't spend coinjoin change with mixed coins** (Caution) — when you hold both.
  - **Don't merge mixed coins together** (Caution) — when you hold two mixed coins or more.
  - **Coins at the same address are already linked — spending them together costs no extra
    privacy** (Note) — one per address with two coins or more; dust-noted coins stay out of
    the run (they are told to stay frozen), so fewer than two other coins leave no advice.
  - Nothing to advise: the page says so (and repeats the basics: a fresh address, coin control).
- **Hide amounts**: amounts masked as everywhere, the value bars dropped, labels masked; each coin
  keeps its address and origin dot; the summary bar **counts coins** instead of weighing them,
  and says so.
- **One endpoint**: `GET /api/privacy` (session-gated, read-only) returns `{coins, groups,
  advice}` from **one computation** (`privacy::report`: the graph and the unspent set built once);
  it **replaces `GET /api/privacy/coins`** — Coins reads the same result. Computed on request,
  nothing persisted, no network request; `/api/portfolio/stored` is untouched and never waits for
  it. Store reads stay in `privacy/history.rs`.
- **Colour tokens** (`app.css`, dark only like the app): the origins — KYC blue `--origin-kyc`,
  non-KYC lilac `--origin-non` **striped**, unknown `--origin-unk` **hatched** — never amber or
  red, and never colour alone: every dot carries its letter (K / N / ?); the level shades
  `--lv-caution`, `--lv-note` (each bar shade ≥ 3:1 on the background); and a teal `--gain`
  reserved for showing privacy gained (the coin history). *(Decided 2026-11-11.)*

## Alternatives considered

- **Order the group letters by value.** Rejected: with *Hide amounts* on, the letters would still
  give the ranking away.
- **A privacy score.** Rejected since D37: the tab stays a mirror with levels, never a ranking.

## Consequences

The tab informs without judging: every group and every piece of advice carries a level, and the
page never uses red. Letters follow the oldest coin rather than value, so masking amounts does
not leak the ranking; they are recomputed on each load, so a new coin can rename groups. A group
needs at least two coins, and single coins stay unnamed in the *Not linked* card. Keeping only a
spanning forest gives each group exactly one explanation, while long link lines are shortened by
the page and can be expanded to the full list. The tab and Coins share one computation; nothing
is persisted and no network request is made, so the portfolio endpoint never waits for the
privacy work. With amounts hidden, the summary bar counts coins instead of weighing them. D52
later adds a close-in-time finding between two groups.

## Amendments

**2026-11-11 — shorter link lines, spent origins.** A real line between two coins ran to eight
steps and read badly. The server still sends every step; the **page** makes the line short: the
same step twice is dropped, steps in one transaction become one (*spent together with its
change*), a run of one kind becomes one phrase (*coinjoin change through 4 coinjoins*, *change of
3 payments*), more than three phrases read first, *via N more transactions*, last; a **Show all N
transactions** button (`aria-expanded`) opens the full list, each tx still a link. Wording is the
page's job (D37), so `src/privacy` is unchanged for this. And a card tagged *KYC + non-KYC* could
show no KYC coin — it was spent: each group gains `kyc_spent_only` / `non_kyc_spent_only` (pure,
in `groups::build`), and the card says *Linked to a coin you marked KYC and already spent.*; the
summary's Exposed line says which side is spent.

**2026-12-19 — D67 adds KYC sources.** The tab gets a section, *Who knows what*, after *What you
can do*: one row for all sources together, then one per source. A source is linked to every coin
of a group in which it directly knows at least one coin, so the groups and the links that explain
them stay the ones decided here. The advice gets one new item, *Keep each source's coins apart*
(Caution).

**2026-12-28 — dust stays out of same-address advice.** A dust-noted coin is told to stay
frozen; it is also left out of the same-address run, so no coin gets both advice. A run with
fewer than two other coins leaves no same-address advice.

**2026-12-28 — the summary says what the app found.** With no named group the summary says
*This app found no link on the blockchain between any two of your coins.* instead of *An
observer couldn't link any two of your coins.* (timing or a picked change can still link them),
and adds *Some were spent close in time, though: see below.* when a close-in-time advice item is
shown. The guide's *Not linked* wording follows: the coins for which this app found no link to
another coin you hold.
