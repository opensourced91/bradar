# User guide: Privacy

[The user guide](../user-guide.md) — the opening, Start here and the contents.

## Privacy

Your coins as someone reading the blockchain could see them: **which of them an observer could
link to one owner, why, and what to avoid when you spend them**. Worked out on this device from
your history and the origins in your labels and wallets, plus your own server's answers about
how the payments you made were spent next (see [Settings → Privacy](settings.md#settings--privacy)). There is no score: like everywhere else, findings are **Note**, **Caution** or
**Exposed**, in amber.

![The Privacy tab, top to bottom. Summary: "1 of your 13 coins is Exposed and 4 need caution. 1 has a note; the other 7 have none. Your coins form 1 group an observer could link. 11 coins aren't linked to any other.", the sentence on how many coins have their public key visible and their total, and the balance-by-level bar (Exposed <1%, Caution 3%, Note 6%, No notes 91%). Then What you can do, numbered: 1 Exposed "Never spend group A (known to exchange-a and exchange-b) with your unlinked non-KYC coin", saying "Group A links non-KYC coins to a coin known to exchange-a and exchange-b and already spent. An observer who knows those coins are yours can tie the others to you as well.", with the coin "Invoice 42 — design work #nokyc" as a button and its Why? · What you can do opened; 2 Exposed "Never spend your unlinked KYC coin with your unlinked non-KYC coin" with its two coins; 3 Caution "Keep the dust frozen"; 4 Caution "Your change is always the last output in Savings" — "In all 5 of this wallet's spends with change" — with "Fingerprint: Savings"; 5 Note "Don't spend separated groups close together" with its pair: Group A and the coin at bc1q… spent 2 blocks apart, 3 times within 6 blocks. Then Who knows what: "All sources together" ("If all your sources shared their data.") and one row per source — exchange-a, exchange-b and Source not named — with the coins, amount, share of your balance, tagged dates and Show coins, and the line "A coin can be linked to more than one source." Then Evidence — coins an observer could link: the Group A card (a change coin and "Meetup again #nokyc", tagged KYC + non-KYC, the line "linked: change of 2 payments, then spent together with its change (7249…551a)", Show all 3 transactions, and "Advice: ↑ 1 · ↑ 5") and the Not linked card (five of its eleven coins, Show 6 more coins, "Advice: ↑ 1 · ↑ 2 · ↑ 3 · ↑ 5"); each coin's dot carries only its origin letter, its level a chip. Last, Evidence — your wallets' fingerprint: Savings (its spends span Sep 2020; its six traits: change last 5 of 5, Version 2, no locktime, every input final, RBF on, sorted (BIP69); Advice: ↑ 4) and Spending (one spend, Sep 2020; its three traits)](../images/privacy-tab.png)

**Summary**

- How many of your coins are **Exposed**, how many need **caution**, how many have a note and how
  many have none.
- How many **groups** an observer could link, and how many coins aren't linked to any other.
  When no link is found between any two coins, it says what this app found (*This app found no
  link on the blockchain between any two of your coins.*), and when some were spent close in
  time it points to that advice below.
- How many coins have their **public key visible on the blockchain**, and their total:
  *N coins (X BTC) have their public key visible on the blockchain* (with the page's unit and
  subject to *Hide amounts*). It counts the keys already visible — Taproot outputs and
  addresses already spent from; a coin marked *Key not yet visible* on
  [Coins](everyday-use.md#coin-privacy) is not counted, and the sentence is absent when no coin
  has a visible key.
- A group that links coins known to a **KYC source** with coins marked **non-KYC** is said in the
  advice about it (below). Only when no advice names such a group does the summary carry its
  **Exposed** line.
- **Your balance by level** — a thin bar split into Exposed, Caution, Note and No notes, with
  each share. With **Hide amounts** on, the bar **counts coins** instead (*Your coins by level —
  counted, not weighed*), so it reveals nothing about amounts.

The tab reads top to bottom: the **summary**, then **what you can do**, then **who knows
what**, then the **evidence** behind it — the coins an observer could link and your wallets'
fingerprint — and last your Lightning node. **Each finding is said once**, in *What you can
do*; the evidence cards hold the facts (coins, the links between them, traits) and end with
**Advice: ↑ 1 · ↑ 5**, buttons that take you to those items.

**What you can do** — advice for your signing wallet (this app only watches), numbered, the most
serious first. Each item has its level, a title, a sentence, the coins it is about (each a
button that takes you to the coin's row below) or *Fingerprint: Savings* (to that wallet's card),
and **Why? · What you can do**:

| Advice | Level | When |
|---|---|---|
| **Never spend group A with group B** | Exposed | One side is tied to a KYC source — a coin marked KYC (or a wallet's default), or one spent in a deposit to a source, spent or not — the other only coins marked non-KYC. Coins linked to nothing else are listed together (*your unlinked KYC coin*, *2 unlinked non-KYC coins*). When the KYC side is linked to a named source, the item names it (*known to exchange-a*). Two non-KYC groups, or a group of unknown origin, never get this. |
| **Keep group C apart from your other coins** | Caution | A group of two coins or more that holds a coin known to a KYC source, or is linked to one, or an Exposed coin — when no *Never spend* already names it. When the source is named, the item names it. |
| **Keep each source's coins apart** | Caution | You hold two groups or more linked to named KYC sources, and a named source is linked to one group and not to another. One item lists the groups of each named source; unlinked coins are counted together (*2 unlinked coins*). |
| **Keep the dust frozen** | Caution | You hold tiny coins from someone else (possible dust, Settings → Privacy). |
| **Don't spend coinjoin change with mixed coins** | Caution | You hold both a coinjoin's change and mixed coinjoin outputs. |
| **Don't merge mixed coins together** | Caution | You hold two mixed coinjoin outputs or more. |
| **Your change is always the last output in Savings** | Caution | A wallet's change took the same place in every one of 5 spends or more. The fix is in the signing wallet: a setting that shuffles or sorts the outputs, or a wallet that does. |
| **Don't spend separated groups close together** | Caution when a group tied to a coin known to a KYC source and one of only non-KYC coins are among them, else Note | Two of your groups were spent within 6 blocks (about an hour) of each other. One line per pair (with its own level when the pairs differ): *Group A and group B were spent close in time: 2 blocks apart (the two transactions, each a link) — 3 times within 6 blocks.* The most serious and closest pairs come first: three are shown, the rest open with *Show N more pairs*. At most 200 pairs are listed; when there are more, a line gives the total. Timing alone can link groups that share no transaction — one person spending from two wallets in one sitting. A pair is a **Caution** when one group is tied to a coin known to a KYC source (marked KYC, a wallet's default, or spent in a deposit) and the other holds only non-KYC coins, a **Note** otherwise. Only confirmed spends count, and never a coinjoin. Let hours or days pass between spending from groups you keep apart. |
| **Coins at the same address are already linked — spending them together costs no extra privacy** | Note | Two coins or more, dust-noted coins left out, sit at one address. Dust coins stay frozen and get no same-address advice. |

When close-in-time analysis reaches its work limit, the tab warns that the pairs and counts shown
may be incomplete; the rest of the privacy report is still shown.

A group that links coins known to a **KYC source** with coins marked **non-KYC** opens the item
that names it with an **Exposed** sentence — whoever knows the KYC coin is yours can tie the
others to you as well — and says when one side is a coin you have already spent (*Group A links
non-KYC coins to a coin known to a KYC source and already spent.*). When the source is named,
the sentence names it (*…known to exchange-a…*). *Your change is always
the last output* says in how many spends. *Group A* in a piece of advice is a button: it takes
you to that group's card. The first five show; **Show N more** opens the rest. When there is
nothing to advise, the tab says so.

![Item 6 of What you can do, Caution "Don't spend separated groups close together": "Timing alone can link groups that share no transaction — here a group tied to a coin known to a KYC source and one of only non-KYC coins." and one line per pair — Caution: Group B and the coin at bc1q… 1 block apart, "an observer who knows the KYC coins are yours could tie the non-KYC ones to you too"; Note: Group A and the coin at bc1q… were spent close in time, 2 blocks apart (two transactions), 3 times within 6 blocks — with Why? · What you can do opened](../images/privacy-close-in-time.png)

**Who knows what** — the KYC sources your coins can be linked to, and how much of your balance
each of them can tie to you:

- **All sources together** is the first row, worded as the worst case: *If all your sources
  shared their data.* Each coin is counted once, even when several sources can link it.
- Then **one row per source**, the largest amount first (ties by name), *Source not named*
  (plain `#kyc` and a wallet's default without a name) included. Each row shows how many coins
  it is linked to, their amount, their share of your balance, and the dates of its first and
  last tagged withdrawal or deposit. A source known only through a wallet's default has no
  dates. When a coin is linked to more than one source, the rows add up to more than the total
  and a line says *A coin can be linked to more than one source.*
- **Show coins** opens [Coins](everyday-use.md#coins) filtered to *Linked to that source*
  (and clears the other Coins filters); *All sources together* opens the existing *Linked to
  KYC* filter. A source linked only to coins you have already spent keeps its row at the end,
  by name, marked *no coins left*, with its dates and no *Show coins*.
- With **Hide amounts** on, the section has no amounts or shares and sorts the rows by name, so
  the order gives nothing away; the counts, dates and *Show coins* stay. With no KYC origin at
  all in your labels or wallets' defaults, the section is one sentence on how to tag a coin or
  a payment you made (a deposit). Many sources fold behind **Show N more sources**.

**Evidence — coins an observer could link**

- Each **card is a group**: coins an observer could link to one owner. Groups are named
  **A, B, C…** by their **oldest coin** (the earliest block first, coins still pending last), so
  the letters stay the same from one visit to the next unless a new coin changes the order.
  Coins uses the same letters (*Group B · linked with 2 other coins*).
- Each **row** is a coin: a dot for its **origin** — **K** (KYC, blue), **N** (non-KYC, striped
  lilac), **?** (unknown, hatched); its label; its origin and short address; its amount with a
  thin bar comparing it to your largest coin; and its level as a chip (or *No notes*).
- **Between two coins, a line says why they are linked**: *spent together (3f2a…c901)*,
  *change of a payment (8be1…04d7)*, *spent into one coin (…)*, *coinjoin change (…)* or *same
  address*. When the link goes through coins you have since spent, the steps follow each other,
  kept short: steps in one transaction read as one (*spent together with its change (…)*), and
  steps of one kind in a row as one phrase (*coinjoin change through 4 coinjoins*, *change of 3
  payments*). A long way reads its first and last steps with *via 5 more transactions* between
  them. For example: *linked: spent into one coin (87dc…8e1f), then coinjoin change through 4
  coinjoins, then spent together with its change (b655…dc10)*. Each transaction named is a link
  to its details in [Activity](everyday-use.md#activity); **Show all N transactions** lists every one of them,
  each a link (**Hide the transactions** closes the list).
- A group holding a coin known to a **KYC source** and a coin of **non-KYC** origin carries a
  **KYC + non-KYC** tag (a group of non-KYC coins where one was spent in a deposit to a source
  carries it too); a group holding an Exposed coin has an
  amber border.
- A card lists only the coins you hold. When its KYC link comes from a coin you have already
  spent, it says so: *Linked to a coin known to a KYC source and already spent.* — on a KYC + non-KYC
  card, the advice item about the group says it instead.
- **Not linked** lists the coins for which this app found no link to another coin you hold:
  those with notes first (the most serious first), then the largest — five, then **Show N more
  coins**.
- **A long card** keeps its five most important coins (the most serious level first, then the
  largest) in their place in the chain; the coins between them, with the lines that link them,
  fold where they are into a row like *▸ 3 more coins · 0.00 120 000 BTC* that opens in place.
- **Click a coin** (or press Enter on it) to open its [notes](everyday-use.md#coin-privacy) right there, with
  **Why? · What you can do**, **View transaction** and **Show history** (its
  [history](#history-of-a-coin)); click again to close.

**Evidence — your wallets' fingerprint**

<a id="your-wallets-fingerprint"></a>

![Evidence — your wallets' fingerprint: the Savings card — 16 spends · Sep 2020; change last 15 of 15, Version 2 16 of 16, no locktime 16 of 16, Show 5 more traits, and "Advice: ↑ 7" (its change habit is said in What you can do); the Spending card — 1 spend · Sep 2020, its three traits: Version 2, no locktime, RBF on](../images/privacy-fingerprint.png)

A card per wallet that has spent: in its header, how many spends and the months they were made
in — e.g. *16 spends · Sep 2020 – Nov 2026*, one month when the first and last spend fall in
it, and the count alone while no spend is confirmed — then each [trait](everyday-use.md#a-spends-fingerprint)
counted over them — e.g. *RBF on 12 of 12 · locktime at the block height 12 of 12 · every input
final (RBF off) 2 of 14 · sorted (BIP69) 0 of 12 · short signatures 12 of 12 · change last 9 of
9 · whole-number fee rate 4 of 12* (the sequence style is counted per style; its *RBF on* share is the *RBF on* line).
When every spend whose rate is known paid the same whole number — at least 3 of them — the card
adds *the same whole number each time: N sat/vB*. **Oldest coins first N of M spends with 3+
inputs** counts the spends of three coins or more of that wallet where every coin chosen was
older than every coin of the wallet left unspent then (coins confirmed in the same block count
as equally old) — a habit of some wallet software, worth something only across several spends;
a spend where nothing was left out tells nothing and isn't counted. *Change last* counts the
spends with exactly one change of that wallet and a payment to someone else, by where the change
sits (first, last or in the middle). Up to six traits all show; with more, the traits a finding
below is about show first (at least three lines), and **Show N more traits** opens the others. Two findings concern a
card — the first is said in *What you can do* (the card points to it), the second on the card:

- **Caution — *Your change is always the last output*** (or the first, or a middle one): in
  every one of at least **5** spends with change. An observer who notices can pick out your
  change every time — and from then on, *an observer could tell which output is your change* is
  noted on those spends: every spend for the first or the last output, and for a middle one each
  spend with exactly three outputs (with more, the middle isn't one output to pick).
- **Note — *this wallet's spends are built differently*** from a date (and block): its spends
  were built one way, then another — as when the software that signs them changes. An observer
  could tell the two periods apart. One odd spend, or traits that change back and forth, don't
  count.

A card whose spends have no details yet says so: **Rescan from scratch** (Settings →
Data) fetches them. With **Hide amounts** on, the card shows the same counts and months; only the
fee rate it names is masked, like every fee rate.

**Your Lightning node**

<a id="your-lightning-node"></a>

With a [Lightning node](lightning.md#lightning) connected, a last section says what someone
watching the Lightning network or the chain could learn about the node itself — worked out from
what your node already tells this app with its read-only credential. Each finding has a line of
**what an observer sees**, and **Why? · What you can do**. Your node's addresses are only ever
shown by kind or count (onion, IPv4, IPv6, or addresses this app can't classify), never the
address itself.

![Your Lightning node: "Open channels: 2 public · 1 private · 0 Taproot."; Exposed — "Your node announces 1 IPv4 address to the Lightning network." with what an observer sees and Why? · What you can do opened; Caution — "Your node announces both an onion address and a clearnet one."; Caution — "2 invoices you issued carried route hints"; then What you can do: Exposed "Announce only your onion address", Caution "Prefer private or Taproot channels", Caution "Keep the change of a public channel's funding apart" with the coin](../images/privacy-lightning.png)

With a Core Lightning node the channel counts omit the Taproot count it does not report, and the
page says so:

![Your Lightning node with a Core Lightning node: "Open channels: 2 public · 1 private. Your node does not report whether its channels are Taproot."; the clearnet, hybrid and invoice-hint findings and their advice](../images/privacy-lightning-cln.png)

| Finding | Level | What it means | What you can do |
|---|---|---|---|
| **Your node announces an IPv4 / IPv6 address** | **Exposed** | Every address a node announces is public: anyone can look up where it runs. | Announce only your onion address (in LND: run with Tor, listen on this machine only, no `externalip` / `externalhosts`; in Core Lightning: no public `announce-addr`, listen on this machine only, `bind-addr` on the loopback address, `proxy` and `always-use-proxy=true`). |
| **Your node announces both an onion address and a clearnet one** | Caution | Whoever reaches the onion can tie it to the clearnet address: the onion no longer hides where the node runs. | Announce only the onion. |
| **Your node has a single open channel**, or **all of its channels are private** | Caution | Nothing else passes through your node, so your peer can tell every payment through it starts or ends with you. | Keep more than one channel open if you can. |
| **N invoices you issued carried route hints** | Caution | An invoice paid through a private channel names that channel (a route hint), and through it the transaction that funded it — to whoever is shown the invoice. | Share invoices only with the people paying them, or keep a public channel open for receiving. |
| **A public channel of your node was funded with coins you marked KYC** | Caution | The channel's announcement points at its funding: coins tied to your identity there tie your node to it. Channels that may have been public count too. | Fund channels with coins you marked non-KYC. |

A node that announces **only an onion address** is told so — that is the private setup, not a
finding. A node that announces an address this app can't classify (such as a host name, or an
old onion address) is told how many, and that a name can lead to where it runs; it is not told
that nothing stands out. Invoices stored before the app recorded route hints are counted as *not checked yet*;
**Rescan from scratch** (Settings → Data) fetches them again. With a Core Lightning node, the
report uses its closed-channel list too, and its stored invoices' route-hint counts. Core
Lightning does not say whether a channel is Taproot, so the Taproot count is left out and the
page says so; a close's classic-or-Taproot note comes from the chain. When a finding cannot be
checked (for example a read your rune does not allow), the page lists it under *Not checked*
with the reason instead of saying nothing was found; a finding from data already stored is
never also listed there. Advice appears only when a
finding or a coin's note makes it relevant: *Fund channels with non-KYC coins*, *Announce only
your onion address*, *Prefer private or Taproot channels*, *Don't fund a channel with coins from
separate groups* (a funding spent several of your coins together — that merge is also noted on
the transaction in Activity, *spent together to open a Lightning channel*) and *Keep the change
of a public channel's funding apart*. Without a node the section isn't shown.

**With Hide amounts on**, amounts and labels are masked and the value bars disappear; each coin
still shows its address and origin dot, and the summary bar counts coins. *Who knows what* shows
no amounts or shares and sorts its rows by name; its counts and dates stay.

![The same tab with Hide amounts on: amounts and labels masked (in the advice's coin buttons too), no value bars; Who knows what shows no amounts or shares and sorts its rows by name; each coin still shows its origin dot and short address, and the bar reads "Your coins by level (counted, not weighed — amounts are hidden)": Exposed 1 coin, Caution 4 coins, Note 1 coin, No notes 7 coins; the fingerprint cards unchanged — they show counts and months, not amounts](../images/privacy-tab-hidden.png)

The tab works its findings out when you open it, and again when your coins or labels change. If
they can't be worked out, it says why above the page.


### History of a coin

Where one coin came from, through your own transactions: each step is one of them, back
through every coin of yours that went into it, to where each came from outside. Open it with **Show history** in a coin's notes, on
[Coins](everyday-use.md#coin-privacy) or on a coin's row in the [Privacy](#privacy) tab. The tab you came from
stays highlighted, and **← Coins** (or **← Privacy**) takes you back. It works for any coin of
yours, held or already spent, and includes pending transactions.

When the history is wider than the page it **opens fitted**, so you see the whole tree at
once — each step reduced to its kind, date, title and level:

![The history of a mixed coin labelled "Mixed — Whirlpool", fitted to the page (about 60 %). The summary reads "This coin went through 10 transactions you know of in 5 branches. It lost privacy 4 times and gained it back once, in a coinjoin." with the legend of the dots (lost privacy, gained privacy, this coin). Above the steps, "Newest at the top · 5 branches, the largest coin on the left. Click a step to zoom in on it." and the zoom bar (−, the percentage, +, Fit the whole tree). The tree: This coin, the Whirlpool coinjoin, "Car deposit" (Spent together, Exposed), then four columns — Coin 1 of 4, the largest (Rent — December, New laptop, Kraken withdrawal #kyc, From outside (Kraken withdrawal)); Coin 2 of 4 (a non-KYC coin received, From outside); Coin 3 of 4, "Groceries", itself spent together from two coins and splitting again into Coin 3a (Sold my old bike #nokyc) and Coin 3b (Birthday gift); Coin 4 of 4 (Salary — November)](../images/coin-history-fit.png)

- **Summary**: the coin (label, amount, address, level), how many transactions it went through
  and in how many branches, how often a step cost it privacy (a Caution or Exposed note) and how
  often it gained privacy back, in a coinjoin.
- **Newest at the top, oldest at the bottom**, one straight line per branch. **This coin** is
  at the top (with its notes now, or *Spent*). A step that spent several coins of yours
  **forks**: a bar, then one column per coin, the **largest on the left** (two equal coins: the
  older first). Each column's first card says which coin it is — *Coin 2 of 4 · amount*, *the
  largest* on the first — and a coin that was itself made from several splits again (*Coin
  3a*, *Coin 3b*). The dot beside each step says what it did: **amber** it cost privacy,
  **teal** it gained privacy, **orange** this coin.
- **Columns have a fixed width**: three fit side by side; more scroll **sideways** inside the
  steps area, and its right edge fades while there is more to see.
- **Zoom**: **−** and **+** zoom out and in, **Fit the whole tree** shows it all. Below 75 % a
  step shows only its kind, date, title and **level** (the most serious note it added); click a
  step — or move to it with Tab and press Enter — to zoom back to 100 % with that step in the
  middle.
- **A step reached twice** — two of your coins that came from the same earlier transaction — is
  drawn once; in the other branch a small card says *Same step as in Coin 1: …*: click it to go
  to that step.

At 100 %, every step shows its details:

![The same history at 100 %: This coin (0.01 000 000 BTC, its Note); the Whirlpool coinjoin with "✓ Gained — Mixed, linked to nothing before"; "Car deposit", spent together — 4 of your coins, paid and change, an Exposed note (a coin you marked KYC and one you marked non-KYC spent together), a Caution note, and "Show 2 more notes"; then the columns, three in view and the rest to the right behind a fading edge: Rent — December and New laptop, each a payment whose change an observer could tell apart, then Kraken withdrawal #kyc received and From outside (Kraken withdrawal); the non-KYC coin received, From outside — nothing known before; Groceries, spent together, splitting into Coin 3a](../images/coin-history.png)

- **Each step** shows its kind (**Received** with the coin's origin, **Payment with change**,
  **Spent together**, **Consolidation**, **To yourself**, **Coinjoin**, such as *Whirlpool ·
  mixed · 5 equal outputs*; with a Lightning node, **Channel open** — the coin is the change of
  a channel's funding — and **From a channel**, with the peer), its date (or *Pending*) at the
  top right, its label or *Sent* / *Received*, the amounts (*paid … · change …*, *… received*),
  and a short link to the transaction in [Activity](everyday-use.md#activity).
- **Added**: the notes that step gave the coin, with their level: the same notes as a
  transaction's [Privacy notes](everyday-use.md#privacy-notes), the ones about the coin it made or about the
  whole spend (coins spent together, KYC and non-KYC spent together, change an observer can
  tell apart, a reused address, a peel chain). The two most serious are shown; **Show N more
  notes** lists the rest.
- **✓ Gained**: a coinjoin whose mixed output the coin is. It is linked to nothing before the
  mix, so the steps below it stay behind the mix. If you also hold that coinjoin's **change**, a
  Caution line says so, with **Show its history**.
- **Details** (a button; press it again to close) lists the coins in and out: which coins were
  *yours* (*the largest* first), the *payment*, and the *change → next step*. It also gives the
  fee and fee rate, and **View in Activity**.
- **Where a branch stops**, under its last step: *From outside — nothing known before* (with the
  sender's label when that step has one, such as *From outside (Kraken withdrawal)*). A coin
  that came out of a channel of your node stops at **From a Lightning channel**: what happened
  inside the channel isn't on the chain. A history shows **50** steps at most, all branches
  together; the newest steps of every branch come first, and a branch cut there ends with
  *Older steps not shown*.

  ![A coin back from a channel: This coin, then the step "From a channel" with the peer, the amount back from a channel of its capacity, and the end "From a Lightning channel"](../images/coin-history-channel.png)
- **On a phone** the coin's own line fits the screen; the branches scroll sideways.

![The same history at phone width: the coin, the coinjoin and Car deposit in one column the width of the screen, then the fork's columns starting below, the first in view and the others to the right](../images/coin-history-phone.png)

**With Hide amounts on**, every amount and label is masked — the branch tags too (the ends read
*From outside — nothing known before*); the steps, kinds, dates, notes and layout stay the same.

![The same history with Hide amounts on: amounts and labels masked, the tree unchanged](../images/coin-history-hidden.png)

The history is worked out when you open it, and again when your coins change, from your local
history, the pending transactions, and the stored answers of your own server about the addresses
you paid ([Settings → Privacy](settings.md#settings--privacy)). The history itself is not stored,
and opening it sends no request. A coin that isn't yours, or that your node hasn't seen yet, shows
a message instead.

---

<a id="10-what-stays-private--and-what-doesnt"></a>

## What stays private — and what doesn't

**What the app does for you**

| | |
|---|---|
| **Your own node only** | Every query goes to the Electrum server *you* configured. No explorer, price feed or other service is contacted. |
| **Over Tor, to an onion only** | Nobody watching your network sees which server you use or which addresses you look up, and nobody in between can alter the answers ([why](getting-started.md#connection)). |
| **Loopback only** | The dashboard listens on `127.0.0.1`; it refuses requests not addressed to `127.0.0.1`/`localhost` on its own port, which blocks malicious websites from reaching it through your browser. |
| **Only its own pages can act** | Unlock, save, rescan, lock… are accepted only from the dashboard's own pages. Pages forbid caching and embedding. |
| **A strict page policy** | The browser runs only the app's own script and style files — no inline code — so even a wallet name containing HTML couldn't run. Text is always shown as text. |
| **Self-contained pages** | No fonts, scripts, analytics or CDNs from the internet, and no outgoing links. The QR code is drawn locally. |
| **Quiet logs, quiet updates** | The terminal shows counts only. Live updates to the page carry only state (phase, block, pending sats per wallet, progress, last error). |
| **Encrypted at rest** | Settings are written only encrypted with your passphrase; the history and labels with a random key stored inside them. |
| **Labels stay here** | Never sent anywhere. An export is encrypted unless you choose plain text, and the page warns you then. |
| **Privacy notes stay here** | Worked out from your local history when you open a transaction, Coins or Privacy; never stored, never sent. The only questions they need — how the payments you made were spent next — go to your own server, about addresses it already sees ([Settings → Privacy](settings.md#settings--privacy)). |
| **A Lightning key that can only read** | The app keeps only a macaroon for its eight LND reads, or a rune for its seven Core Lightning reads; it refuses one that could spend, create invoices or read your on-chain addresses and coins (with LND it reads only the wallet's account keys, when you ask to watch it). It stays in the vault and never goes back to the page. Channels and balances live in memory only; payments and invoices are stored encrypted in `history.db`, without the secrets that prove a payment (preimages) or the payment requests. |

**What to be clear-eyed about**

- **Your Electrum server learns all your addresses.** That is exactly why it must be *yours*.
  While unlocked the app stays connected and subscribes to your addresses.
- **Your server also learns which payments of yours the app looks at again**: with *Check how
  the payments you made were spent next* on, it asks for the history of the addresses you paid.
  Your server already has those addresses in your own transactions; turn the box off if you'd
  rather it never sees them looked up.
- **Your Lightning node sees the app's reads** (about once a minute while unlocked) — it is
  yours, and they say nothing it doesn't already know.
- **While unlocked, your data is decrypted in memory** and visible to anyone using your browser
  on this computer. Lock when you're done.
- **The passphrase is the only lock** on the files. Choose a strong one.
