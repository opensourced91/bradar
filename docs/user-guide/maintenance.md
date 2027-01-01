# User guide: Maintenance

[The user guide](../user-guide.md) — the opening, Start here and the contents.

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
of an error; while offline or stopped, the same reason is printed as text under the pending line
of Overview and under the Electrum server's summary in **Settings → Node**. In the first minute
offline, "last contact" reads *a few seconds ago* and then changes in 10-second steps, so screen
readers aren't told a new text every second.

| Pill | Meaning |
|---|---|
| <img src="../images/pill-live.png" width="179" alt="Live · block N"> | **Live · block 870,123** — connected and up to date; the number is the latest block. |
| <img src="../images/pill-catching-up.png" width="349" alt="Catching up · walking 300 addresses…"> | **Catching up…**, then **Catching up · walking 3,000 addresses…** (comparing fingerprints), then **Catching up · 120 / 340 addresses** (reading what changed). Pulses. |
| <img src="../images/pill-offline.png" width="326" alt="Offline — retrying in a few seconds"> | **Offline — retrying in 30 s · last seen block 870,120, 12 min ago** — the connection failed; the app retries by itself (*retrying now* once the countdown is over). See [Troubleshooting](#troubleshooting). |
| **Connecting to your node…** | Opening the Tor connection. Pulses. |
| **Sync stopped —** **Restart** | An internal error stopped background sync. **Restart** runs a [rescan](settings.md#rescan-from-scratch); with a Lightning node configured, it deletes the stored Lightning history first. Please report it. |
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
  unused ones it checks after the last used address of each chain (receive and change); an
  address once found stays watched. That is about 19,000 used addresses with five wallets — far
  beyond a personal setup. Past it, syncing pauses (the pill says *Sync paused*) instead of
  retrying.

</details>

---

<a id="8-locking"></a>

## Locking and auto-lock

**Lock** ends your session: background sync stops, the decrypted settings are forgotten, the
history is closed, and you're back on the Unlock page. The server keeps running; **Ctrl-C** stops
it. Stopping the app has the same effect as Lock.

<a id="auto-lock"></a>

If you forget, the app **locks itself** after **15 minutes** without activity by default — set
1 to 720 in [Settings → Security](settings.md#settings--security). There is no "never", on purpose. Every
open dashboard tab then goes to the Unlock page. Time your computer spends asleep counts as time
away: after a closed lid or a suspend longer than the limit, the app is locked when you come back.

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
- **Time asleep counts:** closing the lid or suspending the computer uses up the idle time like
  time away; the first click or key press after a sleep past the limit finds the session locked
  and goes to the Unlock page instead of renewing it.
- The page reports activity at most once a minute, and the app checks every 30 seconds (and
  before handling any request), so the lock comes between the set time and about a minute and a
  half after your last activity (15 → between 15 and 16½ minutes), or at once after a longer
  sleep.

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

- [ ] **`vault.age`** from the [data directory](getting-started.md#where-your-data-lives) — your settings (your
  wallets' default origins and named KYC sources and your Lightning node's macaroon or rune included) **and** the key of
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

> [!WARNING]
> **Put an older `vault.age` or `history.db` back only from the same backup.** Unlocking refuses
> and changes nothing when the history holds wallets (with their labels) or a Lightning history
> that the vault doesn't list: an older `vault.age` beside a newer `history.db`, this vault
> beside an older `history.db`, or a removal begun under an earlier version that didn't finish.
>
> To use the history as it is, put back the `vault.age` or `history.db` from the same moment
> as the other file. To keep this history with this vault — or to finish a removal begun under
> an earlier version — stop the app, move `history.db` (and any `history.db-…` file) aside,
> start the app and unlock, add the missing wallets and your Lightning node again in Settings,
> stop the app, delete the new `history.db` (and any `history.db-…` file), put the old
> `history.db` back, start the app and unlock. Every label is still there. If you removed a
> wallet or Lightning node yourself, remove it again in Settings afterwards.

**Restore on a new machine:** start the app once (it creates the data directory), stop it, then
replace that directory with the **whole data folder from one stopped-app backup**. `history.db`
and every `history.db-…` sidecar must come from that same backup; never mix files from different
moments. Start and unlock.

**Rebuild without a history backup:** put `vault.age` alone into an otherwise empty data
directory, then start and unlock. An empty `history.db` is created and rebuilt by itself; once
the app is live, **import your labels export**. If you import it earlier, some labels may be
ignored until the app is live — import the file again then.

**Start over:** export your labels if you want to keep them, stop the app, then delete (or move)
`vault.age`, `history.db` and any `history.db-…` file next to it from the data directory. The
next start shows the Setup page.

> [!NOTE]
> **After you change your passphrase**, an *older* backup of `vault.age` still opens with the
> passphrase that was current when it was made, and an encrypted labels export still opens with
> the passphrase you gave when you exported it. Keep that in mind, or re-export your labels
> with the current passphrase so one passphrase opens every backup. Use an older vault only
> together with the `history.db` of the same backup (see above).

> [!CAUTION]
> **Never commit or share these files.** They are encrypted, but they describe your whole
> financial history, and a weak passphrase can be brute-forced offline. Treat descriptors as
> private too: one descriptor reveals every address — and so every balance and transaction — of
> that wallet.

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
| `bradar: bradar is already running with this data folder (…)` | Another copy of the app is running with the same data directory — in another terminal, say. Two copies would overwrite each other's settings and history. | Use the one that runs: `bradar --open` (with the same `--data-dir`, if you use one) opens its dashboard in the browser, whatever port it uses, and exits — unless that copy is still starting (it has not written its port yet) or is an older version that writes no port; try again in a moment. Or open its address yourself, or stop it (**Ctrl-C** in its terminal) and start again. |
| `could not open the browser: …; open http://127.0.0.1:<port> yourself` | The system's browser opener (`open` on macOS, `xdg-open` on Linux) could not be started. | Nothing is wrong with B-Radar — it keeps running. Open the printed address in your browser yourself, or install `xdg-open` on Linux and start again. |
| `could not bind 127.0.0.1:3000: … (another B-Radar may already be using port 3000 — …)` | Something already uses the port: most often this app, started earlier with another data directory. | Open the address it names if that is your app; if it is another program, stop it or start with e.g. `--port 3999`. |
| `bradar: --port needs a number from 1 to 65535` | Missing, `0`, too large, or not a plain number. | Use e.g. `--port 3999`. |
| Unlocked, then sent straight back to the unlock page — or the unlock page says *Unlocked, but this browser blocks site storage for this page…* | The dashboard keeps its sign-in key in this site's storage in your browser (only this address and port can read it); the browser refuses to store it, or its site data was cleared. | Allow site data for `127.0.0.1` in the browser's settings and unlock again. |
| A blank or error page (HTTP 403), **Request blocked — open the dashboard at the address the terminal printed …** (setup, unlock) or **This request was blocked: reload the page from http://127.0.0.1:…** (in the dashboard) | Wrong host or port, or an action not sent from the dashboard's own page (`forbidden: request origin not allowed`). It is never a wrong passphrase. | Open `http://127.0.0.1:<port>` or `http://localhost:<port>` with the printed port, reload, and retry. |

### Setup, unlock and saving

| Symptom | Cause | Fix |
|---|---|---|
| **Wrong passphrase — try again.** | Passphrases are case-sensitive. | Changed it recently? Use the new one. Restored an older `vault.age`? Before you unlock, read [Backup and restore](#backup-and-restore): the older vault opens with the passphrase of that time. |
| **Busy — another passphrase check is running (in another tab?). Try again in a moment.** (also *Busy — another setup or unlock is running…* at setup, *Busy — another passphrase check is running…* in Settings) | Another passphrase check is running — another tab, an export, a wrong guess still in its pause (each takes a second or two). | Wait a moment and retry. |
| A descriptor is invalid, the gap limit is out of range, wallets *are the same wallet* or *share addresses* | See [what the app checks](getting-started.md#set-up-your-vault). | Fix the field named in the message. Nothing was saved. |
| *Electrum host must be a v3 onion address: …* · *Tor proxy must be on this machine: …* | Not a 56-character `.onion`, or a proxy elsewhere. | Enter your onion address (port in its own field) and a local proxy, e.g. `127.0.0.1:9050`. |
| **A vault already exists — unlock it instead.** | Setup was submitted while a vault exists; the app never overwrites one. | Reload to get the Unlock page. To start over, see [Backup and restore](#backup-and-restore). |
| *The data folder already holds a history.db, but no vault.age to open it. Nothing was changed. …* (setup) | A `history.db` without its vault is still in the data directory; without that vault nobody can open it. | Put back the `vault.age` it belongs to and unlock — read [Backup and restore](#backup-and-restore) first if that vault is from an older backup — or move `history.db` (and any `history.db-…` file next to it) out of the data directory and run setup again. |
| *the vault opened but the history database didn't: …* (unlock) | `history.db` was made by a different setup (another vault, with another key) or is damaged, so this vault's key can't read it. Backups of the same setup share `history.db`'s key. | Stop the app, move `history.db` away (it holds your labels — keep it), start and unlock, then import your labels export once the app is live. |
| *The history holds data this vault.age doesn't list: … Nothing was changed. …* (unlock) | An older `vault.age` was put back beside a newer `history.db`, this vault beside an older `history.db`, or a removal started under an earlier version didn't finish; the history holds a wallet (with its labels) or a Lightning history this vault doesn't list. | Put back the `vault.age` or `history.db` from the same moment as the other file — everything is still there. Or follow the steps in [Backup and restore](#backup-and-restore) to keep this history with this vault; if you removed a wallet or node yourself, remove it again in Settings afterwards. |
| *could not save the vault: …* (Settings) | The vault file couldn't be written, e.g. disk full. | The previous settings stay in force and nothing was deleted. Free some space and save again. |
| **the save failed unexpectedly; unlock again to continue** (Settings) | An internal error interrupted the save; the app locked itself to be safe. | Unlock: the settings shown are the ones the vault holds. Check them and save again if needed. |
| *This vault needs more work to open than this app allows … Nothing was changed, and the passphrase was not checked. …* (unlock) | The vault's encryption asks for far more computing than any version of this app writes — it wasn't made by this app, or is damaged. | Move `vault.age` and `history.db` aside (keep them) and set up again with your descriptors — the history rebuilds from your node; your labels come back only from a labels export or the old files you kept — or put back a `vault.age` from your backup, reading [Backup and restore](#backup-and-restore) first if it is older than `history.db`. |
| *This vault.age is in an old format that this app no longer opens. Nothing was changed. …* (unlock) | The vault was saved in a format this version doesn't read. Your files are untouched. | Stop the app, move `vault.age` and `history.db` out of the data directory (keep them as a backup), start again and set up with your descriptors — the history rebuilds from your node; your labels come back only from a labels export or the old files you kept. |
| *could not read the vault: vault format N is newer than this app understands (it reads up to M); update the app* (unlock) | The vault was written by a newer version of the app, which this one can't read. Nothing was changed. | Run the newer version again, or put back the whole data folder from your pre-update backup ([Updating the app](getting-started.md#updating-the-app)). Don't start over without your descriptors and a labels export. |
| *The wallet or connection settings saved in this vault aren't accepted: … Nothing was changed. …* (unlock) | A saved descriptor isn't valid or has a key that isn't for mainnet, the Electrum or Lightning host isn't a v3 `.onion`, the Electrum port isn't from 1 to 65535, or the Tor proxy isn't on this computer ([why](getting-started.md#connection)). | As for the old format: move `vault.age` and `history.db` aside and set up again with mainnet descriptors, your onion address and a local proxy. |
| *history.db was written by an older version of this app (schema N) that this one can't upgrade. Nothing was changed. …* (unlock) | The history file is older than this version can convert. Your files are untouched. | Stop the app, move `history.db` (and any `history.db-…` file next to it) out of the data directory, keeping it as a backup; start and unlock — the transactions rebuild by themselves — then import your labels export in **Settings → Data** once the app is live. |
| *history.db was written by a newer version of this app (schema N; this one knows up to M). Nothing was changed. …* (unlock) | You went back to an older version after a newer one had converted the data. | Run the newer version again, or put back the copy of the data folder you made before updating ([Updating the app](getting-started.md#updating-the-app)). Without that copy: stop the app, move `history.db` (and any `history.db-…` file next to it) aside, start and unlock — the transactions rebuild — then import your labels export once the app is live. |

### Sync and the status pill

| Symptom | Cause | Fix |
|---|---|---|
| **Offline — retrying in …** (terminal: `live: offline — retrying in N s`) | Tor isn't running, the node or Electrum server is down, or a flaky circuit. | Usually nothing: it retries by itself. The reason is printed on Overview (under the pending line) and in **Settings → Node**, and is in the pill's tooltip (below). You don't need a rescan: with a Lightning node it deletes the stored Lightning history first. |
| **Sync stopped — Restart**, with `internal error: …` printed on Overview and in **Settings → Node** (also in the pill's tooltip) | A bug stopped background sync. | Click **Restart** (it runs a [rescan](settings.md#rescan-from-scratch): with a Lightning node, the stored Lightning history is deleted first), and please report it. |
| **Sync paused — your wallets need more than 20,000 addresses** (terminal: `live: stopped — more addresses to watch than the app supports`) | Your wallets have more used addresses than the app can watch — about 19,000 or more ([built-in limits](#the-status-pill)) — or a very high gap limit. A server reporting activity your wallets never had can cause it too. | Remove a wallet in **Settings → Wallets** first, or lower the gap limit in **Settings → Node** (addresses the app has found stay watched, so lowering the limit frees only the unused addresses after them); after the save the app catches up again by itself. What is stored stays visible meanwhile. If your wallets can't have that many addresses, check the server is yours. |
| `wallets 'A' and 'B' share an address` | Two wallets cover the same addresses. | Remove one in **Settings → Wallets**. |
| *A rescan is already running, or the connection is restarting after a save — watch the status at the top.* | A rescan, or the reconnect after you saved settings, is under way. | Wait for **Live**, then ask again if needed. |
| **Reconnecting to the app…** | The app was stopped or restarted, or more than four tabs are open. | It retries every few seconds; close extra tabs. |
| The chart says *No history yet* | The first catch-up is still running. | Watch the pill; the chart fills in by itself. |
| Balances look out of date | **Live**: your node hasn't seen the payment yet. **Offline**: see above. | If **Live** and still wrong: **Settings → Data → Rescan from scratch** (with a Lightning node, this deletes the stored payments, invoices and channel transactions first). |
| Sent back to the Unlock page | The app was restarted or locked — by you in another tab, a new unlock elsewhere, or auto-lock (terminal: `locked after inactivity`). | Unlock again. |
| *Couldn't read local history: …* | The local database couldn't be read. | Lock, restart, unlock. If it persists, rebuild the history (last row). |
| `history: ownership check failed (retried at next unlock): …` | The unlock-time housekeeping ([removing a wallet](settings.md#settings--wallets)) failed; nothing was deleted. | It retries at every unlock. If it keeps failing, rebuild the history (last row). |
| **To rebuild the history** | — | Export your labels if you can, stop the app, move `history.db` and any `history.db-…` file next to it out of the data directory, start and unlock (the transactions rebuild by themselves), then import the labels export once the app is live. |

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
| `address walk reached index 100000 without finding the gap limit …` | The [safety limit](getting-started.md#set-up-your-vault); most likely the server reports every address as used. |
| An error about a descriptor or key | A mistyped descriptor: fix it in **Settings → Wallets**. |

</details>

### Lightning

| Symptom | Cause | Fix |
|---|---|---|
| *This macaroon allows more than this app reads (…), so it is refused …* (LND saving) | You chose `admin.macaroon`, `readonly.macaroon` or another broad one. | Bake one with the command in [Connect your Lightning node](settings.md#connect-your-lightning-node). Nothing was saved. |
| *This isn't an LND macaroon this app can read …* (LND saving) | Not a macaroon, or its hex was cut short when pasting. | Choose the file instead, or copy the whole hex. |
| *This macaroon doesn't allow GetInfo …* (LND saving) | It was baked without `uri:/lnrpc.Lightning/GetInfo`. | Bake it again with all eight calls. |
| *This rune doesn't limit its methods to a list of the seven reads …* (CLN saving) | You used `readonly`, an unrestricted rune, or a prefix / contains / not-equal / mixed method rule. | Create a new rune with the command in [Connect your Lightning node](settings.md#connect-your-lightning-node). Nothing was saved. |
| *This isn't a Core Lightning rune this app can read …* (CLN saving) | Not a rune, or the string was cut short when pasting. | Copy the whole rune string `lightning-cli createrune` printed, or create one again. |
| *This rune has no unique id …* / *This rune doesn't allow getinfo …* (CLN saving) | It wasn't created by the app's `createrune` command. | Use the exact create command in [Connect your Lightning node](settings.md#connect-your-lightning-node). |
| *a Core Lightning node uses a rune, not a macaroon* / *an LND node uses a macaroon, not a rune* | A credential for the other node kind was entered. | Enter the selected kind's credential, or choose the other **Node software**. Nothing was saved. |
| *Lightning node host must be a v3 onion address …* | The address isn't a 56-character `.onion` (the app reaches your node only through Tor). | Enter your node's REST onion address; the port goes in its own field. |
| **Macaroon refused** (LND) — *Your node refused the macaroon: …* | The node doesn't accept it any more (its root key was deleted, or it expired). | Bake a new one and save it. |
| **Rune refused** (Core Lightning) — *Your node refused the rune: …* | The node doesn't accept it any more (it was blacklisted, or it expired). | Create a new one with the command and save it. |
| **Offline** — *the node's TLS certificate isn't the one you entered …* | LND or Core Lightning made a new certificate (it renews it when it expires). | Paste its current `tls.cert` (LND) or `server.pem` (Core Lightning) in Settings → Node (Lightning → Change) and save. |
| **Offline** — *tor: could not reach your Lightning node: …* | Tor isn't running, the node is down, or the address or port is wrong. | It retries by itself. Check the onion address and the REST port (often `8080` for LND, `3010` for Core Lightning). |
| **Offline** — *your Lightning node didn't answer within 90 s* | A slow Tor circuit or a busy node. | Usually nothing: it retries by itself. |
| A section, the payments line or Activity says *Your macaroon doesn't allow …* (LND) / *Your rune doesn't allow …* (Core Lightning) | The credential has only some of the reads (e.g. the five channel reads, or a rune without `listsendpays` / `listinvoices` / `decode`). | Bake a macaroon or create a rune with all the reads if you want that section or your payments ([Lightning payments](lightning.md#lightning-payments)). |
| *Your Lightning rows may be incomplete — the Lightning tab says why* (Activity) | One of the payments or invoices lists couldn't be read or stored. | Open the Lightning tab and read the reason under *Payments and invoices → Activity*. A missing permission is explained in Activity itself (row above). |
| *Your payments couldn't be stored (…)* or *Your invoices couldn't be stored (…)* (under *Payments and invoices → Activity*) | The app couldn't write the copied payments or invoices to `history.db`; the reason in parentheses names the error. | Check that the data folder and `history.db` have free space and can be written. The app tries again at its next refresh. |
| *Your node numbers its payments differently than before: its database was moved or rebuilt. …* or the same for **invoices** (under *Payments and invoices → Activity*, and Activity says *Your Lightning rows may be incomplete*) | The node's list numbering changed while its key stayed the same — LND's database moved to native SQL, a rebuild from the seed, a payment database replaced, or deleting all payments on LND's SQLite database (new payments then start from 1). The app stopped that list rather than miss entries, store some twice or mark open invoices canceled. Once the app has noticed, nothing stored is changed. | Read what the message says a rescan deletes, then click **Settings → Data → Rescan from scratch** to delete the stored Lightning history (payments, invoices and channel transactions) and copy the node's lists again; entries the node doesn't list are then gone. Nothing is deleted until you confirm the rescan. |
| *Your macaroon doesn't allow ListAccounts …* (LND, Watch the node's on-chain wallet) | The macaroon was baked without `uri:/walletrpc.WalletKit/ListAccounts`. | Bake one with all eight ([Connect your Lightning node](settings.md#connect-your-lightning-node)) and save it. |
| *The node's on-chain wallet is unavailable on Core Lightning* (Watch the node's on-chain wallet) | Core Lightning has no watch-only descriptor or xpub for its on-chain wallet. | Expected: nothing can be imported that way with Core Lightning; your other wallets stay. |
| *Its key is for a test network; this app watches mainnet only.* | Your node runs on testnet, signet or regtest. | Nothing to watch: the app is for mainnet. |
| *Your node derived N receive addresses; set the gap limit to at least M.* | Your node handed out more unused addresses than a walk with your gap limit reaches. | Raise the gap limit in [Settings → Node](settings.md#settings--node). |
| Channel transactions aren't tagged in Activity | The node's channel lists weren't read yet, or the credential doesn't allow them. | Wait a minute after connecting; with all reads allowed (LND's eight calls, Core Lightning's seven methods) they are tagged. |
| *Your node's payment list doesn't page the way this app reads it …* | Your node answered a page of payments or invoices out of its documented order (an unusual node version or a proxy in between). | Nothing is stored from that page; the rest keeps working. Tell the app's maintainer your node's version. |
| *Your node's payment list has … out of range, so it isn't shown* | A payment or invoice with a value the app refuses (an impossible amount or time). | Nothing of that page is stored; it is asked again at the next refresh. |
