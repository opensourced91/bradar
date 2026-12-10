# D58 — UX/UI redesign: five tabs and a Receive button, Settings in five, one Activity feed, a coin's history as a tree, long lists folded
Status: Accepted · Date: 2026-11-21 · Supersedes —

## Context

A UX/UI revision decided 2026-11-21, checked against the
[Bitcoin Design Guide](https://bitcoin.design/guide/). **Desktop first:** the phone layout is not
redesigned, but must keep working. It revises **D32** (information architecture, Settings) and
**D42** (the history's main line and its branches not followed).

## Decision

- **Five tabs:** Overview · Activity · Coins · Privacy · Lightning. **Receive** becomes the
  primary button of the top bar (same `#receive` view, still without a balance); **Settings**
  a gear icon (`#settings`); **Hide amounts** an eye icon button (`aria-pressed`, its name for
  screen readers). The status pill, the unit switch and Lock stay, smaller. Wallet cards on
  Overview show the whole name (the kind on its own line) and open Coins filtered to that wallet.
  *Why:* seven tabs and four controls crowded the bar; Receive is an action, Settings is not a
  place you browse.
- **Settings in five sections:** Wallets · Node · Privacy · Security · Data.
  *Node* = the Electrum connection and the Lightning node, each a summary line with *Change*
  once set up; the Lightning setup is three numbered steps (where your node is → bake a
  read-only macaroon, lncli / Umbrel behind a switch → give the app the macaroon). *Wallets*
  gains *Watch the node's on-chain wallet* (it adds wallets). *Data* = labels export/import
  and rescan from scratch. **The passphrase is asked when Save is pressed** (an inline
  confirm, like Rescan's), not by a field in every form — every save still sends it and the
  server checks it as before (D32). **Every Remove sits in a danger area** at the bottom of its
  section, confirmed inline.
- **One Activity feed** for on-chain and Lightning, with a filter *All · On-chain · Lightning*,
  merged by time on the server behind one cursor. Unpaid invoices join the Pending section;
  failed payments stay behind *show*. **The Lightning tab loses its Payments section** (one home
  for payments; a link to Activity filtered to Lightning). *Units:* Lightning amounts are in
  sats everywhere (the Lightning tab, Overview's card) — **except in the Activity feed, which
  follows the BTC/sats switch** so its amount column has one unit (msat fractions as extra
  decimals in BTC).
- **The Privacy tab, actions first:** Summary → *What you can do* (ranked by level) →
  evidence (groups, fingerprint). Each finding is said once, in *What you can do*; the evidence
  cards hold facts and point back to it. A coin's icon carries its origin only (K / N / ?); the
  level is the chip on the same row (the ring and its legend are gone).
- **Coins:** the row is the click target and opens the coin (address, path, origin, notes,
  and *Add label · View transaction · Show history*); no links in the rows; *Path* moves into
  the opened coin; *No notes* where a coin has none; status chips in one casing.
- **A coin's history is a tree** (revises D42). Every coin of yours that a step spent is
  followed back, each its own branch, the largest on the left; a step reached twice (two
  branches sharing an earlier transaction) is drawn once and pointed to from the other. One
  straight timeline per branch, newest first, the dot's colour saying what the step did.
  Branch columns have a fixed width — three fit, more **scroll sideways** with a fading edge.
  **Zoom** (−, +, *Fit the whole tree*): a history wider than the page **opens fitted**; below
  75 % a card keeps its kind, date, title and **level chip**, and clicking it zooms back in on
  it. The **50-step cap counts every branch**, then *Older steps not shown*. The walk stays an
  explicit loop over an arena, now with a worklist of coins to trace.
- **Long lists: the important lines always, the rest behind one click** — a rule for every
  list that can grow. Each list states its order of importance (level first, then what a
  note points at, then value). Where the order is itself information (a transaction's inputs
  and outputs: their on-chain positions, "input #8"), the order is kept and hidden runs fold
  in place as a gap with their count, positions and total. One shared helper, not a copy per
  list. Already paged lists (Activity, Lightning) keep *Load more*.
- *(Decided 2026-11-21; built in steps — navigation, Settings, the long-lists helper, Privacy
  and Coins, the merged feed, the history tree.)*

## Alternatives considered

- **Collapse branches past three.** Rejected in favour of sideways scrolling and zoom.
- **Keep two activity feeds.** Rejected: payments would have two homes.
- **Follow the unit switch for Lightning everywhere.** Rejected: payments need msat precision.

## Consequences

The top bar has five tabs, with Receive as a primary button and Settings and Hide amounts as
icons, instead of seven tabs and four controls; Receive is an action and Settings is not a place
to browse. Settings is five sections, and a save still asks for the passphrase and still sends it.
On-chain and Lightning activity share one feed behind one cursor, while the Lightning tab keeps
one home for payments. The Privacy tab states each finding once, in *What you can do*, and the
evidence cards point back to it. A coin's history is a tree that scrolls sideways and zooms; a
history wider than the page opens fitted, and the 50-step cap counts every branch. Every growing
list keeps its important lines and folds the rest behind one click, with one shared helper;
already paged lists keep *Load more*.

## Amendments

**2026-11-21 — the merged feed.** `GET /api/transactions` gains `source=all|onchain|lightning`
(default `all`) and `failed=0|1`; `GET /api/lightning/payments` is gone (nothing else called it).
**The merge** (`wallet::feed`): each source keeps its own order and exact cursor — on-chain
`(height, txid)`, Lightning `(time, kind, index)`; a page reads up to `limit` from each after its
own position, merges newest first by time and keeps `limit`; what it took from each is a prefix,
so each source's next position is its last item taken. O(page). **The cursor** carries both:
`o:<height:txid>|l:<time:kind:index>`, a part left out when its source is finished, empty when
not started (a source that gave nothing yet moves to just above the newest item it read, so a
later page can't slip in something stored meanwhile); strict, ≤ 160 bytes. No duplicates or gaps
whatever is stored between loads; on-chain items stay in height order, so two blocks with
out-of-order times can put a Lightning item slightly out of time — never lost or doubled. **The
`q` choice:** a label search lists on-chain only. Memos aren't labels, and matching them means
folding every stored memo per page — measured ~20 ms at the 100,000-invoice cap (release; ~60 ms
debug), and a page that is no longer O(page) — so Lightning rows are left out while `q` is set,
and the page says so. A wallet filter lists on-chain only (Lightning is the node's). Overview's
*Recent activity* is the feed's first five, so its Lightning rows follow the unit switch like
Activity's; routing fees stay in sats everywhere. **Everywhere else Lightning is in sats,
whatever the switch** — the Lightning tab (balance, channels, opening and closing, closed
channels) and Overview's Lightning card (`satsAmt`); *Hide amounts* masks them as before. The
tab's Payments card is now one line under Balance, *Payments and invoices → Activity*.

**2026-11-22 — the history tree.** **The worklist:** `provenance::history` keeps a
`VecDeque` of arena indexes whose coins are still to trace, each with those coins in
`largest_first` order (D42's tie rule); a turn takes the front entry, finds the step that
created each of its coins, and pushes each new step onto the arena and the back of the queue.
A map txid → index is the visited set: a step reached twice is one entry, in both `parents`.
`Step` loses `prev`, `branches` and `branch` and gains `parents` (largest coin first) and `end`.
**The exploration order and the cap:** front out, back in = breadth first, level by level,
largest coin first; `MAX_STEPS` (50) counts every entry, so the cap always cuts the oldest
steps of each branch, never the newest of any (two 41-step chains merged keep 25 + 24). The
worklist never holds more entries than the arena. **Per-leaf ends:** `CoinHistory.end` is gone;
each step's `end` says why its branch stops (`outside`, `channel`, `unknown`) or doesn't go on
in full (`older_not_shown`, when the cap fell among its coins — a step can then have parents
too; the page adds a column for the coins not traced). The page draws one timeline per branch,
a fork of fixed-width `19em` columns, a shared step once (a *Same step as in Coin k* card
elsewhere), and the zoom through CSSOM (`style.zoom`), opening fitted when wider than the area.

**2026-12-01 — UX polish.** **A wallet's share is honest at the ends:** a non-zero share that
would print as 0% reads `<0.1%`, and one below 100% that would print as 100% reads `>99%`; exactly
0 and exactly 100 stay as they are, and the bar's width is unchanged. **Phone fields are 1rem**
from 760 px down in `app.css` and `auth.css` (the `.mono` and `.card input` rules named too), so
iOS Safari does not zoom the page on focus; desktop sizes are unchanged. **An open gap closes from
below too:** `foldRuns` adds a second Hide row after the run's last item (its button's id is
`${gid}-end-btn`), with the same words, `data-fold`, `aria-expanded` and `aria-controls`; either
row closes the run, and the focus returns to the top row.
