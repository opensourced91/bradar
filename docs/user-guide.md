# B-Radar — User guide

B-Radar is a **private, watch-only** viewer for your Bitcoin. You give it your wallets'
*descriptors* (public keys only). It shows your balances, coins and history, and gets them
from **your own node, over Tor**: no third-party service, no account, no cloud.

> [!NOTE]
> **It only watches.** It can't spend, sign or create transactions, and it never asks for a
> seed or a private key. If someone stole everything it stores, they still couldn't move
> your coins.

<a id="start-here"></a>

**Start here:** [What you need](#what-you-need) → [Install and run](#install-and-run) →
[Set up your vault](#set-up-your-vault) → [Unlock](#unlock) → [the tour](#the-top-bar).

<details>
<summary><b>Contents</b></summary>

- [What you need](#what-you-need)
- [Install and run](#install-and-run) · [Where your data lives](#where-your-data-lives) · [Choosing the port](#choosing-the-port)
- [Set up your vault](#set-up-your-vault)
- [Unlock](#unlock)
- [How the pieces fit together](#how-the-pieces-fit-together)
- The tour: [The top bar](#the-top-bar) · [Overview](#overview) · [Activity](#activity) ([Privacy notes](#privacy-notes)) · [Coins](#coins) ([Coin privacy](#coin-privacy)) · [Lightning](#lightning) ([Lightning payments](#lightning-payments)) · [Privacy](#privacy) ([History of a coin](#history-of-a-coin)) · [Receive](#receive) · [Labels](#labels) ([Origin](#origin-kyc-or-non-kyc))
- [Settings](#settings): [Wallets](#settings--wallets) · [Node](#settings--node) ([Connect your Lightning node](#connect-your-lightning-node)) · [Privacy](#settings--privacy) · [Security](#settings--security) · [Data](#settings--data) ([Labels](#labels-export-and-import) · [Rescan](#rescan-from-scratch))
- [Staying in sync](#staying-in-sync) · [The status pill](#the-status-pill)
- [Locking and auto-lock](#locking-and-auto-lock)
- [Backup and restore](#backup-and-restore)
- [What stays private — and what doesn't](#what-stays-private--and-what-doesnt)
- [Troubleshooting](#troubleshooting)

</details>

---

<a id="1-what-you-need"></a>

## What you need

You bring your own infrastructure — that is the point:

- [ ] **Your own Bitcoin full node** (mainnet).
- [ ] **An Electrum server indexing it** — e.g. Fulcrum.
- [ ] **That server as a Tor onion service** — a v3 `….onion` address and a port.
- [ ] **Tor running on this machine** — its SOCKS5 proxy. Either the Tor service (install
  `tor` from your package manager — Homebrew on macOS, `apt install tor` on Debian/Ubuntu — and
  start it: it listens on `127.0.0.1:9050`), or Tor Browser, whose proxy is `127.0.0.1:9150`
  while the browser is open.
- [ ] **macOS or Linux.** Other systems aren't supported.
- [ ] **Rust 1.89 or newer** — install it with [rustup](https://rustup.rs) — and **a C
  toolchain**: the build compiles the encrypted database engine (SQLCipher and OpenSSL) from
  source. On macOS run `xcode-select --install`; on Debian/Ubuntu install `build-essential`
  and `perl`.
- [ ] **This app's source code** — a copy of its repository (`git clone <the repository's
  address>`), or an archive of it unpacked into a folder.
- [ ] **Your wallets' output descriptors**, e.g. `wpkh([fingerprint/84h/0h/0h]xpub…/<0;1>/*)`.
  `<0;1>` means "receive and change chains", `/*` means "every index".
- [ ] *Optional:* **your own LND Lightning node**, its REST interface as a Tor onion service —
  to see your channels and payments next to your wallets ([Connect your Lightning node](#connect-your-lightning-node)).

Descriptors must be **public wildcard descriptors** of an address-bearing script: `pkh(…)`,
`wpkh(…)`, `sh(…)`, `wsh(…)` or `tr(…)` — legacy, native SegWit, nested SegWit, legacy
multisig, SegWit scripts and Taproot. A fixed address — with no `/*` path — can't be scanned
and isn't accepted. **Mainnet only**: every extended key in a descriptor and your LND node
must be mainnet. Raw public keys carry no network marker and are accepted.

<details>
<summary><b>Multisig: what is verified, and what you still check</b></summary>

The test suite derives these 2-of-3 descriptors and compares the addresses (receive chain,
indexes 0 to 4, public test keys) with what **Bitcoin Core v31.2.0** derives:
`wsh(sortedmulti(…))`, `wsh(multi(…))` in two key orders, `sh(wsh(sortedmulti(…)))` and
Taproot `tr(KEY, multi_a(…))`. Other shapes — legacy `sh(multi(…))`, other Taproot trees —
are accepted and derived the same way, but have no such reference.

The tests can't check **your** descriptor. A `multi` vs `sortedmulti` or key-order mix-up
derives valid-looking addresses nobody can spend, and the wallet silently shows zero. Worse,
`multi` and `sortedmulti` over the same keys agree at some indexes (in the test vectors, at 1
and 2). So compare **several** addresses with your coordinator (Sparrow, Specter…), not only
the first: see [Settings → Wallets](#settings--wallets) and [Receive](#receive).

</details>

---

<a id="2-build--run"></a>

## Install and run

In a terminal, from the app's folder (the one with `Cargo.toml` in it):

```sh
cargo run --release
```

The first build takes a while (it compiles an encrypted SQLite, SQLCipher). Later starts are
fast. When the server is up, the terminal prints:

```
Data directory: /Users/you/Library/Application Support/bradar
Dashboard: http://127.0.0.1:3000  (Ctrl-C to stop)
```

Open **http://127.0.0.1:3000** in your browser. Only this machine can reach it. Press
**Ctrl-C** to stop the app.

> [!TIP]
> Keep the terminal visible if you like: background sync prints short lines such as
> `live: caught up — …`, `live: 2 address(es) changed`, `live: offline — retrying in …`.
> Counts only — never names, addresses or amounts.

There is **no configuration file**. You enter every setting in the browser, and the app
stores it encrypted.

### Where your data lives

The app keeps its data in **one folder per user**, wherever you start it from. Two files are
its persistent data:

| File | What it holds |
|---|---|
| `vault.age` | Your settings and the key of `history.db`, encrypted with your passphrase |
| `history.db` | Your transaction history and your labels, encrypted with that random key |

| System | Data directory |
|---|---|
| macOS | `~/Library/Application Support/bradar` |
| Linux | `$XDG_DATA_HOME/bradar`, or `~/.local/share/bradar` if `XDG_DATA_HOME` isn't set |

The app creates the folder on first start, readable by your user only (`0700`; the files are
`0600`). If the folder was ever opened up to others, the app tightens it and prints a warning.
The folder also holds a `.lock` file (the single-instance lock; leave it in place). While the
app runs, SQLite's `history.db-*` sidecars can appear next to the database, and, for the moment
of a vault save, a `vault.age.tmp`. Don't treat these as separate backups: the
[backup checklist](#backup-and-restore) names the files to keep, and a full backup is the whole
folder copied with the app stopped.

If the folder from the app's earlier name (`btc_tracker`) is there and `bradar` isn't, the first
start renames it in place — your vault and history come along. If both exist, the app uses
`bradar`, leaves the old one untouched and says so in the terminal; a copy of the app still
running from the old folder stops the move.

To keep the data elsewhere (an encrypted volume, a test setup…), pass `--data-dir` — and pass
the same one every time. Without it the app looks in the default folder and, finding no vault
there, shows the Setup page.

```sh
cargo run --release -- --data-dir /path/to/folder
```

### Choosing the port

The dashboard listens on port **3000**. Pick another with `--port` (1 to 65535; `0` is
refused), e.g. when 3000 is taken or for a second setup next to your usual one:

```sh
cargo run --release -- --data-dir /path/to/test-folder --port 3999
```

Only the port changes: the app always listens on `127.0.0.1`. Open it with that port —
`http://localhost:3999` works too. Any other host name or port is refused (HTTP 403).

<details>
<summary><b>All command-line options</b> (<code>--help</code>)</summary>

```
usage: bradar [--data-dir <path>] [--port <n>]

  --data-dir <path>  keep vault.age and history.db in <path> instead of the default
                     per-user data directory
  --port <n>         serve the dashboard on http://127.0.0.1:<n> (1-65535, default 3000);
                     the address is always 127.0.0.1 (this machine only)
  -h, --help         show this help
```

Any other argument, a repeated option or a bad value is refused with this usage message.

</details>

<a id="updating-the-app"></a>

### Updating the app

An update can change how your data is stored. The new version converts it by itself, at its
first start or unlock — and that is **one-way**: don't go back to an older version with the
same data folder.

1. **Stop the app** (**Ctrl-C** in its terminal), then **copy the whole data folder**
   somewhere safe (see [Backup and restore](#backup-and-restore)).
2. **Make a labels export** (**Settings → Data → Export labels…**) — do it before step 1, while the
   app still runs, or start it once more for it.
3. **Get the new version**: in the app's folder, `git pull` (or unpack the new archive in its
   place).
4. **Start it as before**, with the same options: `cargo run --release` (plus your usual
   `--data-dir` and `--port`). The first start rebuilds the app, which takes a while.

If the new version refuses your data **before any migration starts**, it says why and what to
do and leaves the schema untouched. With no crash recovery needed, your files stay exactly as
they were. If a crash left a hot `history.db-journal`, SQLite may first roll back that
interrupted write. Migrations commit **one by one**, so after a migration problem don't assume
byte-identical files: run the new version again, or stop it and restore the whole pre-update
backup. The refusal messages are in [Troubleshooting](#setup-unlock-and-saving).

---

<a id="3-first-run--create-your-vault"></a>

## Set up your vault

With no vault yet, the browser shows **Set up your vault**.

![The Setup page: the ₿-RADAR logo and tagline over a radar, then Set up your vault, a wallet row with Name and Descriptor, the Connection fields (Tor proxy, Electrum port, Electrum onion address, Gap limit), the Vault passphrase field and the Create vault & unlock button](images/setup.png)

| Field | What to enter |
|---|---|
| **Name** | A name for the dashboard, e.g. *Savings*. Left empty, it becomes *Wallet 1*, *Wallet 2*, … |
| **Descriptor** | Paste it exactly as your wallet exports it; the `#checksum` is optional. **+ Add wallet** adds a row, **Remove** drops one. |
| **Tor proxy (on this machine)** | `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>`. Pre-filled with Tor's default `127.0.0.1:9050` (Tor Browser uses `127.0.0.1:9150`). |
| **Electrum port** | The port behind your onion address, from `1` to `65535`. Pre-filled with `50001`. |
| **Electrum onion address** | A **v3** onion: 56 letters and digits + `.onion`. No `http://`, no port. Case doesn't matter. |
| **Gap limit** | How many **consecutive unused** addresses the app looks past before it stops. Default **20**, range **1–1000**. Raise it only if your wallet left long runs of unused addresses. |
| **Vault passphrase** | **At least 12 characters.** A long phrase of several words is ideal. |

Click **Create vault & unlock**. It takes a second or two: checking a passphrase is slow on
purpose, which makes it hard to guess. Setup is all or nothing — if the history database can't
be created, the vault is removed again and you can retry.

> [!WARNING]
> **The passphrase is the only key, and there is no recovery.** If you forget it, you start
> over with a new vault and re-enter your descriptors. Your coins are never at risk — only this
> app's data.

The dashboard opens with **zero balances**: the history is still empty. The app builds it in
the background (over Tor the first time can take minutes); the [status pill](#the-status-pill)
shows the progress, and the page fills in by itself.

<details>
<summary><b>What the app checks before it saves</b></summary>

- Every descriptor must be a valid **public** descriptor with a **wildcard** path (`/*`): a
  single fixed address can't be scanned. Errors name the wallet, e.g. *wallet 2: not a valid
  public descriptor (…)* or *wallet 1: the descriptor needs a wildcard path like …/<0;1>/\**.
- Wallets must be **distinct**. The same descriptor twice (even written differently: `84h` vs
  `84'`, with or without `#checksum`) is refused with *wallet 1 ('A') and wallet 2 ('B') are
  the same wallet*; two descriptors sharing addresses (e.g. `…/<0;1>/*` and `…/0/*` of one key)
  with *… share addresses …*.
- The page itself asks for at least one wallet, a descriptor on every row, and a passphrase
  of 12+ characters (*Choose a passphrase of at least 12 characters.*).
- **Limits:** at most **50 wallets**; each descriptor at most **4,096 bytes**; the whole setup
  or settings-save request at most **256 KiB**. A larger one is refused and nothing is saved.
- **Safety limit:** a scan never walks past address index **100,000** on a chain. If that is
  ever reached, the catch-up stops with an error instead of showing a possibly incomplete
  balance.

</details>

<a id="connection"></a>

<details>
<summary><b>Why only a <code>.onion</code> address, and only a local proxy</b></summary>

The Electrum protocol is plain text; Tor provides the privacy **and** the protection. With an
onion address, Tor encrypts the traffic end to end into your server — nobody in between can
read or change it. A normal host or IP would also go through Tor, but the last hop leaves at an
**exit node** run by a stranger, who would see every address you ask about and could answer
with false balances. Old 16-character "v2" onions no longer work in Tor at all.

The proxy must be on this computer for a similar reason: the hop from the app to the proxy is
unencrypted, so a proxy elsewhere on your network would expose which server you use and
everything you ask it.

Setup and Settings refuse anything else, with *Electrum host must be a v3 onion address: …* or
*Tor proxy must be on this machine: …*. Unlock refuses a vault whose saved connection breaks
these rules (see [Troubleshooting](#setup-unlock-and-saving)), so the app never connects with
such a setting.

</details>

---

<a id="4-unlocking"></a>

## Unlock

The app always starts **locked**: decrypted settings live only in memory. Enter your
passphrase and click **Unlock**.

![The Unlock page: the ₿-RADAR logo centred on a glowing radar, the tagline "watch-only · your wallets · via your node · over Tor", a passphrase field and the Unlock button](images/unlock.png)

- A wrong passphrase shows **Wrong passphrase — try again.** Each attempt takes about two
  seconds on purpose, so nobody can try passphrases quickly.
- Only one passphrase check runs at a time. If another one is running (another tab, say),
  Unlock shows **Busy — another passphrase check is running (in another tab?). Try again in a
  moment.**
- **Right after unlocking, the app catches up by itself.** The dashboard opens at once from
  what is stored and redraws with what the catch-up adds. After the first time this takes
  seconds.

---

## How the pieces fit together

Everything except the Tor connection stays on your machine:

```mermaid
flowchart LR
  subgraph you["Your computer"]
    B["Browser<br/>(the dashboard)"] <-->|"127.0.0.1 only"| A["bradar"]
    A --- V[("vault.age<br/>settings + history key<br/>encrypted with your passphrase")]
    A --- H[("history.db<br/>history + labels<br/>encrypted with the key in the vault")]
    A -->|"plain Electrum,<br/>local hop only"| T["Tor proxy<br/>127.0.0.1:9050"]
  end
  T ==>|"Tor, end to end<br/>to a v3 .onion"| E["Your Electrum server"]
  E --- N["Your Bitcoin node"]
  T -.->|"optional: TLS to your LND's<br/>REST onion, eight reads"| L["Your Lightning node (LND)"]
```

The dashboard loads nothing from the internet and links to nothing outside the app. Your node
learns your addresses — which is why it must be **yours**. If you connect your Lightning node,
the app reads its channels and payments through the same Tor proxy, with a key that can only read.

---

<a id="5-reading-the-dashboard"></a>

## The top bar

The dashboard has five tabs: **Overview · Activity · Coins · Privacy · Lightning**. Each tab
has its own address (`…/#activity`, `…/#coins`, …), so **Back**/**Forward** work and you can
bookmark one. The bar on the right is the same on every tab:

| Control | What it does |
|---|---|
| **Status pill** | What the app is doing with your node: see [The status pill](#the-status-pill). |
| **Receive** (the orange button) | Opens [Receive](#receive): a fresh address to give to someone who pays you, with no balance on screen. |
| **BTC / sats** | Shows amounts in bitcoin or in satoshis (1 BTC = 100,000,000 sats). BTC amounts have 8 decimals, grouped: `0.01 234 567`. |
| **Eye** (*Hide amounts*) | Masks every amount for when someone can see your screen (below). The eye is crossed out while amounts are hidden; click again to show them. |
| **Gear** (*Settings*) | Opens [Settings](#settings): your wallets, your node, privacy, security and your data. |
| **Lock** | Ends your session: see [Locking and auto-lock](#locking-and-auto-lock). |

The radar behind **₿-RADAR** echoes the status pill: its sweep turns slowly (one turn every
8 seconds) while **Live**, faster (every 2.5 seconds) while connecting, catching up or working,
and stays where it is while offline, reconnecting to the app, paused or stopped. Reduced motion
stops the sweep.

Receive and Settings have their own addresses too (`…/#receive`, `…/#settings`). On a phone
the tabs sit in a strip under the bar: swipe it sideways to reach them all.

<img src="images/overview-phone.png" width="390" alt="The Overview at phone width: the brand, then the status pill, Receive, BTC / sats, the eye, the gear and Lock on two rows, the tabs in a strip under them, then the total balance">

Your unit and *Hide amounts* choices are remembered in this browser (local storage, this machine
only). If the browser refuses storage, e.g. in a private window, the page starts with BTC and
amounts shown.

**Colours and signs.** Money you **received** is green with a `+`. Money you **sent** has a `−`
in the normal text colour — red is only for errors. An arrow says the same for anyone who
doesn't see colours: ↙ received, ↗ sent, ⇄ to yourself or between your wallets.

---

## Overview

![The Overview tab: the total balance, a pending box with incoming and outgoing amounts, the balance chart, three wallet cards (Savings · Native SegWit, Spending · Taproot, Family vault · Multisig 2-of-3 · SegWit) and the five most recent transactions](images/overview.png)

**What you see**

- **Total balance** — the **confirmed** total of all your wallets. With a
  [Lightning node connected](#connect-your-lightning-node), it adds what you hold in your
  channels (what you can send), and a line under it splits the two:

  ![The total balance with, under it, the on-chain amount and the Lightning amount](images/overview-total-lightning.png)

- **Pending** — when transactions touching your wallets wait to be mined: how many, how much
  is **Incoming** and **Outgoing**, and a link to them in Activity.
- **Balance over time** — a step chart of your confirmed history. Hover to read a date and
  balance. Dates carry their year when the chart spans more than one year.
- **Wallets** — one card per wallet (up to four per row): its whole name with its
  [type](#wallet-types) under it, confirmed balance, **share of the total**, *N coins*, and
  *pending +…* or *pending −…* while a payment to or from it waits to be mined. Click a card for
  [Coins](#coins) showing that wallet's coins only.
- **Lightning** — with a node connected, a card: its name, its state (*Connected · block N*,
  *Offline — retrying in …*, …), what you **can send** and **can receive** (in sats), and how many
  channels. Click it, or **View Lightning**, for the
  [Lightning](#lightning) tab. Your Lightning payments are in *Recent activity* below and in
  [Activity](#activity).

  ![The Lightning card on Overview: the node's name, "Connected · block N", can send and can receive amounts with a bar, and the number of channels](images/overview-lightning.png)
- **Recent activity** — the first five rows of [Activity](#activity): your transactions and,
  with a Lightning node, your Lightning payments, pending ones first. Click a transaction to
  open it in Activity, a Lightning payment for Activity's Lightning payments; **View all
  activity** opens the full list.

**What you can do**

- Click the **eye** (*Hide amounts*) before you share your screen:

  ![The Overview with Hide amounts on: every amount, the pending amounts, the chart scale and the wallet balances are replaced by dots](images/overview-hidden.png)

  Every amount becomes `•••• ••• •••` — balances, fees, fee rates (`•••• ••• ••• sat/vB`) and
  the chart's scale and tooltip; the wallet shares and bars disappear; [labels](#labels) become
  `••••` and their editors close. Screen readers hear *amount hidden* / *label hidden*.
  Transactions, addresses, dates and types stay visible.

> [!NOTE]
> **When the app can't reach your node**, everything stays visible. Under the total a line says
> how fresh it is — *as of block N · last contact X ago* — and the pending box says *Pending
> transactions unavailable while offline.*
>
> ![The Overview while offline: the pill reads "Offline — retrying in a few seconds", the balance is still shown, and the pending box says "Pending transactions unavailable while offline."](images/overview-offline.png)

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
[Lightning node](#lightning) connected — your **Lightning payments**, in one list, newest first.
On top, the **pending** ones: transactions your node has in its mempool, and your invoices
nobody has paid yet.

![The Activity tab: Search labels, Wallet and Type filters; a Pending group with two replaceable transactions; then confirmed transactions under the September 2020 heading, each with label or type, date, fee, wallet, status and amount](images/activity.png)

**What you see**

- **Pending** first, under *Unconfirmed until mined — as reported by your node.* Each shows
  when the app **first saw** it, *replaceable* if its sender may still replace it, and *waiting
  on an unconfirmed parent* if it spends a coin that is itself pending. With a Lightning node,
  your **invoices waiting to be paid** are here too, with when each expires.
- **Confirmed** transactions and **Lightning payments**, newest first, under **month headings**
  (see [Lightning payments](#lightning-payments) for what their rows say).
- **Each row:** direction arrow · its **label** (the type then moves to the second line) or its
  **type** · date, plus **fee** and **fee rate** when you paid them · wallet(s) · status
  (*Confirmed*, or *1–5 confirmations* while Live) · **amount**.
- **Your Lightning channels' transactions** (with a [Lightning node](#lightning) connected) read
  as what they did instead of *Sent* / *Received*: **Channel open** (your node funded a
  channel), **Channel close**, and **Channel close · swept** (the coins of a closed channel
  taken back into your node's wallet), with the peer's name (or shortened key) and the
  channel's capacity. The amount is still what moved for your wallets. The **Type** filter keeps
  its words: a channel open counts as *Sent*, a close or a sweep as *Received*. The details add
  the **channel point** (the funding output). Pending ones are tagged too.

  With a Lightning node, your **Lightning payments** sit in the same list, by time — the
  *Lightning* column says where each one moved:

  ![Activity with All chosen: Pending holds an invoice waiting to be paid; November 2026 holds the Lightning payments (sent in flight, received by keysend, to yourself, sent with their fees, received); September 2020 the on-chain transactions — Channel close · swept, Channel close, Channel open — each with its wallet, confirmations and amount](images/activity-all.png)

  ![Activity with channel transactions: "Channel close · swept" and "Channel close" received, "Channel open" sent, each with the peer and the capacity](images/activity-channels.png)

**What you can do**

- **Filter** with **Search labels**, **Wallet** (*All wallets* or one) and **Type** (*All*,
  *Received*, *Sent*, *Internal*). A search says how many match, e.g. *3 transactions match
  “rent”*.
- **All · On-chain · Lightning** (shown with a Lightning node) chooses what is listed. The
  address bar keeps it (`#activity?source=lightning`), so a bookmark or the Lightning tab's
  *Payments and invoices → Activity* opens the list that way. For Lightning payments, **Type** reads
  *Received*, *Sent* and *Internal* = to yourself. Lightning payments belong to your node, not
  to a wallet: with a **Wallet** chosen, only its on-chain transactions show; **Search labels**
  looks at your labels, so Lightning payments aren't searched either (the list says so).
- **Load older activity** fetches the next fifty — on-chain and Lightning together, in order.
- **Click a row** (or focus it and press Enter/Space) to open its details:

  ![An expanded transaction "Rent — November": its label with Edit label, the transaction ID with Copy transaction ID, fee, size, rate and block, then the input (yours, Spending 0/0, No label · Add label), the external output, and Privacy with one Note: "This spend shows: Version 2 · no locktime · RBF on — an observer could narrow down which wallet software you use."](images/activity-details.png)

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

  ![The details of an exchange's payout received in Savings: four external inputs; Outputs · 22 — the first output (yours, Savings 0/21, marked #1, No label · Add label), then the row "19 more outputs · #2–#20 · not yours · 0.01 233 000 BTC", the largest output (#21) and the last one; then Privacy with its Note "This payment came in a transaction with 22 outputs to 2 address types…" pointing at output #1](images/activity-long-tx.png)

  ![The details of a consolidation in Savings: Inputs · 9 — the row "8 more inputs · #1–#8 · yours · 0.00 462 000 BTC", then the largest input (#9, yours); one output, yours and change; Privacy: Caution "9 of your coins are merged into one" pointing at every input, and a Note on the spend's fingerprint](images/activity-consolidation.png)

### Privacy notes

Every transaction's details end with a **Privacy** section: what anyone reading the blockchain
— a chain-analysis company, a payer, a payee — could learn from this transaction, and what to
do about it next time.

![The details of "Laptop from Anna": two inputs of 0.003 and 0.002 BTC from the same Savings address, marked #1 and #2; outputs of 0.004 BTC (external) and 0.00 099 000 BTC (change, marked #2); then Privacy — Exposed: "This address received 2 times — an observer can link all those payments to the same owner", with its Why? · What you can do opened; Caution: "2 of your coins are spent together…"; Caution: "An observer could tell which output is your change (0.00 099 000 BTC), because the payment is a round amount while the change isn't and it is smaller than every coin spent…"; Note: "This spend shows: Version 2 · no locktime · RBF on · inputs sorted · outputs not sorted — an observer could narrow down which wallet software you use."](images/activity-privacy.png)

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
| **An observer could tell which output is your change** | Caution | The usual tricks — a round payment amount, a change smaller than every coin spent (to pay that little, a wallet wouldn't have added a coin it didn't need), the same script type as your coins, a reused address, the place where this wallet always puts its change (see [your wallets' fingerprint](#your-wallets-fingerprint)), or [how your change was spent next](#change-found-by-its-next-spend) — point at your change, and they would be right. | Avoid round amounts when you can; keep your coins and the payee of the same type; let coin control pick coins that fit. |
| **A tiny coin arrived from someone else** | Caution | A coin below your dust threshold (1,000 sats unless you [change it](#settings--privacy)) from someone else: possibly a *dusting attack*, to see which coins you spend it with. | Freeze it in your signing wallet and never spend it with your other coins. |
| **Your coin is one of N identical outputs of a coinjoin** | Note | A Whirlpool, WabiSabi or other coinjoin (equal outputs from many people): an observer can't tell which is yours. Equal outputs alone aren't enough: a transaction that reuses an address, carries a data (`OP_RETURN`) output, has more than five times as many outputs as inputs (or the reverse), or pays mostly different amounts looks like a batch of payments, not a coinjoin. | Keep mixed coins apart from unmixed ones. |
| **This payment came in a transaction with N outputs to N address types — it looks like a payout from an exchange or a service** | Note | Someone paid you in a transaction with more than 20 outputs of two or more address types: the shape of a batched payout. Whoever sent it keeps a record of whom it paid. | If it came from a service that knows who you are, mark it KYC — the opened coin offers **Set origin: KYC** (see [Coin privacy](#coin-privacy)). |
| **This coinjoin change isn't mixed** | Caution | The leftover of a coinjoin is unique, so it stays linked to the coins you put in. | Don't spend it with your mixed coins: spend it alone, or mix it again. |
| **N coins you marked KYC and N you marked non-KYC are spent together** | Exposed | Coins whose [origin](#origin-kyc-or-non-kyc) you marked KYC and non-KYC are inputs of one transaction: whoever knows the KYC coins are yours (the exchange, anyone it shares records with) can now tie the others to you too. | Keep KYC and non-KYC coins apart — separate wallets, or never selected together in coin control. |
| **These coins are spent from a multisig / nested SegWit wallet** | Note | Few wallets use that script type, so these spends stand out. | Nothing now; for a new wallet, a common type (Native SegWit, Taproot) blends in best. |
| **This spend shows: Version 2 · locktime at the block height · RBF on · …** | Note | Your spend's **fingerprint**: how your wallet software built it (below). An observer could narrow down which wallet software you use, and follow your spends by it. | Nothing for this spend; a widely used wallet with its default settings blends in best. |

#### Change found by its next spend

An observer can look at what happened **after** your spend: each output that was spent later,
by a transaction built with the same settings as yours (version, RBF, locktime, SegWit), from
an address type your wallet uses, with nothing else spent alongside — and, if your wallet always
puts its change in one place, sitting there. When **exactly one** output fits, they take it for
your change. The app gives the reason *its next spend was built like this one while the payment's wasn't*
only when that one output really is your change.

![The details of "Coffee beans", a payment from Savings: one input (change, 1/9), outputs of 0.00 005 000 BTC (external) and 0.00 007 920 BTC (change, 1/10, marked #2); Privacy — Caution: "An observer could tell which output is your change (0.00 007 920 BTC), because it sits where this wallet always puts its change and its next spend was built like this one while the payment's wasn't (or the payment hasn't been spent). output #2"; then the spend's Note with its traits](images/activity-next-spend.png)

- Your change's next spend is in your own history. Whether the payment was spent, and how, is
  asked of your own server ([Settings → Privacy](#settings--privacy)) — a few at a time, in the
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
([Settings → Data → Rescan from scratch](#rescan-from-scratch)) to fetch the missing details.

> [!NOTE]
> **These are heuristics, worked out on this device.** They are the rules of thumb chain
> analysis uses, applied to your own history: they can miss things, and an observer may know
> more (an exchange knows who you are). The notes are computed when you open a transaction,
> from your local history only — no request goes anywhere and nothing is stored. Because the
> app knows which output really is your change, it only says *an observer could tell* when the
> observer's guess would be right.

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
  parent is dropped, so is it. Past **25** unconfirmed ancestors the app stops resolving the
  coins it spends: those inputs read *Unknown while pending* and the fee isn't shown.
- **Replaceable:** a *replace-by-fee* transaction can be replaced by its sender with one paying
  more. The old one leaves the list and the replacement appears as a new transaction. A
  transaction can also simply be evicted from the mempool and leave the list.
- **Pending transactions unavailable while offline.** The pending list lives only in memory
  (never in your history file), and is known only while the pill says **Live**. While offline
  (or while sync is stopped) the list says so instead of pretending nothing is pending; while
  the app is still connecting or catching up it says *Checking pending transactions…*.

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

![The Coins tab: Search labels, Wallet, Sort by and Privacy filters, and a table of coins — amount, label (own or "from transaction" / "from address"), wallet, age, status (Confirmed, Change, Spending, Pending), Privacy (a Note or Caution chip, or No notes) and a chevron at the end of each row; no links in the rows](images/coins.png)

**What you see**

| Column | Meaning |
|---|---|
| **Amount (BTC)** / **(sats)** | The coin's value, all 8 decimals in BTC. |
| **Label** | Its own [label](#labels), else its address's (*from address*), else its transaction's (*from transaction*). |
| **Wallet** | Which wallet holds it. |
| **Age** | How long ago its block was mined, e.g. `14 days`, `5 months`; `—` while unconfirmed. |
| **Status** | **Confirmed** (plus **Change** for a change coin: on the wallet's change chain **and** made by a payment of yours — a coin someone else sent to one of your change addresses isn't change) · **Pending** — incoming, still in the mempool, counted in the pending amount · **Spending** — a confirmed coin a pending transaction spends, still in your confirmed balance until that is mined. |
| **Privacy** | The most serious of the coin's [privacy notes](#coin-privacy) — **Note**, **Caution** or **Exposed** — or *No notes*. |
| *(last column)* | A chevron: the button that opens the coin. |

**Open a coin** by clicking its row (or tab to its chevron and press Enter or Space); click
again to close it. One coin is open at a time. It shows:

- **Address** (whole), **Path** (`chain/index` — chain `0` = receive, `1` = change), **Origin**
  (see [Coin privacy](#coin-privacy)) and **Received** (the date and, while Live, the block —
  *Not confirmed yet* for a pending coin);
- its group, *Group B · linked with N other coins* (see below);
- its [privacy notes](#coin-privacy), the three most serious first (**Show N more notes** opens
  the others), or *No notes*;
- **Add label** (**Edit label** once the coin has its own label — an inherited one doesn't
  count), which labels the coin right in the table · **View transaction**, the transaction that
  created it in Activity · **Show history**, the coin's [history](#history-of-a-coin).

The first **25 coins** in the chosen order show; **Show N more coins** lists the others right
there (**Show fewer coins** folds them again).

**What you can do:** search by label, filter by wallet, sort by **Value (largest first)**
or **Age (oldest first)**, and filter by **Privacy** (below). If a search can't run, the error
shows above the table (*Couldn't search your coins: …*) — never a misleading *No coins match*.

### Coin privacy

What someone reading the blockchain could learn about **each coin you still hold**, worked out
on this device from your whole history — the same kind of notes as a transaction's
[Privacy notes](#privacy-notes), seen from the coin.

![Coins filtered to "Linked to KYC": a 0.00 347 000 change coin marked Caution, and a 0.00 060 000 coin labelled "Meetup again #nokyc" marked Exposed and opened: on the left its whole address, Path 0/14 · receive, Origin non-KYC, Received with its date and block, Linked "Group A · linked with 1 other coin"; on the right Exposed — "This address received 2 times…" with its Why? · What you can do opened, and Exposed — "This coin, marked non-KYC, is linked to 1 coin you marked KYC — an observer who knows those are yours can tie this one to you too."; under them Edit label, View transaction and Show history; below, a 0.00 001 500 coin of the Spending wallet with No notes](images/coins-privacy.png)

- **Open a coin** (above) to see its notes, each with **Why? · What you can do**.
- A coin carries the notes of the transaction that created it **that are about that coin**:
  its address was reused, it is dust, it looks like an exchange's payout, it is change an
  observer can tell apart, it is coinjoin change or one of a coinjoin's mixed outputs. Two more
  are only seen per coin:

| Note | Level | What it means | What you can do |
|---|---|---|---|
| **An observer can follow N of your payments in a row up to this coin** | Caution | A *peel chain*: three or more payments where each one's change could be told apart and was spent by the next, each built the same way as the one before (the same version, kind of locktime and sequence numbers — a payment built differently is probably someone else's, so the chain stops there; one whose change goes back to the address it spent from doesn't continue it either). Following it shows what you hold and whom you pay. When every one of the payments paid a whole-number fee rate, the note says so: an observer could read that as software paying automatically. | Avoid round payment amounts, keep your coins and the payee of the same script type, and now and then pay from a coin that isn't this chain's change. |
| **This coin is linked to N coins you marked KYC** | **Exposed** when you marked this coin non-KYC · Caution when its origin is unknown | Coins linked to it (see below) include coins you marked KYC: whoever knows those are yours could put your name on this one too. A coin you marked KYC itself gets no such note. | Don't spend it with coins you want to keep apart from your identity. If it came from a KYC source anyway, mark it KYC. |

With a [Lightning node](#lightning) connected, two more notes can appear on coins that went into
or came out of its channels:

| Note | Level | What it means | What you can do |
|---|---|---|---|
| **This coin is the change of opening your Lightning channel with … , a public channel** — or **came out of** such a channel | Caution | A public channel is announced to the whole Lightning network, naming its funding transaction and your node: an observer can tie this coin to your node. A channel that closed before the app could tell whether it was public reads *which may have been public* — it is never assumed private. A private channel's coins get no such note. | Keep the coin apart from your other coins; for channels you only use to pay, private channels don't show up in the network's list. |
| **This coin came out of the close of a Lightning channel with …** | Note | The channel was a classic one: its two-key (2-of-2) script appears on the chain when it closes, so an observer can tell the coin came from a Lightning channel. A Taproot channel closed together looks like an ordinary payment. | Nothing for this coin; Taproot channels leave no such mark. |

![An opened coin on Coins (Path 1/8 · change, Origin Unknown, not linked): Caution — the change of a payment an observer could tell apart; Caution — "This coin is the change of opening your Lightning channel with peer-alpha, a public channel — its announcement shows the channel's funding transaction and your node, so an observer can tie this coin to your node.", with its Why? · What you can do opened; then Add label, View transaction, Show history](images/coins-lightning.png)

A coin's [history](#history-of-a-coin) shows these notes on the step that added them.

**Set origin: KYC.** A coin that looks like an exchange's payout, and whose origin is still
unknown, offers **Set origin: KYC** next to its origin when you open it. It opens the label editor of the coin's
**transaction** in Activity with Origin already set to KYC — the `#kyc` tag added to the label
text. Nothing is saved until you press **Save label**; **Cancel** (or Escape) leaves everything
as it was, and like any label you can change or remove it later. It isn't offered once the coin
has an origin (from a tag or its wallet's default), nor while **Hide amounts** is on.

![An opened coin on Coins: Origin "Unknown" with the button "Set origin: KYC" and "Opens its transaction's label, ready to save.", Received, Not linked with your other coins; Note — "This payment came in a transaction with 22 outputs to 2 address types — it looks like a payout from an exchange or a service, which would know it paid you.", Why? · What you can do opened; then Add label, View transaction, Show history](images/coins-payout.png)

![The transaction opened in Activity by Set origin: KYC: its label editor with "#kyc" in the field, Origin set to KYC, Save label and Cancel](images/activity-set-origin.png)

- **Group B · linked with N other coins** lists how many of your **other coins still unspent**
  an observer could tie to this one, and the letter of their group — the same letter as on the
  [Privacy](#privacy) tab. Click it to show **only that group** — the filter shows above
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
  you marked KYC and every coin linked to one) · **Looks like an exchange payout**. It combines with the search and the wallet
  filter.
- The notes are worked out when you open Coins — and again when your coins or labels change —
  from your local history and the pending transactions; nothing is stored and no request goes
  anywhere. If they can't be worked out, the error shows above the table and the coins are still
  listed. With **Hide amounts** on, amounts inside the notes are masked.

---

## Lightning

Your own Lightning node, **read-only**: its channels and balances, and your
[payments and invoices](#lightning-payments), fetched over Tor about once a minute while the app
is unlocked. The channels and balances are kept in memory only — the tab shows what your node
said last; your payments, invoices and channel transactions are stored in the encrypted
`history.db`, so [Activity](#activity) lists them without asking your node each time. To connect
one, see [Connect your Lightning node](#connect-your-lightning-node).

![The Lightning tab: "Connected · block N · last contact a few seconds ago"; the node's card (name, key, version, network, active/inactive/pending channels, synced); Balance with Can send and Can receive in sats, a bar and the line "Payments and invoices → Activity"; three channels — the inactive one first, then by capacity — each with its peer, its capacity, a bar and Can send / Can receive (one private); Opening and closing with an opening channel and a force-closing one; Closed channels](images/lightning.png)

**What you see**

- **The state** at the top:

  | State | Meaning |
  |---|---|
  | **Connected · block N** | Your node answered and is in sync with the chain. *last contact …* says when. |
  | **Syncing with the chain · block N** | Your node answered but is still catching up with the chain: its balances may be behind. |
  | **Offline — retrying in …** | No answer (Tor, the node, the onion): the app retries by itself, sooner first, then every few minutes. The last data stays shown, with the reason. |
  | **Macaroon refused** | Your node didn't accept the macaroon (e.g. it was deleted on the node), or it isn't one the app keeps. The text says why and how to bake a new one. |
  | **No Lightning node connected** | Nothing to show yet: **Open Settings → Node**. |

- **Your node** — its name (alias), key, version, network, how many channels are active,
  inactive and pending, and whether it is synced with the chain and the network graph; then
  *N privacy findings · see Privacy*, a link to [Your Lightning node](#your-lightning-node).
- **Balance** — **Can send** (outbound: your side of all your channels) and **Can receive**
  (inbound: the other side), with a bar showing the split; channels still opening and payments
  in flight are listed under it when there are any. Under it, *Payments and invoices →
  Activity* leads to your payments and invoices in Activity; while the app copies your history
  the first time, it says how far it is.
- **Channels** — one row per open channel: the peer's name (or its shortened key), *private*
  or *inactive* when so, the capacity, and a bar of your side (orange) against theirs. Inactive
  channels come first, then the largest; beyond five, **Show N more channels** lists the rest.
- **Opening and closing** — channels being opened or closed: what is yours, what is on its way
  back on-chain, and for a force-close how many blocks until you can sweep it.
- **Closed channels** — click to open: how each one was closed (*Closed together*,
  *Force-closed by you* / *by the peer*, …), at which block, and what came back to you.

**Lightning amounts are in sats**, here and on Overview's Lightning card, whatever the BTC /
sats switch says — Lightning works in sats (and fractions of a sat). Only
[Activity](#activity) follows the switch for Lightning, so its amount column has one unit.

**Hide amounts** masks every Lightning amount, on this tab and on Overview, and hides the bars (they show how your funds are split):

![The Lightning tab with Hide amounts on: every amount, fee and memo is dots and the bars are gone; peers, states and counts stay](images/lightning-hidden.png)

> [!NOTE]
> A macaroon may allow fewer than the eight reads (see [below](#connect-your-lightning-node)):
> a section whose read isn't allowed says *Your macaroon doesn't allow …, so this isn't shown.*

<a id="lightning-payments"></a>

### Lightning payments

What your node sent and received is listed in [Activity](#activity), with your on-chain
transactions — **Lightning** in the filter shows them alone. The Lightning tab's Balance links
there (*Payments and invoices → Activity*).

![Activity with Lightning chosen in All · On-chain · Lightning: Pending, an invoice "Invoice 43 — design work" waiting to be paid, with when it expires; "1 failed Lightning payment · hide"; then November 2026: a payment sent, In flight; a keysend payment received; a payment to yourself with its memo and its fee in sats; payments sent to a shortened node key and to peer-alpha, each with its fee; a received invoice "Coffee beans — November"; a failed payment, muted and unsigned — every amount in BTC, a fraction of a sat as one more group (−0.00 120 500 250 BTC)](images/activity-lightning.png)

- **Received** (green, `+`) — an invoice of yours that was paid: its description (the *memo*
  you gave it), or **Keysend** when someone paid without an invoice.
- **Sent** (`−`) — a payment you made: the amount the payee got, the **fee** you paid for the
  route under it, and the node it went to — your channel peer's name when it is one, else its
  shortened key. A payment still on its way says **In flight** until it succeeds or fails.
- **To yourself** — a payment from your node to one of your own invoices (for example to move
  funds between your channels): one row, with your invoice's memo; only the fee is a cost.
- **Amounts follow the BTC / sats switch**, like every amount in Activity (the Lightning tab
  itself is always in sats): a payment with a
  fraction of a sat shows it as three more decimals — `0.00 001 234 567 BTC`, `1,234.567 sats`.
  Fees stay in sats.
- **Failed payments are hidden.** *N failed Lightning payments · show* lists them (muted, no
  sign: no money moved); **hide** hides them again.
- **Waiting to be paid** — your invoices nobody has paid yet, in the **Pending** group, with
  when each expires. An invoice your node has discarded after cancellation leaves this group.
- **Hide amounts** masks every amount and fee, and the memos too (like your labels).

**What isn't shown**

- **Labels** — Lightning payments can't be labelled.
- **Routing income** — fees your node earns forwarding other people's payments.
- **What you paid for**, for a payment you sent: the description is in the payee's invoice,
  which the app doesn't read; it shows the node the payment went to instead.

**The first time** the app copies your whole history, a page at a time:
*Loading your history from your node… N payments and M invoices so far* — with many payments
over Tor it can take a few minutes. Locking pauses it; at the next unlock it resumes from the
progress stored in `history.db`. Then new and still-open ones are read. The latest canceled
invoice is checked too, so a payment to a different invoice that reuses
its number is included. The newest 100,000 payments and 100,000 invoices are kept; beyond that the
Lightning tab says older ones aren't shown.

**A macaroon for the channel reads only** (the first five calls, without `ListPayments` and
`ListInvoices`) keeps working for the channels and balances; Activity then says
*Your macaroon doesn't allow ListPayments and ListInvoices* and shows the command. To see your
payments, bake a new macaroon with the eight calls
([Connect your Lightning node](#connect-your-lightning-node)), then in Settings → Node (Lightning →
**Change**) add it (file or hex), **Save Lightning node** and confirm with your passphrase — the
address and certificate stay as they are.

---

## Privacy

Your coins as someone reading the blockchain could see them: **which of them an observer could
link to one owner, why, and what to avoid when you spend them**. Worked out on this device from
your history and the origins in your labels and wallets, plus your own server's answers about
how the payments you made were spent next (see [Settings → Privacy](#settings--privacy)). There is no score: like everywhere else, findings are **Note**, **Caution** or
**Exposed**, in amber.

![The Privacy tab, top to bottom. Summary: "1 of your 13 coins is Exposed and 4 need caution. 1 has a note; the other 7 have none. Your coins form 1 group an observer could link. 11 coins aren't linked to any other." and the balance-by-level bar (Exposed <1%, Caution 3%, Note 6%, No notes 91%). Then What you can do, numbered: 1 Exposed "Never spend group A with your unlinked non-KYC coin", saying only "Group A links coins you marked non-KYC to a coin you marked KYC and already spent. An observer who knows a KYC coin is yours can tie the others to you as well.", with the coin "Invoice 42 — design work #nokyc" as a button and its Why? · What you can do opened; 2 Exposed "Never spend your unlinked KYC coin with your unlinked non-KYC coin" with its two coins; 3 Caution "Keep the dust frozen"; 4 Caution "Your change is always the last output in Savings" — "In all 5 of this wallet's spends with change" — with "Fingerprint: Savings"; 5 Note "Don't spend separated groups close together" with its pair: Group A and the coin at bc1q… spent 2 blocks apart, 3 times within 6 blocks. Then Evidence — coins an observer could link: the Group A card (a change coin and "Meetup again #nokyc", tagged KYC + non-KYC, the line "linked: change of 2 payments, then spent together with its change (7249…551a)", Show all 3 transactions, and "Advice: ↑ 1 · ↑ 5") and the Not linked card (five of its eleven coins, Show 6 more coins, "Advice: ↑ 1 · ↑ 2 · ↑ 3 · ↑ 5"); each coin's dot carries only its origin letter, its level a chip. Last, Evidence — your wallets' fingerprint: Savings (its spends span Sep 2020; its six traits: change last 5 of 5, Version 2, no locktime, every input final, RBF on, sorted (BIP69); Advice: ↑ 4) and Spending (one spend, Sep 2020; its three traits)](images/privacy-tab.png)

**Summary**

- How many of your coins are **Exposed**, how many need **caution**, how many have a note and how
  many have none.
- How many **groups** an observer could link, and how many coins aren't linked to any other.
- A group that links coins you marked **KYC** with coins you marked **non-KYC** is said in the
  advice about it (below). Only when no advice names such a group does the summary carry its
  **Exposed** line.
- **Your balance by level** — a thin bar split into Exposed, Caution, Note and No notes, with
  each share. With **Hide amounts** on, the bar **counts coins** instead (*Your coins by level —
  counted, not weighed*), so it reveals nothing about amounts.

The tab reads top to bottom: the **summary**, then **what you can do**, then the **evidence**
behind it — the coins an observer could link and your wallets' fingerprint — and last your
Lightning node. **Each finding is said once**, in *What you can do*; the evidence cards hold the
facts (coins, the links between them, traits) and end with **Advice: ↑ 1 · ↑ 5**, buttons that
take you to those items.

**What you can do** — advice for your signing wallet (this app only watches), numbered, the most
serious first. Each item has its level, a title, a sentence, the coins it is about (each a
button that takes you to the coin's row below) or *Fingerprint: Savings* (to that wallet's card),
and **Why? · What you can do**:

| Advice | Level | When |
|---|---|---|
| **Never spend group A with group B** | Exposed | One side holds a coin you marked KYC (or is linked to one), the other only coins you marked non-KYC. Coins linked to nothing else are listed together (*your unlinked KYC coin*, *2 unlinked non-KYC coins*). Two non-KYC groups, or a group of unknown origin, never get this. |
| **Keep group C apart from your other coins** | Caution | A group of two coins or more that holds a KYC coin or an Exposed coin — when no *Never spend* already names it. |
| **Keep the dust frozen** | Caution | You hold tiny coins from someone else (possible dust, Settings → Privacy). |
| **Don't spend coinjoin change with mixed coins** | Caution | You hold both a coinjoin's change and mixed coinjoin outputs. |
| **Don't merge mixed coins together** | Caution | You hold two mixed coinjoin outputs or more. |
| **Your change is always the last output in Savings** | Caution | A wallet's change took the same place in every one of 5 spends or more. The fix is in the signing wallet: a setting that shuffles or sorts the outputs, or a wallet that does. |
| **Don't spend separated groups close together** | Caution when a group tied to a KYC coin and one of only non-KYC coins are among them, else Note | Two of your groups were spent within 6 blocks (about an hour) of each other. One line per pair (with its own level when the pairs differ): *Group A and group B were spent close in time: 2 blocks apart (the two transactions, each a link) — 3 times within 6 blocks.* Timing alone can link groups that share no transaction — one person spending from two wallets in one sitting. A pair is a **Caution** when one group is tied to a coin you marked KYC (or a wallet's default) and the other holds only non-KYC coins, a **Note** otherwise. Only confirmed spends count, and never a coinjoin. Let hours or days pass between spending from groups you keep apart. |
| **Coins at the same address are already linked — spending them together costs no extra privacy** | Note | Two coins or more sit at one address. |

When close-in-time analysis reaches its work limit, the tab warns that the pairs and counts shown
may be incomplete; the rest of the privacy report is still shown.

A group that links coins you marked **KYC** with coins you marked **non-KYC** opens the item
that names it with an **Exposed** sentence — whoever knows the KYC coin is yours can tie the
others to you as well — and says when one side is a coin you have already spent (*Group A links
coins you marked non-KYC to a coin you marked KYC and already spent.*). *Your change is always
the last output* says in how many spends. *Group A* in a piece of advice is a button: it takes
you to that group's card. The first five show; **Show N more** opens the rest. When there is
nothing to advise, the tab says so.

![Item 6 of What you can do, Caution "Don't spend separated groups close together": "Timing alone can link groups that share no transaction — here a group tied to a coin you marked KYC and one of only non-KYC coins." and one line per pair — Note: Group A and the coin at bc1q… were spent close in time, 2 blocks apart (two transactions), 3 times within 6 blocks; Caution: Group B and the coin at bc1q… 1 block apart, "an observer who knows the KYC coins are yours could tie the non-KYC ones to you too" — with Why? · What you can do opened](images/privacy-close-in-time.png)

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
  to its details in [Activity](#activity); **Show all N transactions** lists every one of them,
  each a link (**Hide the transactions** closes the list).
- A group mixing origins carries a **KYC + non-KYC** tag; a group holding an Exposed coin has an
  amber border.
- A card lists only the coins you hold. When its KYC link comes from a coin you have already
  spent, it says so: *Linked to a coin you marked KYC and already spent.* — on a KYC + non-KYC
  card, the advice item about the group says it instead.
- **Not linked** lists the coins an observer can't tie to any other coin you hold: those with
  notes first (the most serious first), then the largest — five, then **Show N more coins**.
- **A long card** keeps its five most important coins (the most serious level first, then the
  largest) in their place in the chain; the coins between them, with the lines that link them,
  fold where they are into a row like *▸ 3 more coins · 0.00 120 000 BTC* that opens in place.
- **Click a coin** (or press Enter on it) to open its [notes](#coin-privacy) right there, with
  **Why? · What you can do**, **View transaction** and **Show history** (its
  [history](#history-of-a-coin)); click again to close.

**Evidence — your wallets' fingerprint**

<a id="your-wallets-fingerprint"></a>

![Evidence — your wallets' fingerprint: the Savings card — 16 spends · Sep 2020; change last 15 of 15, Version 2 16 of 16, no locktime 16 of 16, Show 5 more traits, and "Advice: ↑ 7" (its change habit is said in What you can do); the Spending card — 1 spend · Sep 2020, its three traits: Version 2, no locktime, RBF on](images/privacy-fingerprint.png)

A card per wallet that has spent: in its header, how many spends and the months they were made
in — e.g. *16 spends · Sep 2020 – Nov 2026*, one month when the first and last spend fall in
it, and the count alone while no spend is confirmed — then each [trait](#a-spends-fingerprint)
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

With a [Lightning node](#lightning) connected, a last section says what someone
watching the Lightning network or the chain could learn about the node itself — worked out from
what your node already tells this app, with no new request. Each finding has a line of **what an
observer sees**, and **Why? · What you can do**. Your node's addresses are only ever shown by
kind (onion, IPv4, IPv6), never the address itself.

![Your Lightning node: "Open channels: 2 public · 1 private · 0 Taproot."; Exposed — "Your node announces 1 IPv4 address to the Lightning network." with what an observer sees and Why? · What you can do opened; Caution — "Your node announces both an onion address and a clearnet one."; Caution — "2 invoices you issued carried route hints"; then What you can do: Exposed "Announce only your onion address", Caution "Prefer private or Taproot channels", Caution "Keep the change of a public channel's funding apart" with the coin](images/privacy-lightning.png)

| Finding | Level | What it means | What you can do |
|---|---|---|---|
| **Your node announces an IPv4 / IPv6 address** | **Exposed** | Every address a node announces is public: anyone can look up where it runs. | Announce only your onion address (in LND: run with Tor, listen on this machine only, no `externalip` / `externalhosts`). |
| **Your node announces both an onion address and a clearnet one** | Caution | Whoever reaches the onion can tie it to the clearnet address: the onion no longer hides where the node runs. | Announce only the onion. |
| **Your node has a single open channel**, or **all of its channels are private** | Caution | Nothing else passes through your node, so your peer can tell every payment through it starts or ends with you. | Keep more than one channel open if you can. |
| **N invoices you issued carried route hints** | Caution | An invoice paid through a private channel names that channel (a route hint), and through it the transaction that funded it — to whoever is shown the invoice. | Share invoices only with the people paying them, or keep a public channel open for receiving. |
| **A public channel of your node was funded with coins you marked KYC** | Caution | The channel's announcement points at its funding: coins tied to your identity there tie your node to it. Channels that may have been public count too. | Fund channels with coins you marked non-KYC. |

A node that announces **only an onion address** is told so — that is the private setup, not a
finding. Invoices stored before the app recorded route hints are counted as *not checked yet*;
**Rescan from scratch** (Settings → Data) fetches them again. Advice appears only when a
finding or a coin's note makes it relevant: *Fund channels with non-KYC coins*, *Announce only
your onion address*, *Prefer private or Taproot channels*, *Don't fund a channel with coins from
separate groups* (a funding spent several of your coins together — that merge is also noted on
the transaction in Activity, *spent together to open a Lightning channel*) and *Keep the change
of a public channel's funding apart*. Without a node the section isn't shown.

**With Hide amounts on**, amounts and labels are masked and the value bars disappear; each coin
still shows its address and origin dot, and the summary bar counts coins.

![The same tab with Hide amounts on: amounts and labels masked (in the advice's coin buttons too), no value bars; each coin still shows its origin dot and short address, and the bar reads "Your coins by level (counted, not weighed — amounts are hidden)": Exposed 1 coin, Caution 4 coins, Note 1 coin, No notes 7 coins; the fingerprint cards unchanged — they show counts and months, not amounts](images/privacy-tab-hidden.png)

The tab works its findings out when you open it, and again when your coins or labels change. If
they can't be worked out, it says why above the page.


### History of a coin

Where one coin came from, through your own transactions: each step is one of them, back
through every coin of yours that went into it, to where each came from outside. Open it with **Show history** in a coin's notes, on
[Coins](#coin-privacy) or on a coin's row in the [Privacy](#privacy) tab. The tab you came from
stays highlighted, and **← Coins** (or **← Privacy**) takes you back. It works for any coin of
yours, held or already spent, and includes pending transactions.

When the history is wider than the page it **opens fitted**, so you see the whole tree at
once — each step reduced to its kind, date, title and level:

![The history of a mixed coin labelled "Mixed — Whirlpool", fitted to the page (about 60 %). The summary reads "This coin went through 10 transactions you know of in 5 branches. It lost privacy 4 times and gained it back once, in a coinjoin." with the legend of the dots (lost privacy, gained privacy, this coin). Above the steps, "Newest at the top · 5 branches, the largest coin on the left. Click a step to zoom in on it." and the zoom bar (−, the percentage, +, Fit the whole tree). The tree: This coin, the Whirlpool coinjoin, "Car deposit" (Spent together, Exposed), then four columns — Coin 1 of 4, the largest (Rent — December, New laptop, Kraken withdrawal #kyc, From outside (Kraken withdrawal)); Coin 2 of 4 (a non-KYC coin received, From outside); Coin 3 of 4, "Groceries", itself spent together from two coins and splitting again into Coin 3a (Sold my old bike #nokyc) and Coin 3b (Birthday gift); Coin 4 of 4 (Salary — November)](images/coin-history-fit.png)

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

![The same history at 100 %: This coin (0.01 000 000 BTC, its Note); the Whirlpool coinjoin with "✓ Gained — Mixed, linked to nothing before"; "Car deposit", spent together — 4 of your coins, paid and change, an Exposed note (a coin you marked KYC and one you marked non-KYC spent together), a Caution note, and "Show 2 more notes"; then the columns, three in view and the rest to the right behind a fading edge: Rent — December and New laptop, each a payment whose change an observer could tell apart, then Kraken withdrawal #kyc received and From outside (Kraken withdrawal); the non-KYC coin received, From outside — nothing known before; Groceries, spent together, splitting into Coin 3a](images/coin-history.png)

- **Each step** shows its kind (**Received** with the coin's origin, **Payment with change**,
  **Spent together**, **Consolidation**, **To yourself**, **Coinjoin**, such as *Whirlpool ·
  mixed · 5 equal outputs*; with a Lightning node, **Channel open** — the coin is the change of
  a channel's funding — and **From a channel**, with the peer), its date (or *Pending*) at the
  top right, its label or *Sent* / *Received*, the amounts (*paid … · change …*, *… received*),
  and a short link to the transaction in [Activity](#activity).
- **Added**: the notes that step gave the coin, with their level: the same notes as a
  transaction's [Privacy notes](#privacy-notes), the ones about the coin it made or about the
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

  ![A coin back from a channel: This coin, then the step "From a channel" with the peer, the amount back from a channel of its capacity, and the end "From a Lightning channel"](images/coin-history-channel.png)
- **On a phone** the coin's own line fits the screen; the branches scroll sideways.

![The same history at phone width: the coin, the coinjoin and Car deposit in one column the width of the screen, then the fork's columns starting below, the first in view and the others to the right](images/coin-history-phone.png)

**With Hide amounts on**, every amount and label is masked — the branch tags too (the ends read
*From outside — nothing known before*); the steps, kinds, dates, notes and layout stay the same.

![The same history with Hide amounts on: amounts and labels masked, the tree unchanged](images/coin-history-hidden.png)

The history is worked out when you open it, and again when your coins change, from your local
history and the pending transactions. Nothing is stored and no request goes anywhere. A coin
that isn't yours, or that your node hasn't seen yet, shows a message instead.

---

## Receive

An address to give to someone who pays you — with **no balance on screen**, so you can show it
to the payer. Open it with the orange **Receive** button of the top bar.

![The Receive view for the Savings wallet: a QR code, the address in groups of four characters, "Receive address #N", the Copy address, Copy bitcoin: link and Next address buttons, and Add label](images/receive.png)

**What you see**

- The wallet buttons at the top, then the wallet's **first unused receive address** (never paid,
  according to your history and, while Live, the mempool) with its **QR code** and its number
  (*Receive address #N*).
- The address in **groups of four characters**, easy to read aloud and compare — on one line, or
  two balanced lines, never broken inside a group.
- If the QR code can't be shown (the app didn't answer), its box says *The QR code couldn't be
  shown. Copy the address instead.* — the address and the copy buttons still work.

**What you can do**

- **Copy address**, or **Copy bitcoin: link** (a `bitcoin:…` link payment apps open directly).
- **Next address** shows the next unused one, when you need several at once.
- **Add label** opens an optional field — *Who is paying you?* — to label the address, e.g.
  *Salary — November*, with the same counter, **Save label**, **Cancel** and **Remove label** as
  every label editor. It sits behind a button because the payer may see this screen; a saved
  label isn't shown here either (the button just says **Edit label**, and **Remove label**
  appears only once there is a label). The payment that arrives then shows that label in
  Activity.

> [!TIP]
> **Use a fresh address for every payment.** Reusing one links your payments together for
> anyone who looks at the chain.

**The gap limit.** Next address stops at your gap limit (20 by default) past the last address
that was ever paid: a wallet restored from your descriptor — and this app — wouldn't look
further, so a payment there wouldn't be found. At that point the line reads *Receive address
\#N · the last one before the gap limit* and **Next address** is disabled. Use an earlier
address, or wait until one is paid.

**Your node's wallet isn't offered.** A wallet that belongs to your Lightning node (one added with
[Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet)) has no button here. Your
node only watches addresses it derived itself, so it might not see a payment to an address this
app worked out. Instead the view says *Take addresses for your node's wallet from your node (for
example `lncli newaddress p2tr`)*. With only node wallets, that line replaces the wallet buttons.

![The Receive view with your node's wallets configured: one button, Family vault, and under it the line "Take addresses for your node's wallet from your node (for example lncli newaddress p2tr)", then the vault's address](images/receive-node-wallet.png)

A wallet that is only a change chain (your node's Native SegWit change, for example) isn't offered
either: change addresses aren't handed out to be paid.

### Multisig wallets

For a multisig wallet the view adds a warning:

![The Receive view for the Family vault multisig wallet, with the warning "Multisig wallet — verify this address before you use it." above the QR code](images/receive-multisig.png)

> [!WARNING]
> **Verify a multisig address before you use it.** Check that your coordinator (e.g. Sparrow)
> or signing devices show the **same** address. A `multi`/`sortedmulti` or key-order mismatch
> derives addresses that look valid but nobody can spend — and some of them can still match.
> So compare **more than one** address (use **Next address**). The first receive address of
> every wallet is also listed in [Settings → Wallets](#settings--wallets).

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

![The label editor of a coin: "Label for this coin" holding "Meetup again #nokyc", the Origin selector set to non-KYC with "Effective origin: non-KYC — from this coin's label" under it, the 19 / 255 counter, Save label, Cancel and Remove label](images/label-origin.png)

- The origin is a **tag in the label**: the word `#kyc` or `#nokyc`. The **Origin** selector in
  every label editor (**Unknown** · **KYC** · **non-KYC**) adds, swaps or removes that word for
  you; typing it yourself works too, and the selector follows. The selector shows **this label's
  own tag** — a coin's origin may come from another label or from its wallet, so a coin's editor
  also says what decides today, e.g. *Effective origin: KYC — from its transaction's label* or
  *— the wallet's default*. Save the label as usual. Because
  it is plain label text, it travels with a [labels export](#labels-export-and-import) — other
  BIP329 wallets keep it as text.
- A tag counts only as a **word of its own**, in any case: `#KYC` counts, `#kycx` or `x#kyc`
  don't. A label with **both** tags means **Unknown**.
- **Inherited** like the shown label — the coin's own label, else its address's, else its
  transaction's — but the **first label with a tag** decides: tag a transaction `#kyc` and every
  coin it paid you is KYC, even one that has its own label without a tag. A label with both tags
  still decides (Unknown).
- **A wallet's default origin** comes last: when none of those labels has a tag, the coin takes
  the origin set for its wallet in [Settings → Wallets](#settings--wallets) — for every coin of
  that wallet, change included. A tag always wins over it: a `#nokyc` coin in a KYC wallet is
  non-KYC. The coin's notes then say *Origin: KYC (wallet default)*. Handy for a wallet that only
  ever receives from an exchange.

  | Order | Where the origin comes from |
  |---|---|
  | 1 | The coin's own label, if it has a tag |
  | 2 | Its address's label, if it has a tag |
  | 3 | Its transaction's label, if it has a tag |
  | 4 | Its wallet's default origin, if set |
  | — | Otherwise **Unknown** |
- The wallet's default is a setting, not a label: it is kept in `vault.age`, not in a labels
  export (BIP329 files have no place for a whole wallet). Your `vault.age` backup carries it.
- If the label is already near 255 characters, the selector says there's no room for the tag.
- An unknown origin is never guessed: it only ever yields a Caution, never Exposed.

> [!IMPORTANT]
> **Your node can rebuild your history, but not your labels.** Keep a labels export next to your
> vault backup: [Settings → Data](#labels-export-and-import).

---

<a id="7-settings"></a>

## Settings

Open Settings with the **gear** of the top bar. Five sections, chosen with the buttons under
the title: **Wallets · Node · Privacy · Security · Data**.

**Your passphrase is asked when you save.** The forms show only their own fields; when you
press a Save button, a box opens under the form: one sentence saying what will be saved (for
example *Save 1 change to your wallets: 'Spending' renamed to 'Daily'.*), a **Passphrase** field,
**Save** and **Cancel**. Type your passphrase and press **Enter** (or **Save**); **Escape** or
**Cancel** closes the box and nothing is saved. Every save is checked against your passphrase,
section by section: saving the Electrum connection never touches your wallets. The passphrase
field is emptied after every try; a wrong passphrase keeps the box open and says **Wrong
passphrase.** Changing a field while the box is open closes it, so it never saves something
other than what it said.

![The Electrum form open after Change: the gap limit set to 1000, Save connection and Cancel, then the box under it — "Save the Electrum connection: fakenodefa…kenode.onion:50001 through the Tor proxy 127.0.0.1:…, gap limit 1000. Enter your passphrase to confirm.", a Passphrase field, Save and Cancel](images/settings-ask.png)

While a save runs, the box's button reads **Saving…** — it can take a few seconds, because the
connection to your node stops and starts again with the saved settings. Then, next to the
section's Save button (or its summary line): *✓ Saved at 14:05 — reconnecting to your node with
the new settings.* (for Wallets: *…with your wallets as saved.*; for Security and Privacy:
*…reconnecting to your node.*; for Lightning: *…connecting to your Lightning node.*). It stays
until you change something in that section or save it again.

![The Electrum summary line after a save: "Live · fakenodefa…kenode.onion:50001 · Tor 127.0.0.1:… · gap limit 1000", Change, and under it "✓ Saved at HH:MM — reconnecting to your node with the new settings."](images/settings-saved.png)

**Remove sits in a danger area.** Removing a wallet, or your Lightning node, is never next to an
ordinary button: it is at the bottom of its form or section, under an amber line, and asks
inline before anything happens.

<details>
<summary><b>How saving works</b></summary>

- A save sends only that section's changes; unsaved typing elsewhere is never saved by accident.
- The app first checks the passphrase really opens the current vault (so a typo can't
  re-encrypt it under a passphrase you don't know). A wrong one shows **Wrong passphrase.**
  after the same pause as unlocking. *This request was blocked: reload the page from
  http://127.0.0.1:…* means the app refused the request as coming from another site — not a
  wrong passphrase: reload the dashboard from the address the terminal printed.
- Edits are checked as at setup: at least one wallet, valid wildcard descriptors, gap limit
  1–1000, auto-lock 1–720 minutes, dust threshold 1–100,000 sats, a local proxy and a v3 onion
  (for a Lightning node too, plus [its macaroon](#connect-your-lightning-node)). What the page
  can check is said next to the Save button before the passphrase is asked; what the app
  refuses is said in the passphrase box, and nothing is saved.
- The vault file is replaced atomically: even a crash mid-save leaves the previous one intact.
- Once started, a save runs to the end even if you close the tab or lose the connection;
  reload to see the settings in force. If another save has already changed the settings this one
  was based on, it answers *settings changed meanwhile — reload* and changes nothing; reload
  Settings before saving again.
- Background sync pauses while saving, then restarts with the new settings and catches up — so
  a new wallet's history builds by itself.
- A labels import waiting for its confirmation is dropped by a save: choose the file again.

</details>

### Settings → Wallets

![Settings → Wallets: Savings and Family vault each with name, type, shortened descriptor, first receive address (the multisig one adds "verify it on your coordinator") and Edit; Spending open in its editor — Name, Descriptor, Origin set to KYC with "For this wallet's coins whose labels have no #kyc or #nokyc tag.", Done, and at the bottom the danger area "Remove this wallet — When you save, its stored history and its labels are deleted from this device." with Remove wallet…; then Add wallet and Save wallets](images/settings-wallets.png)

- Each wallet shows its name, **type**, descriptor (shortened; hover for all of it) and **First
  receive address** — compare it with your wallet software (*verify it on your coordinator* for
  a multisig). A wallet that is only a change chain shows its **First change address** instead.
- A wallet of your Lightning node carries a **Lightning node** tag. It is set when you add or
  mark the wallet from [Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet), and
  it stays when you rename the wallet or set its origin. It keeps the wallet out of
  [Receive](#receive).
- **Edit** opens a wallet's editor: rename it, change its descriptor or set its **Origin**;
  **Done** closes it. **Add wallet** adds one. Then **Save wallets** and your passphrase.
- **Remove** is at the bottom of a wallet's editor: **Remove wallet…** asks *Remove 'Spending'?
  When you save, its stored history and its labels are deleted from this device.* — **Remove**
  takes it out of the list, **Cancel** keeps it. Nothing is deleted until you save.
- **Origin** (**Unknown** · **KYC** · **non-KYC**) is the wallet's default
  [origin](#origin-kyc-or-non-kyc): every coin of the wallet whose labels have no `#kyc` or
  `#nokyc` tag takes it. A wallet with a default shows it on its row. Changing it deletes
  nothing.
- If syncing paused because your wallets need more addresses watched than the app supports, a
  note at the top of this section says so, with the number, until a save brings them under it
  (see [Troubleshooting](#sync-and-the-status-pill)).
- With a Lightning node connected, the section ends with
  [Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet).

The app knows each wallet by its **descriptor**, not its name or place:

| Change | What happens |
|---|---|
| **Rename or reorder** | Always safe; coins stay with their wallet. |
| **Set its origin** | Always safe; the coin privacy notes follow. |
| **Add a wallet** (or raise the gap limit) | Nothing to do: after the save the app catches up and builds the new history. |
| **Remove a wallet** | Deletes its stored history **and its labels** from this device (below). |
| **Change a descriptor** | Counts as removing the old wallet and adding a new one. |

> [!CAUTION]
> **A save that deletes says so first.** The passphrase box adds *Delete stored history and
> labels?*, naming each wallet and what goes, e.g. *(212 transactions, 9 labels)*, and its
> button reads **Delete history, labels & save**. **Export your labels first** if you might add
> the wallet back: its history comes back from your node, its labels don't. Transactions that
> also involve a remaining wallet are kept, with their labels. The deletion happens only after
> your passphrase is checked, and the freed space is overwritten.

Rewriting a descriptor the same way (`84h` instead of `84'`, or adding the `#checksum`) is the
same wallet: the app checks this before saving, asks nothing more, and keeps the history and
labels. Unnamed wallets are listed as *Wallet 1*, *Wallet 2*… by their place, as on every tab.

<a id="watch-the-nodes-on-chain-wallet"></a>

#### Watch the node's on-chain wallet

Shown once a [Lightning node is connected](#connect-your-lightning-node). Your node keeps an
on-chain wallet of its own: the coins it opens channels with and gets back when channels close.
The app can watch it like any other wallet — you choose, once, and save.

1. Under **Watch the node's on-chain wallet**, click **Read the node's accounts**. The app asks
   your node for its wallet's account keys (public keys only) — now, and only when you click.
2. Each account is listed with its type, its path and how many receive and change addresses
   your node has used, and the wallet(s) the app would add (their descriptors):

   ![Watch the node's on-chain wallet: the node's accounts — its Nested SegWit account as two wallets (receive, and its Native SegWit change), Native SegWit and Taproot already watched as Savings and Spending, each with "mark as the node's wallet" ticked, the imported keys skipped with the reason, and the note that Receive leaves the node's wallets out](images/settings-lightning-import.png)

   - **Native SegWit**, **Taproot** (and Nested SegWit) accounts become one wallet each, named
     e.g. *Node · Native SegWit*.
   - LND's **Nested SegWit** account gives receive addresses of one type and change of another,
     so it becomes **two wallets**: *Node · Nested SegWit · receive* and *Node · Native SegWit ·
     change* — only if your node has used an address in it.
   - **Already watched as …** — a wallet you have already, with the same key and address type:
     not added again.
   - **Already watched as … — mark as the node's wallet** — a wallet you have already that
     doesn't say yet that it belongs to your node (added by hand, for example). Its tick marks it:
     it gets the [Lightning node tag](#settings--wallets), [Receive](#receive) leaves it out, and
     for the change wallet of the Nested SegWit account, its coins count as
     [change](#activity). Its descriptor, history and labels stay as they are.
   - An account the app can't watch says why (single imported keys; an address type it doesn't
     know; a key for a test network — the app watches mainnet only).
   - *watch-only on your node* marks an account your node only watches itself.
3. Untick what you don't want, click **Watch the ticked wallets** and confirm with your
   passphrase. They are saved like any wallet (*✓ Saved*), marked as your node's (the
   **Lightning node** tag), and the app catches up with them. Rename them, or give them a
   default origin, like any other wallet. Nothing is added or marked until you save.

**The gap limit.** Your node may have handed out many addresses nobody paid yet. If it used
more than the app's [gap limit](#settings--node) can reach, the list says so — *Your node
derived 35 receive addresses; set the gap limit to at least 35* — with a button that opens the
setting. Raise it there, or the app may miss some of your node's coins.

Take new addresses for your node's wallet **from your node** (for example `lncli newaddress
p2tr`): [Receive](#receive) leaves the node's wallets out, because your node only sees payments
to addresses it derived itself.

A macaroon without `ListAccounts` keeps working for everything else; the button then says *Your
macaroon doesn't allow ListAccounts* and shows the commands. Bake one with the eight calls
([below](#connect-your-lightning-node)) and save it.

### Settings → Node

Your Electrum server, and your Lightning node if you connect one. Once each is set up, it is a
**summary line** — its state, where it is, and how it is reached — with **Change**, which opens
its form (**Cancel** closes it with the stored values back in).

![Settings → Node with both set up: Electrum server — "Live · fakenodefa…kenode.onion:50001 · Tor 127.0.0.1:… · gap limit 1000" with Change; Lightning — "Connected · fakenodefa…kenode.onion:8080 · macaroon set · 8 of 8 calls allowed · any certificate for this onion" with Change; at the bottom the danger area "Remove the Lightning node" with Remove Lightning node…](images/settings-node.png)

**Electrum server.** The same fields as at [setup](#set-up-your-vault): Tor proxy, Electrum
port, onion address and gap limit. **Save connection**, then your passphrase.

**Lightning.** The summary line says what is stored: the connection's state, where your node
is, how many of the eight reads its macaroon allows, and whether a certificate is pinned. The
macaroon and the certificate themselves are never shown again — only kept, encrypted, in your
vault. With no node yet, the three steps below are shown at once:

![Settings → Node without a Lightning node: the Electrum summary line with Change, then Lightning as three numbered steps — 1 Where your node is (lndconnect link with Fill in from the link, the amber warning that an lndconnect link from Umbrel carries the admin macaroon, Node onion address, REST port, TLS certificate behind a disclosure), 2 Bake a macaroon that can only read (an lncli / Umbrel switch, the command, Copy command), 3 Give the app the macaroon (Choose macaroon file… or paste its hex, Save Lightning node)](images/settings-node-setup.png)

<a id="connect-your-lightning-node"></a>

#### Connect your Lightning node

You need LND with its **REST interface reachable as a Tor onion service** (on Umbrel and most
node packages it is: the address ends in `.onion`, the port is usually `8080`). The app reaches
it through the **Tor proxy** of the Electrum connection.

1. **Where your node is.** Enter its **onion address** and **REST port** — or paste an
   **lndconnect link** (`lndconnect://…`) and click **Fill in from the link**: the app takes the
   address, the port and the certificate from it and clears the field at once.
   Optionally open **TLS certificate** and paste the node's `tls.cert` (the whole
   `-----BEGIN CERTIFICATE-----` block): the app then talks only to a node holding that exact
   certificate. Without one, any certificate is accepted for this onion address — the onion
   address itself already proves it is your node, and the connection is encrypted either way.
2. **Bake a macaroon that can only read.** A macaroon is a key to your node. This app accepts
   only one that allows exactly the eight reads it makes — the node's info, your channels,
   channels being opened or closed, closed channels, your channel balance, your payments, your
   invoices, and the account keys of your node's on-chain wallet (public keys, read only when
   you [watch that wallet](#watch-the-nodes-on-chain-wallet)) — and nothing else: nothing that
   can spend or create an invoice. On your node, run (**lncli**):

   ```sh
   lncli bakemacaroon --save_to bradar.macaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts
   ```

   This saves `bradar.macaroon`. **On Umbrel** (the **Umbrel** switch), run it inside
   LND's container, without `--save_to` — lncli then prints the macaroon's hex, which you paste
   in step 3:

   ```sh
   docker exec -it lightning_lnd_1 lncli bakemacaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts
   ```

   **Copy command** copies the one shown.
3. **Give the app the macaroon:** **Choose macaroon file…** (`bradar.macaroon`), or paste
   its hex. Then **Save Lightning node** and your passphrase. The app checks the macaroon
   first; then the [Lightning](#lightning) tab and the Overview card fill in within a few
   seconds — over Tor, the first answer can take longer.

> [!WARNING]
> **An lndconnect link from Umbrel carries your *admin* macaroon** — full control of your node,
> including spending your Lightning funds. This app never uses it: it reads only the address,
> port and certificate from the link, and the macaroon in it never leaves the page. **Never
> share that link**, and don't keep it in a note, a chat or a screenshot.

**What the macaroon check refuses** — with the reason, and the bake command above:

| Macaroon | Why it is refused |
|---|---|
| `admin.macaroon` | It can spend, open and close channels, and change your node. |
| `readonly.macaroon` | It reads far more: on-chain addresses and transactions, the node's wallet, peers and more. |
| One with entity permissions, e.g. `offchain:read` | Same: a whole area of your node, not eight calls. |
| One that adds any other call, even read-only | The app keeps only what it uses. |
| One without `GetInfo` | The app needs it to tell whether your node is reachable and in sync. |

A macaroon with only **some** of the eight calls (and `GetInfo`) is accepted: what it doesn't
allow simply isn't shown. Expiry and IP restrictions on the macaroon are fine.

**Change or remove it.** **Change** opens the steps: to change the address or port, edit them
and save — the stored macaroon and certificate are kept unless you enter new ones. To use a new
macaroon or certificate, add it and save. **Changing to a different node (a different pubkey)
deletes the old node's stored payments, invoices and channel transactions before the app
rebuilds history from the new node; the new node cannot reconstruct the old node's history.**
If that history matters, [back up the whole data folder with the app stopped](#backup-and-restore)
**before saving the change**. Changing only the macaroon or certificate of the **same node (same
pubkey)** keeps its history. **Remove Lightning node…**, in the danger area at the
bottom of the section, asks *Remove your Lightning node from this app?* with the passphrase
field and **Remove**: it deletes the address, macaroon and certificate from the vault, and the
payments, invoices and channel transactions copied from that node from `history.db`; nothing
changes on your node. Wallets you added with
[Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet) stay, with their
descriptors, history and labels, and keep the **Lightning node** tag: [Receive](#receive) still
doesn't offer them, so take their addresses from your node (for example `lncli newaddress
p2tr`). Remove them in Settings → Wallets if you want. To revoke this app's access on the
node itself, delete its macaroon's root key there (`lncli deletemacaroonid`).

### Settings → Privacy

![Settings → Privacy: "Treat incoming coins below this as possible dust (sats)" set to 1000, its hint, the ticked box "Check how the payments you made were spent next" with its sentence on what your server is asked, and Save privacy settings](images/settings-privacy.png)

- **Treat incoming coins below this as possible dust (sats)** — 1 to 100,000, default 1,000.
  A coin from someone else below it gets the *tiny coin* note in its
  [privacy notes](#privacy-notes).
- **Check how the payments you made were spent next** — on by default. It lets the app tell
  whether your change can be picked out by [how each output was spent
  next](#change-found-by-its-next-spend). Your own Electrum server is asked about the addresses
  you paid — addresses it already sees in your own transactions — at most 100 an hour, over Tor,
  through the connection the app already keeps. Off: nothing is asked; the answers already
  stored are kept and still used, and the Privacy tab says *Checking how your payments were
  spent next is off*.
- **Save privacy settings**, then your passphrase.
- The privacy notes are worked out on this device from your own history (and, with the box
  above ticked, from your server's answers about the addresses you paid).

<a id="changing-your-passphrase"></a>

### Settings → Security

![Settings → Security: "Auto-lock after (minutes without activity)" with Save auto-lock, then Change passphrase with Current passphrase, New passphrase and Confirm new passphrase](images/settings-security.png)

- **Auto-lock after (minutes without activity)** — 1 to 720, default 15; **Save auto-lock**,
  then your passphrase. See [Locking and auto-lock](#locking-and-auto-lock).
- **Change passphrase** — your **Current passphrase**, a **New passphrase** (12+ characters)
  and **Confirm new passphrase**, then **Change passphrase**. The current passphrase is its
  confirmation, so nothing more is asked. Only the vault is re-encrypted (the history key lives
  inside it), so it is quick and you stay signed in.

<details>
<summary><b>Change passphrase: every message</b></summary>

| Message | Meaning |
|---|---|
| *Passphrase changed — use the new one next time you unlock* (a toast) | Done. Only the new passphrase unlocks from now on. |
| **Current passphrase is wrong.** | After the usual pause. Nothing changed. |
| *Enter your current passphrase.* · *Choose a new passphrase of at least 12 characters.* · *The new passphrase and its confirmation don't match.* | Fix the field; nothing changed. |
| **Busy — another passphrase check is running. Try again in a moment.** | Wait a moment and retry. |

Old backups of `vault.age` still open with the **old** passphrase: see
[Backup and restore](#backup-and-restore).

</details>

### Settings → Data

Your labels, and Rescan from scratch.

![Settings → Data: Labels — "N labels on this device · N transactions · 1 coin · 1 address", the Export choices (Encrypted with your passphrase, recommended, or Plain text BIP329) and Export labels…; Import, with a preview of a chosen file: 2 new, 1 replace a label you have, 1 ignored, 1 shortened, the replacement "Salary — October → Salary — October (with bonus)", and Import 3 labels / Cancel; then Rescan from scratch, with its confirmation "Re-check every address with your node now?" and the Rescan and Cancel buttons](images/settings-data.png)

<a id="labels-export-and-import"></a>

#### Labels: export and import

The summary line counts your labels, e.g. *142 labels on this device · 96 transactions · 31
coins · 15 addresses*.

**Export** writes all your labels in **BIP329** — the format Sparrow, Nunchuk and other wallets
read — as a browser download. Choose the format, click **Export labels…** and confirm with your
passphrase:

| Choice | File | Use it for |
|---|---|---|
| **Encrypted with your passphrase** (recommended) | `bradar-labels-YYYY-MM-DD.jsonl.age` | Your backup. This app imports it; `age -d file.jsonl.age > file.jsonl` opens it too. |
| **Plain text (BIP329)** | `bradar-labels-YYYY-MM-DD.jsonl` | Importing into another wallet. |

The date is today's in UTC. The app writes nothing to disk: the download is the only copy.

> [!WARNING]
> **Anyone who gets a plain-text export can read it.** It lists your transactions, addresses and
> amounts with your labels — enough to link them to you. Delete it once you've imported it
> elsewhere.

**Import** reads a BIP329 file from this app, Sparrow or another wallet, plain or encrypted
(`.age`, with any passphrase — the page asks for it, then **Open file**). Click **Import
labels…** and choose the file; the app shows **what would change** before anything does:

- **new** — labels for things that have none yet;
- **replace a label you have** — listed *old → new*;
- **ignored — not in your wallets** — anything not provably yours (another wallet's, a testnet
  address, a type this app doesn't use, a malformed reference), and empty labels;
- **shortened to 255 characters**;
- sometimes also **origin / spendable changes** and **already the same**.

**Import N labels** writes them all at once (or nothing, if something fails); **Cancel** drops
the preview. Each record is checked against your wallets once more when you confirm: if you
removed a wallet in between, its labels are not written, and the toast says so — *Imported 3
labels · 2 no longer match your wallets*. If nothing would change, the page says *Nothing to import: these labels are already
here, or not for your wallets.*

<details>
<summary><b>Export and import details and limits</b></summary>

- The export asks for your passphrase, checked like any save (**Wrong passphrase.** after a
  pause); an encrypted file you import asks for its own.
- Besides each label, an export holds what BIP329 suggests and the app knows: the wallet's
  *origin* (script type and key origin, no key), the block height (only at 6+ confirmations
  and only while Live), time, fee and amount, an address's derivation path and the heights it
  was used at.
- A preview is valid for 10 minutes and once only; locking or saving your settings drops it.
- A record without a label leaves your label alone (BIP329's rule); its origin still applies and
  is written back at the next export. Records for inputs or for your wallets' extended keys are
  kept and written back too, though not shown.
- Limits: **10 MB** and **100,000 lines** per file. A line that isn't valid BIP329 JSON stops
  the import with its number (*line 12: not valid JSON*); nothing is imported.
- An encrypted file set to more decryption work than an `age -p` file (2¹⁸) is refused —
  re-encrypt it with `age -p`, or import it as plain text.

</details>

<a id="rescan-from-scratch"></a>

#### Rescan from scratch

Rarely needed; use it **if something looks wrong**, or when a spend shows no
[fingerprint](#a-spends-fingerprint). The app forgets the stored state of every address,
re-reads every address's history and fetches every transaction again, fixing whatever differs
and filling in any details missing. With a Lightning node configured, **its stored payments,
invoices and channel transactions are deleted first**, then fetched again from the node. Those
Lightning entries can disappear at once and remain missing while the node cannot answer.
**Rescan from scratch…** asks first; confirm with **Rescan** and watch the status pill. Your
**on-chain transactions and labels stay**; nothing on-chain is deleted. Over Tor it can take a
few minutes. If you lock (or the app locks itself) before it finishes,
it carries on at the next unlock. Asking again meanwhile says *A rescan is already running, or
the connection is restarting after a save — watch the status at the top.*

---

<a id="6-staying-in-sync--automatic-and-live"></a>

## Staying in sync

While unlocked, the app **keeps itself in sync and the page updates itself** — you never need to
reload it.

- **At unlock it catches up.** For every address it asks your node for a short fingerprint of
  its history (Electrum's *status*) and compares it with the stored one. Only changed addresses
  are read again.
- **Then it listens.** Your node announces new transactions at your addresses and new blocks. A
  new payment shows as **pending** at once; once mined, it is stored with its fee and size and
  the pending amount goes away. At unlock, addresses with pending activity are re-read, so
  pending transactions reappear after a restart.
- **The page redraws itself** over a local connection to the app. If that connection drops
  (e.g. you restarted the app), the page reconnects within seconds; if the app was locked
  meanwhile, it goes to the Unlock page.
- **The history mirrors the chain.** In a rare *reorganization*, a transaction re-mined in
  another block gets its new height and date; one no longer in any block is removed (with
  anything that spent from it) until it confirms again — even if it happened while you were
  away.
- **If the connection drops**, the app retries after 5 seconds, then longer each time, up to 5
  minutes, and catches up when it is back. Nothing stored is lost.

### The status pill

At the top right, one line says what the app is doing. The words carry the meaning (the dot's
colour only echoes them), and screen readers announce changes. Hover the pill to read the reason
of an error.

| Pill | Meaning |
|---|---|
| <img src="images/pill-live.png" width="179" alt="Live · block N"> | **Live · block 870,123** — connected and up to date; the number is the latest block. |
| <img src="images/pill-catching-up.png" width="349" alt="Catching up · walking 4,500 addresses…"> | **Catching up…**, then **Catching up · walking 3,000 addresses…** (comparing fingerprints), then **Catching up · 120 / 340 addresses** (reading what changed). Pulses. |
| <img src="images/pill-offline.png" width="326" alt="Offline — retrying in a few seconds"> | **Offline — retrying in 30 s · last seen block 870,120, 12 min ago** — the connection failed; the app retries by itself (*retrying now* once the countdown is over). See [Troubleshooting](#troubleshooting). |
| **Connecting to your node…** | Opening the Tor connection. Pulses. |
| **Sync stopped —** **Restart** | An internal error stopped background sync. **Restart** runs a rescan. Please report it. |
| **Sync paused — your wallets need more than 20,000 addresses** | Your wallets need more addresses watched than the app supports (see the limits below). Nothing is retried; what is stored stays visible. **Settings → Wallets** says what helps. |
| **Reconnecting to the app…** | The page lost its connection to the app itself (not to your node). |

Pulsing stops if your system asks for reduced motion.

<details>
<summary><b>Built-in limits</b> — protection against a broken or hostile server</summary>

- Every request to your node must finish within **2 minutes**; a single read within 60 s, a
  write within 30 s.
- One round stores at most **100,000** new transactions.
- Every transaction must be exactly the one asked for, and every address history must match the
  fingerprint the node announced.
- Live updates fetch at most **600 address histories per sliding minute**. A larger burst of
  changed addresses is deduplicated and processed as the window makes room, without going
  **Offline** or changing the sync phase.
- The server is treated as **misbehaving** — the app disconnects and retries later — if it
  lies about fingerprints, reports more than 10,000 unspent coins at addresses with pending
  activity, more than **1,000 pending transactions** (or 8 MiB of them), or overflows the
  message queue.
- A reply larger than **16 MiB** is refused. Aggregate replies are bounded too: one batch uses at
  most **256 MiB / 3,000,000 entries**, one 100-address catch-up round
  **256 MiB / 3,000,000 entries**, and one pending refresh **64 MiB / 750,000 entries**. History
  and listunspent entries count, not just replies; pending transactions and their parents share
  the refresh's budget. The entry ceilings leave ordinary large histories to the byte limits.
- Each round of changes is stored completely or not at all.
- Transactions are stored once they have **1 confirmation**. Mempool activity is never stored:
  it lives in memory only.
- One session gets live updates in up to **4** browser tabs; a fifth shows *Reconnecting to the
  app…* until another closes.
- The app watches at most **20,000 addresses**: every used address of every wallet, plus the
  unused ones it checks after the last used address of each chain (receive and change). That is
  about 19,000 used addresses with five wallets — far beyond a personal setup. Past it, syncing
  pauses (the pill says *Sync paused*) instead of retrying.

</details>

---

<a id="8-locking"></a>

## Locking and auto-lock

**Lock** ends your session: background sync stops, the decrypted settings are forgotten, the
history is closed, and you're back on the Unlock page. The server keeps running; **Ctrl-C** stops
it. Stopping the app has the same effect as Lock.

<a id="auto-lock"></a>

If you forget, the app **locks itself** after **15 minutes** without activity by default — set
1 to 720 in [Settings → Security](#settings--security). There is no "never", on purpose. Every
open dashboard tab then goes to the Unlock page.

```mermaid
stateDiagram-v2
  direction LR
  [*] --> Setup: no vault yet
  [*] --> Locked: app starts
  Setup --> Unlocked: Create vault & unlock
  Locked --> Unlocked: passphrase
  Unlocked --> Locked: Lock
  Unlocked --> Locked: auto-lock (no activity)
  Unlocked --> [*]: Ctrl-C (nothing decrypted survives)
```

<details>
<summary><b>What counts as activity</b></summary>

- **Counts:** a key press, a click, moving the mouse or scrolling the wheel **on the dashboard
  page**; and actions you take — unlock, save, rescan, change passphrase, save a label, export or
  import labels.
- **Doesn't count:** the page sitting open, its live updates, or anything it loads by itself —
  so a forgotten tab can't keep the app unlocked.
- The page reports activity at most once a minute, and the app checks every 30 seconds, so the
  lock comes between the set time and about a minute and a half after your last activity (15 →
  between 15 and 16½ minutes).

</details>

> [!TIP]
> Lock when you step away: while unlocked, anyone using your computer and browser can see your
> dashboard. Auto-lock is a safety net, not a replacement.

---

<a id="9-backup--restore"></a>

## Backup and restore

The app holds **no keys**: losing its files never loses coins — only this app's setup, history
and labels. Your real backup is your wallet's seed, kept as your wallet software tells you.

**Your backup checklist**

- [ ] **`vault.age`** from the [data directory](#where-your-data-lives) — your settings (your
  wallets' default origins and your Lightning node's macaroon included) **and** the key of
  `history.db`. Without it `history.db` can't be read.
- [ ] **A labels export** (*Settings → Data → Export labels…*, encrypted) — re-export after you label
  more. Your node rebuilds the transactions, but **not your labels**.
- [ ] **Your descriptors**, kept privately — enough to recreate the vault from scratch.
- [ ] `history.db` is optional: the app rebuilds its transactions (and your Lightning payments)
  from your nodes. If you copy
  it, **stop the app first** — a copy taken while it writes can be unreadable. (`vault.age` is
  safe to copy at any time: it is replaced in one step.)

```mermaid
flowchart LR
  subgraph keep["Keep safe"]
    V["vault.age"]
    L["labels export<br/>.jsonl.age"]
  end
  V --> S1["New machine: start the app once,<br/>stop it, copy vault.age<br/>into the data directory"]
  S1 --> S2["Start and unlock<br/>with your passphrase"]
  S2 --> S3["History rebuilds<br/>from your node"]
  L --> S4["Settings → Data → Import labels…"]
  S3 --> S4
```

**Restore on a new machine:** start the app once (it creates the data directory), stop it, then
replace that directory with the **whole data folder from one stopped-app backup**. `history.db`
and every `history.db-…` sidecar must come from that same backup; never mix files from different
moments. Start and unlock.

**Rebuild without a history backup:** put `vault.age` alone into an otherwise empty data
directory, then start and unlock. An empty `history.db` is created and rebuilt by itself; then
**import your labels export**.

**Start over:** export your labels if you want to keep them, stop the app, then delete (or move)
`vault.age`, `history.db` and any `history.db-…` file next to it from the data directory. The
next start shows the Setup page.

> [!NOTE]
> **After you change your passphrase**, an *older* backup of `vault.age` still opens with the
> passphrase that was current when it was made, and an encrypted labels export still opens with
> the passphrase you gave when you exported it. Keep that in mind, or re-export your labels
> with the current passphrase so one passphrase opens every backup.

> [!CAUTION]
> **Never commit or share these files.** They are encrypted, but they describe your whole
> financial history, and a weak passphrase can be brute-forced offline. Treat descriptors as
> private too: one descriptor reveals every address — and so every balance and transaction — of
> that wallet.

---

<a id="10-what-stays-private--and-what-doesnt"></a>

## What stays private — and what doesn't

**What the app does for you**

| | |
|---|---|
| **Your own node only** | Every query goes to the Electrum server *you* configured. No explorer, price feed or other service is contacted. |
| **Over Tor, to an onion only** | Nobody watching your network sees which server you use or which addresses you look up, and nobody in between can alter the answers ([why](#connection)). |
| **Loopback only** | The dashboard listens on `127.0.0.1`; it refuses requests not addressed to `127.0.0.1`/`localhost` on its own port, which blocks malicious websites from reaching it through your browser. |
| **Only its own pages can act** | Unlock, save, rescan, lock… are accepted only from the dashboard's own pages. Pages forbid caching and embedding. |
| **A strict page policy** | The browser runs only the app's own script and style files — no inline code — so even a wallet name containing HTML couldn't run. Text is always shown as text. |
| **Self-contained pages** | No fonts, scripts, analytics or CDNs from the internet, and no outgoing links. The QR code is drawn locally. |
| **Quiet logs, quiet updates** | The terminal shows counts only. Live updates to the page carry only state (phase, block, pending sats per wallet, progress, last error). |
| **Encrypted at rest** | Settings are written only encrypted with your passphrase; the history and labels with a random key stored inside them. |
| **Labels stay here** | Never sent anywhere. An export is encrypted unless you choose plain text, and the page warns you then. |
| **Privacy notes stay here** | Worked out from your local history when you open a transaction, Coins or Privacy; never stored, never sent. The only questions they need — how the payments you made were spent next — go to your own server, about addresses it already sees ([Settings → Privacy](#settings--privacy)). |
| **A Lightning key that can only read** | The app keeps only a macaroon for its eight reads; it refuses one that could spend, create invoices or read your on-chain addresses and coins (it reads only the wallet's account keys, when you ask to watch it). It stays in the vault and never goes back to the page. Channels and balances live in memory only; payments and invoices are stored encrypted in `history.db`, without the secrets that prove a payment (preimages) or the payment requests. |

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

---

<a id="11-troubleshooting"></a>

## Troubleshooting

### Starting the app

| Symptom | Cause | Fix |
|---|---|---|
| The **Setup** page appears, but you have a vault | The app looks in another data directory. | Check the `Data directory:` line; start with your usual `--data-dir`. |
| `warning: … was accessible to other users; tightened it to owner-only (0700)` | The folder's permissions were too open. | Nothing — already fixed. |
| `bradar: data directory: an older btc_tracker is still running with …; stop it, then start again` | A copy of the app from its earlier name still runs from the `btc_tracker` folder, so the folder can't be renamed to `bradar`. Nothing was changed. | Stop that copy (**Ctrl-C** in its terminal), then start B-Radar again. |
| `bradar: data directory: could not move … to …: …` or `… could not lock the old data folder: …` | The `btc_tracker` folder couldn't be renamed to `bradar` (the system's reason follows). The old folder is untouched and the app didn't start. | Fix what the reason names (often permissions on the parent folder), then start again. |
| `warning: both … and … exist; using the new one and leaving the old one untouched` | Both the `btc_tracker` and the `bradar` folders are there. The app uses `bradar`. | If your vault and history are in `bradar`, delete the old folder or keep it as a backup elsewhere. If they're in the old one, stop the app, move `bradar` aside, and start again: the old folder is then renamed. |
| `bradar: bradar is already running with this data folder (…)` | Another copy of the app is running with the same data directory — in another terminal, say. Two copies would overwrite each other's settings and history. | Use the one that runs (open its address), or stop it (**Ctrl-C** in its terminal) and start again. |
| `could not bind 127.0.0.1:3000: … (another B-Radar may already be using port 3000 — …)` | Something already uses the port: most often this app, started earlier with another data directory. | Open the address it names if that is your app; if it is another program, stop it or start with e.g. `--port 3999`. |
| `bradar: --port needs a number from 1 to 65535` | Missing, `0`, too large, or not a plain number. | Use e.g. `--port 3999`. |
| Unlocked, then sent straight back to the unlock page — or the unlock page says *Unlocked, but this browser blocks site storage for this page…* | The dashboard keeps its sign-in key in this site's storage in your browser (only this address and port can read it); the browser refuses to store it, or its site data was cleared. | Allow site data for `127.0.0.1` in the browser's settings and unlock again. |
| A blank or error page (HTTP 403), **Request blocked — open the dashboard at the address the terminal printed …** (setup, unlock) or **This request was blocked: reload the page from http://127.0.0.1:…** (in the dashboard) | Wrong host or port, or an action not sent from the dashboard's own page (`forbidden: request origin not allowed`). It is never a wrong passphrase. | Open `http://127.0.0.1:<port>` or `http://localhost:<port>` with the printed port, reload, and retry. |

### Setup, unlock and saving

| Symptom | Cause | Fix |
|---|---|---|
| **Wrong passphrase — try again.** | Passphrases are case-sensitive. | Changed it recently? Use the new one. Restored an older `vault.age`? Use the passphrase of that time. |
| **Busy — another passphrase check is running (in another tab?). Try again in a moment.** (also *Busy — another setup or unlock is running…* at setup, *Busy — another passphrase check is running…* in Settings) | Another passphrase check is running — another tab, an export, a wrong guess still in its pause (each takes a second or two). | Wait a moment and retry. |
| A descriptor is invalid, the gap limit is out of range, wallets *are the same wallet* or *share addresses* | See [what the app checks](#set-up-your-vault). | Fix the field named in the message. Nothing was saved. |
| *Electrum host must be a v3 onion address: …* · *Tor proxy must be on this machine: …* | Not a 56-character `.onion`, or a proxy elsewhere. | Enter your onion address (port in its own field) and a local proxy, e.g. `127.0.0.1:9050`. |
| **A vault already exists — unlock it instead.** | Setup was submitted while a vault exists; the app never overwrites one. | Reload to get the Unlock page. To start over, see [Backup and restore](#backup-and-restore). |
| *The data folder already holds a history.db, but no vault.age to open it. Nothing was changed. …* (setup) | A `history.db` without its vault is still in the data directory; without that vault nobody can open it. | Put back the `vault.age` it belongs to and unlock — or move `history.db` (and any `history.db-…` file next to it) out of the data directory and run setup again. |
| *the vault opened but the history database didn't: …* (unlock) | `history.db` doesn't belong to this `vault.age` (e.g. different backups). | Stop the app, move `history.db` away (it holds your labels — keep it), start and unlock, then import your labels export. |
| *could not save the vault: …* (Settings) | The vault file couldn't be written, e.g. disk full. | The previous settings stay in force and nothing was deleted. Free some space and save again. |
| **the save failed unexpectedly; unlock again to continue** (Settings) | An internal error interrupted the save; the app locked itself to be safe. | Unlock: the settings shown are the ones the vault holds. Check them and save again if needed. |
| *This vault needs more work to open than this app allows … Nothing was changed, and the passphrase was not checked. …* (unlock) | The vault's encryption asks for far more computing than any version of this app writes — it wasn't made by this app, or is damaged. | Move `vault.age` and `history.db` aside (keep them) and set up again with your descriptors; or put back a `vault.age` from your backup. |
| *This vault.age is in an old format that this app no longer opens. Nothing was changed. …* (unlock) | The vault was saved in a format this version doesn't read. Your files are untouched. | Stop the app, move `vault.age` and `history.db` out of the data directory (keep them as a backup), start again and set up with your descriptors — the history rebuilds from your node. |
| *could not read the vault: vault format N is newer than this app understands (it reads up to M); update the app* (unlock) | The vault was written by a newer version of the app, which this one can't read. Nothing was changed. | Run the newer version again, or put back the whole data folder from your pre-update backup ([Updating the app](#updating-the-app)). Don't start over without your descriptors and a labels export. |
| *The connection settings saved in this vault aren't accepted: … Nothing was changed. …* (unlock) | The saved Electrum host isn't a v3 `.onion`, or the Tor proxy isn't on this computer ([why](#connection)). | As for the old format: move `vault.age` and `history.db` aside and set up again with your onion address and a local proxy. |
| *history.db was written by an older version of this app (schema N) that this one can't upgrade. Nothing was changed. …* (unlock) | The history file is older than this version can convert. Your files are untouched. | Stop the app, move `history.db` (and any `history.db-…` file next to it) out of the data directory, keeping it as a backup; start and unlock — the transactions rebuild by themselves — then import your labels export in **Settings → Data**. |
| *history.db was written by a newer version of this app (schema N; this one knows up to M). Nothing was changed. …* (unlock) | You went back to an older version after a newer one had converted the data. | Run the newer version again, or put back the copy of the data folder you made before updating ([Updating the app](#updating-the-app)). Without that copy: stop the app, move `history.db` (and any `history.db-…` file next to it) aside, start and unlock — the transactions rebuild — then import your labels export. |

### Sync and the status pill

| Symptom | Cause | Fix |
|---|---|---|
| **Offline — retrying in …** (terminal: `live: offline — retrying in N s`) | Tor isn't running, the node or Electrum server is down, or a flaky circuit. | Usually nothing: it retries by itself. **Hover the pill** for the reason (below). **Rescan from scratch** retries at once. |
| **Sync stopped — Restart**, hover shows `internal error: …` | A bug stopped background sync. | Click **Restart**, and please report it. |
| **Sync paused — your wallets need more than 20,000 addresses** (terminal: `live: stopped — more addresses to watch than the app supports`) | Your wallets have more used addresses than the app can watch — about 19,000 or more ([built-in limits](#the-status-pill)) — or a very high gap limit. A server reporting activity your wallets never had can cause it too. | Remove a wallet in **Settings → Wallets**, or lower the gap limit in **Settings → Node**; after the save the app catches up again by itself. What is stored stays visible meanwhile. If your wallets can't have that many addresses, check the server is yours. |
| `wallets 'A' and 'B' share an address` | Two wallets cover the same addresses. | Remove one in **Settings → Wallets**. |
| *A rescan is already running, or the connection is restarting after a save — watch the status at the top.* | A rescan, or the reconnect after you saved settings, is under way. | Wait for **Live**, then ask again if needed. |
| **Reconnecting to the app…** | The app was stopped or restarted, or more than four tabs are open. | It retries every few seconds; close extra tabs. |
| The chart says *No history yet* | The first catch-up is still running. | Watch the pill; the chart fills in by itself. |
| Balances look out of date | **Live**: your node hasn't seen the payment yet. **Offline**: see above. | If **Live** and still wrong: **Settings → Data → Rescan from scratch**. |
| Sent back to the Unlock page | The app was restarted or locked — by you in another tab, a new unlock elsewhere, or auto-lock (terminal: `locked after inactivity`). | Unlock again. |
| *Couldn't read local history: …* | The local database couldn't be read. | Lock, restart, unlock. If it persists, rebuild the history (last row). |
| `history: ownership check failed (retried at next unlock): …` | The unlock-time housekeeping ([removing a wallet](#settings--wallets)) failed; nothing was deleted. | It retries at every unlock. If it keeps failing, rebuild the history (last row). |
| **To rebuild the history** | — | Export your labels if you can, stop the app, move `history.db` and any `history.db-…` file next to it out of the data directory, start and unlock (the transactions rebuild by themselves), then import the labels export. |

<details>
<summary><b>What the pill's reason can say</b></summary>

| Reason | Meaning |
|---|---|
| `electrum: connection closed` | The server or the Tor circuit dropped the connection. |
| `electrum error: (id N) …` | Your Electrum server rejected a request. |
| `could not reach the tor proxy at …` | Tor isn't running, or the **Tor proxy** setting is wrong. |
| `tor: could not reach the Electrum onion service: socks5: connect failed: …` | Tor runs but can't reach your server (e.g. *host unreachable*: wrong onion, or server offline). Gives up after 2 minutes. |
| `electrum: socket timed out` | A read stalled for 60 s (or a write for 30 s). Usually a flaky circuit. |
| `electrum: overall deadline exceeded` | One request took more than 2 minutes in total. |
| `electrum: over 1000 unrelated replies — giving up` | The server kept sending lines that don't answer the request. |
| `electrum: response exceeds 16777216 bytes` | A reply over the 16 MiB cap. |
| `electrum: … exceeded its reply byte budget …` / `… reply item budget …` | A batch, catch-up round or pending refresh sent an exceptional amount of data and exceeded its aggregate safety limit. The app shows **Offline** and retries; no partial result was stored. A catch-up round over **256 MiB** is refused to bound memory, including a round from an unusually large wallet. |
| `node returned a different transaction for txid …` | The server sent the wrong transaction; nothing from it was stored. |
| `node misbehaving: …` | The server broke a safety rule — e.g. *an address's history does not match the status it announced* (even after three re-checks), *more than 10000 unspent outputs at addresses with pending activity*, or a repeatedly overflowing queue. Check the server is yours, healthy and up to date. |
| `the node reported N new transactions; the limit per round is 100000` | Far beyond a personal wallet: a misconfigured or hostile server. |
| `address walk reached index 100000 without finding the gap limit …` | The [safety limit](#set-up-your-vault); most likely the server reports every address as used. |
| An error about a descriptor or key | A mistyped descriptor: fix it in **Settings → Wallets**. |

</details>

### Lightning

| Symptom | Cause | Fix |
|---|---|---|
| *This macaroon allows more than this app reads (…), so it is refused …* (saving) | You chose `admin.macaroon`, `readonly.macaroon` or another broad one. | Bake one with the command in [Connect your Lightning node](#connect-your-lightning-node). Nothing was saved. |
| *This isn't an LND macaroon this app can read …* | Not a macaroon, or its hex was cut short when pasting. | Choose the file instead, or copy the whole hex. |
| *This macaroon doesn't allow GetInfo …* | It was baked without `uri:/lnrpc.Lightning/GetInfo`. | Bake it again with all eight calls. |
| *Lightning node host must be a v3 onion address …* | The address isn't a 56-character `.onion` (the app reaches your node only through Tor). | Enter your node's REST onion address; the port goes in its own field. |
| **Macaroon refused** — *Your node refused the macaroon: …* | The node doesn't accept it any more (its root key was deleted, or it expired). | Bake a new one and save it. |
| **Offline** — *the node's TLS certificate isn't the one you entered …* | LND made a new certificate (it renews it when it expires). | Paste its current `tls.cert` in Settings → Node (Lightning → Change) and save. |
| **Offline** — *tor: could not reach your Lightning node: …* | Tor isn't running, the node is down, or the address or port is wrong. | It retries by itself. Check the onion address and the REST port (often `8080`). |
| **Offline** — *your Lightning node didn't answer within 90 s* | A slow Tor circuit or a busy node. | Usually nothing: it retries by itself. |
| A section (or Activity) says *Your macaroon doesn't allow …* | The macaroon has only some of the eight calls (e.g. the five channel reads). | Bake one with all eight if you want that section or your payments ([Lightning payments](#lightning-payments)). |
| *Your macaroon doesn't allow ListAccounts …* (Watch the node's on-chain wallet) | The macaroon was baked without `uri:/walletrpc.WalletKit/ListAccounts`. | Bake one with all eight ([Connect your Lightning node](#connect-your-lightning-node)) and save it. |
| *Its key is for a test network; this app watches mainnet only.* | Your node runs on testnet, signet or regtest. | Nothing to watch: the app is for mainnet. |
| *Your node derived N receive addresses; set the gap limit to at least M.* | Your node handed out more unused addresses than a walk with your gap limit reaches. | Raise the gap limit in [Settings → Node](#settings--node). |
| Channel transactions aren't tagged in Activity | The node's channel lists weren't read yet, or the macaroon doesn't allow them. | Wait a minute after connecting; with a macaroon of all eight calls they are tagged. |
| *Your node's payment list doesn't page the way this app reads it …* | Your node answered a page of payments or invoices out of the order LND documents (an unusual LND version or a proxy in between). | Nothing is stored from that page; the rest keeps working. Tell the app's maintainer your LND version. |
| *Your node's payment list has … out of range, so it isn't shown* | A payment or invoice with a value the app refuses (an impossible amount or time). | Nothing of that page is stored; it is asked again at the next refresh. |

---

*How it works inside: [`architecture.md`](architecture.md). Why it works that way:
[the decision records](adr/README.md).*
