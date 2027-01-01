# Architecture: Page

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## The page (`index.html` + `/app.js` + `/app.css`, D32)

### Files and delivery

`index.html` is a slim shell (markup only); the dashboard's logic is `src/web/app/` and its styles
`src/web/app.css`, served at `/app.js` and `/app.css`; `setup.html` and `unlock.html` load
`/setup.js` / `/unlock.js` and the shared `/auth.css`. All three pages name `/icon.svg` as the
browser tab's icon (`<link rel="icon" type="image/svg+xml">`, D60), so the icon is the same while
the app is locked and says nothing about wallets or state. The six assets are compiled into the
binary (`include_str!` in the `ASSETS` table of `server/assets.rs`, one `GET` route each) — the
app still ships as one file and loads nothing from elsewhere. Splitting them out is what lets the
CSP say `script-src 'self'; style-src 'self'` instead of `'unsafe-inline'`.

Consequences the code follows:

- no inline `<script>` or `<style>`, no `on…=` handler attributes and no `style="…"` attributes
  in any served HTML **or in markup that `app.js` builds**;
- events are wired with `addEventListener` (delegated on list containers, since rows are
  re-rendered);
- dynamic geometry uses SVG attributes (the wallet share bars are `<rect width="…">`) or CSSOM
  (`el.style.left = …` for the chart tooltip — the CSP governs `style` *attributes* and
  `setAttribute('style', …)`, not CSSOM property writes);
