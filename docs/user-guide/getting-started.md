# User guide: Getting started

[The user guide](../user-guide.md) — the opening, Start here and the contents.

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
- [ ] **Rust 1.95 or newer** — install it with [rustup](https://rustup.rs) — and **a C
  toolchain**: the build compiles the encrypted database engine (SQLCipher and OpenSSL) from
  source. On macOS run `xcode-select --install`; on Debian/Ubuntu install `build-essential`
  and `perl`.
- [ ] **This app's source code** — a copy of its repository (`git clone <the repository's
  address>`), or an archive of it unpacked into a folder.
- [ ] **Your wallets' output descriptors**, e.g. `wpkh([fingerprint/84h/0h/0h]xpub…/<0;1>/*)`.
  `<0;1>` means "receive and change chains", `/*` means "every index".
- [ ] *Optional:* **your own LND or Core Lightning Lightning node**, reachable as a Tor onion
  service — LND's REST interface or Core Lightning's clnrest — to see your channels and payments
  next to your wallets ([Connect your Lightning node](settings.md#connect-your-lightning-node)).

Descriptors must be **public wildcard descriptors** of an address-bearing script: `pkh(…)`,
`wpkh(…)`, `sh(…)`, `wsh(…)` or `tr(…)` — legacy, native SegWit, nested SegWit, legacy
multisig, SegWit scripts and Taproot. A fixed address — with no `/*` path — can't be scanned
and isn't accepted. **Mainnet only**: every extended key in a descriptor and your LND or Core
Lightning node must be mainnet. Raw public keys carry no network marker and are accepted.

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
the first: see [Settings → Wallets](settings.md#settings--wallets) and [Receive](everyday-use.md#receive).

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

To open the dashboard in your browser once the server is listening, start with `--open`:

```sh
cargo run --release -- --open
```

Without `--open` no browser is opened. With B-Radar already running on the same data folder,
`--open` (and the same `--data-dir`, if you use one) prints the running dashboard's address —
whatever port it uses — opens it in the browser, and exits successfully. If no browser can be
opened, the app keeps running and the terminal prints its address
(`Dashboard: http://127.0.0.1:<port>`) to open yourself.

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
The folder also holds a `.lock` file: while the app runs it holds the single-instance lock and
the dashboard's port (so `--open` can find the running one); leave it in place. While the
app runs, SQLite's `history.db-*` sidecars can appear next to the database, and, for the moment
of a vault save, a `vault.age.tmp`. Don't treat these as separate backups: the
[backup checklist](maintenance.md#backup-and-restore) names the files to keep, and a full backup is the whole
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

To see which version you have, run `cargo run --release -- --version` (`-V`): it prints
`bradar <version>` and doesn't read or create the data directory.

### Choosing the port

The dashboard listens on port **3000**. Pick another with `--port` (1 to 65535; `0` is
refused), e.g. when 3000 is taken or for a second setup next to your usual one:

```sh
cargo run --release -- --data-dir /path/to/test-folder --port 3999
```

Only the port changes: the app always listens on `127.0.0.1`. Open it with that port —
`http://localhost:3999` works too. Any other host name or port is refused (HTTP 403).
`--open` opens the chosen port's address (`http://127.0.0.1:<port>`).

<details>
<summary><b>All command-line options</b> (<code>--help</code>)</summary>

```
usage: bradar [--data-dir <path>] [--port <n>] [--open]

  --data-dir <path>  keep vault.age and history.db in <path> instead of the default
                     per-user data directory
  --port <n>         serve the dashboard on http://127.0.0.1:<n> (1-65535, default 3000);
                     the address is always 127.0.0.1 (this machine only)
  --open             open the dashboard in the browser once it is ready (with B-Radar
                     already running on this data folder, open that one)
  -V, --version      show the version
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
   somewhere safe (see [Backup and restore](maintenance.md#backup-and-restore)).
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
backup. The refusal messages are in [Troubleshooting](maintenance.md#setup-unlock-and-saving).

---

<a id="3-first-run--create-your-vault"></a>

## Set up your vault

With no vault yet, the browser shows **Set up your vault**.

![The Setup page: the ₿-RADAR logo and tagline over a radar, then Set up your vault, a wallet row with Name and Descriptor, the Connection fields (Tor proxy, Electrum port, Electrum onion address, Gap limit), the Vault passphrase field and the Create vault & unlock button](../images/setup.png)

| Field | What to enter |
|---|---|
| **Name** | A name for the dashboard, e.g. *Savings*. Left empty, it becomes *Wallet 1*, *Wallet 2*, … |
| **Descriptor** | Paste it exactly as your wallet exports it; the `#checksum` is optional. **+ Add wallet** adds a row, **Remove** drops one. |
| **Tor proxy (on this machine)** | `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>`. Pre-filled with Tor's default `127.0.0.1:9050` (Tor Browser uses `127.0.0.1:9150`). |
| **Electrum port** | The port behind your onion address, from `1` to `65535`. Pre-filled with `50001`. |
| **Electrum onion address** | A **v3** onion: 56 letters and digits + `.onion`. No `http://`, no port. Case doesn't matter. |
| **Gap limit** | How many **consecutive unused** addresses the app looks past before it stops. Default **20**, range **1–1000**. Raise it only if your wallet left long runs of unused addresses. An address the app has found stays watched, even if you lower the limit. The field carries the same explanation under it. |
| **Vault passphrase** | **At least 12 characters.** A long phrase of several words is ideal. |

Click **Create vault & unlock**. It takes a second or two: checking a passphrase is slow on
purpose, which makes it hard to guess. Setup is all or nothing — if the history database can't
be created, the vault is removed again and you can retry.

> [!WARNING]
> **The passphrase is the only key, and there is no recovery.** If you forget it, your labels
> can't be read. An older backup of `vault.age` opens with the passphrase it had then: see
> [Backup and restore](maintenance.md#backup-and-restore) before you use one. Otherwise stop the
> app, move `vault.age` and `history.db` (and any `history.db-…` file) out of the data
> directory, start again and set up with your descriptors. The transactions rebuild from your
> node; labels come back only from a labels export, and an encrypted one needs the passphrase
> you gave when you exported it. Your coins are never at risk — only this app's data.

The dashboard opens with **zero balances**: the history is still empty. The app builds it in
the background (over Tor the first time can take minutes); the [status pill](maintenance.md#the-status-pill)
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
- The page itself asks for at least one wallet, a descriptor on every row (naming the wallet
  with none and moving the focus to its field: *Wallet 2 needs a descriptor.*), and a passphrase
  of 12+ characters (*Choose a passphrase of at least 12 characters.*).
- The Setup page refuses, before sending anything, a number the app could not read: a fraction,
  a negative number, a port above 65535, or a number too large to read. The message names the
  field's range (*The port must be a whole number from 1 to 65535.*) and the focus moves to
  that field. A number the app can read but that is outside the allowed range is refused by
  the app with its reason.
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
these rules (see [Troubleshooting](maintenance.md#setup-unlock-and-saving)), so the app never connects with
such a setting.

</details>

---

<a id="4-unlocking"></a>

## Unlock

The app always starts **locked**: decrypted settings live only in memory. Enter your
passphrase and click **Unlock**.

![The Unlock page: the ₿-RADAR logo centred on a glowing radar, the tagline "watch-only · your wallets · via your node · over Tor", a passphrase field and the Unlock button](../images/unlock.png)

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
  T -.->|"optional: TLS to your Lightning node's onion<br/>(LND REST, eight reads; Core Lightning clnrest, seven)"| L["Your Lightning node<br/>(LND or Core Lightning)"]
```

The dashboard loads nothing from the internet and links to nothing outside the app. Your node
learns your addresses — which is why it must be **yours**. If you connect your Lightning node,
the app reads its channels and payments through the same Tor proxy, with a key that can only read.
