# User guide: Settings

[The user guide](../user-guide.md) — the opening, Start here and the contents.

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

![The Electrum form open after Change: the gap limit set to 1000, Save connection and Cancel, then the box under it — "Save the Electrum connection: fakenodefa…kenode.onion:50001 through the Tor proxy 127.0.0.1:…, gap limit 1000. Enter your passphrase to confirm.", a Passphrase field, Save and Cancel](../images/settings-ask.png)

While a save runs, the box's button reads **Saving…** — it can take a few seconds, because the
connection to your node stops and starts again with the saved settings. Then, next to the
section's Save button (or its summary line): *✓ Saved at 14:05 — reconnecting to your node with
the new settings.* (for Wallets: *…with your wallets as saved.*; for Security and Privacy:
*…reconnecting to your node.*; for Lightning: *…connecting to your Lightning node.*). It stays
until you change something in that section or save it again.

![The Electrum summary line after a save: "Live · fakenodefa…kenode.onion:50001 · Tor 127.0.0.1:… · gap limit 1000", Change, and under it "✓ Saved at HH:MM — reconnecting to your node with the new settings."](../images/settings-saved.png)

**Remove sits in a danger area.** Removing a wallet, or your Lightning node, is never next to an
ordinary button: it is at the bottom of its form or section, under an amber line, and asks
inline before anything happens.

<details>
<summary><b>How saving works</b></summary>

- A save sends only that section's changes; unsaved typing elsewhere is never saved by accident
  and stays in its form. Only the saved section's fields take the stored values again.
- The page refuses beside **Save**, before the passphrase is asked, a number the app could not
  read: a fraction, a negative number, a port above 65535, or a number too large to read. The
  message names the field's range. A number the app can read but outside the allowed range is
  refused by the app in the passphrase box, with its reason.
