# Architecture: Privacy

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## Privacy findings (`privacy/`, D37)

Rationale: [D37](../adr/0037-privacy-metrics-design.md)
and its threshold choices in [D39](../adr/0039-privacy-thresholds.md).

**What and where.** Every transaction detail (stored or pending) carries `privacy`: what a chain
observer could learn from that transaction. Computed **on request** in the detail's own blocking
DB task, from the rows the detail already loaded; nothing is stored, nothing is sent anywhere,
no network request is made.

```mermaid
flowchart LR
  db[("history.db")] -- "detail rows<br/>(transactions::detail)" --> rows["InputView / OutputView"]
  pend["pending txs<br/>(engine snapshot)"] -.-> rows
  rows -- "borrowed" --> view["TxView&lt;'a&gt;"]
  db -- "COUNT per owned address<br/>(idx_outputs_address)" --> ix["HistoryIndex"]
  pend -. "receives in the mempool" .-> ix
  cfg["Config: descriptors,<br/>dust_threshold_sats"] --> ix
  cfg --> st["Settings"]
  view --> an["analyze — HEURISTICS<br/>pure fns"]
  ix --> an
  st --> an
  an -- "Vec&lt;Finding&gt; → JSON<br/>kind + data + level" --> page["app.js writes the sentences"]
```

1. `privacy::TxView::new(&inputs, &outputs)` borrows the detail's rows: each coin's `n`
   (vin/vout), value (`None` = unknown), address, `ScriptType` (from the address: p2pkh, p2sh,
   p2wpkh, p2wsh, p2tr, unknown) and owner (wallet id, chain). No string is copied.
2. `privacy::history::load_index` reads (under the DB lock) and `index_from` builds the
   `HistoryIndex` **before** any rule runs: for each
   distinct owned address in the tx, `SELECT COUNT(*) FROM outputs WHERE address = ?` (indexed)
   plus the outputs paying it among the engine's pending txs (never stored, so nothing counts
   twice); and each configured wallet whose descriptor stands out (`WalletScript`: multisig,
   nested SegWit).
3. `privacy::analyze` runs every function of `HEURISTICS`, drops `merged_coins` when a
   `consolidation` was found (the replacement rule), and sorts by level, most serious first
   (stable: within a level, in list order).
4. Each `Finding` serializes flat: `{"kind": "address_reuse", "address": …, "times": 3,
   "level": "exposed", "outputs": [1], "inputs": []}` — `outputs`/`inputs` are vout/vin. The
   page words it (`FINDINGS` in `app.js`): sentence, *Why? · What you can do*, the coins it
   points at.

**The rules** (each `fn` in `privacy/heuristics.rs` documents its own):