- the receive QR is fetched through `api()` and shown as a `blob:` object URL of the answer
  (`img-src blob:`, D51 — see [the request rule](security.md#the-request-rule-d51)); the select arrow is a
  `data:` SVG (`img-src data:`, unchanged).

`server::tests::assets::assets_are_served_with_their_type_and_the_strict_csp` asserts the CSP, the asset
types and headers, and greps the pages and assets for inline code and external URLs.

### Navigation (D32, D58)

Hash routing, no server router: `#overview`, `#activity`, `#coins`, `#privacy`, `#lightning`
(the five tabs of the nav), and `#receive` and `#settings`, opened from the top bar's Receive
button and Settings gear. A route can carry one parameter, checked by `parseHash` like every
input: `#activity?tx=<txid>`, `#coins?wallet=<id>` (a wallet you don't have shows every coin)
and `#coins/history/<txid>:<vout>`. A hash change moves focus to the view's `<h1>`; the link of
the view shown carries `aria-current="page"`. The total lives on Overview only, so the Receive
view never shows a balance.

### Receive

The page asks `GET /api/receive` every time Receive is opened, starting from the index shown: an
address reached with **Next address** stays there while unused, and one paid meanwhile gives the
next unused address. A reload on `#receive` asks once the portfolio has arrived, and a failed
request is tried again on the next visit. Pressing the wallet's button for the wallet shown asks
for its first unused address.

An address is marked checked only after the server answers while the app is Live; until then,
and during a disconnection, Receive shows a warning that the address may already have been used.
When Live arrives from another phase, the page asks again from the shown index and replaces the
address if the server now returns a later one. While already Live, a change to the store or
pending transactions asks again from the shown index: a later index means the shown address was
paid, so the page keeps it, takes the new `max_index` from that answer, and shows a notice to
take a new one for the next payment instead of changing it under the user. A label editor being
typed does not stop the check: a later index on a checked address shows the notice, on an
unchecked one the warning stays and the replacement waits until the editor closes. Hide amounts
hides the editor without stopping checks or the wallet's button. A check never supersedes a
request on its way from a visit, Next address or the wallet buttons: it runs once that answer has
been applied. On a visit, the QR code is fetched only after the fresh answer confirms the shown
address, never for a paid address or one waiting on an answer that may replace it. A 409 from
`/api/receive` clears the shown address with the error so an old address never stays beside it.

### Settings (D32, D58)

Five sections behind the gear: Wallets · Node · Privacy · Security · Data. Each saves on its
own to the unchanged `POST /config`, with the server's current config and only that section's
fields changed (`sectionPayload`), so a save never touches another section. After a successful
save `loadConfig(section)` takes the stored values into that section's form only: typing in the
other sections and a changed wallet draft stay. `saveSection`
captures the settings together with the values before any await, and `sectionPayload` sends
that snapshot's `revision`: a reload while the confirm is open cannot pair old values with a
new revision. Before the passphrase is asked, the page refuses a number the server could not
read — a fraction, a negative number, a port above 65535, or a value past its type's maximum
(`numberError`); ranges stay the server's. When a save answers **409**, the page closes the
passphrase box so its stale values can't be resent and loads the settings again (`loadConfig`)
so every form shows the current values. For *settings changed meanwhile — reload* (the settings changed after the page
read them: another tab, or an earlier save whose answer was lost) it says that this save changed
nothing and unsaved typing may have been lost. The message sits by the section's Save button
when that section and its form are shown; it is at the top of Settings when the reloaded
settings hide the form, when a Lightning node removal is refused, or when the user has moved to
another section. Any other 409 (an old-format vault) shows the server's own text. It never
sends the save again by itself, and an ordinary save after the reload sends the new revision.
A changed wallet draft is marked **not saved** on its row and beside **Save wallets**
(`walletUnsaved`); a removed wallet shows only the line. Both go when the draft matches the
stored wallets again, after a save or when the edited values are put back. Saving the node's
wallets (`lnacc`) merges into the draft (`mergeWalletDraft`): unchanged rows take the stored
values (`draftWallets`), a changed row keeps its name, descriptor, origin and source name and
takes the stored `source` and `chain` markers, removed and added rows stay, and the wallets the
save added are appended (that save sends the stored wallets, not the draft). A wallet's editor
shows its optional **Source** field only when its Origin is KYC (D67 §1, §6): the label
editor's name rule and `GET /api/labels/sources` suggestions (which include wallet defaults),
checked by the field and sent as `origin_source`; changing it starts no rescan and re-reads the
privacy report as changing the origin does. **The passphrase is
asked when Save is pressed**: an inline confirm under the form (`openAsk`: one sentence saying
what will be saved, the passphrase field, Save and Cancel), emptied after every attempt and
never stored; the server checks it on every save as before. A save that forgets wallets says so
inside that confirm (with the counts of `/api/labels/forget-preview`). The labels export asks
the same way. A labels import's result stays in the Data section beside **Import labels…**
until another file is chosen, and a passphrase change's confirmation stays beside its button; a
refused import or confirm keeps its reason there, and the file input is emptied once a file is
read so the same file can be chosen again. Every Remove (a wallet, in its editor; the Lightning
node) sits in a danger area at the bottom and asks inline. The Node section shows each
connection as a summary line once it is set up, its form behind *Change*. Both gap-limit fields
(Settings → Node and Setup) explain what the limit does beside the field; the page also refuses
numbers the server could not read on both pages before sending (Settings before the passphrase
ask, Setup before the request); a wallet with no descriptor is named in the error, its editor
opens when closed, and the focus moves to the descriptor field.

### Structure of `app.js`

One IIFE, strict mode; a `window.BT` object exposes pure helpers for the JavaScriptCore checks.

The source is in parts, `src/web/app/*.js`, joined at compile time in the order
`src/web/app/parts.txt` lists them (`APP_JS` in `server/assets.rs`, D56): the browser gets one
file, and a part uses the names of the parts before it. Which part holds what:
[code-map](../code-map.md#srcweb--what-the-browser-gets-compiled-in).

What each function does is the comment above it, in its part. Five rules hold across every
part:

- **Amounts reach the page only through `amt()` / `amtText()`** (`format.js`): satcomma BTC or
  grouped sats, a fee always in sats (`feeText`), received green and sent in the normal text
  colour — never red, which is kept for errors (`app.css`).
- **Hide amounts has two masks only**: `MASK` for anything that is or reveals an amount (fee
  rates, chart ticks and the chart's screen-reader text included), `LABEL_MASK_TEXT` for labels
  (`format.js`).
- **Every server string goes through `esc()` or `textContent`**, and every event is wired with
  `addEventListener` in `wire.js` (the CSP allows no inline code; `head.js`).
- **A list that can grow folds through one helper** (D58, `format.js`): `foldMore` shows the
  first N items of a list already in order of importance and a *Show N more …* button for the
  rest; `foldRuns` keeps an ordered list in its order (a transaction's inputs and outputs, a
  group card's chain of coins) and folds each run of unimportant items in place behind a gap
  row (count, places, total); while a run is open a second gap row after its last item closes it
  from below. They are real buttons (`aria-expanded`, `aria-controls`) over items rendered with
  `hidden`; the open folds are kept in `S.fold`, so a re-render keeps them, and `toggleFold`
  re-renders the view and returns focus to the button (the gap's top row). Amounts in a fold go
  through `amt()` like any other. Already paged lists (Activity, Lightning payments) keep
  *Load older activity*.
- **A redraw keeps the reader's place** (D58): a view is rebuilt by replacing its HTML, so what
  is being done lives in the state. An open label editor keeps its typed label, Source field
  and error lines in `S.edit`, which `editorHTML` draws into the editor; each label button has
  an id of its own (its kind, its reference and the detail it sits in, or Coins' own) and the
  editor keeps that id, since Activity, hidden, may hold the same coin's button and one
  transaction can be shown in the list and the selected panel. Only one editor is in the
  document: opening or closing one also redraws a hidden view that still held an old editor.
  A save remembers the editor it started from, so a late answer closes or writes an error into
  that editor only; a failure whose editor is gone or replaced says `Label not saved: …` in a
  toast, never in another editor opened meanwhile. `draw` captures the focused element
  and restores it afterwards with `focus({ preventScroll: true })` (`keepFocus`, `focusId`),
  without scrolling: by id, or for a control without one by its tag, href and data attributes —
  its words and place among equal controls choose among matches, or when its words change and
  the number of attribute matches is the same, its place among them (a wallet card, recent row
  and the pending line carry stable ids, so a changed balance, amount or count keeps the focus).
  The redraws caused by data go through `draw` too (coin history, recent rows, the Coins search),
  and a waiting focus / a focus after a save or an import gives way when the user moves the
  focus meanwhile.
  A control not drawn yet (its row reloads after a save) is awaited until a redraw brings it:
  `focusSoon` waits for it and gives up if the user moves the focus; Cancel, Escape and the
  other closing actions return the focus to the opener at once. A row that disappears while
  its editor is open drops the editor without moving the focus elsewhere. A failed read of the
  selected transaction drops a `Set origin: KYC` request, as does closing it or opening another
  while it loads; asking again opens the editor once the read works. Every disclosure
  (`<details>`) is drawn by `detailsHTML` with a stable id and a summary id: its open state is
  kept in `S.fold` like the long lists' folds, its key built from what the item is (a finding's
  kind and fields; an advice item's kind and stable subject — for a group its oldest coin,
  never its letter; for a same-address item its address's oldest coin; for *never mix* its KYC
  side; for advice sent at most once, its kind alone) so an item added or removed above, a
  group whose letter moves or a coin joining the non-KYC side does not open or close another,
  and a redraw restores the focus to its summary. Folds inside an advice item, a group card,
  the summary's mixed-group lines and a coin's sources name what they hold: a link list by its
  two coins, a source's groups or path by the source name, and a mixed group's source list by
  its oldest coin. A coin's open button names its coin in its screen-reader text: its amount,
  unless amounts are hidden, and its outpoint. Escape closes the rescan and remove-wallet
  questions and returns the focus to the button that opened them.

The page never decides what a wallet *is*: type labels, the multisig flag and the first receive
address come from the server (`config::wallet_kind`, `Wallet::first_address`).

---

## The transaction history view (`/api/transactions`, D25)

Rationale: [D25](../adr/0025-transaction-history-view.md), [D31](../adr/0031-pending-transactions.md), [D32](../adr/0032-tabbed-dashboard.md).

**Pagination by cursor.** Order: `height DESC, txid DESC` (txid breaks ties between txs of the
same block). A page's `next_cursor` is `height:txid` of its last item; `before=<cursor>` returns
the txs strictly after it — the row-value comparison `(t.height, t.txid) < (?, ?)`. With no
cursor the bound is `(i64::MAX, '')`, above every real row. Unlike an offset, a cursor can't
produce duplicates or gaps when the engine stores new txs between two "Load older activity"
clicks (tested). The server fetches `limit + 1` rows: the extra one only says a next page
exists, so the last page has `next_cursor: null` and no empty page follows.

**The type filter (D32).** A tx's type comes from the classifier, not from SQL, so a page with
`type=` reads candidates in batches of at least `FILTER_BATCH` (100) — the same page query, from
the cursor — classifies each and keeps the matches, until it holds `limit + 1` matches or the
history ends. The cursor is still the last **listed** tx: every candidate between it and the
next match failed the filter, so the next page skips nothing and repeats nothing (tested with
sparse matches across several batches and every page size). Cost grows with how far back the
matches lie, bounded by the history; without a filter nothing changes. The first page's pending
list goes through the same `TypeFilter::matches`. A label search `q` (D34) does **not** scan the
history ([Labels](#labels-d34)): its txids come from one stored-id intersection
(`store::stored_heights`) and only those candidates are read, in the list's order and under the
cursor, wallet and type rules; one that matched no label is an empty page at once (D47).

**Bounded cost, in two steps.**

1. *The page* — one query walks `idx_txs_height_txid` backwards from the cursor and keeps each
   tx that touches an owned address of the selected wallet (or of any wallet), by the same three
   paths as `store`'s "touches": an output paying it, an input whose stored `address` is it, or
   (an input row whose `address` is NULL) the stored output an input spends. `LIMIT limit + 1`. A test
   pins the plan: the index is used and there is no sort step. The batch's txs are then read with
   their inputs and outputs in three statements (`transactions::load_txs`), not three per
   transaction; the rows stay in the page's candidate cache for its label count (below).
2. *The rows* — for only those txids: the tx row, its inputs and its outputs, each
   `LEFT JOIN addresses` for the owner. An input's value/address is
   `COALESCE(inputs.value/address, spent stored output's value/address)`, so an input row
   lacking them is resolved through the outpoint link; still NULL = unknown — the page says
   *Unknown coin*, never a zero; a value with a NULL address is a non-standard script.

**Classification is pure** (`classify::classify`): SQL hands over tagged inputs and outputs, the
function returns the type, the per-wallet nets (Σ owned outputs − Σ owned inputs, per wallet;
all-wallets = their sum), the fee (shown only with an owned input), `fee_shared` (an owned input
**and** an external one) and the change flags — **one rule** (`classify::is_change`, D25/D44): a
coin is change when it is on your change chain (`CHANGE_CHAIN` = 1) **and** the tx that made it
spends coins of yours. An output: chain 1 in this tx, which spends your coins; an input: the coin
it spends was such a coin (`InputView::from_your_spend`: the indexed `with_spends_yours!`
expression for one transaction, or derived from the owners the whole-history loader already read;
for pending txs `pending_tx::mark_coin_parents`). The Coins view's *Change* tag is the same
rule (`Utxo.change`). The type is computed once per tx from the whole tx;
the filter only picks which net is reported (`net_for`). Rules and their rationale:
[D25](../adr/0025-transaction-history-view.md).

**Input checks** (`transactions::parse_list_query`, `parse_txid`): `limit` all digits, 1..=200;
cursor `height:txid` with the height all digits fitting `u32` and the txid 64 lowercase hex;
`wallet` exactly one of the current config's ids; `type` one of three words; the detail's txid
64 lowercase hex. Nothing is clamped or defaulted silently. The handler takes the query as
`Result<Query<_>, QueryRejection>` so the session check runs first (401 before any 400).

**Pending transactions (D31).** The handler takes the engine's `PendingReader` before the
blocking read and calls `snapshot()` **inside** it, under the DB lock, right after the page
query: the page and the pending rows are one consistent view (see the live engine's
[Pending transactions](sync.md#pending-transactions-d31)). Only the first page (no `before`) carries
`pending_available` and, when available, `pending` — summaries from `pending_tx::summaries` (the
wallet filter keeps the txs involving that wallet, with its net; newest `first_seen` first). The
cursor still walks stored txs only. The detail route looks in the store first, then in the
snapshot (`pending: true`; an input's `value`/`address`/`owner` `null` where unresolved).

**UTXO → transaction.** The portfolio carries each coin's `txid`/`vout` (a pending row's from
`listunspent`'s `tx_hash`/`tx_pos`, checked to be a canonical txid and a `u32`) and each wallet's
`id` (for the filter). The Coins view links every coin — pending ones too — to
`#activity?tx=<txid>`, which fetches that detail directly (stored, else pending), so it works
whether or not the list page holding it was ever loaded. Under a wallet filter the opened row
shows that wallet's net share; a transaction the wallet has no share in keeps its own net.

**Frontend.** `app.js` builds each row as a `<button aria-expanded aria-controls>` over a lazily
filled detail region (keyboard: Tab + Enter/Space, visible focus ring), fetches a row's detail on
first expand and caches it, keeps expanded rows open across re-renders (BTC/sats toggle), drops
stale responses after a filter change (a generation counter), and reloads the list when the
event stream says the store changed, `pending_version` moved, or the engine entered or left Live
— or shows the "New transactions · Show" banner instead if the reader loaded more pages or opened
a row (D30). A failed load with no rows loaded for its filter clears the previous filter's rows,
drops the list state that belonged to them (pages, open rows, details, the "New transactions"
banner), shows the error (`tx-error`), and marks the list stale so the next change reads it
again; a failed background refresh of the **same** filter with rows loaded keeps its rows. A
failed filter switch restores the focus to its button (and a failed show-failed-payments switch
to the pressed source button). A change that marks the list stale keeps an expanded row's cached
detail until a newer list or detail replaces it, and the transaction opened from a link is read
again in place
(also after a label save): its old detail stays until the answer and on a failed read (while the
engine isn't Live the pending list isn't served, so a 404 is one too); a live 404 shows the page's
not-found message, and a later change reads it again. The reread keeps the focus, the scroll
position and an open label editor — restoring its text, counter, Origin, unsaved Source value and
error message only into the editor of the same label. The chart (`/api/history`) and Overview's
recent rows are read one request at a time too, with one more after the answer when a change
came meanwhile (D47); a failed recent read keeps its reason in the page state (`S.recent.error`)
so a redraw shows *Couldn't load recent activity: …* with the reason, and a later answer
replaces it. Every server string goes through `esc()` or `textContent`. No link to any external
URL (D25). Pending txs (D31) are a **Pending** group on top of the Activity list, dated by
`first_seen`, reusing the row and detail components, with a callout on Overview; when
`pending_available` is false, the page looks at the engine's phase: offline or stopped (offline,
failed, or paused at the address ceiling) → *"Pending transactions unavailable while offline."*
in Activity, and the same line followed by the engine's last error as text (`esc()`ed, and the
reason is left out while Live) in Overview's callout; Settings → Node prints that error under
the Electrum summary; Connecting or Catching up → *"Checking pending transactions…"* in Activity
and no callout on Overview (they are being checked, not unavailable).

### The merged feed (D58)

Rationale: [D58](../adr/0058-ux-ui-redesign.md).
`wallet::feed` puts the on-chain list above and the Lightning list ([the list](lightning.md#the-list-in-the-activity-feed))
into one page, without changing either.

```mermaid
flowchart LR
  C["before = o:120:ab…|l:1763120800:p:3"] -- "FeedCursor::parse" --> O["transactions::list<br/>after (120, ab…), limit"]
  C --> L["lightning::store::list<br/>after (1763120800, p, 3), limit"]
  O -- "≤ limit, newest first" --> M["merge (Peekable × 2)<br/>by time, keep limit"]
  L -- "≤ limit, newest first" --> M
  M --> P["items"]
  M -- "last item taken of each source" --> N["next_cursor = o:…|l:…"]
```

- **Each source keeps its own order and its own exact cursor**: on-chain `(height, txid)`,
  Lightning `(time, kind, index)`. A page reads up to `limit` items from each (plus one: is
  there more?) after its own position, merges them newest first by time — an on-chain item by
  its block time (one without keeps its place in its list), a Lightning item by its time; at the
  same second, on-chain first — and keeps `limit` (`feed::merge`, two `Peekable` iterators).
  What a page takes from each source is a prefix of that source's page, so each source's next
  position is its last item taken (`feed::assemble`). A page costs O(page): two bounded reads,
  a merge of at most `2 × limit` items.
- **The cursor** (`FeedCursor`) carries one position per source: `o:<height:txid>|l:<time:kind:index>`.
  A part is **left out** when its source is finished (or not listed) and **empty** (`o:`) when it
  hasn't started; no part at all means no next page (`next_cursor: null`). Parsed strictly
  (≤ `MAX_CURSOR_LEN` = 160 bytes, `o:` before `l:`, each part by its own parser), **400**
  otherwise. A source that gave nothing to a page yet (all its items older) moves to just above
  the newest item it read (`onchain_ceiling` `(h + 1, 000…0)`, `ln_ceiling`), so a later page
  can't slip in something stored meanwhile.
- **No duplicates, no gaps** whatever the live engine stores between two loads (tested at every
  page size, with new items stored before each page): a source never reads before its own
  cursor, and what is stored meanwhile is newer than either position — it shows on a reload
  (the *New transactions* banner), not on *Load older activity*. **One honest limit:** on-chain
  items keep their source's order, by **height**. Two blocks whose times are out of order
  (consensus allows a block's time to be earlier than its parent's, within limits; rare) can put
  a Lightning item slightly out of time between them — never lost, never twice (tested).
- **Filters.** `type=received|sent|internal` maps to Lightning received / sent / to yourself
  (`feed::ln_filter`). A **wallet** filter lists on-chain only (Lightning is the node's, not a
  wallet's). A **label search** `q` lists on-chain only too: memos aren't labels, and searching
  them would cost a scan of every stored memo per page (measured: ~20 ms at the 100,000-invoice
  cap in a release build, ~60 ms in debug) — a page would no longer be O(page). Failed payments
  only with `failed=1`.
- **The first page** adds the on-chain pending txs (when on-chain is listed, D31) and the
  **unpaid invoices** (`waiting`, when Lightning is listed), read under the same DB lock.

**Frontend (D58).** Activity's *All · On-chain · Lightning* filter (`#act-source`, shown with a
node; in the hash as `#activity?source=lightning`, plain `#activity` = All) is `S.tx.source`.
A Lightning row (`lnTxRowHTML`) uses the transaction row grid without a detail to open; its
amount follows the BTC/sats switch (`msatText`: BigInt, the leftover msat as three more decimals)
while its fee stays in sats, marked with a `+` because it is on top of the amount. The Pending
group lists the unpaid invoices with their expiry (`waitingRowHTML`); *N failed Lightning
payments · show* sends `failed=1`. Overview's *Recent activity* is the feed's first five; its
Lightning rows are dated by day with their year, and a payment in flight says *In flight* before
the date; a change of `/api/lightning`'s history counts or latest movements reloads the feed like
a store change does.

**Fee rate (D26).** The server returns facts — `fee`, `vsize` (and in the detail `tx_fee`); the
page computes `fee / vsize` and prints it with one decimal (`12.4 sat/vB`). In a row the rate
sits under the fee and follows the fee's rule (shown only with an owned input); the detail's fee
line shows `tx_fee`, the size in vB and the rate whenever known, received txs included. A `null`
vsize reads *rate unknown* in a row, and the detail's rate *unknown*.

## Labels (D34)

Your words on transactions, coins and addresses — stored in `history.db` (schema **v8**), shown
with inheritance, searchable, exported and imported as BIP329. Rationale:
[D34](../adr/0034-labels-bip329.md).

**Storage.** `labels (type, ref, label, origin, spendable, wallet_id)`, primary key
`(type, ref)`; `ref` canonical per type (`labels::normalize_ref`: lowercase txid, `txid:index`,
standard mainnet address, xpub). `label` NULL = a row that only carries an imported `spendable`.
`wallet_id` = the owning wallet of an `addr` label (needed for an address not used yet, which
`addresses` doesn't list). Nothing derived is stored: inheritance happens at read time
(`LabelIndex`, loaded per request).

**Lifecycle.** A rescan and a reorg never touch the table. `store::forget_wallets` deletes the
forgotten wallets' labels in its own transaction (`LabelPurge`: their coins', inputs' and
addresses' labels while their `addresses` rows still exist, then the labels of the txs that went,
then every `xpub` label for a key no remaining wallet has). A label of a pending tx the store
doesn't hold yet is never purged by a wallet removal. `store::forget_preview` runs the same steps
in a rolled-back transaction: the Settings confirmation's exact counts.

**What is "yours"** (`labels::store::Ownership::tie`):

| Type | Kept when | Editable on the page |
|---|---|---|
| `tx` | stored, or pending while Live | yes |
| `output` | a stored output paying one of your addresses, or a pending output of yours | yes (coins; an input row edits the coin it spends) |
| `input` | a stored input spending a coin of yours | no — round-tripped from an import to the next export |
| `addr` | recorded in `addresses`, or derived up to the gap window of its chain (`receive::max_index` — what Receive can show). Only the indexes `addresses` doesn't list are derived — the unused ones below the last used, and the window — about `gap_limit` per chain, not one per address ever used (D47) | yes |
| `xpub` | a key of a configured descriptor | no — round-tripped |
| `pubkey`, `spscan` | never (can't be checked) | no |

**Display.** Coin = own → address → transaction (`coin_inherited`; Coins). Detail rows = own →
address (`coin`; the tx label is at the top). Activity row title = tx label → distinct labels of
your non-change outputs' addresses, joined (`row`, `inherited: true`). The page escapes every
label (`esc`), isolates it in `<bdi>`, strips bidi controls again (defence in depth), puts it in
attributes only escaped and never in a URL; *Hide amounts* masks it (`••••` + sr-only "label
hidden") and hides every editor. Every editor — Activity details, Coins, Receive — has the
counter, **Save label**, **Cancel**, and **Remove label** when a label exists; a button says
**Add label** when the thing has no own label (an inherited one doesn't count), else **Edit
label**. Receive never shows the saved text outside the opened editor (that screen faces the
payer). The editors also share the origin rules (D40, D67): **Origin** sets the label's tag;
with KYC chosen an optional **Source** field edits one `#kyc:<name>` source name, suggests the
names `GET /api/labels/sources` returns, follows a tag typed in the label, and is read-only
listing them when the label names two or more (with a note to edit the label text). The field's
draft is checked as you type; a valid edited name is written to the label when the field changes
or on Save, while an untouched field leaves the label text exactly as written. A refused name or
a tag that doesn't fit shows a message by the field, leaves the label unchanged and keeps Save
open; the label's other words keep their order and spelling (`originOf`, `withOrigin`,
`withSource`). Settings → Data's counts line shows the stored totals, or *Couldn't count your
labels: …* with the reason when `GET /api/labels` fails, and does not stay on *Loading…*.

**Search** (`q`): `labels::fold` = Unicode lowercase. Activity: `matching_txids` builds the
candidate set from the matching labels (tx labels; output labels → their txid; address labels →
the txids paying that address), `transactions::list` pages through it like a type filter
(batches, skipping non-candidates before loading them — and reading each staying batch's rows in
bulk), `count_matching` gives the first page's `match_count`, reusing the rows that page already
loaded (at most `LOAD_TXS_MAX`) and reading the rest in chunks of that size; pending rows are
filtered by `LabelIndex::tx_matches`. Coins:
`GET /api/labels/coins?q=` → the outpoints whose shown label matches.

### Label routes

All session-gated; POSTs behind the Origin guard; `DefaultBodyLimit` 16 KiB except the import.

| Route | Does |
|-------|------|
| `GET /api/labels` | `{ total, transactions, coins, addresses }` (rows with a label). |
| `POST /api/labels` `{type, ref, label}` | Set/remove one label; **400** type not `tx`/`output`/`addr` or bad ref; **404** not yours; one transaction; counts as activity; no passphrase. Answers `{ label }` (`null` = removed). |
| `GET /api/labels/coins?q=` | `{ matches: ["txid:vout", …] }` — stored coins, and pending ones while Live. |
| `GET /api/labels/sources` | `{ sources: ["…", …] }` — the distinct valid `#kyc:<name>` source names in your shown labels and the valid KYC source names of your wallet defaults (D67 §1, §6), lower-cased and sorted, for the Source fields' suggestions. Read-only through `read_db`; stores nothing; no cap (D59). |
| `GET /api/labels/forget-preview?wallet=<id>` | `{ transactions, labels }` that removing that wallet would delete (dry run). **400** no or unknown wallet. |
| `POST /api/labels/export` `{passphrase, format: age\|jsonl}` | **400** for any other format. KDF slot: the passphrase must open the vault (**403**, throttled 1 s; **429** busy) → every row as BIP329 JSONL with the optional fields we know (`tx`: `height` only with ≥ 6 confirmations and only while Live, `time`, `fee`, `value` = net; `addr`: `keypath`, `heights`; `output`/`input`: `value`, `height`, `time`, `keypath`; `keypath` is the descriptor's own path steps after the xkey plus the address index — `/1/7` for `…/<0;1>/*`'s chain 1, `/7` for `…/*` — and left out when a multisig's keys take different steps or a key has no wildcard; `heights` holds only settled heights (≥ 6 confirmations) and is left out while the tip is unknown, since an empty list means "unused for confirmed transactions"; `origin` = the stored one, else the owning wallet's abbreviated descriptor) → for `age`, encrypted to the same passphrase with age's scrypt recipient at 2^18. Built in a `Zeroizing` buffer, sent as the body: `Content-Type: application/octet-stream` (age) or `application/jsonl; charset=utf-8`, `Content-Disposition: attachment; filename="bradar-labels-YYYY-MM-DD.jsonl[.age]"`, `Cache-Control: no-store`. Nothing on disk. **409** if there are no labels. An export whose file as sent is over an import limit (64 MiB or 500,000 lines) still sends the whole file, with `X-Labels-Export-Warning: 1`; the page shows what to do. |
| `POST /api/labels/import` (body = the file, ≤ 64 MiB → **413**) | Plain or age (by its header; passphrase in `x-labels-passphrase`, percent-encoded UTF-8; **400** if missing). Age: KDF slot, scrypt work factor capped at 2^18 (`set_max_work_factor`, checked before any scrypt work → **400**), wrong passphrase **403** (throttled), plaintext ≤ 64 MiB. Then `bip329::parse` (**400** with the line; lines for one item merge field by field, a later value winning and an omitted field staying), `plan_import` (tie + compare: new / replace (old → new, first 50) / details (spendable or origin) / unchanged / ignored / shortened; an origin-only record with no stored row is ignored; `history_complete` = the live engine was Live when read before the comparison) and the rows to write go into the session as the one `PendingImport` (a fresh 64-hex token, 10 min). Nothing is written. |
| `POST /api/labels/import/confirm` `{token}` | KDF slot (**429** if busy — the import stays) → constant-time token check, taken out of the session (single use) together with the session's config and DB → **410** if older than 10 min, **404** if unknown → `labels::store::import`: **ownership checked again** (`Ownership::tie`, against the DB and that config, inside the same SQL transaction as the writes) — only what is still yours is written → `{ imported, dropped }`. |
| `POST /api/labels/import/cancel` `{token}` | Drops it. **204**. |

```mermaid
sequenceDiagram
  participant P as Page, Settings - Data
  participant H as server/routes/labels.rs
  participant K as KDF slot
  participant S as Session memory
  participant D as history.db
  Note over P,D: Export
  P->>H: POST /api/labels/export — passphrase + format (age or jsonl)
  H->>K: take the slot (429 if busy)
  H->>H: verify the passphrase against vault.age (403 after 1 s)
  H->>D: labels::store::export — BIP329 JSONL in a Zeroizing buffer
  H->>H: format age — encrypt to the passphrase, scrypt 2^18
  H-->>P: the file as an attachment, no-store (409 if no labels; over an import limit: still the whole file, with X-Labels-Export-Warning: 1)
  Note over P,D: Import, step 1 — preview, nothing written
  P->>H: POST /api/labels/import — body = the file, at most 64 MiB
  opt the file starts with the age header
    H->>K: take the slot
    H->>H: decrypt with x-labels-passphrase, work factor at most 2^18
  end
  H->>H: bip329::parse — strict, at most 500 000 lines, sanitized
  H->>D: plan_import — tie each record to your wallets, compare
  H->>S: keep the rows as the one PendingImport, fresh token, 10 min
  H-->>P: preview — new, replace, details, unchanged, ignored, shortened, history_complete
  Note over P,D: Import, step 2 — confirm or cancel
  alt confirm
    P->>H: POST /api/labels/import/confirm — the token
    H->>K: take the slot (429 if busy) — no config save in between
    H->>S: take it out, with the config in force — single use (404 unknown, 410 expired)
    H->>D: labels::store::import — ONE SQL transaction, ownership checked again inside it
    H-->>P: imported and dropped counts
  else cancel
    P->>H: POST /api/labels/import/cancel — the token
    H->>S: drop it
    H-->>P: 204
  end
```

**Threats and answers.**

| Threat | Answer |
|---|---|
| Hostile import files | Size, line and plaintext caps (64 MiB, 500,000 lines); strict JSON per line; per-type ref validation; labels sanitized (no controls, no line breaks, no bidi overrides/isolates or invisible characters, ≤ 255 `char`s); only provably-yours records kept, so a file can't fill the DB with strangers' data; a capped scrypt work factor and the single KDF slot, so an `.age` file can't burn CPU or RAM. |
| Injection on the page | Escaping + `<bdi>` + the strict CSP. |
| Pending imports | One per session, in memory, gone at Lock/auto-lock (with `Unlocked`) and at a config save, single-use, expiring. |
| A stale import (previewed, then a wallet removed, then confirmed) | Two defences: a successful config save drops the waiting import; and the confirm checks every record against the DB and config of that moment, inside its write transaction, so a removed wallet's labels — already purged — can't come back (they would never be purged again). The confirm and a config save share the KDF slot, so they can't interleave. |
| Exports | Passphrase-gated and encrypted by default; a plain export only by explicit choice, with a warning; never cached, never written server-side; an export over an import limit still downloads in full, with a warning header. |
| Leaks | Labels are never sent to the Electrum node (the live engine never reads the table) and never logged. |
