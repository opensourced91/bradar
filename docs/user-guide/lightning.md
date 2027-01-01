# User guide: Lightning

[The user guide](../user-guide.md) — the opening, Start here and the contents.

## Lightning

Your own Lightning node, **read-only**: its channels and balances, and your
[payments and invoices](#lightning-payments), fetched over Tor about once a minute while the app
is unlocked. The channels and balances are kept in memory only — the tab shows what your node
said last; your payments, invoices and channel transactions are stored in the encrypted
`history.db`, so [Activity](everyday-use.md#activity) lists them without asking your node each time. To connect
one, see [Connect your Lightning node](settings.md#connect-your-lightning-node).

![The Lightning tab with a Core Lightning node: "Connected · block N · last contact a few seconds ago"; the node's card (name, shortened key, version, network, active/inactive/pending channels, synced with the chain); Balance with Can send and Can receive in sats, a bar, what is opening and in flight, and the line "Payments and invoices → Activity"; three channels — the inactive one first, then by capacity — each with its shortened peer key, its capacity, a bar and Can send / Can receive (one private); Opening and closing with an opening, a closing and a force-closing channel, the locked amounts marked approximate and the force-close's sweep wait; Closed channels](../images/lightning.png)

**What you see**

- **The state** at the top:

  | State | Meaning |
  |---|---|
  | **Connected · block N** | Your node answered and is in sync with the chain. *last contact …* says when. |
  | **Syncing with the chain · block N** | Your node answered but is still catching up with the chain: its balances may be behind. |
  | **Offline — retrying in …** | No answer (Tor, the node, the onion): the app retries by itself, sooner first, then every few minutes. The last data stays shown, with the reason. |
  | **Macaroon refused** (LND) / **Rune refused** (Core Lightning) | Your node didn't accept the macaroon or rune (e.g. it was deleted on the node, or it isn't one the app keeps). The text says why and how to bake a new macaroon or create a new rune. |
  | **No Lightning node connected** | Nothing to show yet: **Open Settings → Node**. |

- **Your node** — its name (alias), key, version, network, how many channels are active,
  inactive and pending, and whether it is synced with the chain and — when the node reports it —
  the network graph; then *N privacy findings · see Privacy*, a link to
  [Your Lightning node](privacy.md#your-lightning-node).
- **Balance** — **Can send** (outbound: what your node can send from all your channels; on
  Core Lightning this leaves out the channel reserve and, for a channel you opened, the fee the
  node keeps aside for the closing (commitment) transaction, so it can be a little less than the
  Lightning amount in the [total on Overview](everyday-use.md#overview)) and **Can receive**
  (inbound: the other side), with a bar showing the split; channels still opening and payments
  in flight are listed under it when there are any. *In flight* splits the money in HTLCs into
  **out** (what you are sending) and **in** (what is arriving). Under it, *Payments and invoices →
  Activity* leads to your payments and invoices in Activity; while the app copies your history
  the first time, it says how far it is. If a payments or invoices list can't be read or stored,
  or the credential doesn't allow it, its reason is shown under that line.
- **Channels** — one row per open channel: the peer's name (or its shortened key), *private*
  or *inactive* when so, the capacity, and a bar of your side (orange) against theirs. Inactive
  channels come first, then the largest; beyond five, **Show N more channels** lists the rest.
- **Opening and closing** — channels being opened or closed: what is yours, what is on its way
  back on-chain, and for a force-close how many blocks until you can sweep it (or that you can
  sweep it now). A cooperative close whose transaction confirmed still reads *Closing* until the
  node forgets the channel, with nothing on its way back; a forced close reads *Force-closing*,
  even when both sides had agreed on a cooperative close (a rune without `listchainmoves` can't
  tell which transaction confirmed: see the note below). After a force close's main output is
  swept, nothing is shown as waiting to unlock. Core Lightning's locked amount is approximate —
  fees and pending HTLCs aren't counted — and the page says so. A pending state Core Lightning
  adds later is shown as *Unknown (STATE)* until the app knows it.
- **Closed channels** — click to open: how each one was closed (*Closed together*,
  *Force-closed by you* / *by the peer* for LND; *Closed by you*, *Closed by the peer*, *Closed
  after a protocol error*, *Closed on-chain while offline* or *Closed* when Core Lightning states
  the cause), at which block (or *block unknown* when the node doesn't record it), and what came
  back to you.

**Lightning amounts are in sats**, here and on Overview's Lightning card, whatever the BTC /
sats switch says — Lightning works in sats (and fractions of a sat). Only
[Activity](everyday-use.md#activity) follows the switch for Lightning, so its amount column has one unit.

**Hide amounts** masks every Lightning amount, on this tab and on Overview, and hides the bars (they show how your funds are split):

![The Lightning tab with Hide amounts on: every amount, fee and memo is dots and the bars are gone; peers, states and counts stay](../images/lightning-hidden.png)

> [!NOTE]
> A macaroon (LND) or rune (Core Lightning) may allow fewer than all the reads (see
> [Connect your Lightning node](settings.md#connect-your-lightning-node)): a section whose read
> isn't allowed says *Your macaroon doesn't allow …, so this isn't shown.* or *Your rune doesn't
> allow …, so this isn't shown.* The payments and invoices lists give their own reasons under
> *Payments and invoices → Activity*. On Core Lightning a rune that allows `listpeerchannels` but
> not `listchainmoves` still shows the balance, open channels and closing channels, but a closing
> channel has no closing transaction, a force close has no locked amount or sweep wait, a close
> both sides had agreed on reads *Closing* even if the peer then forced it, *Closed channels*
> says which reads are missing instead of its list, and Activity can't tag those closes.

### What Core Lightning doesn't provide, and why

Core Lightning works through the same Lightning tab, history, channel transactions and privacy
findings as LND. A few things the LND API offers have no Core Lightning equivalent, so the page
states the limit plainly and does not guess:

- **Graph sync** — Core Lightning does not report whether it is synced to the network graph; the
  node card shows synced with the chain only.
- **Peer names** — `listpeerchannels` has no peer alias, so channels show the shortened peer key,
  not a name; the app does not make an extra per-peer lookup for it.
- **Spontaneous AMP receipts** — they have no invoice in Core Lightning's `listinvoices`,
  so only receipts that have one are listed.
- **Payments without an exact amount** — a raw `sendonion` entry has no exact amount or fee, so
  it isn't listed; the page says *some payments have no exact amount and aren't listed*.
- **Deleted invoices** — Core Lightning can delete a paid, unpaid or expired invoice, so an open
  invoice that disappears is shown as *Deleted on the node · final state unknown*, not as
  canceled.
- **Node-reported Taproot type** — Core Lightning does not say whether a channel is Taproot; the
  Privacy tab leaves the Taproot count out and says so, and a close's classic-or-Taproot note
  comes from the chain instead.
- **The node's on-chain wallet** — Core Lightning has no watch-only descriptor or xpub for it, so
  *Watch the node's on-chain wallet* says it is unavailable on Core Lightning; nothing is
  guessed and no wallets are imported that way.

<a id="lightning-payments"></a>

### Lightning payments

What your node sent and received is listed in [Activity](everyday-use.md#activity), with your on-chain
transactions — **Lightning** in the filter shows them alone. The Lightning tab's Balance links
there (*Payments and invoices → Activity*). If a payments or invoices list couldn't be read or
stored, Activity says *Your Lightning rows may be incomplete — the Lightning tab says why.* and
links to the reason on the Lightning tab. When the credential doesn't allow a list's read,
Activity's own warning names the missing call and shows how to make a new macaroon or rune; the
Lightning tab gives the reason too.

![Activity with Lightning chosen in All · On-chain · Lightning: Pending, an invoice "Invoice 43 — design work" waiting to be paid, with when it expires; "1 failed Lightning payment · hide"; then November 2026: a payment sent, In flight; a keysend payment received; a payment to yourself with its memo and its fee in sats; payments sent to a shortened node key and to peer-alpha, each with its fee; a received invoice "Coffee beans — November"; a failed payment, muted and unsigned — every amount in BTC, a fraction of a sat as one more group (−0.00 120 500 250 BTC)](../images/activity-lightning.png)

With a Core Lightning node, its payments and invoices fill the same list; a payment made of
several parts is one row with the summed amount and fee:

![Activity with Lightning chosen and a Core Lightning node: Pending, an invoice "Invoice 43 — design work" waiting to be paid; when shown, "1 failed Lightning payment · hide"; the months with a sent payment, a payment to yourself with its memo and fee in sats, payments to shortened node keys, and received invoices "Podcast donation" and "Coffee beans — November" — every amount in BTC](../images/activity-lightning-cln.png)

- **Received** (green, `+`) — an invoice of yours that was paid: its description (the *memo*
  you gave it), or **Keysend** when someone paid without an invoice, followed by the sender's
  text when there is one (Core Lightning).
- **Sent** (`−`) — a payment you made: the amount the payee got, the **fee** you paid for the
  route under it marked with a `+` (`+ fee 15.410 sats`), and the node it went to — your channel
  peer's name when it is one, else its shortened key. A payment still on its way says **In
  flight** until it succeeds or fails; in Overview's *Recent activity* it says so before its
  date, and dates there carry their year. With Core Lightning, a payment in flight shows the sum
  of its pending parts, without failed attempts; when the node gives no amount (a failed payment,
  or an all-failed one not yet known to be final), the amount is left blank, not 0.
- **To yourself** — a payment from your node to itself: one of your own invoices, or a
  circular payment made without an invoice (for example a rebalancing tool moving funds between
  your channels): one row, with your invoice's memo when there is one; only the fee is a cost.
- **Amounts follow the BTC / sats switch**, like every amount in Activity (the Lightning tab
  itself is always in sats): a payment with a
  fraction of a sat shows it as three more decimals — `0.00 001 234 567 BTC`, `1,234.567 sats`.
  Fees stay in sats.
- **Failed payments are hidden.** *N failed Lightning payments · show* lists them (muted, no
  sign: no money moved); **hide** hides them again.
- **Waiting to be paid** — your invoices nobody has paid yet, in the **Pending** group, with
  when each expires. An invoice paid, expired or removed from your node leaves this group. A
  Core Lightning keysend receipt's own invoice is never listed here.
- **Deleted on the node · final state unknown** — with Core Lightning, an invoice deleted on the
  node while it was still open is listed in Activity (with the default *All* filter) at the time
  it was made, marked *Deleted on the node · final state unknown*, never as canceled: its final
  state is unknown, and it leaves Pending at once. A paid invoice the node deletes after it was
  seen stays *Received*.
- **Hide amounts** masks every amount and fee, and the memos too (like your labels).

**What isn't shown**

- **Labels** — Lightning payments can't be labelled.
- **Routing income** — fees your node earns forwarding other people's payments.
- **What you paid for**, for a payment you sent: the description is in the payee's invoice,
  which the app doesn't read; it shows the node the payment went to instead.
- **Later payments to a reusable AMP invoice** — with LND, an AMP invoice can be paid more than
  once; the app lists it once, with the amount received when the app first read it as paid, and
  adds later payments only by a rescan from scratch.
- **Payments without an exact amount** — with Core Lightning, a raw `sendonion` entry has no
  exact amount or fee, so it isn't listed; the page says *some payments have no exact amount
  and aren't listed*.

**When a node renumbers or is rebuilt**

If the app finds proof that your node numbers its payments or invoices differently than the
copy in `history.db` — for example after moving LND's database to native SQLite, or after
rebuilding a node from its seed under the same key — it stops updating that list and shows the
reason under *Payments and invoices → Activity* on the Lightning tab. Once the app has noticed,
the stop leaves the stored rows as they are: nothing stored is deleted or marked canceled.
Before it has noticed — for example when a node restarts between two refreshes without the app
seeing an outage — an ordinary reread can still mark an open invoice canceled (LND) or deleted
on the node (Core Lightning). The app compares the newest finished entry it stored (a settled
invoice or a succeeded payment, preferring one with a hash). On LND a missing or changed
settled invoice at that position, or an invoice listed above a missing settled one, proves the
numbering changed; an empty invoice list, or entries not where they were stored, isn't proof.
While finished rows are stored, the app holds a list whose entries it can't place (payments
or invoices) and an empty invoice list: that list's later rereads wait (and, for an invoice
list with a settled invoice stored, its new entries too) for the round, the app looks again at
the next minute's refresh and leaves open invoices as they are. An empty payment list isn't
held: payments keep updating and the check looks again at the next refresh. Rare states on
LND go unnoticed without a message. A payment list whose stored copy is incomplete (beyond
the 100,000-row limit or interrupted while first copying) is held when the node was rebuilt or
renumbered and its newest 25 entries are all new at numbers below the stored ones, so its new
entries are missing. An invoice list is held too when the stored settled entry's number holds
an entry without a hash and no other listed entry decides (LND 0.22 also returns an empty hash
for an old hold invoice whose stored request it can't decode, so it isn't proof). A rebuilt
node whose payments all sit between the last succeeded payment stored and the highest stored
number isn't reported and those payments aren't shown. And when the only settled entries are
receipts without a hash, a different receipt without a hash at the same number matches:
nothing is reported, and a stored open invoice at a reused number can be replaced.
The reason says what **Settings → Data → Rescan from scratch** does before you start it: it
deletes the stored Lightning history (payments,
invoices and channel transactions) and copies your node's lists again, so entries the node
doesn't list are then gone. Your on-chain
transactions and labels stay. Until you choose a rescan, the stored payments and invoices stay
visible. Deleting some old entries or having gaps in the numbering isn't reported as
renumbered; on LND using SQLite, deleting all payments restarts the numbering from 1, so that
is reported as a changed numbering after the first new payment.

**The first time** the app copies your whole history, a page at a time. Your channels and
balance appear as soon as the node answers; the history loads behind them, and the Lightning
tab says *Loading your history from your node…*; once the first pages are stored and more
remain, the line continues *… N payments and M invoices so far* — with many payments over Tor
it can take a few minutes. Locking pauses it; at the next unlock it resumes from the progress
stored in `history.db`. Then new and still-open ones are read. With LND, the latest canceled
invoice is checked too, so a payment to a different invoice that reuses
its number is included. Core Lightning has no reverse paging, so its first catch-up reads
forward from the first entry, keeping the newest payments and invoices as the cap trims older
ones. The newest 100,000 payments and 100,000 invoices are kept; beyond that the
Lightning tab says older ones aren't shown.

**A credential for the channel reads only.** With LND, a macaroon for the first five calls
(without `ListPayments` and `ListInvoices`) keeps working for the channels and balances; Activity
then says *Your macaroon doesn't allow ListPayments and ListInvoices* and shows the bake command.
With Core Lightning, a rune without `listsendpays`, `listinvoices` or `decode` works the same way,
and Activity names the missing methods and shows the `lightning-cli createrune` command. The
Lightning tab's Balance gives the reason too, under *Payments and invoices → Activity*. To see
your payments, give the app a credential with all the reads — LND's eight-call macaroon or Core
Lightning's seven-method rune ([Connect your Lightning node](settings.md#connect-your-lightning-node))
— then in Settings → Node (Lightning → **Change**) add it and **Save Lightning node**, confirming
with your passphrase; the address and certificate stay as they are.