| Finding | Level | Fires when |
|---|---|---|
| `address_reuse` `{address, times}` | Exposed | An owned address in the tx (input or output) has received more than one coin (stored + pending). One per address. |
| `merged_coins` `{count, wallets}` | Caution; Exposed if ≥ 2 wallets | ≥ 2 owned inputs. Not for a coinjoin. |
| `consolidation` `{count}` | Caution | ≥ 3 owned inputs and exactly one output, owned. Replaces `merged_coins`. |
| `change_identifiable` `{reasons}` | Caution | A spend with an owned input and one real change — the one owned output beside an external output (or the single chain-1 output if several are owned), or the single chain-1 output when every output is yours (a move between your own wallets) — where the observer's heuristics — script type, round payment (multiple of 10,000 sats), unnecessary input (an output below the smallest input, with ≥ 2 inputs), reused address — pick at least once and **only** the real change. A wrong pick → nothing. Not for a coinjoin. |
| `kyc_merge` `{kyc, non_kyc, sources}` | Exposed | Owned inputs include a coin of KYC origin and one of non-KYC origin (label tags, D40); `sources` = the named KYC sources that directly knew the KYC inputs before this spend (D67 §5; omitted when none; a source that learns them only from this deposit does not count). Not for a coinjoin. |
| `sources_together` `{sources}` | Caution | Owned inputs directly known before this spend to two or more named KYC sources (not counting a source that learns a coin only from this deposit), and at least one of those sources does not know every input that has a named source (`HistoryIndex::coin_sources`, D67 §5). Not for a coinjoin; unnamed sources do not count. |
| `non_kyc_deposit` `{sources, non_kyc}` | Exposed | The tx is a deposit (D67 §2: a KYC-tagged spend of yours with an output that isn't yours, not a coinjoin or channel opening), its label names at least one KYC source (`sources`), and at least one owned input has non-KYC origin (wallet defaults included; `non_kyc` how many). |
| `dust` `{value}` | Caution | An owned output below `dust_threshold_sats` in a non-coinbase tx with no owned input. One per coin. |
| `coinjoin_mixed` `{coinjoin, equal_outputs}` | Note | A coinjoin shape — never when every input is yours — and an owned output among the mixed values. Shapes: Whirlpool: 5 × 5 at 100,000 / 1,000,000 / 5,000,000 / 50,000,000 sats; WabiSabi: ≥ 50 inputs and outputs, ≥ 5 values repeated ≥ 3 times; generic: ≥ 3 equal outputs, as many inputs, one of the outputs yours, with D52's address, `OP_RETURN` and ratio conditions, and either the distinct-values shape or inputs of yours and someone else's with at least two equal outputs not yours and equal outputs at least half of all outputs. One per value. |
| `toxic_change` `{coinjoin}` | Caution | Owned outputs of a coinjoin that aren't mixed. |
| `script_fingerprint` `{script}` | Note | Owned inputs from a multisig or `sh(wpkh)` wallet (from its descriptor). One per script kind. |
| `wallet_fingerprint` `{traits}` | Note | A spend of yours (owned input, not a coinbase or coinjoin) whose v9 details are stored: its traits, unknown ones left out (D43, [Wallet fingerprint](#wallet-fingerprint-privacyfingerprintrs-d43)). |

`change_identifiable`'s fifth observer heuristic, `position` (D43): every wallet spending in the
tx has a change habit (`HistoryIndex::change_side`, first or last) and they agree → that output.
Its habit comes from the whole history, so `history::load_index` also reads it (`load` once).

**Unknowns never make a finding.** A rule that needs a value or address the app doesn't have
(an unresolved pending input, a coin not stored, an output without an address) abstains.

**Cost.** O(inputs + outputs) per heuristic, plus one indexed count per distinct owned address
of the tx and one pass over the pending txs in memory (≤ `MAX_PENDING_TXS`). No new cap: the
detail is one tx, already bounded by what the store and the engine accept.

**Frontend.** `privacyHTML(d)` renders the section after the inputs and outputs, the most
serious first (`byLevel`, a stable sort) — three shown, the rest behind *Show N more notes*: per finding a
badge (`pv-note` muted outline, `pv-caution` amber outline, `pv-exposed` amber filled — `--pending`,
never `--bad`), the sentence (numbers through `fmtNum`, amounts through `amt()` so *Hide amounts*
masks them, names through `esc()`), *input #k · output #k* (places in the lists, from 1; the
coins are marked in the lists too, `markedCoins`), and a `<details>` *Why? · What you can do*.
Inputs and outputs (`ioListHTML`) all show up to six rows; beyond, the marked ones, yours and
the largest stay in their on-chain order and the runs between them fold in place (`foldRuns`).
An unknown kind or level renders nothing; no finding reads *No privacy notes for this
transaction.* Settings → Privacy edits `dust_threshold_sats` through `sectionPayload`, like the
other sections.

---

## Coin privacy (`privacy/`, D40)

Rationale: [D40](../adr/0040-per-coin-privacy.md).

**What and where.** `GET /api/privacy` gives every **unspent coin** (stored, and created by a
pending tx while the engine is Live) its privacy: the notes, their highest level, the other
unspent coins of its group, its origin — in its `coins`, beside the Privacy tab's `groups` and
`advice` ([The Privacy tab](#the-privacy-tab-privacy-d41)). Only Coins and Privacy fetch it — the
portfolio and the live updates never wait for it. Computed **on request**, nothing persisted, no
network request.

```mermaid
flowchart LR
  db[("history.db")] -- "load: every txid, input, output<br/>(3 one-pass queries)" --> rows["StoredRows"]
  db -- "labels::store::index" --> lab["LabelIndex"]
  pend["pending txs<br/>(engine snapshot)"] --> views
  rows -- "borrowed" --> views["views → Vec&lt;HistoryTx&lt;'a&gt;&gt;"]
  views --> cix["coins_index: receives,<br/>origins (#kyc / #nokyc),<br/>direct sources (D67),<br/>deposit inputs and label sources,<br/>wallet defaults, scripts"]
  lab --> cix
  cfg["config<br/>(Wallet.origin)"] --> cix
  views --> graph["graph::build<br/>union-find + peel chains<br/>+ why (links kept)"]
  cix --> graph
  graph --> coins["coins::analyze_with<br/>notes · level · linked · origin<br/>· kyc_linked · sources (D67) · key_visible (D66)<br/>· SourceInfo dates · spent-only sources (D67 §4)"]
  cix --> coins
  graph --> groups["groups::build<br/>letters · order · links"]
  cix --> groups
  coins --> advice["advice::advice"]
  groups --> advice
  views --> cs["change_sides: focused pass<br/>(change places only)"]
  cs -- "change habits" --> cix
  views --> fp["fingerprint::profiles<br/>traits counted · change place<br/>· switch (D43), once"]
  fp --> advice
  fp -- "wallets" --> ep
  coins -- "{coins, groups, advice, wallets} JSON" --> ep["GET /api/privacy"]
  groups --> ep
  advice --> ep
  ep --> page["app.js: Coins (column, notes, filters)<br/>and the Privacy tab"]
```

1. Under the DB lock (only for the reads): `history::load` reads **every** stored tx — its
   inputs (with the value, address and owner of the coin each spends) and outputs (with owner),
   in primary-key order — plus the labels and the engine's pending snapshot (taken under the
   same lock, so a tx confirming meanwhile is never missed; one in both is taken once). The
   store holds only txs that touch your addresses (D21), so this is your history.
2. The lock is released. `history::views` **borrows** the stored rows and the pending txs into
   `HistoryTx { txid, pending, height, view }` — no string copied. `coins_index` counts each address's
   receives (stored + pending, from those rows — no query), reads the origin each of your coins'
   labels give it (`LabelIndex::tagged_origin_from`, `None` without a tag; with D67 §2's narrowed
   inheritance: a deposit to a KYC source with three or more outputs doesn't pass its transaction
   tag on to its owned outputs), records the coins spent in a deposit to a KYC source (the pure
   `is_deposit` over each tx, with the node's channel funding txids passed in as data), each
   deposit's transaction label sources (by txid), records
   the KYC sources that directly know each coin (D67 §2–3: a withdrawal's or deposit's label
   names, or *Source not named*; a deposit's spent coins; the change of a two-output deposit when
   its transaction tag decides the change; a wallet's default origin — its named KYC source when
   it has one, D67 §1, §6), and takes the wallets'
   default origins and source names from the config (wallet id → `WalletDefault`). The
   one-transaction index (`history::index_from`) carries the same direct sources and deposit
   label sources for the detail's inputs.
   Its change habits come from
   `fingerprint::change_sides`, a focused pass that counts only where each wallet's change sits.
   The full `fingerprint::profiles` runs **once** per report, for the `wallets` it shows; the
   change habits are read from those profiles (`change_sides_of`), not aggregated a second time.
3. `graph::build` interns your addresses (`HashMap<&'a str, usize>`, borrowing from the rows)
   and unions them in a `UnionFind`:

   | Link | When |
   |---|---|
   | Merged inputs | Your inputs in one tx — **not** in a coinjoin (`detect_coinjoin`). |
   | Identifiable change | Your inputs + your change, only when `change_identifiable` fires. Its `txid → vout` is kept for peel chains. |
   | Toxic change | A coinjoin's unmixed outputs of yours (`coinjoin`'s `toxic_change`) + your inputs of that coinjoin. |
   | Sweep | A spend whose single output is yours: inputs + that output. |

   A coinjoin's mixed outputs are reached by no rule. Then the groups are frozen (`find` for every
   node) and peel chains measured: per tx with identifiable change, 1 + the longest chain among
   the txs whose identifiable change it spends (an explicit stack, no recursion).
4. `coins::analyze_with`, per unspent coin: the per-transaction findings of its creating tx (`analyze`, once
   per tx) that point at its output — `address_reuse`, `dust`, `change_identifiable`,
   `toxic_change`, `coinjoin_mixed`; `peel_chain {length}` (Caution) from `PEEL_CHAIN_MIN` = 3;
   `kyc_link {kyc_coins, sources}` when its group holds a coin known to a KYC source (spent or not — a KYC
   coin or one spent in a deposit to a source, D67 §2) — `kyc_coins` counts those coins and
   `sources` names the named sources linked to the coin (D67 §5; omitted when none); Exposed
   if the coin's origin is non-KYC, Caution if unknown, none if its origin is KYC; sorted most
   serious first; and
   `key_visible` (D66) — whether its public key is visible on the blockchain: `taproot` for
   `P2tr`; `spent_from` for `P2pkh`, `P2wpkh`, `P2sh`, `P2wsh` when the address has been an
   input of your transactions (stored or pending); `revealed_by_next_spend` when it has not been
   spent from and two or more of your unspent coins sit at that address; `null` when only its
   hash is on the chain or its type is unknown. It is a fact apart from `level`, never a finding
   or a privacy note. The spent-from set is one linear pass over the inputs (your own addresses
   only, borrowed from the rows); the unspent-per-address count comes from the unspent set
   (`HistoryIndex::receives` counts every received coin, spent or not, so it is not used there).

```json
{"sources": [{"source": "exchange-a", "first_time": 1600000000, "last_time": 1600006000},
             {"source": null}],
 "spent_sources": [{"source": "old-exchange", "first_time": 1500000000,
                    "last_time": 1500000300}],
 "coins": [{"txid": "…", "vout": 1, "level": "caution",
            "notes": [{"kind": "change_identifiable", "reasons": ["round_payment"], "level": "caution"},
                      {"kind": "peel_chain", "length": 3, "level": "caution"},
                      {"kind": "kyc_link", "kyc_coins": 2, "level": "caution"}],
            "linked": ["…:0", "…:0"], "origin": "unknown", "origin_default": false,
            "kyc_linked": true, "sources": [0], "key_visible": "taproot"}]}
// a coin whose origin a label tag decided also has "origin_from": "coin" | "address" | "transaction"
```

`level` is `null` without notes; `origin` is `kyc` · `non_kyc` · `unknown` (what its labels and
wallet default say); `origin_default` =
it is the wallet's default (the page adds *(wallet default)*); `origin_from` = whose label's tag
decided it (absent when none did; D44 — the label editor shows *Effective origin: KYC — from its
transaction's label*, since its Origin selector edits only the label being edited); `kyc_linked` = the group holds a
coin known to a KYC source (this one included — D67 §2) — the page's *Linked to KYC* filter;
`sources` = the report's KYC sources linked to at least one unspent coin (D67 §3–4), named
sources sorted, then `null` for *Source not named*, each a `SourceInfo {source, first_time?,
last_time?}`, so a name is stored once; a coin's `sources` is the union of its group's direct
sources, spent or not, and is non-empty exactly when `kyc_linked` is true; `spent_sources` = the
same source entries for sources linked only to spent coins (D67 §4), by name, not indexed by
any coin. `first_time` / `last_time` = the block times (unix seconds) of the earliest and latest
tagged withdrawal or deposit of that source: a withdrawal (or deposit change) is dated by the
transaction that created the coin, a deposit by its own transaction, and a pending or undated
transaction gives no date; a source known only through a wallet default has none (both absent);
`key_visible` = `taproot` · `spent_from` · `revealed_by_next_spend` · `null` (D66) — a fact about
the coin, not part of `level`.

**Origin tags.** `labels::origin_tags`: the one parser for a label's origin tags (D40, D67) —
whole words `#kyc` / `#nokyc` and `#kyc:<name>` (split on whitespace, ASCII case-insensitive;
both kinds = unknown). A `#kyc:<name>` word names a KYC source: 1 to `MAX_SOURCE_NAME_CHARS`
ASCII letters, digits, `-` or `_`, lower-cased and without duplicates; an invalid name counts as
plain `#kyc`. `origin_tag` reads only the origin; `source_names` collects the distinct valid
names in a label index, sorted; `GET /api/labels/sources` adds the valid names of the wallet
defaults (D67 §1, §6) for the Source fields' suggestions.
`LabelIndex::tagged_origin_from`: the coin's own label, then its address's, then its tx's — the
first label carrying a tag decides, and it also says which (`OriginFrom`). History loads origins
through `history::tagged_origin`: for a transaction that is a **deposit** to a KYC source with
three or more outputs its transaction tag does not pass to its owned outputs (D67 §2); with two
outputs the change still inherits it, and a coin's own or address's label still decides.
`HistoryIndex::coin_origin`
adds the last step: no tag → the owning wallet's default (`Wallet.origin`, Settings → Wallets) →
else unknown; a tag always wins, a both-tags label (unknown) included. `WalletDefault` carries
that default's origin and, for KYC, its valid `Wallet.origin_source` name (`origin_source_name`,
lower-cased; a bad stored name reads as `None`). `HistoryIndex` keeps two facts apart:
- **origin** (`coin_origin`) — what its labels (and wallet default) say, used by `CoinPrivacy.origin`,
  `Group.non_kyc`, a coin's history and the `kyc_merge` finding;
- **direct sources** (`HistoryIndex::coin_sources`) — the KYC sources that directly know a coin
  and how (`sources::KnownSource { source, how }`, D67 §2): `paid_you` (a withdrawal, or a KYC
  tag deciding the coin), `deposit` (a coin spent in a deposit), `deposit_change` (the change
  of a two-output deposit whose transaction tag decides it) or `wallet_default`; `source` is the
  lower-cased `#kyc:<name>` name, or `None` for plain `#kyc` and a wallet default without a name.
  A coin marked non-KYC and deposited stays
  non-KYC and is known to that source. `HistoryIndex::with_direct_sources` carries the
  whole-history map; a hand-built or one-transaction index falls back to its origins, deposit
  facts and wallet defaults (named when the default names one), and `history::index_from` fills
  the map for the detail's inputs from the same rule. `HistoryIndex::with_deposit_label_sources`
  carries each deposit's transaction label sources by txid (both indexes); `deposit_sources`
  reads them for the `non_kyc_deposit` finding. `coins::analyze_with` unions a group's direct sources
  over all its coins, spent or not, and gives each unspent coin the indexes of that union in
  the report's `sources` list (a coin without an address is alone in its set and carries its
  own direct sources). `kyc_linked`, `Group.kyc`, the KYC link note and *Linked to KYC* all
  say whether that union is non-empty; `origin` stays what the labels say. It also collects
  every source's earliest and latest tagged withdrawal or deposit (`SourceInfo`, D67 §4) from
  the block times already loaded: `paid_you` and `deposit_change` from the coin's creating
  transaction, `deposit` from the transaction that spent the coin, nothing for `wallet_default`
  or a pending/undated transaction; sources linked only to spent coins go in `spent_sources`
  (the union of all direct sources minus those linked to an unspent coin), by name.

`is_deposit(txid, tx, tag, fundings)` is pure: a tx is a deposit when its transaction label's tag
is `Some(Origin::Kyc)` (not contradicted by `#nokyc`), it has at least one input of yours and at
least one output that isn't yours, is not a coinjoin (`detect_coinjoin`), and `txid` isn't a
funding tx of your node's channels (`ChannelIndex::fundings`, passed in as data). The same
narrowed origin inheritance is applied in the three places origins are loaded:
`history::coins_index_with_sides` (the whole history), `index_from` (a coin's creating tx is in
the rows already loaded, for the detail's `kyc_merge`) and `lightning_facts` (three indexed
lookups per distinct creating tx of a funding input: existence, inputs and outputs). The detail,
Coins, Privacy and a coin's history agree on one coin. The default
lives in the vault's config, not in `labels`: BIP329 has no record type for a whole wallet
(`xpub` names one key — not a multisig), so a labels export doesn't carry it; the `vault.age`
backup does.

**Cost.** Three queries, each one pass over its table in key order (the `inputs` row joins the
spent output by primary key and its owner by `addresses`' primary key): O(inputs + outputs)
rows, then O((inputs + outputs) · α) in memory for the union-find, one `analyze` per tx that
created an unspent coin, and the source dates from one more linear pass over your owned
outputs and inputs (one direct-source lookup each, no extra query). `is_deposit` runs once per
tx inside the existing `coins_index` pass (no extra pass; only tagged txs are checked for
coinjoin shape), and each coin's deposit-known check is one hash lookup; there is no cap. For a personal wallet (thousands of txs) that is
milliseconds; the DB lock is held only for the reads, so the live engine waits no longer than
for any other read. No cap: the history is already bounded by what the store holds.

**The sources of an opened coin.** `GET /api/privacy/sources?coin=<txid>:<vout>` gives the
reason for each source linked to one coin (D67 §3), computed on request from the same rows as
`GET /api/privacy` (`load_privacy_rows`, `full_index`, `graph::build`), nothing persisted, no
network request; store reads stay in `history.rs`. `sources::reasons` is pure: for each source
linked to the coin (its group's union, or its own when it has no address) it finds the nearest
coin that source directly knows — breadth-first over the graph from the opened coin's address,
including spent coins, never a search per pair — records `how` that source knows it, and takes
the `links` on `Graph::path` from the opened coin to it (empty for the coin itself,
`same_address` for another coin at its address). The report never carries a path per coin and
source: in one large group that grows with the square of its coins. No cap (D59): one traversal
of the group and one path per source. Handler `coin_sources` is session-gated (401), parses the
reference strictly (400: 64 lowercase hex, `:`, a `u32`), and answers 404 for a coin that isn't
yours or isn't in your history; the page asks it only when a coin is opened.

```json
{"sources": [{"source": "exchange-a", "nearest": "…:0",
              "how": "paid_you",
              "links": [{"kind": "change", "txid": "…"}]}]}
```
// `source`: a name or `null` (Source not named); `how`: `paid_you` | `deposit` | `deposit_change` | `wallet_default`

**Frontend.** `loadPrivacy` runs when Coins (or Privacy) is shown and the data is stale (it
goes stale on every portfolio load, i.e. every engine change and every label save); both tabs
read the one result in `S.privacy`. The table has seven columns (Amount · Label · Wallet · Age ·
Status · Privacy · a chevron) and no links: `pvCell` shows the highest level's chip (the Activity
classes, amber, never red) or a muted *No notes*, and — when `key_visible` is set (D66) —
`keyMark` adds a small neutral marker (`Key visible` for `taproot` and `spent_from`, `Key not
yet visible` for `revealed_by_next_spend`; muted, never red or a privacy-level colour, with the
words in `KEY_VISIBLE`). **The row opens the coin** (D58): a click
anywhere on it (not on a control or selected text), or its last cell's `<button aria-expanded
aria-controls>` (the keyboard's way in: Enter, Space), opens `coinDetailHTML` in a row below —
the whole address, the path, the origin (with *Set origin: KYC* where it is offered), when it
was received, *Group B · linked with N other coins* (the Privacy tab's letter, from the report's
`groups`) → `S.coins.group` (a visible, clearable filter), its **Linked to:** row when it has
sources — each source (escaped user text; `null` is *Source not named*) with its reason, the
path rendered by the Privacy tab's `linkStepsHTML` so it reads the same, sources folded with
`foldMore` — the notes through the Activity
renderer (`findingHTML(…, places = false)`; the coin's own value feeds the change sentence,
through `amt()` so *Hide amounts* masks it; three shown, the rest folded), then when
`key_visible` is set one *Public key* line with the reason and its explanation behind the
*Why?* expansion (`KEY_VISIBLE`), and *Add label* (a
button) · *View transaction* · *Show history* (links). It opens before the privacy data
arrives, with the facts it has. One coin is open at a time (`S.coins.open`); the focus stays on
its button. Each coin is its own `<tbody>`, so the first 25 show and the rest fold together with
their open rows (`foldMore`). `pvKeeps` applies the Privacy filter
(`caution`, `exposed`, `kyc`, `source:<name>` and `source:*` for *Source not named*; without
data a filter keeps nothing). `loadPrivacy` parses each report source (`parseSource`) into
`S.privacy.sourceInfo` (aligned with the names in `S.privacy.sources`) and the spent-only ones
into `S.privacy.spentSources`. `renderPvFilter` fills the empty `#coins-pv` select with the
fixed choices and one `<option>` *Linked to <source>* per report source (escaped text and
value), keeps a chosen source across a live update while it is still in the report, and sends
the choice back to *All* when it disappears. Opening a coin asks
`GET /api/privacy/sources` (`loadCoinReasons`, gated through `api`); a live privacy reload asks
it again for the open coin. *Hide amounts* hides labels, not a source or its reason. The panel
is `position: sticky` so it stays in view in the horizontally scrolling table at phone width
(`.cdetail`). The label editors carry an Origin `<select>`: `withOrigin` rewrites the tag word
in the field, `originOf` follows typing — the same rule as the server.

---

## The Privacy tab (`privacy/`, D41)

Rationale: [D41](../adr/0041-privacy-tab.md).

**What and where.** The Privacy tab shows your coins as **groups an observer could link**, the
reason between every two coins of a group, and **what you can do**. It reads the same
`GET /api/privacy` as Coins: `privacy::report` builds the graph and the unspent set **once** and
lends them to the three parts — `coins::analyze_with` (the per-coin notes above),
`groups::build` and `advice::advice`. `groups::build` returns a `GroupAnalysis`: advice reads its
one-direction close-in-time pairs, then `GroupAnalysis::emit` fills the two directed views in the
report's groups. Computed on request, nothing persisted, no network request; store reads stay in
`history.rs`.

**Why two addresses are linked.** The graph keeps one `Link { kind, txid }` per union that
joined two sets — a spanning forest, so two addresses of a group have exactly one path of links
between them (`Graph::path`; the rules are in `privacy/graph.rs`'s header). The links borrow
their txid from the rows; `groups::build` turns the ones it shows into owned `LinkStep`s, so the
report can leave the closure that owns the rows.

| `kind` | Kept when | Between |
|---|---|---|
| `spent_together` | your inputs in one tx (not a coinjoin) | your first input and each other one |
| `change` | `change_identifiable` fires | your first input and the change |
| `single_output` | a spend whose single output is yours | your first input and that output |
| `toxic_change` | a coinjoin with your unmixed change | your first input, your other inputs and the change |
| `same_address` | never kept — nodes *are* addresses | written between two coins at one address |

**Groups.** Every unspent coin is in one group: the unspent coins of one set of the graph (a coin
without an address is alone). For each group:

- **order** — a depth-first walk (preorder) of its tree from the address of its oldest coin,
  links in the order they were found; the coins at one address listed together, oldest first.
  Neighbours in a tree walk are close, so the path between two listed coins is short, and coins at
  one address are always next to each other (which the *same address* advice relies on, skipping
  dust-noted coins);
- **links** — `links[i]` explains `coins[i]` and `coins[i + 1]`: `[same_address]`, or the tree's
  path between their addresses, in order;
- **`kyc` / `non_kyc`** — `kyc`: the group holds a coin **known to a KYC source** (D67 §2), **spent
  or not** — a KYC coin (`HistoryIndex::coin_origin`) or one spent in a deposit; `non_kyc`: a coin
  of non-KYC origin;
- **`kyc_spent_only` / `non_kyc_spent_only`** — that fact comes **only** from spent coins: none
  of the listed (unspent) coins has it. Each listed coin carries its origin and whether it is
  known (`Member::origin`, `Member::known`), and `members.iter().any(…)` asks whether one of
  them is known to a KYC source (non-KYC); a coin without an address is its own set, so never
  "spent only";
- **letter** — groups of two coins or more are named `A`, `B`, … `Z`, `AA`, `AB`… (bijective base
  26, `groups::letter`) in the order of their **oldest coin**: the key `(pending, height, txid,
  vout)` — a tuple, so its derived `Ord` compares field by field (`false < true`: confirmed
  first). **Not by value**, which would give away the ranking with *Hide amounts* on. Single
  coins come after the named groups, unnamed (`letter: null`).

**Advice** (`advice.rs`) — a pure function of the groups, the coins' notes and the report's
source names, returning data (`AdviceKind`, tagged JSON) that the page words:

| `kind` | Level | When | Data |
|---|---|---|---|
| `never_mix` | Exposed | you hold a set tied to a KYC source (`kyc`) **and** a set whose unspent coins are all non-KYC (and not `kyc`) | `kyc`: one named group — or every single KYC coin together; `non_kyc`: every all-non-KYC set; `sources`: the named KYC sources of the `kyc` side, omitted when none |
| `keep_apart` | Caution | a **named** group tied to a KYC source or holding an Exposed coin, not already a `never_mix` KYC side | `group`; `sources`: the named KYC sources linked to it, omitted when none |
| `keep_sources_apart` | Caution | you hold two groups or more linked to named KYC sources, and a named source is linked to one group and not to another | `by_source`: one `{source, groups}` per named source, sorted by name; unlinked coins are single-coin groups, grouped by the page as *never mix* does |
| `freeze_dust` | Caution | unspent coins with a dust note | `coins` |
| `change_with_mixed` | Caution | coinjoin change **and** mixed outputs | `change`, `mixed` |
| `mixed_together` | Caution | two mixed outputs or more | `coins` |
| `same_address` | Note | coins at one address (a run joined by `same_address`), dust-noted coins left out | `group`, `coins` |

Groups are indexes into `groups`, coins `txid:vout` in the groups' order. The rules push in the
order above, then `sort_by_key(|a| Reverse(a.level))` — a **stable** sort over the derived `Ord`
of `Level` — puts the most serious first and keeps that order within a level.

```json
{"coins": [ … ],
 "groups": [{"letter": "A", "coins": ["…:1", "…:0"],
             "links": [[{"kind": "change", "txid": "…"}, {"kind": "spent_together", "txid": "…"}]],
             "kyc": true, "non_kyc": false, "kyc_spent_only": true, "non_kyc_spent_only": false},
            {"letter": null, "coins": ["…:0"], "links": [], "kyc": false, "non_kyc": true,
             "kyc_spent_only": false, "non_kyc_spent_only": false}],
 "advice": [{"kind": "never_mix", "kyc": [0], "non_kyc": [1], "level": "exposed"}]}
```

**Cost.** On top of the coin analysis: the links are kept during the unions (O(addresses)); per
group one tree walk, rooted once (parent, depth and the link to the parent), and per pair of
listed coins two lifts to the deepest common ancestor — O(the path's length), not a search over
the group for every pair. The
close-in-time sweep is bounded as described below; its advice is linear in the retained pairs and
the other advice is linear in the coins.

**Frontend.** `#privacy` (between Coins and Lightning) renders `privacyTabHTML()` from
`S.privacy` and the portfolio's rows (amount, label, address — joined by `txid:vout`), in the
order Summary → What you can do → Who knows what → the evidence (groups, fingerprint) → Your
Lightning node (D58). **Each finding is said once**, in What you can do; the evidence cards
hold facts and end with *Advice: ↑ 1 · ↑ 5* buttons (`adviceIndex` numbers the items and maps
each to the groups and wallets it is about, `backLinksHTML` writes the links; the focus moves
to the item's title).

- **Summary** — `summaryText` (coins per level and groups in sentences, never a score; with no
  named group it says *This app found no link on the blockchain between any two of your coins.*,
  and adds *Some were spent close in time, though: see below.* when a valid close-in-time advice
  item is present), and `levelBarHTML`: a thin stacked SVG bar (rect
  geometry as attributes — the CSP forbids `style`), weighed by value, or **counted** when
  *Hide amounts* is on (and it says so), with a key and an `aria-label`. When any coin's key is
  visible (`taproot` or `spent_from`, D66), `privacySummaryHTML` adds one sentence from the same
  report: *N coins (X BTC) have their public key visible on the blockchain*, the amount through
  `amt()` so the unit and *Hide amounts* apply; a `revealed_by_next_spend` coin is not counted
  and the sentence is absent when none is visible. A group tying KYC and
  non-KYC coins is said by the advice that names it (`mixedIn`: never mix for its KYC side, keep
  apart for its group; `mixLines` starts that item with `mixSentence`); only a mix no advice
  names keeps an Exposed line here. `mixSentence`, `spentOriginText` and the KYC advice name the
  group's named sources when it has any (`sourceListHTML`: short lists inline, a long list folded
  with `foldMore`) and read as before when none is named.
- **Group cards** — `groupCardHTML` per named group, a *Not linked* card for the rest. A row is
  a `<button aria-expanded aria-controls>`: the origin dot (fill per origin — blue KYC, striped
  lilac non-KYC, hatched unknown — **plus its letter K / N / ?**; the origin only), label,
  origin word, short address, amount with a thin value bar, level chip; clicking it opens the
  coin's notes through `coinNotesHTML`. A card keeps its five most important coins in their
  place in the chain and folds the rest in place (`foldRuns`); *Not linked* shows five
  (`foldMore`). A card whose KYC coin is spent says so (`spentOriginText`) — unless the group is
  a KYC + non-KYC mix an advice item already says. Between two rows,
  `linkStepsHTML` writes a **short** line from the server's steps: `linkPlan` drops a step seen
  before (same kind, same tx), merges consecutive steps of one tx (*spent together with its
  change*), then groups consecutive transactions of the same kinds into one phrase (*coinjoin
  change through 4 coinjoins*); more than three phrases become the first, *via N more
  transactions*, the last. A single-tx phrase names its tx (*spent into one coin (87dc…8e1f)*);
  when any tx isn't named, a `<button aria-expanded aria-controls>` *Show all N transactions*
  opens an `<ol>` with one line per tx. Every txid is checked against `TXID` and links to
  `#activity?tx=…`. Which lists are open is kept in `S.privacy.links` (by `clk-<letter>-<i>`),
  so a re-render keeps them, and focus returns to the button. An opened coin's *Linked to* row
  on Coins reuses the same `linkStepsHTML` for its source paths (route in [Coin privacy](#coin-privacy-privacy-d40)).
- **What you can do** — `ADVICE` holds one entry per kind (title, text, an optional `detail`,
  the coins shown as chips, *Why?*, *What you can do*), numbered and ranked by level (the
  server's order), five shown and the rest folded. *Keep each source's coins apart* lists one
  line per named source — its groups as buttons and its loose coins counted — folded when long;
  the other KYC advice names its source names inline (folded when long). *group A* is a button that focuses its card,
  a coin chip a button that shows its row (opening its fold, `S.privacy.reveal`), *Fingerprint:
  Savings* a button to that wallet's card. *Don't spend separated groups close together* lists
  each pair with its blocks, transactions and count (`closeHTML`, from the groups'
  `close_in_time`), sorted by level and then distance in blocks: three in view, the rest folded
  with `foldMore`, at most `PAIRS_LISTED` (200) in the page — laying out every pair the server
  may send (up to 32,000) freezes the page for seconds — and past 200 pairs a line gives the
  total. *Your change is always the last output* says in how many spends. When the close-in-time
  sweep stops at a bound, the report carries `close_in_time_truncated: true` and the tab says
  *Close-in-time analysis reached its limit, so the pairs and counts shown may be incomplete.*
  The field is absent from a complete report. An unknown kind or level renders nothing.
- **Who knows what** — `whoKnowsHTML(list, P)` over the report's coins and `S.privacy`: the
  *All sources together* row first (`If all your sources shared their data.`; a coin linked to
  more than one source counted once), then one row per source (`whoRowHTML`) with its unspent
  coins, amount, share of the balance and `whoDatesText` (*Tagged Sep 20, 2020 – Dec 19, 2026*,
  one date when both fall on one day, nothing when undated), then sources linked only to spent
  coins (D67 §4) last by name, marked *no coins left* and without *Show coins*. Counts, amounts
  and shares use the same portfolio values as `levelBarHTML` (`shareText` is shared: `<1%` for a
  rounded-down share, `0%` for a zero balance). Rows sort by amount then name, or by name under
  *Hide amounts* before `foldMore` (the first five rows show, the total first, the rest behind
  *Show N more sources*); *Hide amounts* drops amounts and shares but keeps counts and dates. A
  coin with several sources makes the rows add up past the total; only then a line says *A coin
  can be linked to more than one source.* With no source at all the section is one sentence on
  how to tag a coin or a payment. *Show coins* carries the Coins filter value (`kyc` for *All
  sources together*, `source:<name>` / `source:*` for a source) to `showCoinsFor` in the Coins
  part, which clears the wallet, search and linked-group filters, sets the privacy filter, opens
  `#coins` and lets the tab change focus its heading.
- **Hide amounts** — amounts masked, value bars dropped, labels masked; addresses and origin
  dots stay, so a coin can still be told apart; the bar counts coins; *Who knows what* drops
  amounts and shares and sorts its rows by name.
- Colour tokens in `app.css`: `--origin-kyc`, `--origin-non` (+ `--origin-non-line`),
  `--origin-unk` (+ line), `--lv-caution`, `--lv-note`, and `--gain` (teal, kept for showing
  privacy gained). The app is dark only; each bar shade is ≥ 3:1 on `--bg` and `--panel`, the
  dots' letters ≥ 4.5:1 on their fill. No `--bad`: amber for levels, never red.

---

## Wallet fingerprint (`privacy/fingerprint.rs`, D43)

Rationale: [D43](../adr/0043-wallet-fingerprinting.md).

**Where the data comes from.** Schema v9's four columns are filled **whenever a tx is stored**,
from the decoded `bitcoin::Transaction`: `sync::build_record` (the only production store path:
catch-up, live rounds, rescans — all through `apply_histories` → `store::apply_changes` →
`insert_record`) and, for the pending txs held in memory, `pending_tx::assemble` (which also
keeps the tip it was assembled at, for the locktime). `low_r` is read per input by
`fingerprint::low_r(&TxIn, ScriptType)` — the spent coin's type says where the signatures are;
each is parsed by `bitcoin::ecdsa::Signature::from_slice` and is low when
`serialize_compact()[0] < 0x80`. No fill-in: a row from before v9 stays `NULL` (unknown) until
a **rescan from scratch** stores every tx again ([Rescan](sync.md#rescan)).

```mermaid
flowchart LR
  node["node: raw tx<br/>(verified against its txid)"] --> br["sync::build_record<br/>version · locktime<br/>sequence · low_r"]
  node -. "mempool" .-> asm["pending_tx::assemble<br/>(+ the tip)"]
  br --> db[("history.db v9<br/>txs · inputs")]
  db -- "history::load / transactions::detail" --> view["TxView + TxMeta<br/>(borrowed)"]
  asm -.-> view
  view --> tr["traits → wallet_fingerprint<br/>(a Note per spend)"]
  view --> pr["profiles → per wallet<br/>counts · change place · switch"]
  pr -- "change_sides" --> ix["HistoryIndex"]
  ix --> ci["change_identifiable<br/>reason: position"]
  pr --> adv["advice: change_position"]
```

**Traits** (`traits(view)`, `None` when the tx isn't a spend of yours or has no stored
version): `version` (`v1` / `v2` / `v3` / `other`), `locktime` (`zero` · `at_height` — a height
at most `ANTI_FEE_SNIPING_WINDOW` = 100 below `TxMeta::height`, the confirming block or the tip
while pending · `other_height` · `time` ≥ `LOCK_TIME_THRESHOLD`; a height with nothing to compare
to is unknown), `rbf` (an input's `nSequence` < `0xfffffffe`) and `sequence` (`final` /
`no_rbf` / `rbf` / `other` / `mixed`, over every input; unknown if one is missing),
`inputs_order` / `outputs_order` (BIP69: previous txid as shown — the reversed hash bytes, which
is how the store keeps it, so the text compares — then vout; value, then `scriptPubKey` bytes,
rebuilt from the address only to break a tie; `not_applicable` below two), `low_r` (over your
inputs with a known value). Unknown traits are skipped in the JSON:

```json
{"kind": "wallet_fingerprint", "level": "note", "outputs": [], "inputs": [],
 "traits": {"version": "v2", "locktime": "at_height", "rbf": true, "sequence": "rbf",
            "inputs_order": "not_applicable", "outputs_order": "unsorted", "low_r": true}}
```

**Per wallet** (`profiles(txs)` over the whole history, stored and pending; a spend from two
wallets counts for each), in `GET /api/privacy`'s `wallets`:

```json
{"wallet": "3r0wrtd9", "spends": 12, "missing": 0,
 "first_time": 1600000000, "last_time": 1700000000, "version": {"v2": 12},
 "locktime": {"at_height": 12}, "sequence": {"rbf": 12}, "rbf": {"yes": 12, "of": 12},
 "sorted": {"yes": 0, "of": 12},
 "low_r": {"yes": 12, "of": 12}, "change": {"last": 9},
 "notes": [{"kind": "change_position", "position": "last", "spends": 9, "level": "caution"},
           {"kind": "fingerprint_changed", "level": "note", "txid": "…", "height": 120,
            "time": 1700000000, "from": {"version": "v1", "locktime": "at_height", "sequence": "rbf"},
            "to": {"version": "v2", "locktime": "at_height", "sequence": "rbf"}}]}
```

- `first_time` / `last_time`: the block time (unix seconds) of the **earliest** and **latest
  confirmed** spend counted in `spends` — a spend with no details stored counts too, and a
  pending spend has no block time, so it leaves the span alone. Both are absent while the
  wallet has no confirmed spend. Two comparisons per spend over the history already loaded: no
  read, no allocation. The card prints them as *Sep 2020 – Nov 2026* (`fmtMonthShort`), one
  month when both fall in it.

- `change`: for spends where `heuristics::real_change` is that wallet's output — first, middle
  or last. One place only and ≥ `CHANGE_POSITION_MIN_SPENDS` = 5 → the `change_position`
  **Caution**, the `{"kind": "change_position", "wallet", "position", "level": "caution"}`
  advice, and the habit in `HistoryIndex` (`change_sides`), where `by_position` picks that
  output (first / last; a middle habit only in a spend with exactly three outputs, where the
  middle is one output — D44) — graded like every change heuristic: only when every pick is
  the real change.
- `fingerprint_changed` (**Note**): the spends with a known *style* (version, locktime kind,
  sequence style), oldest first, form exactly two runs, each ≥ `SWITCH_MIN_SPENDS` = 2; the
  first spend of the second run dates it.
- `missing`: spends without v9 details — the card says a rescan fetches them.
- No wallet software is named anywhere (a test checks the JSON).

**Frontend.** `FINDINGS.wallet_fingerprint` (`traitsText` writes "Version 2 · locktime at the
block height · RBF on · outputs not sorted · short signatures" — the RBF word is the sequence
style's (`SEQUENCE_WORDS`: *every input final (RBF off)*, *RBF off (locktime on)*, *RBF on*,
*unusual sequence numbers*, *mixed sequence numbers*), with a bare *RBF on/off* only for the
last two, D44), `change_position`,
`fingerprint_changed`, `CHANGE_REASONS.position`, `ADVICE.change_position`; the Privacy tab's
*Evidence — your wallets' fingerprint* (`fingerprintsHTML`: a `gcard fpcard` per wallet in
config order, its header *12 spends · Sep 2020 – Nov 2026* — the count, then the months its
confirmed spends span (`fmtMonthShort`), one month when both fall in it, the count alone while
none is confirmed; dates are not amounts, so *Hide amounts* leaves them —, the counts as
`.fp-traits` chips — the sequence styles among them, except *RBF
on*, which the RBF line counts; the traits a finding is about first, the others folded
(`findingTraits`) —, its notes with `findingHTML`, except a change habit the advice already says,
then *Advice: ↑ k*). Counts only, so *Hide amounts*
changes nothing there except the one fee rate it names (D52, masked like every rate); no level
colour on a count, no red.

## What published chain analysis adds (`privacy/`, D52)

Rationale: [D52](../adr/0052-chain-analysis-rules.md).
Six rules from published chain analysis, computed from what `history.db` v13 already holds — no
new request, no schema change. Each sits where the data it needs already is:

| Rule | Where | Reads | Output |
|---|---|---|---|
| Exchange-type payout | `heuristics::exchange_payout` (in `HEURISTICS`) | one `TxView` | `FindingKind::ExchangePayout {payees, types}`, Note, at your outputs; coins inherit it (`coins::about_the_coin`) |
| Generic coinjoin rule | `heuristics::{detect_coinjoin, join_shaped, equal_majority}` | one `TxView` | JoinMarket-like rounds recognised; own splits are never coinjoins; fewer false `Generic` coinjoins |
| Whole-number fee rate | `fingerprint::whole_fee_rate`, `traits` | `TxMeta.fee`, `TxMeta.vsize` | traits `whole_fee_rate` / `fee_rate`; profile `whole_fee_rate`, `same_fee_rate` |
| Stricter peel chains | `graph::build`, `peel_lengths` (`Built`, `LockKind`, `Peel`) | `TxMeta`, input sequences, `HistoryTx.fee/vsize` | `peel_chain` length; `PeelChain.whole_fee_rates` |
| Close in time | `groups::{close_in_time, sweep}` (end of `groups::build`) | confirmed spends' heights, the graph | one-direction `ClosePair`; emitted `Group.close_in_time`; advice `CloseInTime` |
| Oldest coins first | `selection::oldest_first` (called by `fingerprint::profiles`) | the whole history | profile `oldest_first` |

- **Whole fee rate, in integers.** `n = (fee + vsize/2) / vsize` (the nearest whole number), whole
  when `20·|fee − n·vsize| ≤ vsize` and `n ≥ 1` (`checked_*`: no overflow, no float). `TxMeta`
  carries `fee` and `vsize` (the stored tx fee, or the pending one's; the detail fills them from
  `tx_fee` and `vsize`); a zero or missing size → unknown.
- **`join_shaped`** — for the generic branch, after `detect_coinjoin` rejects a transaction
  whose every input is yours (D39): the ratio `n_in·5 ≥ n_out` and `n_out·5 ≥ n_in` runs first;
  addresses are hashed in a `HashSet` (no output address twice, none equal to an input's;
  unknown addresses never count); no output with no address **and** value 0 (the store's
  stand-in for `OP_RETURN`); and either `2·(distinct input values + unknown input values +
  distinct output values) ≤ n_in + n_out` or `equal_majority`: inputs of yours **and** of
  someone else, at least three equal outputs of one value with one yours and at least two not,
  at least as many inputs as equal outputs, and equal outputs at least half of all outputs.
- **Peel links.** `peel_lengths` keeps, per payment with identifiable change, a `Built` (version
  as `TxVersion`, locktime as `LockKind` zero / height / time, `SequenceStyle` over every
  input) and whether its own rate is whole. A parent counts only if `Built::same_as` — every
  setting known on both sides equal (`Option::zip` → `is_none_or`). The longest parent wins
  (`Peel` orders by length, then all-whole); `whole` = own rate whole ∧ the parent chain's.
  `build` doesn't enter a payment into `change` when its identifiable change pays one of its own
  input addresses — the graph's links still record the change, the chain doesn't pass.
- **Close in time.** `groups::build` keeps each card's graph set (`SetKey`) through the sort,
  then `close_in_time` collects `(height, card, txid)` for every confirmed, non-coinjoin spend of
  a card's set (one per card and tx), sorts them, and for each looks back while the gap is ≤
  `CLOSE_IN_TIME_BLOCKS` = 6. A `BTreeMap<(card, card), Pair>` counts the pairs and keeps the
  closest, stopping at `MAX_CLOSE_IN_TIME_COMPARISONS` or `MAX_CLOSE_IN_TIME_PAIRS`. The resulting
  `ClosePair` borrows its txids and appears once, lower card first. `advice::advice` reads those
  pairs directly; `GroupAnalysis::emit` then creates each card's directed `CloseInTime`, its own
  spend first. `ClosePair::level` is Caution when `kyc_against_non_kyc` (one card `kyc`, the other
  `non_kyc && !kyc`), so `advice::advice` emits one `CloseInTime {pairs, kyc}` (Caution when `kyc`,
  else Note). A bound that stops the sweep sets `close_in_time_truncated`; partial counts are never
  presented as complete.
- **Oldest first — one pass.** Coins: every confirmed owned output, `outpoint → (wallet, age)`
  with `Age = (height, txid, vout)`; `spent_at`: the height of the confirmed tx spending it.
  Events: `Arrive` at `height + 1`, `Leave` at the spending height (a coin gone by the block
  after its own is skipped), `Check` for each confirmed own spend with ≥ 3 coins of one wallet.
  Sorted by `(block, Event)` — the derived order puts `Arrive`/`Leave` before `Check` within a
  block; a `BTreeSet<Age>` per wallet holds what is available. A check: empty set → no answer; a
  chosen coin not in `coins` → no answer; else oldest first unless a chosen coin is younger
  than an available one (`younger_than`: the set's first element in an earlier block, or an
  earlier output of the **same** tx — a `range` query; other coins of one block are a tie).
  **O((coins + inputs) · log coins)**. Pending spends are not checked (no block).

```mermaid
flowchart LR
  txs["HistoryTx[] (borrowed rows)"] --> ev["events: Arrive c+1 · Leave x · Check h"]
  ev --> sort["sort by (block, kind)"]
  sort --> walk["walk: BTreeSet&lt;Age&gt; per wallet"]
  walk --> out["(txid, wallet) → bool"]
  out --> prof["profiles: oldest_first Share"]
```

**Frontend.** `FINDINGS.exchange_payout`; `setOriginButton(txid, c)` (only for an unknown
origin, not while hidden, a valid txid) → `data-set-origin` → `setOriginKyc(txid)`: `S.edit =
{kind: "tx", ref, preset: "kyc"}` and `#activity?tx=…`; `editorHTML` applies the preset with
`withOrigin` (when it fits 255 characters) and offers *Remove label* only for a label that
exists; `showTxFocus` focuses the field. Nothing is posted until Save. `traitsText` adds
*whole-number fee rate (N sat/vB)* (`rateWord`: masked when hidden); `fpLinesHTML` the shares
and *the same whole number each time*, *oldest coins first N of M spends with 3+ inputs*;
`FINDINGS.peel_chain` its whole-rate sentence; `ADVICE.close_in_time` with `closeHTML` lines for
the pairs it lists (each pair once); the Coins filter `payout`. Styles `.pv-act`,
`.adv-pairs` (no level colour beyond the badge, no red).

## Change found by its next spend (`privacy/next_spend.rs`, D53)

Rationale: [D53](../adr/0053-next-spend-change.md).

The published *findNext2* rule (Kappos et al. 2022), applied as an observer would to a spend `S`
of yours. An output **qualifies** when it is spent (1), its address type is in the sender's
cluster — `S`'s input addresses and every address ever spent with them, a union-find over every
non-coinjoin tx of the history (2) —, its spender has `S`'s settings: version, RBF, locktime
kind, SegWit (3), that spender's inputs were only ever spent together with each other (4), and
it sits at the wallet's change position when it has that habit (5). **Exactly one** qualifying
output is the observer's change; the reason `ChangeReason::NextSpend` fires only when that one
output **is** your change (D39).

- **Your change** — all five decided from the store: its spend and every co-spend of your
  addresses are in your history. Unknown (a setting not stored, a foreign input) → *doesn't
  qualify*.
- **A payment** — 2 and 5 are local; 1 and 3 come from the stored answer; 4 is taken as
  satisfied (asking it would need more queries). No answer, an error, a busy address → *may
  qualify* → no finding. Unknown is never *doesn't qualify*.
- **No question unless it can matter**: a payment is only asked about when your change already
  qualifies and the payment passes 2 and 5. Coinjoins, self-transfers, single-output spends,
  pending spends and spends whose settings aren't stored are skipped.

```mermaid
flowchart LR
  H["history.db: txs + next_spends"] --> A["assess (pure)"]
  A -- "picks, unchecked" --> I["HistoryIndex.next_spends"] --> F["change_identifiable: NextSpend"]
  A -- "asks (live engine only)" --> Q["get_history(payee) → ≤ 8 txs at/after S's block"]
  Q -- "verified by txid; spender's 4 settings only" --> W["save → next_spends (write gate)"]
```

**The checks (`chain/live/next_spend_step.rs`).** `Worker::next_spend_step`, called only in a **quiet moment of the
live loop** (a poll with no notification), so never during a catch-up, never blocking the pill,
the page or a Lock, and on the engine's one connection (no new host or connection type). Each
call: the setting on? the hourly budget (`Timing::max_next_spend_checks` =
`MAX_CHECKS_PER_HOUR`, a sliding window kept across reconnects) not used up? Then, if nothing is
queued, work out the queue (`assess_history` over the stored rows and answers at the tip —
after every catch-up and at each new tip; the DB lock held only for the reads); pop **one** ask;
`get_history` of the payee address (counted in the per-minute history bound like every other);
more than `MAX_HISTORY` entries → `unknown_busy`; else fetch at most `MAX_CANDIDATES` txs of that
history at or after `S`'s block (`sync::fetch_txs`, each verified against its txid) and find the
one spending the payment outpoint — keeping only its id, block and four settings. An error reply
(`provider::ServerError`) → `error`; any other failure ends the session like every failed call.
The answer is saved through the write gate; when the queue empties the store version is bumped
(the page reloads its findings). **Spread:** at most one history and one batch of ≤ 8 txs per
poll (1 s), at most 100 checks an hour — far below the 600 histories a minute bound (D27/D47).
**Re-checks:** *not spent* and errors after `RECHECK_BLOCKS`, a spender with fewer than
`FINAL_CONFIRMATIONS` (a mempool one included); busy never. Logs: counts only.

**What your Electrum server learns.** The addresses you paid — which it already sees as outputs
of your own transactions — looked up by the app, at most 100 an hour, over Tor. With the setting
off, nothing is asked; the answers already stored are kept and still used.

**API.** `GET /api/privacy` gains `next_spend: {checking, unchecked}`; the reason
`next_spend` joins `change_identifiable`'s `reasons` everywhere it appears (Activity detail, coin
notes, groups, a coin's history, advice). **Frontend:** `CHANGE_REASONS.next_spend`;
`nextSpendLineHTML` (the Summary's quiet line: *N of your payments haven't been checked yet …*
or *Checking … is off*); Settings → Privacy `p-next`, sent with every section's save
(`sectionPayload`) so only Privacy changes it. A fingerprint trait counted 0 of N isn't listed.

## A coin's history (`privacy/provenance.rs`, D42)

Rationale: [D42](../adr/0042-coin-history.md), revised by [D58](../adr/0058-ux-ui-redesign.md) (a tree).

**What and where.** `GET /api/privacy/history?coin=<txid>:<vout>` gives the history of **one coin
of yours**, held or spent, stored or pending: the transactions of yours it came through, newest
first, back through every coin of yours each one spent to where it came from outside. The handler (`server::routes::privacy::coin_history`) reads the
same rows as `GET /api/privacy` (`load_privacy_rows`: `history::load`, the labels and the
pending snapshot under the DB lock), then runs `provenance::history` after the lock is released.
Computed on request, nothing persisted, no network request; store reads stay in `history.rs`.

```mermaid
flowchart LR
  ref["?coin=txid:vout"] --> parse["parse_coin<br/>64 lowercase hex : u32<br/>(else 400)"]
  parse --> rows["load_privacy_rows<br/>(under the DB lock)"]
  rows --> views["history::views<br/>+ coins_index"]
  views --> walk["provenance::history"]
  walk --> graph["graph::build<br/>(peel chains)"]
  walk --> loop["worklist (VecDeque), breadth first:<br/>each coin spent → its step (largest_first)<br/>seen: txid → index · ≤ MAX_STEPS in all"]
  loop --> step["Ctx::step<br/>kind_of · analyze → added<br/>gained · held_change"]
  step --> arena["Vec&lt;Step&gt; + parents indexes<br/>end per leaf"]
  arena --> json["CoinHistory JSON<br/>(404 when not yours)"]
```

**The walk** (D58, revising D42). Start at the tx that created the coin: build its step and put
it on a **worklist** (a `VecDeque` of arena indexes, each with the coins of yours that step
spent, largest first). Each turn takes the **front** entry and, for each of its coins, finds
the step that created it: a step already in the arena (the map `seen`: txid → index) is only
pointed at; a new one is built (`Ctx::step`), pushed onto the arena and onto the **back** of
the worklist. Its index goes into the spending step's `parents`. Front out, back in = breadth
first, level by level, largest coin first — so when the cap is reached the steps left out are
always the oldest of their branches. No recursion; the worklist never holds more entries than
the arena.

- **Every coin spent is followed**, each its own branch, in `largest_first` order: by value; a
  tie goes to the oldest (the lower block of its creating tx; pending or unknown counts as
  newest), then the smaller `txid:vout` — a sort over the key `(value, Reverse(height),
  Reverse((txid, vout)))`, reversed. The first is the input with `role: history`.
- **A step reached twice** (two branches sharing an earlier tx) is **one** entry, its index in
  both `parents`; it follows the coin it was first reached by. Two coins of one tx spent in one
  step give that step one parent.
- **The cap**: `MAX_STEPS` = 50 entries in the arena, all branches together.
- **Each leaf carries its end** (`Step::end`; `null` = every coin of yours it spent is in
  `parents`):

| `end` | When |
|---|---|
| `outside` | the step spent no coin of yours: its coins came from outside |
| `channel` | the step brought the coin out of a channel of your node (D48): the branch stops |
| `older_not_shown` | at least one coin it spent wasn't traced: 50 steps were already in the arena (a step can have parents **and** this end, when the cap fell among its coins) |
| `unknown` | a coin it spent isn't in the history (never seen in practice) |

- **The arena.** Every step is one entry of `Vec<Step>`; links are indexes (`parents`). Step 0
  is the coin's creating tx. A step is built **before** it is linked, so no borrow of the
  vector is held while it grows, and a shared step needs no second owner. The JSON is a flat
  list the page walks by `parents`. Invariants (the module docs): `steps.len() ≤ MAX_STEPS`,
  each txid once, every index in range, same input → same order.

**A step** (`Step`): txid, pending, height, block `time`, `fee`, `vsize` (`HistoryTx` now carries
the last three, read by `history::load` with the height), the tx's own `label`, the `coin` it made
that the history follows, and:

| Field | From |
|---|---|
| `kind` (tagged: `received` · `payment_with_change` · `spent_together {count}` · `consolidation {count}` · `to_yourself` · `coinjoin {coinjoin, equal_outputs}`) | `kind_of`: `detect_coinjoin` first (the per-transaction rule), then your inputs (0 = received) and whether every output is yours |
| `inputs` / `outputs` (`StepCoin { n, value, address, role, coin, origin, label }`) | the rows; `role` = `history` · `also_spent` · `followed` · `yours` · `external`; for your coins their `txid:vout`, effective origin and inherited label |
| `added` (`CoinNote`s, most serious first) | `analyze` on that tx (the per-transaction rules): the findings pointing at the followed output, plus `merged_coins`, `kyc_merge`, `sources_together`, `non_kyc_deposit` and `script_fingerprint` (about the whole spend); a `peel_chain` at the coin (`coins::peel_note`); a coinjoin's `coinjoin_mixed` is left out — it is the gain |
| `gained` (`"mixed"` or null) | a `coinjoin_mixed` finding on the followed output |
| `held_change` | a coinjoin's `toxic_change` outputs other than the followed one, still unspent (`coins::unspent`) |

The coin itself (`ThisCoin`): value, address, wallet, origin (+ `origin_default`), inherited
label, `spent` (by a stored tx, or a pending tx spending a pending coin — as on Coins), `pending`.

```json
{"coin": {"txid": "ab9d…", "vout": 1, "value": 7000, "address": "bc1q…", "wallet": "3r0wrtd9",
          "origin": "unknown", "origin_default": false, "label": null, "spent": false, "pending": true},
 "steps": [
  {"txid": "ab9d…", "pending": true, "height": null, "time": null, "fee": 1000, "vsize": 113,
   "kind": "payment_with_change", "label": null, "coin": "ab9d…:1",
   "inputs": [{"n": 0, "value": 18000, "address": "bc1q…", "role": "history",
               "coin": "4561…:1", "origin": "unknown", "label": null}],
   "outputs": [{"n": 0, "value": 10000, "address": "bc1q…", "role": "external", "coin": null, "origin": null, "label": null},
               {"n": 1, "value": 7000, "address": "bc1q…", "role": "followed", "coin": "ab9d…:1", "origin": "unknown", "label": null}],
   "added": [{"kind": "change_identifiable", "reasons": ["round_payment"], "level": "caution"},
             {"kind": "peel_chain", "length": 3, "level": "caution"}],
   "gained": null, "held_change": [], "parents": [1], "end": null},
  {"kind": "spent_together", "count": 2, "parents": [2, 3], "end": null, "…": "…"},
  {"kind": "payment_with_change", "parents": [4], "end": null, "…": "…"},
  {"kind": "received", "parents": [], "end": "outside", "…": "…"},
  {"kind": "received", "parents": [], "end": "outside", "…": "…"}]}
```

**The page.** `#coins/history/<txid>:<vout>` (or `#privacy/…`): `parseHash` checks the
reference (`coinRef`: the server's rule); `showView` keeps the opening tab `aria-current` and
shows `view-history`; `showHistory` → `loadCoinHistory` (a generation counter drops a stale
answer; 404 and 400 have their own messages) and `loadPrivacy` (the coin's notes now come from
the shared report). `historyHTML` writes everything:
- `historyReach` lists the steps reachable from step 0 by `parents` (breadth first, guarded
  against a loop or a bad index, at most 50) for `historySummary`: how many transactions and
  branches, how often privacy was lost (a step that added a Caution or Exposed note) and gained.
- `STEP_KINDS` holds each kind's icon, word, detail and title.
- `treeHTML` draws the tree: `column(start, …)` writes one straight timeline (`<ol class="tl">`)
  from a step down to a leaf or a fork; at a fork (`forkColumns`: one column per parent, with
  the coins of yours it traces and their total, plus a column for the coins not traced when
  `end` says so) it writes a `.fork` of `.branch` columns, each another `column`. A step drawn
  already (the `drawn` map) is not drawn again: a small card *Same step as in Coin k: title*
  (`data-goto`) points to it. Branch names: 1, 2 … at the first fork, 2a, 2b … under it
  (`branchName`); each branch's first card has its tag *Coin k of n · amount (· the largest)*.
- `stepCardHTML`, `thisCoinHTML` and `endHTML` render the parts; `addedHTML` reuses
  `FINDINGS`' sentences, the notes folded after the top two (`foldMore`, the long-lists rule);
  the date sits in the card; the dot on the rail is amber (`t-loss`), teal (`t-gain`) or
  orange (`t-this`); `stepLevel` gives the **level chip** (`.st-lvl`, shown only in the
  overview).
- **Layout** (CSS, every length of the tree in `em` — `rem` doesn't follow the zoom in
  WebKit): branch columns are `19em` wide (three fit the page), the tree is `max-content` wide
  inside `#tree-scroll`, which scrolls sideways; its right edge fades (a mask) until the class
  `at-end` is toggled on scroll (`treeEdge`, a capturing `scroll` listener). Each column draws
  its stretch of the fork's bar (`::after`) and its drop to the first card (`::before`).
- **Zoom**: `S.hist.zoom` (0.3…1), applied after each render through CSSOM
  (`#hist-tree.style.zoom`, which the CSP allows — never a `style` attribute). −/+ step through
  `ZOOM_STEPS`; *Fit the whole tree* = `fitZoom(width at 100 %, area width)`. A coin's first
  render opens fitted when the tree is wider than the area. Below 75 % the tree gets the class
  `overview` (kind, date, title and level chip only); its cards get `tabindex="0"` and
  `data-zoomin`, and a click or Enter calls `setZoom(1, i)`, which redraws at 100 % and brings
  that card into the middle with the focus. A redraw keeps the sideways scroll.

Step details are `<button aria-expanded aria-controls>`, kept open across re-renders in
`S.hist.open`. Every txid is checked against `TXID` and every coin reference against
`coinRef` before it becomes a link. Amounts go through `amt()` and labels through
`histLabel` (masked when hidden). Teal `--gain` is used only for *Gained*.
