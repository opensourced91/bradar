# User guide: Everyday use

[The user guide](../user-guide.md) — the opening, Start here and the contents.

<a id="5-reading-the-dashboard"></a>

## The top bar

The dashboard has five tabs: **Overview · Activity · Coins · Privacy · Lightning**. Each tab
has its own address (`…/#activity`, `…/#coins`, …), so **Back**/**Forward** work and you can
bookmark one. The bar on the right is the same on every tab:

| Control | What it does |
|---|---|
| **Status pill** | What the app is doing with your node: see [The status pill](maintenance.md#the-status-pill). |
| **Receive** (the orange button) | Opens [Receive](#receive): a fresh address to give to someone who pays you, with no balance on screen. |
| **BTC / sats** | Shows amounts in bitcoin or in satoshis (1 BTC = 100,000,000 sats). BTC amounts have 8 decimals, grouped: `0.01 234 567`. |
| **Eye** (*Hide amounts*) | Masks every amount for when someone can see your screen (below). The eye is crossed out while amounts are hidden; click again to show them. |
| **Gear** (*Settings*) | Opens [Settings](settings.md#settings): your wallets, your node, privacy, security and your data. |
| **Lock** | Ends your session: see [Locking and auto-lock](maintenance.md#locking-and-auto-lock). |

The radar behind **₿-RADAR** echoes the status pill: its sweep turns slowly (one turn every
8 seconds) while **Live**, faster (every 2.5 seconds) while connecting, catching up or working,
and stays where it is while offline, reconnecting to the app, paused or stopped. Reduced motion
stops the sweep.

Receive and Settings have their own addresses too (`…/#receive`, `…/#settings`). On a phone
the tabs sit in a strip under the bar: swipe it sideways to reach them all.

<img src="../images/overview-phone.png" width="390" alt="The Overview at phone width: the brand, then the status pill, Receive, BTC / sats, the eye, the gear and Lock on two rows, the tabs in a strip under them, then the total balance">

Your unit and *Hide amounts* choices are remembered in this browser (local storage, this machine
only). If the browser refuses storage, e.g. in a private window, the page starts with BTC and
amounts shown.

**Colours and signs.** Money you **received** is green with a `+`. Money you **sent** has a `−`
in the normal text colour — red is only for errors. An arrow says the same for anyone who
doesn't see colours: ↙ received, ↗ sent, ⇄ to yourself or between your wallets.

---

## Overview

![The Overview tab: the total balance, a pending box with incoming and outgoing amounts, the balance chart, three wallet cards (Savings · Native SegWit, Spending · Taproot, Family vault · Multisig 2-of-3 · SegWit) and the five most recent transactions](../images/overview.png)

**What you see**

- **Total balance** — the **confirmed** total of all your wallets. With a
  [Lightning node connected](settings.md#connect-your-lightning-node), it adds what you hold in your
  channels, and a line under it splits the two — `On-chain … · Lightning …`. What you hold is your
  side of every open channel, less payments still leaving it: the channel reserve is included (the
  small part of a channel's capacity the protocol keeps each side from spending at once), and, on
  Core Lightning, so is what the node keeps aside for the fee of the closing (commitment)
  transaction of a channel you opened. **Can send** on the
  [Lightning tab](lightning.md#lightning) is what your node can send: on Core Lightning it leaves
  out the reserve and, for a channel you opened, that fee (a channel the other side opened has no
  such fee for you); LND counts the reserve in **Can send** too, so there the two amounts agree.
  When the node's balance isn't known (connecting, offline, a refused macaroon
  or rune, or a credential without the balance call), the line says `Lightning not included: its balance isn't
  known` and the total is your on-chain balance alone. A Lightning balance from an earlier answer
  carries the date of that answer (`as of …`) while the node is offline or refused. Money in a
  channel that is opening or closing is named on a line of its own under the total (`Not in the
  Lightning amount: 740,000 sats opening · 120,000 sats on their way back`): it isn't in the
  Lightning amount, and an opening channel's money may still be in the on-chain amount until its
  funding transaction confirms.

  ![The total balance with, under it, the on-chain amount, the Lightning amount and a line naming the money in opening and closing channels](../images/overview-total-lightning.png)

- **Pending** — when transactions touching your wallets wait to be mined: how many, how much
  is **Incoming** and **Outgoing**, and a link to them in Activity.
- **Balance over time** — a step chart of your confirmed on-chain history, titled **On-chain
  balance over time** with a [Lightning node](lightning.md#lightning) connected. Hover to read a
  date and balance. Dates carry their year when the chart spans more than one year. Screen readers
  hear its first, highest and current balances, masked by *Hide amounts*.
- **Wallets** — one card per wallet (up to four per row): its whole name with its
  [type](#wallet-types) under it, confirmed balance, **share of the total** (with a Lightning
  node, of your on-chain total), *N coins*, and *pending +…* or *pending −…* while a payment to
  or from it waits to be mined. Click a card for [Coins](#coins) showing that wallet's coins only.
- **Lightning** — with a node connected, a card: its name, its state (*Connected · block N*,
  *Offline — retrying in …*, …), what you **can send** and **can receive** (in sats), and how many
  channels. Click it, or **View Lightning**, for the
  [Lightning](lightning.md#lightning) tab. Your Lightning payments are in *Recent activity* below and in
  [Activity](#activity).

  ![The Lightning card on Overview: the node's name, "Connected · block N", can send and can receive amounts with a bar, and the number of channels](../images/overview-lightning.png)
- **Recent activity** — the first five rows of [Activity](#activity): your transactions and,
  with a Lightning node, your Lightning payments, pending ones first. Confirmed transactions and
  Lightning payments carry their year in their dates, and a Lightning payment still on its way
  says **In flight** before its date. Click a transaction to open it in Activity, a Lightning
  payment for Activity's Lightning payments; **View all activity** opens the full list. If the
  list can't be read, the error says why there (*Couldn't load recent activity: …*).

**What you can do**

- Click the **eye** (*Hide amounts*) before you share your screen:

  ![The Overview with Hide amounts on: every amount, the pending amounts, the chart scale and the wallet balances are replaced by dots](../images/overview-hidden.png)

  Every amount becomes `•••• ••• •••` — balances, fees, fee rates (`•••• ••• ••• sat/vB`) and
  the chart's scale, tooltip and text for screen readers; the wallet shares and bars disappear;
  [labels](#labels) become `••••` and their editors close. Screen readers hear *amount hidden* /
  *label hidden*. Transactions, addresses, dates and types stay visible.

> [!NOTE]
> **When the app can't reach your node**, everything stays visible. Under the total a line says
> how fresh it is: *as of block N · last contact X ago* once the app has completely checked your
> addresses up to block N, or *from the history stored here · not fully checked with your node
> yet* when it hasn't. While it is reading your histories, the line says *still reading your
> history · this total can still change*. The pending box says *Pending transactions unavailable
> while offline.* followed by the reason (also printed in **Settings → Node** and in the pill's
> tooltip).
>
> ![The Overview while offline: the pill reads "Offline — retrying in a few seconds", the total shows the on-chain amount with "Lightning not included: its balance isn't known" and the stored-history line, the chart is "On-chain balance over time", and the pending box says "Pending transactions unavailable while offline." followed by the reason the connection failed.](../images/overview-offline.png)

<a id="wallet-types"></a>

<details>
<summary><b>Wallet types</b> — read from the descriptor's structure, not guessed</summary>

| Type | Descriptor |
|---|---|
| **Native SegWit** | `wpkh(…)` — addresses `bc1q…` |
| **Taproot** | `tr(KEY)` with no script tree — addresses `bc1p…` |
| **Nested SegWit** | `sh(wpkh(…))` — addresses `3…` |
| **Legacy** | `pkh(…)` — addresses `1…` |
| **Multisig M-of-N · SegWit** | `wsh(multi(…))` or `wsh(sortedmulti(…))` |
| **Multisig M-of-N · Nested SegWit** | `sh(wsh(multi/sortedmulti(…)))` |
| **Multisig M-of-N · Legacy** | `sh(multi/sortedmulti(…))` |
| **Multisig M-of-N · Taproot** | `tr(KEY, multi_a(…))` with `multi_a` as the only leaf |
| **Script · SegWit / Nested SegWit / Taproot / Legacy** | any other script |

</details>

---

## Activity

Every confirmed transaction touching your wallets, read from your local history, and — with a
[Lightning node](lightning.md#lightning) connected — your **Lightning payments**, in one list, newest first.
On top, the **pending** ones: transactions your node has in its mempool, and your invoices
nobody has paid yet.

![The Activity tab: Search labels, Wallet and Type filters; a Pending group with two replaceable transactions; then confirmed transactions under the September 2020 heading, each with label or type, date, fee, wallet, status and amount](../images/activity.png)

**What you see**

- **Pending** first, under *Unconfirmed until mined — as reported by your node.* Each shows
  when the app **first saw** it, *replaceable* if its sender may still replace it, and *waiting
  on an unconfirmed parent* if it spends a coin that is itself pending. With a Lightning node,
  your **invoices waiting to be paid** are here too, with when each expires.
- **Confirmed** transactions and **Lightning payments**, newest first, under **month headings**
  (see [Lightning payments](lightning.md#lightning-payments) for what their rows say).
- **Each row:** direction arrow · its **label** (the type then moves to the second line) or its
  **type** · date, plus **fee** and **fee rate** when you paid them · wallet(s) · status
  (*Confirmed*, or *1–5 confirmations* while Live) · **amount**.
- **Your Lightning channels' transactions** (with a [Lightning node](lightning.md#lightning) connected) read
  as what they did instead of *Sent* / *Received*: **Channel open** (your node funded a
  channel), **Channel close**, and **Channel close · swept** (a force-closed channel's coins
  taken back into your node's wallet), with the peer's name (or shortened key) and the
  channel's capacity. The amount is still what moved for your wallets. A coin a cooperative close
  paid your wallet is an ordinary coin, so spending it is a payment. The **Type** filter keeps
  its words: a channel open counts as *Sent*, a close or a sweep as *Received*. The details add
  the **channel point** (the funding output). Pending ones are tagged too.

  With a Lightning node, your **Lightning payments** sit in the same list, by time — the
  *Lightning* column says where each one moved:

  ![Activity with All chosen: Pending holds an invoice waiting to be paid; November 2026 holds the Lightning payments (sent in flight, received by keysend, to yourself, sent with their fees, received); September 2020 the on-chain transactions — Channel close · swept, Channel close, Channel open — each with its wallet, confirmations and amount](../images/activity-all.png)

  ![Activity with On-chain chosen and channel transactions: "Channel close · swept" and "Channel close" received, "Channel open" sent, each with the peer and the capacity](../images/activity-channels.png)

  With a Core Lightning node the tags come from its channel lists and forward chain moves:
  ![Activity with On-chain chosen and a Core Lightning node's channel transactions: "Channel close · swept" and "Channel close" received, "Channel open" sent, each with the peer and the capacity](../images/activity-channels-cln.png)

**What you can do**

- **Filter** with **Search labels**, **Wallet** (*All wallets* or one) and **Type** (*All*,
  *Received*, *Sent*, *Internal*). A search says how many match, e.g. *3 transactions match
  “rent”*. If a filter's load fails, the error says so under the list (*Couldn't load activity:
  …*) and the previous filter's rows leave the screen; a failed refresh of the same filter keeps
  its rows. Opening Activity again, or the next change from your node, reads a failed filter
  again.
- **All · On-chain · Lightning** (shown with a Lightning node) chooses what is listed. The
  address bar keeps it (`#activity?source=lightning`), so a bookmark or the Lightning tab's
  *Payments and invoices → Activity* opens the list that way. For Lightning payments, **Type** reads
  *Received*, *Sent* and *Internal* = to yourself. Lightning payments belong to your node, not
  to a wallet: with a **Wallet** chosen, only its on-chain transactions show; **Search labels**
  looks at your labels, so Lightning payments aren't searched either (the list says so).
- **Load older activity** fetches the next fifty — on-chain and Lightning together, in order.
- **Click a row** (or focus it and press Enter/Space) to open its details:

  ![An expanded transaction "Rent — November": its label with Edit label, the transaction ID with Copy transaction ID, fee, size, rate and block, then the input (yours, Spending 0/0, No label · Add label), the external output, and Privacy with one Note: "This spend shows: Version 2 · no locktime · RBF on — an observer could narrow down which wallet software you use."](../images/activity-details.png)

  You get the full transaction ID with **Copy transaction ID**; its **fee**, **size** (vB),
  **rate** and **block** (also for a payment you *received*: what the sender paid); and every
  input and output with amount and address, marked **yours (wallet, chain/index)** — e.g.
  *yours (Savings, 0/3)* — or **external**, and **change** for your change. Your label sits at
  the top (see [Labels](#labels)). Below them, **Privacy** lists what someone reading the
  blockchain could learn from this transaction (see [Privacy notes](#privacy-notes)).

  **A transaction with more than six inputs or outputs** — an exchange's payout, a coinjoin —
  shows the lines that matter: those a privacy note points at (*#k*), the largest, and yours
  when the list mixes yours and someone else's. In a list of only your coins (a consolidation)
  "yours" picks nothing out, and neither does a note that points at every line: then the lines
  a note singles out and the largest stay. They stay in their on-chain order (the order is
  itself something an observer reads), and each run of the others folds where it is into one
  row, e.g. *▸ 19 more outputs · #2–#20 · not yours · 0.01 233 000 BTC* — how many, their
  places, whose, their total. Click it to open those lines in place; *▾ Hide outputs #2–#20*
  above them, or the same row after the last one, folds them again. The heading counts them all
  (*Outputs · 22*).

  ![The details of an exchange's payout received in Savings: four external inputs; Outputs · 22 — the first output (yours, Savings 0/21, marked #1, No label · Add label), then the row "19 more outputs · #2–#20 · not yours · 0.01 233 000 BTC", the largest output (#21) and the last one; then Privacy with its Note "This payment came in a transaction with 22 outputs to 2 address types…" pointing at output #1](../images/activity-long-tx.png)

  ![The details of a consolidation in Savings: Inputs · 9 — the row "8 more inputs · #1–#8 · yours · 0.00 462 000 BTC", then the largest input (#9, yours); one output, yours and change; Privacy: Caution "9 of your coins are merged into one" pointing at every input, and a Note on the spend's fingerprint](../images/activity-consolidation.png)

### Privacy notes

Every transaction's details end with a **Privacy** section: what anyone reading the blockchain
— a chain-analysis company, a payer, a payee — could learn from this transaction, and what to
do about it next time.

![The details of "Laptop from Anna": two inputs of 0.003 and 0.002 BTC from the same Savings address, marked #1 and #2; outputs of 0.004 BTC (external) and 0.00 099 000 BTC (change, marked #2); then Privacy — Exposed: "This address received 2 times — an observer can link all those payments to the same owner", with its Why? · What you can do opened; Caution: "2 of your coins are spent together…"; Caution: "An observer could tell which output is your change (0.00 099 000 BTC), because the payment is a round amount while the change isn't and it is smaller than every coin spent…"; Note: "This spend shows: Version 2 · no locktime · RBF on · inputs sorted · outputs not sorted — an observer could narrow down which wallet software you use."](../images/activity-privacy.png)

- Each note has a **level**: **Note** (worth knowing), **Caution** (an observer could plausibly
  link or guess something), **Exposed** (an observer can link your coins with near certainty).
  They are shown in amber, never red: nothing here is an error, and there is no score.
- It says **which coins** it is about — *input #1*, *output #2*, counted in the lists above,
  where those coins are marked too.
- The most serious notes come first. The first three show; **Show N more notes** opens the
  others (**Show fewer notes** folds them again).
- **Why? · What you can do** opens a short explanation and the advice. The app only watches,
  so the advice is always for **your signing wallet** (Sparrow, a hardware wallet's app…).
- *No privacy notes for this transaction.* means none of the checks below found anything.
- With **Hide amounts** on, the amounts inside the notes are masked too.

| Note | Level | What it means | What you can do |
|---|---|---|---|
| **This address received N times** | Exposed | You used one of your addresses for more than one payment. Everything paid to it is linked to the same owner. | Use a fresh address for every payment (**Receive** gives one). Don't spend those coins with your others. |
| **N of your coins are spent together** | Caution — **Exposed** when they come from two of your wallets | Chain analysis assumes all coins spent in one transaction have one owner; two wallets you keep apart become linked. | Use coin control: pay with one coin when it covers the amount; keep coins from different sources apart. |
| **N of your coins are merged into one** | Caution | A consolidation (3+ coins into one of yours): those coins are linked for good. | Consolidate only coins that are already linked, e.g. from the same source. |
| **An observer could tell which output is your change** | Caution | The usual tricks — a round payment amount, a change smaller than every coin spent (to pay that little, a wallet wouldn't have added a coin it didn't need), the same script type as your coins, a reused address, the place where this wallet always puts its change (see [your wallets' fingerprint](privacy.md#your-wallets-fingerprint)), or [how your change was spent next](#change-found-by-its-next-spend) — point at your change, and they would be right. | Avoid round amounts when you can; keep your coins and the payee of the same type; let coin control pick coins that fit. |
| **A tiny coin arrived from someone else** | Caution | A coin below your dust threshold (1,000 sats unless you [change it](settings.md#settings--privacy)) from someone else: possibly a *dusting attack*, to see which coins you spend it with. | Freeze it in your signing wallet and never spend it with your other coins. |
| **Your coin is one of N identical outputs of a coinjoin** | Note | A Whirlpool, WabiSabi or other coinjoin (equal outputs from many people): an observer can't tell which is yours. Equal outputs alone aren't enough: a transaction whose inputs are all yours, one that reuses an address, carries a data (`OP_RETURN`) output, has more than five times as many outputs as inputs (or the reverse), or pays mostly different amounts looks like a batch of payments, not a coinjoin. Not every coinjoin can be recognised: a Wasabi 1.1 mix with several levels, a small WabiSabi round, or a join where you watch only the receiving wallet may show as an ordinary transaction; a payout from several inputs of one value can look like a coinjoin. | Keep mixed coins apart from unmixed ones. |
| **This payment came in a transaction with N outputs to N address types — it looks like a payout from an exchange or a service** | Note | Someone paid you in a transaction with more than 20 outputs of two or more address types: the shape of a batched payout. Whoever sent it keeps a record of whom it paid. | If it came from a service that knows who you are, mark it KYC — the opened coin offers **Set origin: KYC** (see [Coin privacy](#coin-privacy)). |
| **This coinjoin change isn't mixed** | Caution | The leftover of a coinjoin is unique, so it stays linked to the coins you put in. | Don't spend it with your mixed coins: spend it alone, or mix it again. |
| **N coins you marked KYC and N you marked non-KYC are spent together** | Exposed | Coins whose [origin](#origin-kyc-or-non-kyc) you marked KYC and non-KYC are inputs of one transaction: whoever knows the KYC coins are yours (the exchange, anyone it shares records with) can now tie the others to you too. When the KYC coins are known to a named source, the note names it (for example *known to exchange-a*). | Keep KYC and non-KYC coins apart — separate wallets, or never selected together in coin control. |
| **Coins known to N sources are spent together** | Caution | Coins of yours already known to two or more named KYC sources are inputs of one transaction, and a source does not already know every coin there that a named source knows: a source that knows one coin can link the others to you, reaching coins only another knew. The source of a deposit this payment makes does not count: it learns the coins from this payment. Not for a coinjoin; unnamed sources don't count. | Keep each source's coins apart: never select coins linked to different sources for the same payment. Separate wallets make that hard to do by mistake. |
| **This deposit to a named source spends N coins you marked non-KYC** | Exposed | A payment you tagged KYC for a named source (a [deposit](#origin-kyc-or-non-kyc)) spends coins you marked non-KYC (a wallet's non-KYC default included): the source sees those coins and can tie them to your identity. The note names the source. | Pay a source only with coins already linked to it, or keep coins you marked non-KYC out of payments to a source. |
| **These coins are spent from a multisig / nested SegWit wallet** | Note | Few wallets use that script type, so these spends stand out. | Nothing now; for a new wallet, a common type (Native SegWit, Taproot) blends in best. |
| **This spend shows: Version 2 · locktime at the block height · RBF on · …** | Note | Your spend's **fingerprint**: how your wallet software built it (below). An observer could narrow down which wallet software you use, and follow your spends by it. | Nothing for this spend; a widely used wallet with its default settings blends in best. |

#### Change found by its next spend

An observer can look at what happened **after** your spend: each output that was spent later,
by a transaction built with the same settings as yours (version, RBF, locktime, SegWit), from
an address type your wallet uses, with nothing else spent alongside — and, if your wallet always
puts its change in one place, sitting there. When **exactly one** output fits, they take it for
your change. The app gives the reason *its next spend was built like this one while the payment's wasn't*
only when that one output really is your change.

![The details of "Coffee beans", a payment from Savings: one input (change, 1/9), outputs of 0.00 005 000 BTC (external) and 0.00 007 920 BTC (change, 1/10, marked #2); Privacy — Caution: "An observer could tell which output is your change (0.00 007 920 BTC), because it sits where this wallet always puts its change and its next spend was built like this one while the payment's wasn't (or the payment hasn't been spent). output #2"; then the spend's Note with its traits](../images/activity-next-spend.png)

- Your change's next spend is in your own history. Whether the payment was spent, and how, is
  asked of your own server ([Settings → Privacy](settings.md#settings--privacy)) — a few at a time, in the
  background, at most 100 an hour.
- Until every payment of a spend has been checked, no finding is shown for it, and the Privacy
  tab's summary says *N of your payments haven't been checked yet*.
- **What to do:** that change is now linkable to the payment and to you. Treat it like any change
  an observer can identify: keep it apart, and don't spend it with coins you keep separate.

#### A spend's fingerprint

Every wallet builds its transactions in its own way, and anyone can read how. On each spend of
yours (a transaction where at least one coin spent is yours) the Privacy section lists what it
shows — only what is known, and never the name of a wallet: the app reports traits, not a guess
at which software you use. Payments you **receive** get no fingerprint: they carry the sender's
habits, not yours. Coinjoins don't either — the coordinator builds them.

| Trait | What it says |
|---|---|
| **Version 1 / 2 / 3** | The transaction format's version number. Most wallets today use 2; 1 is older software; 3 is newer and rare. |
| **No locktime / locktime at the block height / another block height / a time-based locktime** | The locktime says from when a transaction may be mined. Many wallets set it to the newest block when they sign (*at the block height* — within 100 blocks of the block that confirmed it, or of the newest block while pending), to discourage miners from rewriting recent blocks; others leave it at 0. |
| **Every input final (RBF off) / RBF off (locktime on) / RBF on / unusual or mixed sequence numbers** | How the spend's inputs set their *sequence number*: all to the final value (no replace-by-fee, and the locktime is ignored); all one below (no replace-by-fee, but the locktime applies); all two below, which signals *replace-by-fee* — the spend may be replaced by one paying a higher fee; another value (a relative timelock, say); or not all the same. Wallets differ here even when they agree on RBF. With unusual or mixed numbers, **RBF on / off** is shown as well. |
| **Inputs / outputs sorted or not sorted** | Some wallets sort the coins spent and the outputs in a standard order (BIP69); most don't. A list of one tells nothing and isn't shown. |
| **Short signatures** | Some wallets make every signature one byte shorter (a *low-R* signature); others get a short one only about half of the time. Shown for single-key and multisig spends; Taproot signatures have a fixed length. One signature the app cannot read makes the answer unknown, and unknown answers are left out of the wallet's count. |
| **Whole-number fee rate (N sat/vB)** | The fee divided by the size is within 0.05 of a whole number (7.03 counts as 7). People and fixed settings pick round rates; the same one every time hints at a fixed setting or software paying automatically. Shown only when it is whole, and only when the fee and the size are known; masked with **Hide amounts**, like every fee rate. |

If a spend shows no fingerprint, run **Rescan from scratch** once
([Settings → Data → Rescan from scratch](settings.md#rescan-from-scratch)) to fetch the missing details.

> [!NOTE]
> **These are heuristics, worked out on this device.** They are the rules of thumb chain
> analysis uses, applied to your own history: they can miss things, and an observer may know
> more (an exchange knows who you are). Opening a transaction sends no request. The notes use
> your local history and the stored answers of your own server about the addresses you paid
> ([Settings → Privacy](settings.md#settings--privacy)). Because the app knows which output
> really is your change, it only says *an observer could tell* when the observer's guess would
> be right.

> [!TIP]
> **The list updates by itself — without jumping.** If you loaded older activity or opened a
> row, a banner **New transactions · Show** appears instead, and the list reloads only when you
> click **Show**.

<details>
<summary><b>The four transaction types</b></summary>

Decided once for the whole transaction, from your point of view:

| Type | Meaning |
|---|---|
| **Received** | None of the coins it spent were yours: someone paid you (newly mined coins too). Also when you spent a coin but still ended up with more — e.g. a *payjoin*. |
| **Sent** | You spent coins, some money went to someone else, and your wallets ended up with less. |
| **To yourself** | You spent coins and every output came back to the **same** wallet (e.g. consolidating). The amount is just the fee. |
| **Between wallets** | You spent coins and every output came back to **two or more** of your wallets. |

The **Internal** filter shows the last two. **The wallet filter** lists the transactions that
touch that wallet and shows **that wallet's** amount; the type doesn't change. Example: you
move 0.1 BTC from *Spending* to *Savings*. Under *All wallets* it is *Between wallets*, minus the
fee; under *Savings* it is still *Between wallets*, **+0.1 BTC**; under *Spending*, −0.1 BTC
minus the fee.

</details>

<details>
<summary><b>Fees and fee rates</b></summary>

- A fee shows only when you spent a coin (otherwise the sender paid it), and only when known.
- Fees are **always in sats** — e.g. *fee 1,000 sats · 12.2 sat/vB* — whatever the BTC/sats
  switch says. Fees are small and compared in sats, never in fractions of a bitcoin.
- **shared** means other people's coins were spent in the same transaction (a payjoin or
  coinjoin): the number is the whole transaction's fee, not just your part.
- **The rate (sat/vB)** is the fee divided by the size in *virtual bytes*. Miners pick
  transactions by rate, so a big transaction pays more sats for the same priority. Compare a
  rate with the rates of that day. (A virtual byte counts signature data at a quarter — why
  SegWit and Taproot spends are cheaper.)
- *rate unknown*: the app doesn't have this transaction's size, so it can't compute the rate.
  The fee itself is still right.

</details>

<details>
<summary><b>Notes that can stand in place of an address</b></summary>

- ***Unknown coin — amount and address not stored*** (with *amount unknown*): the app doesn't
  have the amount and address of someone else's coin spent here. The amount is never shown as
  zero, and your own amounts aren't affected.
- ***Non-standard script (no address)***: the coin's script has no address form (e.g. a bare
  script or an `OP_RETURN` output). That is the real transaction, not missing data.
- ***Unknown while pending — too deep in a chain of unconfirmed transactions***: see below.

</details>

<details>
<summary><b>About pending transactions</b></summary>

- A pending transaction has the same type, amount, fee and details as a confirmed one. When a
  block confirms it, it moves to the confirmed list in one step — never twice, never missing.
- **Waiting on an unconfirmed parent:** it spends a coin that is itself pending (your node
  reports height `-1`, the others `0`). It can only be mined with or after its parent; if the
  parent is dropped, so is it. The app resolves a chain up to **64** unconfirmed transactions
  deep (Bitcoin Core's default cluster limit), and any coin whose parent is already in the
  pending list at any depth. Past **64**, an input whose parent isn't already in the pending list
  reads *Unknown while pending* and the fee isn't shown.
- **Replaceable:** a *replace-by-fee* transaction can be replaced by its sender with one paying
  more. The old one leaves the list and the replacement appears as a new transaction. A
  transaction can also simply be evicted from the mempool and leave the list.
- **Pending transactions unavailable while offline.** The pending list lives only in memory
  (never in your history file), and is known only while the pill says **Live**. While offline
  (or while sync is stopped) Activity's Pending group says *Pending transactions unavailable
  while offline.*; Overview's pending box and **Settings → Node** also print the reason the
  connection failed. While the app is still connecting or catching up the list says *Checking
  pending transactions…*.

</details>

> [!WARNING]
> **A pending transaction has no proof-of-work behind it.** It is only *as reported by your
> node* until a miner puts it in a block. It may be replaced — a replaceable payment *to* you
> can be redirected by its sender — or never confirm. Count on it only once it is confirmed.

**Why there are no block-explorer links.** Looking a transaction up on a public explorer tells
that website — and anyone watching your connection — which transactions are yours. So the
dashboard never links out. Use **Copy transaction ID** and look it up in a tool you trust.

---

## Coins

All your **coins** (unspent outputs — the pieces your balance is made of), across every
wallet, in one table.

![The Coins tab: Search labels, Wallet, Sort by and Privacy filters, and a table of coins — amount, label (own or "from transaction" / "from address"), wallet, age, status (Confirmed, Change, Spending, Pending), Privacy (a Note or Caution chip, or No notes, and the neutral Key visible marker where the coin's key is visible) and a chevron at the end of each row; no links in the rows](../images/coins.png)

**What you see**

| Column | Meaning |
|---|---|
| **Amount (BTC)** / **(sats)** | The coin's value, all 8 decimals in BTC. |
| **Label** | Its own [label](#labels), else its address's (*from address*), else its transaction's (*from transaction*). |
| **Wallet** | Which wallet holds it. |
| **Age** | How long ago its block was mined, e.g. `14 days`, `5 months`; `—` while unconfirmed. |
| **Status** | **Confirmed** (plus **Change** for a change coin: on the wallet's change chain **and** made by a payment of yours — a coin someone else sent to one of your change addresses isn't change) · **Pending** — incoming, still in the mempool, counted in the pending amount · **Spending** — a confirmed coin a pending transaction spends, still in your confirmed balance until that is mined. |
| **Privacy** | The most serious of the coin's [privacy notes](#coin-privacy) — **Note**, **Caution** or **Exposed** — or *No notes*, plus the neutral **Key visible** / **Key not yet visible** marker when the coin has [key visibility](#coin-privacy). |
| *(last column)* | A chevron: the button that opens the coin. |

**Open a coin** by clicking its row (or tab to its chevron and press Enter or Space); click
again to close it. One coin is open at a time. Screen readers announce the button with the
coin's amount (unless amounts are hidden) and its outpoint, so every row's button is told
apart. It shows:

- **Address** (whole), **Path** (`chain/index` — chain `0` = receive, `1` = change), **Origin**
  (see [Coin privacy](#coin-privacy)) and **Received** (the date and, while Live, the block —
  *Not confirmed yet* for a pending coin);
- its group, *Group B · linked with N other coins* (see below);
- its **Linked to:** line when it is linked to a KYC source, naming each source and why (see
  [Coin privacy](#coin-privacy));
- its [privacy notes](#coin-privacy), the three most serious first (**Show N more notes** opens
  the others), or *No notes*;
- its **Public key** line when the key is visible or will be shown by the next spend, with
  *Why?* (see [Coin privacy](#coin-privacy));
- **Add label** (**Edit label** once the coin has its own label — an inherited one doesn't
  count), which labels the coin right in the table · **View transaction**, the transaction that
  created it in Activity · **Show history**, the coin's [history](privacy.md#history-of-a-coin).

The first **25 coins** in the chosen order show; **Show N more coins** lists the others right
there (**Show fewer coins** folds them again).

**What you can do:** search by label, filter by wallet, sort by **Value (largest first)**
or **Age (oldest first)**, and filter by **Privacy** (below). If a search can't run, the error
shows above the table (*Couldn't search your coins: …*) — never a misleading *No coins match*.

### Coin privacy

What someone reading the blockchain could learn about **each coin you still hold**, worked out
on this device from your whole history — the same kind of notes as a transaction's
[Privacy notes](#privacy-notes), seen from the coin.

![Coins filtered to "Linked to KYC": a 0.00 347 000 change coin marked Caution, and a 0.00 060 000 coin labelled "Meetup again #nokyc" marked Exposed and opened: on the left its whole address, Path 0/14 · receive, Origin non-KYC, Received with its date and block, Linked "Group A · linked with 1 other coin", Linked to: "exchange-a and exchange-b, each — spent together (…) with a coin it paid you"; on the right Exposed — "This address received 2 times…" with its Why? · What you can do opened, Exposed — "This coin, marked non-KYC, is linked to 1 coin known to exchange-a and exchange-b — an observer who knows those are yours can tie this one to you too.", and Public key: visible on the blockchain — a spend from this address has already shown it, with its Why?; under them Edit label, View transaction and Show history; below, a 0.00 001 500 coin of the Spending wallet with No notes](../images/coins-privacy.png)

**Known to a KYC source.** A coin is **known to a KYC source** when you marked it KYC (a tag,
or its wallet's default) or when you spent it in a [deposit](#origin-kyc-or-non-kyc) to a KYC
source. A coin marked non-KYC that you deposited stays non-KYC and is known to the source — it
gets the Exposed note below. *Linked to KYC* and the KYC link note use this fact: a coin is
linked to KYC when its group (see below) holds any coin known to a source, spent or not.
Tagging a deposit can link more coins than tagging withdrawals alone.

**Linked to a source.** A named KYC tag (`#kyc:exchange-a`), or a KYC wallet default that names
a source, marks its source; plain `#kyc` and a wallet's default without a name give *Source not
named*. A source is linked to every coin of a group in
which at least one coin is directly tied to it, spent or not — one level only. Each coin is
linked to the sources of its group, and has at least one source exactly when it is *Linked to
KYC*. Open a coin to see **Linked to:**, one entry per source: its name (or *Source not named*)
and why. When the opened coin is directly tied to the source, the reason says *paid you this
coin* (it paid you, or a tag on the coin, its address or its withdrawal says so), *you paid it
with this coin* (you spent it in a deposit), *this coin is the change of a deposit you paid it*,
or *your wallet's default*. When another coin of the group is directly tied to the source, the
line gives the path in the same words as the Privacy tab (*spent together*, *change of a
payment*, …) and how the nearest such coin is tied to it (*with a coin it paid you*, *with a
coin you paid it*, …). A long list of sources folds with **Show N more sources**; a long path's
transactions fold with **Show all N transactions**. With Hide amounts on, labels are hidden; a
source and its reason stay.

**Visible public keys.** Whether a coin's public key is visible on the blockchain is a fact
about the coin, apart from its privacy notes and level. A small neutral marker on the coin's
row reads **Key visible** when a public key for it is on the chain, or **Key not yet visible**
when two or more of your unspent coins are at an address not spent from yet; opening the coin
gives the reason in one line (*Public key: …*) and the explanation behind *Why?*.

- A **Taproot** output carries its output key in the output itself: **Key visible**.
- A **P2PKH, P2WPKH, P2SH or P2WSH** output carries only a hash of the key or script. Its key
  or script is on the chain once a spend from its address is in your history (stored or
  pending): **Key visible**. With a single unspent coin at a never-spent address, only the
  hash is there and there is no marker; with **two or more of your unspent coins** at that
  address, the first spend shows the key or script for the coins left there, unless they are
  spent together: **Key not yet visible**.
- An output the app cannot read an address for (a bare public-key output, for example) shows
  no marker and no line.
- The app can't see a public key someone else derived from a shared xpub, nor what the
  mempool shows others while a spend is pending.

The [Privacy](privacy.md#privacy) tab's summary carries the total for coins whose key is
visible.

- **Open a coin** (above) to see its notes, each with **Why? · What you can do**.
- A coin carries the notes of the transaction that created it **that are about that coin**:
  its address was reused, it is dust, it looks like an exchange's payout, it is change an
  observer can tell apart, it is coinjoin change or one of a coinjoin's mixed outputs. Two more
  are only seen per coin:

| Note | Level | What it means | What you can do |
|---|---|---|---|
| **An observer can follow N of your payments in a row up to this coin** | Caution | A *peel chain*: three or more payments where each one's change could be told apart and was spent by the next, each built the same way as the one before (the same version, kind of locktime and sequence numbers — a payment built differently is probably someone else's, so the chain stops there; one whose change goes back to the address it spent from doesn't continue it either). Following it shows what you hold and whom you pay. When every one of the payments paid a whole-number fee rate, the note says so: an observer could read that as software paying automatically. | Avoid round payment amounts, keep your coins and the payee of the same script type, and now and then pay from a coin that isn't this chain's change. |
| **This coin is linked to N coins known to a KYC source** | **Exposed** when the coin is marked non-KYC · Caution when its origin is unknown | Coins linked to it (see below) include coins known to a KYC source: coins you marked KYC, and coins someone spent in a deposit to a KYC source. Whoever knows those are yours could put your name on this one too. When a named source is linked to it, the note names the source(s). A coin whose origin is KYC itself gets no such note; a non-KYC coin spent in a deposit keeps its origin, is known to the source and gets this Exposed note. | Don't spend it with coins you want to keep apart from your identity. If it came from a KYC source anyway, mark it KYC. |

With a [Lightning node](lightning.md#lightning) connected, two more notes can appear on coins that went into
or came out of its channels:

| Note | Level | What it means | What you can do |
|---|---|---|---|
| **This coin is the change of opening your Lightning channel with … , a public channel** — or **came out of** such a channel | Caution | A public channel is announced to the whole Lightning network, naming its funding transaction and your node: an observer can tie this coin to your node. A channel that closed before the app could tell whether it was public reads *which may have been public* — it is never assumed private. A private channel's coins get no such note. | Keep the coin apart from your other coins; for channels you only use to pay, private channels don't show up in the network's list. |
| **This coin came out of the close of a Lightning channel with …** | Note | The channel was a classic one: its two-key (2-of-2) script appears on the chain when it closes, so an observer can tell the coin came from a Lightning channel. A Taproot channel closed together looks like an ordinary payment. | Nothing for this coin; Taproot channels leave no such mark. |

![An opened coin on Coins (Path 1/8 · change, Origin Unknown, not linked): Caution — the change of a payment an observer could tell apart; Caution — "This coin is the change of opening your Lightning channel with peer-alpha, a public channel — its announcement shows the channel's funding transaction and your node, so an observer can tie this coin to your node.", with its Why? · What you can do opened; then Add label, View transaction, Show history](../images/coins-lightning.png)

A coin's [history](privacy.md#history-of-a-coin) shows these notes on the step that added them.

**Set origin: KYC.** A coin that looks like an exchange's payout, and whose origin is still
unknown, offers **Set origin: KYC** next to its origin when you open it. It opens the label editor of the coin's
**transaction** in Activity with Origin already set to KYC — the `#kyc` tag added to the label
text. Nothing is saved until you press **Save label**; **Cancel** (or Escape) leaves everything
as it was, and like any label you can change or remove it later. It isn't offered once the coin
has an origin (from a tag or its wallet's default), nor while **Hide amounts** is on.

![An opened coin on Coins: Origin "Unknown" with the button "Set origin: KYC" and "Opens its transaction's label, ready to save.", Received, Not linked with your other coins; Note — "This payment came in a transaction with 22 outputs to 2 address types — it looks like a payout from an exchange or a service, which would know it paid you.", Why? · What you can do opened; then Add label, View transaction, Show history](../images/coins-payout.png)

![The transaction opened in Activity by Set origin: KYC: its label editor with "#kyc" in the field, Origin set to KYC, an empty optional Source field, Save label and Cancel](../images/activity-set-origin.png)

- **Group B · linked with N other coins** lists how many of your **other coins still unspent**
  an observer could tie to this one, and the letter of their group — the same letter as on the
  [Privacy](privacy.md#privacy) tab. Click it to show **only that group** — the filter shows above
  the table (*Showing a coin and the N coins linked with it*); **Show all coins** clears it.
  Coins are linked when they:
  - sit at the **same address**;
  - were **spent together** in one transaction (but not in a coinjoin, whose inputs belong to
    many people);
  - are a payment's coins and its **change**, when an observer could tell which output is the
    change (the same rule as the Activity note);
  - are a coinjoin's **unmixed change** and the coins you put in;
  - were **swept** into one coin of yours (a transaction with a single output, yours).

  Links carry over: if A is linked to B and B to C, all three are one group, even through coins
  you have since spent. A coinjoin's mixed outputs are linked to nothing.
- **Origin** shows the coin's origin: *KYC*, *non-KYC* or *Unknown* — from the tags in your
  labels, else from its wallet's default origin, shown as *KYC (wallet default)*; see
  [Origin: KYC or non-KYC](#origin-kyc-or-non-kyc).
- **The Privacy filter:** **All** · **Caution or worse** · **Exposed** · **Linked to KYC** (coins
  known to a KYC source — marked KYC or spent in a deposit to one — and every coin linked to
  one) · **Linked to <source>** for each KYC source linked to a coin you hold (including
  **Linked to Source not named**) · **Looks like an exchange payout**. The filter keeps its
  choice when your coins or labels update; if a chosen source is not linked to a coin you hold,
  it goes back to **All**. It combines with the search and the wallet filter.
- The notes are worked out when you open Coins — and again when your coins or labels change —
  from your local history and the pending transactions, and the stored answers of your own
  server about the addresses you paid ([Settings → Privacy](settings.md#settings--privacy));
  opening Coins sends no request. If they can't be worked out, the error shows above the table
  and the coins are still listed. With **Hide amounts** on, amounts inside the notes are masked.

---

## Receive

An address to give to someone who pays you — with **no balance on screen**, so you can show it
to the payer. Open it with the orange **Receive** button of the top bar.

![The Receive view for the Savings wallet: a QR code, the address in groups of four characters, "Receive address #N", the Copy address, Copy bitcoin: link and Next address buttons, and Add label](../images/receive.png)

**What you see**

- The wallet buttons at the top, then the wallet's **first unused receive address** (never paid,
  according to your history and, while Live, the mempool) with its **QR code** and its number
  (*Receive address #N*). The page asks for the address again each time you open Receive and
  when you reload the page, so a payment that arrived meanwhile moves you to the next unused one.
  If the request fails, the error shows by the address; open Receive again to try once more.
- Until the app has checked the address with your node — the status at the top says **Live** — a
  warning reads *Not checked with your node: this address may already have been used.* Wait for
  **Live** before giving the address out. The warning also shows while the connection is down.
  When **Live** arrives while Receive is open, the page checks again by itself and replaces the
  address if it has already been used; a label editor you are typing keeps its text and address,
  with the warning shown until you close it, then the used address is replaced.
- If the shown address is paid while you are on Receive, it stays on screen with *This address
  was just paid. Take a new one for the next payment.* With a label editor open, the typing stays
  and the notice appears; the notice stays after you close the editor. Otherwise open Receive
  again, press **Next address**, or press the wallet's button for the next unused address. If the
  paid address was the last one before the gap limit, the limit moves past it so **Next address**
  works.
- The address in **groups of four characters**, easy to read aloud and compare — on one line, or
  two balanced lines, never broken inside a group.
- If the QR code can't be shown (the app didn't answer), its box says *The QR code couldn't be
  shown. Copy the address instead.* — the address and the copy buttons still work.

**What you can do**

- **Copy address**, or **Copy bitcoin: link** (a `bitcoin:…` link payment apps open directly).
- **Next address** shows the next unused one, when you need several at once. After it, press the
  wallet's button at the top to go back to that wallet's first unused address.
- **Add label** opens an optional field — *Who is paying you?* — to label the address, e.g.
  *Salary — November*, with the same counter, **Save label**, **Cancel** and **Remove label** as
  every label editor. A label you are typing keeps its text and address through a live check or
  payment while the warning or just-paid notice still appears; an unchecked address that was used
  is replaced when you close the editor. It sits behind a button because the payer may see this
  screen; a saved label isn't shown here either (the button just says **Edit label**, and
  **Remove label** appears only once there is a label). The payment that arrives then shows that
  label in Activity.

> [!TIP]
> **Use a fresh address for every payment.** Reusing one links your payments together for
> anyone who looks at the chain.

**The gap limit.** Next address stops at your gap limit (20 by default) past the last address
that was ever paid: a wallet restored from your descriptor — and this app — wouldn't look
further, so a payment there wouldn't be found. At that point the line reads *Receive address
\#N · the last one before the gap limit* and **Next address** is disabled. Use an earlier
address, or wait until one is paid.

**Your node's wallet isn't offered.** A wallet that belongs to your Lightning node (one added with
[Watch the node's on-chain wallet](settings.md#watch-the-nodes-on-chain-wallet)) has no button here. Your
node only watches addresses it derived itself, so it might not see a payment to an address this
app worked out. Instead the view says *Take addresses for your node's wallet from your node (for
example `lncli newaddress p2tr`)*. With only node wallets, that line replaces the wallet buttons.

![The Receive view with your node's wallets configured: one button, Family vault, and under it the line "Take addresses for your node's wallet from your node (for example lncli newaddress p2tr)", then the vault's address](../images/receive-node-wallet.png)

A wallet that is only a change chain (your node's Native SegWit change, for example) isn't offered
either: change addresses aren't handed out to be paid.

### Multisig wallets

For a multisig wallet the view adds a warning:

![The Receive view for the Family vault multisig wallet, with the warning "Multisig wallet — verify this address before you use it." above the QR code](../images/receive-multisig.png)

> [!WARNING]
> **Verify a multisig address before you use it.** Check that your coordinator (e.g. Sparrow)
> or signing devices show the **same** address. A `multi`/`sortedmulti` or key-order mismatch
> derives addresses that look valid but nobody can spend — and some of them can still match.
> So compare **more than one** address (use **Next address**). The first receive address of
> every wallet is also listed in [Settings → Wallets](settings.md#settings--wallets).

The QR code is drawn by the app on your machine; nothing is sent anywhere.

---

## Labels

A **label** is your own short note — *Rent — November*, *Salary*, *Cold storage* — on a
**transaction**, a **coin** or an **address**. Labels stay **on this device**, encrypted in
your history, and are never sent anywhere (not to your node either). Saving one needs no
passphrase.

| To label… | Go to |
|---|---|
| a **transaction** | Open its row in **Activity**: **Add label** / **Edit label** at the top of the details. |
| a **coin** | In a transaction's details, under each input or output of yours (*No label · Add label*); or **Add label** / **Edit label** in **Coins**. |
| an **address** | **Add label** on **Receive**. |

The editor has **Save label**, **Cancel**, **Remove label** (when there is a label) and a
counter of the 255 characters — the same on Activity, Coins and Receive. A button says **Add
label** when the thing has no label of its own yet, **Edit label** when it has. A toast confirms
*Label saved* or *Label removed*.

- **Inheritance — shown, never copied.** A coin shows its own label, else its address's, else
  its transaction's. A transaction without its own label is titled with the labels of your
  addresses that received the coins — so labelling an address on Receive names the incoming
  payment. Inherited labels look quieter; remove the address label and the payment loses its
  title too.
- **Search** (*Search labels* on Activity and Coins) ignores upper/lower case, also for accented
  letters (*ÉTÉ* finds *été*), but accents count (*ete* doesn't). Activity matches a
  transaction's own label, the labels of your outputs in it and the labels of the addresses
  those outputs pay; a label on a coin the transaction spends doesn't find the transaction.
  Coins searches each coin's label as shown.
- **Rules:** up to 255 characters on one line. Line breaks and tabs become spaces; invisible
  control and text-direction characters are removed. Saving an empty label removes it.
- Labels **survive a rescan**. **Removing a wallet removes its labels.**

### Origin: KYC or non-KYC

You can mark where coins came from, for the [coin privacy](#coin-privacy) notes: **KYC** —
bought or withdrawn where you proved who you are (an exchange, a broker) — or **non-KYC** —
obtained without identity checks (cash, a meetup, mining).

![The label editor of a coin: "Label for this coin" holding "Meetup again #nokyc", the Origin selector set to non-KYC with "Effective origin: non-KYC — from this coin's label" under it, the 19 / 255 counter, Save label, Cancel and Remove label](../images/label-origin.png)

- The origin is a **tag in the label**: the word `#kyc`, `#kyc:<name>`, or `#nokyc`. The
  **Origin** selector in every label editor (**Unknown** · **KYC** · **non-KYC**) adds, swaps or
  removes the tag for you; typing it yourself works too, and the selector follows. Choosing
  **KYC** keeps any source name already in the label; choosing **non-KYC** or **Unknown** removes
  every `#kyc` tag, named or not. The selector shows **this label's own tag** — a coin's origin
  may come from another label or from its wallet, so a coin's editor also says what decides
  today, e.g. *Effective origin: KYC — from its transaction's label* or *— the wallet's
  default*. Save the label as usual. Because it is plain label text, the tag and its source name
  travel with a [labels export](settings.md#labels-export-and-import) — other BIP329 wallets keep
  them as text.
- **Naming the source.** When **KYC** is chosen, an optional **Source** field appears in the
  editor, on Activity, Coins and Receive. A name there becomes `#kyc:<name>` in the label — for
  example `#kyc:exchange-a` — and the rest of the label stays as written. A source name has 1 to
  32 letters, digits, `-` or `_`; upper and lower case are the same. The field suggests the names
  already used in your labels or as a wallet's default source. It follows a tag you type in the
  label, and the field edits one
  name: clearing it leaves plain `#kyc` (**KYC, source not named**). Saving without editing the
  field keeps the label text exactly as written. A name the rule refuses, or one that won't fit
  in 255 characters, shows a message by the field and is not written to the label; saving waits
  until the name is fixed or cleared. A label can name several sources
  (`#kyc:exchange-a #kyc:exchange-b`); with two or more, the Source field shows them read-only
  and asks you to edit the label text.
- A tag counts only as a **word of its own**, in any case: `#KYC`, `#KYC:Exchange-A` and plain
  `#kyc` count; `#kycx`, `x#kyc` or `#nokyc:x` don't. An invalid source name (`#kyc:` with no
  name, a longer name, another character) counts as plain `#kyc`, so a typo never hides the KYC
  tag. A label with **both** `#kyc` (named or not) and `#nokyc` means **Unknown**.
- **Inherited** like the shown label — the coin's own label, else its address's, else its
  transaction's — but the **first label with a tag** decides: tag a transaction `#kyc` and every
  coin it paid you is KYC, even one that has its own label without a tag. A label with both tags
  still decides (Unknown).
- **Tagging a payment you made (a deposit).** Put `#kyc` or `#kyc:<name>` on the **transaction's
  label** of a payment that spends your coins and pays someone else: the app counts the coins you
  spent as known to that KYC source (and a named tag names the source on them and their group's
  coins), and the coins linked to them show as *Linked to KYC*. Tagging a deposit can therefore
  link more coins than tagging withdrawals alone — the source saw the coins you spent. Its
  change counts through the transaction's tag only when the payment has **exactly two
  outputs** (the payment and the change). With **three or more outputs** the transaction's tag
  does not pass to your outputs; the change is linked only when the app's change detection
  identifies it. A tag on the change coin or its address still decides. A tagged payment that
  only pays yourself, a coinjoin, and a transaction that opens a channel of your own Lightning
  node keep the ordinary inheritance above: the tag passes to every coin they paid you.
- **A wallet's default origin** comes last: when none of those labels has a tag, the coin takes
  the origin set for its wallet in [Settings → Wallets](settings.md#settings--wallets) — for every coin of
  that wallet, change included. A tag always wins over it: a `#nokyc` coin in a KYC wallet is
  non-KYC. The coin's notes then say *Origin: KYC (wallet default)*. Handy for a wallet that only
  ever receives from an exchange. A **KYC** wallet can also name its **Source** there
  (`exchange-a`, the same rule as a tag's name): the coins of that wallet without a tag are
  then linked to that source as if each carried `#kyc:exchange-a`. A tag on a coin still wins:
  `#nokyc` leaves it non-KYC, a plain `#kyc` leaves it *Source not named*, and `#kyc:other`
  links it to `other` instead. A wallet's default
  without a source is *Source not named*.

  | Order | Where the origin comes from |
  |---|---|
  | 1 | The coin's own label, if it has a tag |
  | 2 | Its address's label, if it has a tag |
  | 3 | Its transaction's label, if it has a tag (on a deposit with three or more outputs, not for its own outputs) |
  | 4 | Its wallet's default origin (and named KYC source), if set |
  | — | Otherwise **Unknown** |
- The wallet's default (its origin and source) is a setting, not a label: it is kept in
  `vault.age`, not in a labels export (BIP329 files have no place for a whole wallet). Your
  `vault.age` backup carries it.
- If the label is already near 255 characters, the selector says there's no room for the tag.
- An unknown origin is never guessed: it only ever yields a Caution, never Exposed.

> [!IMPORTANT]
> **Your node can rebuild your history, but not your labels.** Keep a labels export next to your
> vault backup: [Settings → Data](settings.md#labels-export-and-import).