- The app first checks the passphrase really opens the current vault (so a typo can't
  re-encrypt it under a passphrase you don't know). A wrong one shows **Wrong passphrase.**
  after the same pause as unlocking. *This request was blocked: reload the page from
  http://127.0.0.1:…* means the app refused the request as coming from another site — not a
  wrong passphrase: reload the dashboard from the address the terminal printed.
- Edits are checked as at setup: at least one wallet, valid wildcard descriptors, gap limit
  1–1000, auto-lock 1–720 minutes, dust threshold 1–100,000 sats, a local proxy and a v3 onion
  (for a Lightning node too, plus [its credential](#connect-your-lightning-node) — an LND
  macaroon or a Core Lightning rune). What the page
  can check is said next to the Save button before the passphrase is asked; what the app
  refuses is said in the passphrase box, and nothing is saved.
- The vault file is replaced atomically: even a crash mid-save leaves the previous one intact.
- Once started, a save runs to the end even if you close the tab or lose the connection;
  reload to see the settings in force. If the settings have changed since the page read them —
  another save changed them (for example in another tab or window), or a save's answer was
  lost — the save changes nothing: the page loads the current settings again and says so;
  anything typed in the forms may be lost, and you make your change again.
- Background sync pauses while saving, then restarts with the new settings and catches up — so
  a new wallet's history builds by itself.
- A labels import waiting for its confirmation is dropped by a save: choose the file again.

</details>

### Settings → Wallets

![Settings → Wallets: Savings and Family vault each with name, type, shortened descriptor, first receive address (the multisig one adds "verify it on your coordinator") and Edit; Spending open in its editor — Name, Descriptor, Origin set to KYC with "For this wallet's coins whose labels have no #kyc or #nokyc tag.", the optional Source field with its hint, Done, and at the bottom the danger area "Remove this wallet — When you save, its stored history and its labels are deleted from this device." with Remove wallet…; then Add wallet and Save wallets](../images/settings-wallets.png)

- Each wallet shows its name, **type**, descriptor (shortened; hover for all of it) and **First
  receive address** — compare it with your wallet software (*verify it on your coordinator* for
  a multisig). A wallet that is only a change chain shows its **First change address** instead.
- A wallet of your Lightning node carries a **Lightning node** tag. It is set when you add or
  mark the wallet from [Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet), and
  it stays when you rename the wallet or set its origin or source. It keeps the wallet out of
  [Receive](everyday-use.md#receive).
- **Edit** opens a wallet's editor: rename it, change its descriptor, set its **Origin** and —
  with KYC chosen — its optional **Source**; **Done** closes it. **Add wallet** adds one. Then
  **Save wallets** and your passphrase.
- **Done is not a save.** A wallet whose draft differs from the stored one carries a **not saved**
  tag on its row, and beside **Save wallets** the line *Changes not saved yet: press Save wallets
  to keep them.* says so. A removed wallet shows that line alone. Both go when you save, or when
  the wallet is back to its stored values. A reload or lock drops the unsaved changes.
- **Remove** is at the bottom of a wallet's editor: **Remove wallet…** asks *Remove 'Spending'?
  When you save, its stored history and its labels are deleted from this device.* — **Remove**
  takes it out of the list, **Cancel** or **Escape** keeps it. Nothing is deleted until you save.
- **Origin** (**Unknown** · **KYC** · **non-KYC**) is the wallet's default
  [origin](everyday-use.md#origin-kyc-or-non-kyc): every coin of the wallet whose labels have no `#kyc` or
  `#nokyc` tag takes it. A wallet with a default shows it on its row. Changing it deletes
  nothing.
- With **KYC** chosen, an optional **Source** field names the KYC source of that whole wallet
  (an exchange, a broker), for example `exchange-a`; a wallet that names one shows it on its
  row next to its origin. It follows the [label editor's name rule](everyday-use.md#origin-kyc-or-non-kyc):
  1 to 32 letters, digits, `-` or `_`, upper and lower case the same, and the field suggests the
  names already used in your labels or as a wallet's default source. Clearing it leaves KYC
  with **Source not named**. Choosing an origin other than KYC hides the field and clears the
  name. The coins of the wallet without a tag are then linked to that source in
  [coin privacy](everyday-use.md#coin-privacy); a tag on a coin still wins. Changing the source
  deletes nothing, starts no rescan, and the privacy notes follow.
- If syncing paused because your wallets need more addresses watched than the app supports, a
  note at the top of this section says so, with the number, until a save brings them under it
  (see [Troubleshooting](maintenance.md#sync-and-the-status-pill)).
- With a Lightning node connected, the section ends with
  [Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet).

The app knows each wallet by its **descriptor**, not its name or place:

| Change | What happens |
|---|---|
| **Rename or reorder** | Always safe; coins stay with their wallet. |
| **Set its origin or source** | Always safe; the coin privacy notes follow. |
| **Add a wallet** (or raise the gap limit) | Nothing to do: after the save the app catches up and builds the new history. |
| **Lower the gap limit** | Addresses the app has found stay watched; only unused addresses past the new window are left out. |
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

Shown once a [Lightning node is connected](#connect-your-lightning-node). With **LND**, your node
keeps an on-chain wallet of its own: the coins it opens channels with and gets back when channels
close. The app can watch it like any other wallet — you choose, once, and save.

With **Core Lightning**, the node's on-chain wallet is **unavailable on Core Lightning**: Core
Lightning has no watch-only descriptor or xpub for it, only addresses it already issued, so this
app shows that plain reason in the section and does not ask for accounts or guess a descriptor.
Nothing is imported or changed; your other wallets stay as they are.

![Watch the node's on-chain wallet with a Core Lightning node: the plain note that the node's on-chain wallet is unavailable on Core Lightning, with no Read the node's accounts button, accounts, tickboxes or macaroon command](../images/settings-wallets-cln.png)

**With LND:**

1. Under **Watch the node's on-chain wallet**, click **Read the node's accounts**. The app asks
   your node for its wallet's account keys (public keys only) — now, and only when you click.
2. Each account is listed with its type, its path and how many receive and change addresses
   your node has used, and the wallet(s) the app would add (their descriptors):

   ![Watch the node's on-chain wallet: the node's accounts — its Nested SegWit account as two wallets (receive, and its Native SegWit change), Native SegWit and Taproot already watched as Savings and Spending, each with "mark as the node's wallet" ticked, the imported keys skipped with the reason, and the note that Receive leaves the node's wallets out](../images/settings-lightning-import.png)

   - **Native SegWit**, **Taproot** (and Nested SegWit) accounts become one wallet each, named
     e.g. *Node · Native SegWit*.
   - LND's **Nested SegWit** account gives receive addresses of one type and change of another,
     so it becomes **two wallets**: *Node · Nested SegWit · receive* and *Node · Native SegWit ·
     change* — only if your node has used an address in it.
   - **Already watched as …** — a wallet you have already, with the same key and address type:
     not added again.
   - **Already watched as … — mark as the node's wallet** — a wallet you have already that
     doesn't say yet that it belongs to your node (added by hand, for example). Its tick marks it:
     it gets the [Lightning node tag](#settings--wallets), [Receive](everyday-use.md#receive) leaves it out, and
     for the change wallet of the Nested SegWit account, its coins count as
     [change](everyday-use.md#activity). Its descriptor, history and labels stay as they are.
   - An account the app can't watch says why (single imported keys; an address type it doesn't
     know; a key for a test network — the app watches mainnet only).
   - *watch-only on your node* marks an account your node only watches itself.
3. Untick what you don't want, click **Watch the ticked wallets** and confirm with your
   passphrase. They are saved like any wallet (*✓ Saved*), marked as your node's (the
   **Lightning node** tag), and the app catches up with them. Rename them, or give them a
   default origin, like any other wallet. Nothing is added or marked until you save. Saving
   these keeps what is not saved yet in this section: edits, added and removed wallets stay in
   the list as pending, and the newly watched wallets (and the **Lightning node** marks on ones
   already in the list) appear beside them.

**The gap limit.** Your node may have handed out many addresses nobody paid yet. If it used
more than the app's [gap limit](#settings--node) can reach, the list says so — *Your node
derived 35 receive addresses; set the gap limit to at least 35* — with a button that opens the
setting. Raise it there, or the app may miss some of your node's coins.

Take new addresses for your node's wallet **from your node** (for example `lncli newaddress
p2tr`): [Receive](everyday-use.md#receive) leaves the node's wallets out, because your node only sees payments
to addresses it derived itself.

With LND, a macaroon without `ListAccounts` keeps working for everything else; the button then
says *Your macaroon doesn't allow ListAccounts* and shows the commands. Bake one with the eight
calls ([below](#connect-your-lightning-node)) and save it.

### Settings → Node

Your Electrum server, and your Lightning node if you connect one. Once each is set up, it is a
**summary line** — its state, where it is, and how it is reached — with **Change**, which opens
its form (**Cancel** closes it with the stored values back in).

![Settings → Node with both set up: Electrum server — "Live · fakenodefa…kenode.onion:50001 · Tor 127.0.0.1:… · gap limit 1000" with Change; Lightning — "Connected · fakenodefa…kenode.onion:8080 · LND · macaroon set · 8 of 8 calls allowed · any certificate for this onion" with Change; at the bottom the danger area "Remove the Lightning node" with Remove Lightning node…](../images/settings-node.png)

**Electrum server.** The same fields as at [setup](getting-started.md#set-up-your-vault): Tor proxy, Electrum
port, onion address and gap limit. The gap limit's hint on the page says what it does: how many
unused addresses in a row the app looks past before it stops. **Save connection**, then your
passphrase. The summary line shows the connection's state; while it is offline or stopped, the
reason is printed under the summary line.

**Lightning.** The summary line says what is stored and which node kind it is: the connection's
state, where your node is, whether it has a macaroon (LND) or rune (Core Lightning), how many of
the app's calls its credential allows, and whether a certificate is pinned. The credential and
the certificate themselves are never shown again — only kept, encrypted, in your vault. A Core
Lightning rune that lacks a read names the missing call and says to create a new rune; the
on-chain wallet's *unavailable on Core Lightning* reason is not counted as a missing call. With
no node yet, choose **Node software** — **LND** or **Core Lightning** — and the three steps below
follow the choice:

![Settings → Node with a Core Lightning node connected: Electrum server summary and Change, then Lightning — "Connected · fakenodefa…kenode.onion:3010 · Core Lightning · rune set · 5 of 5 calls allowed · any certificate for this onion" with Change, and the danger area "Remove the Lightning node"](../images/settings-node-cln.png)

![Settings → Node without a Lightning node: Node software set to LND, the Electrum summary line with Change, then Lightning as three numbered steps — 1 Where your node is (lndconnect link with Fill in from the link, the amber warning that an lndconnect link from Umbrel carries the admin macaroon, Node onion address, REST port, TLS certificate behind a disclosure), 2 Bake a macaroon that can only read (an lncli / Umbrel switch, the command, Copy command), 3 Give the app the macaroon (Choose macaroon file… or paste its hex, Save Lightning node)](../images/settings-node-setup.png)

With **Core Lightning** chosen, the form shows its fields and rune command instead:

![Settings → Node with Core Lightning chosen: 1 Where your node is (onion address, REST port, TLS certificate behind a disclosure labelled server.pem), 2 Create a rune that can only read (the lightning-cli createrune command and Copy command), 3 Give the app the rune (Rune field, Save Lightning node)](../images/settings-node-setup-cln.png)

<a id="connect-your-lightning-node"></a>

#### Connect your Lightning node

You can connect one Lightning node at a time: **LND** with its **REST interface**, or **Core
Lightning** with **clnrest** — each reachable as a **Tor onion service** (on Umbrel and most node
packages it is: the address ends in `.onion`; LND's REST port is usually `8080`, clnrest's usually
`3010`). The app reaches it through the **Tor proxy** of the Electrum connection. Choose **Node
software** at the top of the Lightning form: **LND** or **Core Lightning**.

1. **Where your node is.** Enter its **onion address** and **REST port**.
   - For **LND**, you can instead paste an **lndconnect link** (`lndconnect://…`) and click
     **Fill in from the link**: the app takes the address, the port and the certificate from it
     and clears the field at once.
   - Optionally open **TLS certificate** and paste the node's certificate (the whole
     `-----BEGIN CERTIFICATE-----` block): LND's `tls.cert`, or Core Lightning's `server.pem`. The
     app then talks only to a node holding that exact certificate. Without one, any certificate is
     accepted for this onion address — the onion address itself already proves it is your node,
     and the connection is encrypted either way.

**LND — the macaroon steps**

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
   first; then the [Lightning](lightning.md#lightning) tab and the Overview card fill in within a few
   seconds — over Tor, the first answer can take longer.

**Core Lightning — the rune steps**

2. **Create a rune that can only read.** A rune is a key to your node. This app accepts only
   one whose single restriction limits it to exactly the seven reads it makes — the node's info,
   its channels and their balances, closed channels and their chain moves, payments, and invoices
   and their decoding — and nothing that can spend, create an invoice or change the node. Core
   Lightning **v25.09.3 or newer** is required (run the current patched release operationally).
   On your node, run:

   ```sh
   lightning-cli createrune restrictions='[["method=getinfo","method=listpeerchannels","method=listclosedchannels","method=listchainmoves","method=listsendpays","method=listinvoices","method=decode"]]'
   ```

   The outer array is one restriction and the inner array is the methods allowed by it; separate
   restrictions are ANDed and would allow nothing. The command prints the rune string and its
   unique id. **Copy command** copies the one shown.
3. **Give the app the rune:** paste the rune string (the base64 text) into **Rune**, then **Save
   Lightning node** and your passphrase. The app checks the rune first; then the
   [Lightning](lightning.md#lightning) tab and the Overview card fill in within a few seconds —
   over Tor, the first answer can take longer.

> [!WARNING]
> **An lndconnect link from Umbrel carries your *admin* macaroon** — full control of your node,
> including spending your Lightning funds. This app never uses it: it reads only the address,
> port and certificate from the link, and the macaroon in it never leaves the page. **Never
> share that link**, and don't keep it in a note, a chat or a screenshot.

**What the macaroon check refuses (LND)** — with the reason, and the bake command above:

| Macaroon | Why it is refused |
|---|---|
| `admin.macaroon` | It can spend, open and close channels, and change your node. |
| `readonly.macaroon` | It reads far more: on-chain addresses and transactions, the node's wallet, peers and more. |
| One with entity permissions, e.g. `offchain:read` | Same: a whole area of your node, not eight calls. |
| One that adds any other call, even read-only | The app keeps only what it uses. |
| One without `GetInfo` | The app needs it to tell whether your node is reachable and in sync. |

A macaroon with only **some** of the eight calls (and `GetInfo`) is accepted: what it doesn't
allow simply isn't shown. Expiry and IP restrictions on the macaroon are fine.

**What the rune check refuses (Core Lightning)** — with the reason, and the create command above:

| Rune | Why it is refused |
|---|---|
| The `readonly` shortcut | It allows almost every `list*` / `get*` method and `summary`, not just the seven reads. |
| An unrestricted rune | It can call anything on your node. |
| A prefix, contains, not-equal or mixed method rule | It could allow methods outside the seven reads. |
| No unique id (`=<n>` first), or a non-numeric one | The rune can't be blacklisted on your node. |
| One without `getinfo` | The app needs it to tell whether your node is reachable and in sync. |

A rune with only **some** of the seven reads (and `getinfo`) is accepted: the missing reads are
named on the page. Other valid restrictions — an expiry, a rate limit, a peer lock — are
accepted, because restrictions are ANDed and can only narrow what a rune may do.

**Change or remove it.** **Change** opens the form with the stored node's kind. To change the
address or port, edit them and save — the stored credential and certificate are kept unless you
enter new ones. To use a new credential or certificate, add it and save. To switch between LND and
Core Lightning, choose the other **Node software** and enter that kind's credential: the old
kind's credential and any pinned certificate are not carried across. **Changing to a different
node (a different pubkey) deletes the old node's stored payments, invoices and channel
transactions before the app rebuilds history from the new node; the new node cannot reconstruct
the old node's history.** When you change the address or switch between LND and Core Lightning,
the save confirmation warns that if this is a different node, its stored payments, invoices and
channel transactions are deleted. If that
history matters, [back up the whole data folder with the app
stopped](maintenance.md#backup-and-restore) **before saving the change**. Changing only the
credential or certificate of the **same node (same pubkey)** keeps its history. **Remove
Lightning node…**, in the danger area at the bottom of the section, asks *Remove your Lightning
node from this app?* with the passphrase field and **Remove**: it deletes the address, the
credential (macaroon or rune) and certificate from the vault, and the payments, invoices and
channel transactions copied from that node from `history.db`; nothing changes on your node. The
hint above the button and the question name the credential and say that those stored rows are
deleted too.
Wallets you added with [Watch the node's on-chain wallet](#watch-the-nodes-on-chain-wallet) (an
LND feature) stay, with their descriptors, history and labels, and keep the **Lightning node**
tag: [Receive](everyday-use.md#receive) still doesn't offer them, so take their addresses from
your node (for example `lncli newaddress p2tr`). Remove them in Settings → Wallets if you want.
To revoke this app's access on the node itself, delete its macaroon's root key there (LND:
`lncli deletemacaroonid`) or blacklist the rune on your node by its unique id (Core Lightning).

### Settings → Privacy

![Settings → Privacy: "Treat incoming coins below this as possible dust (sats)" set to 1000, its hint, the ticked box "Check how the payments you made were spent next" with its sentence on what your server is asked, and Save privacy settings](../images/settings-privacy.png)

- **Treat incoming coins below this as possible dust (sats)** — 1 to 100,000, default 1,000.
  A coin from someone else below it gets the *tiny coin* note in its
  [privacy notes](everyday-use.md#privacy-notes).
- **Check how the payments you made were spent next** — on by default. It lets the app tell
  whether your change can be picked out by [how each output was spent
  next](everyday-use.md#change-found-by-its-next-spend). Your own Electrum server is asked about the addresses
  you paid — addresses it already sees in your own transactions — at most 100 an hour, over Tor,
  through the connection the app already keeps. Off: nothing is asked; the answers already
  stored are kept and still used, until a rescan from scratch deletes them, and the Privacy tab
  says *Checking how your payments were spent next is off*.
- **Save privacy settings**, then your passphrase.
- The privacy notes are worked out on this device from your own history (and, with the box
  above ticked, from your server's answers about the addresses you paid).

<a id="changing-your-passphrase"></a>

### Settings → Security

![Settings → Security: "Auto-lock after (minutes without activity)" with Save auto-lock, then Change passphrase with Current passphrase, New passphrase and Confirm new passphrase](../images/settings-security.png)

- **Auto-lock after (minutes without activity)** — 1 to 720, default 15; **Save auto-lock**,
  then your passphrase. See [Locking and auto-lock](maintenance.md#locking-and-auto-lock).
- **Change passphrase** — your **Current passphrase**, a **New passphrase** (12+ characters)
  and **Confirm new passphrase**, then **Change passphrase**. The current passphrase is its
  confirmation, so nothing more is asked. Only the vault is re-encrypted (the history key lives
  inside it), so it is quick and you stay signed in. The result — *✓ Passphrase changed — use
  the new one next time you unlock.* — stays beside the button until the next try.

<details>
<summary><b>Change passphrase: every message</b></summary>

| Message | Meaning |
|---|---|
| *✓ Passphrase changed — use the new one next time you unlock.* (beside the button) | Done. Only the new passphrase unlocks from now on. |
| **Current passphrase is wrong.** | After the usual pause. Nothing changed. |
| *Enter your current passphrase.* · *Choose a new passphrase of at least 12 characters.* · *The new passphrase and its confirmation don't match.* | Fix the field; nothing changed. |
| **Busy — another passphrase check is running. Try again in a moment.** | Wait a moment and retry. |

Old backups of `vault.age` still open with the **old** passphrase: see
[Backup and restore](maintenance.md#backup-and-restore). Put one back only together with the
`history.db` of the same backup.

</details>

### Settings → Data

Your labels, and Rescan from scratch.

![Settings → Data: Labels — "N labels on this device · N transactions · 1 coin · 1 address", the Export choices (Encrypted with your passphrase, recommended, or Plain text BIP329) and Export labels…; Import, with a preview of a chosen file: 2 new, 1 replace a label you have, 1 ignored, 1 shortened, the replacement "Salary — October → Salary — October (with bonus)", and Import 3 labels / Cancel; then Rescan from scratch, with its confirmation "Re-check every address with your node now?" and the Rescan and Cancel buttons](../images/settings-data.png)

<a id="labels-export-and-import"></a>

#### Labels: export and import

The summary line counts your labels, e.g. *142 labels on this device · 96 transactions · 31
coins · 15 addresses*. If the counts can't be read, the line says why (*Couldn't count your
labels: …*).

**Export** writes all your labels in **BIP329** — the format Sparrow, Nunchuk and other wallets
read — as a browser download. Choose the format, click **Export labels…** and confirm with your
passphrase:

| Choice | File | Use it for |
|---|---|---|
| **Encrypted with your passphrase** (recommended) | `bradar-labels-YYYY-MM-DD.jsonl.age` | Your backup. This app imports it; `age -d file.jsonl.age > file.jsonl` opens it too. |
| **Plain text (BIP329)** | `bradar-labels-YYYY-MM-DD.jsonl` | Importing into another wallet. |

The date is today's in UTC. The app writes nothing to disk: the download is the only copy.
An export over the import limits (64 MB or 500,000 lines) still downloads in full, with a
warning on the page: keep it, and to import it back with this app, decrypt it if it is
encrypted and split it into files under the limits.

> [!WARNING]
> **Anyone who gets a plain-text export can read it.** It lists your transactions, addresses and
> amounts with your labels, including the names of your sources — enough to link them to you.
> Delete it once you've imported it elsewhere.

**Import** reads a BIP329 file from this app, Sparrow or another wallet, plain or encrypted
(`.age`, with any passphrase — the page asks for it, then **Open file**). Click **Import
labels…** and choose the file; the app shows **what would change** before anything does:

- **new** — labels for things that have none yet;
- **replace a label you have** — listed *old → new*;
- **ignored — not in your wallets** — anything not provably yours (another wallet's, a testnet
  address, a type this app doesn't use, a malformed reference), empty labels, and lines with
  only an origin for an item with nothing stored;
- **shortened to 255 characters**;
- sometimes also **origin / spendable changes** and **already the same**.

When the app isn't live yet and something was ignored, the preview also says *Some labels may
be yours: the app hasn't finished syncing, so import this file again once the app is live.*

**Import N labels** writes them all at once (or nothing, if something fails); **Cancel** drops
the preview. Each record is checked against your wallets once more when you confirm: if you
removed a wallet in between, its labels are not written, and the result beside **Import
labels…** says so — *Imported 3 labels · 2 no longer match your wallets*. It stays on the page
until you choose a file again. If nothing would change, the page says *Nothing to import: these
labels are already here, or not for your wallets.* A refused file leaves its reason beside the
import; fix it and choose the same file again (the file field is emptied once the file is read,
so choosing the same file works).

<details>
<summary><b>Export and import details and limits</b></summary>

- The export asks for your passphrase, checked like any save (**Wrong passphrase.** after a
  pause); an encrypted file you import asks for its own.
- Besides each label, an export holds what BIP329 suggests and the app knows: the wallet's
  *origin* (script type and key origin, no key), the block height (only at 6+ confirmations
  and only while Live), time, fee and amount, an address's derivation path (the descriptor's own
  path steps; left out when a multisig's keys take different steps or a key has no wildcard) and
  the heights it was used at (only at 6+ confirmations, and left out while the app isn't Live
  because an empty list means the address is unused for confirmed transactions).
- A preview is valid for 10 minutes and once only; locking or saving your settings drops it.
- A record without a label leaves your label alone (BIP329's rule); on an item you already have,
  its origin still applies and is written back at the next export. An origin-only record for an
  item with nothing stored is ignored. Records for inputs or for your wallets' extended keys are
  kept and written back too, though not shown. When a file has several lines for the same item,
  they are merged field by field: a later label, origin or spendable value replaces an earlier
  one, while an omitted field leaves the earlier value.
- Limits: **64 MB** and **500,000 lines** per file. A line that isn't valid BIP329 JSON stops
  the import with its number (*line 12: not valid JSON*); nothing is imported.
- An encrypted file set to more decryption work than an `age -p` file (2¹⁸) is refused —
  re-encrypt it with `age -p`, or import it as plain text.

</details>

<a id="rescan-from-scratch"></a>

#### Rescan from scratch

Rarely needed; use it **if something looks wrong**, or when a spend shows no
[fingerprint](everyday-use.md#a-spends-fingerprint). The app forgets the stored state of every address,
re-reads every address's history and fetches every transaction again, fixing whatever differs
and filling in any details missing. With a Lightning node configured, **its stored payments,
invoices and channel transactions are deleted first**, then fetched again from the node. Those
Lightning entries can disappear at once and remain missing while the node cannot answer.
Entries your node no longer has don't come back.
**Rescan from scratch…** asks first; confirm with **Rescan**, or **Cancel** or **Escape** to
close the question, and watch the status pill. Your
**on-chain transactions and labels stay**; nothing on-chain is deleted. Over Tor it can take a
few minutes. If you lock (or the app locks itself) before it finishes,
it carries on at the next unlock. Asking again meanwhile says *A rescan is already running, or
the connection is restarting after a save — watch the status at the top.*
