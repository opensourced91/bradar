# B-Radar — User guide

B-Radar is a **private, watch-only** viewer for your Bitcoin. You give it your wallets'
*descriptors* (public keys only). It shows your balances, coins and history, and gets them
from **your own node, over Tor**: no third-party service, no account, no cloud.

> [!NOTE]
> **It only watches.** It can't spend, sign or create transactions, and it never asks for a
> seed or a private key. If someone stole everything it stores, they still couldn't move
> your coins.

<a id="start-here"></a>

**Start here:** [What you need](user-guide/getting-started.md#what-you-need) → [Install and run](user-guide/getting-started.md#install-and-run) →
[Set up your vault](user-guide/getting-started.md#set-up-your-vault) → [Unlock](user-guide/getting-started.md#unlock) → [the tour](user-guide/everyday-use.md#the-top-bar).

<details>
<summary><b>Contents</b></summary>

- [What you need](user-guide/getting-started.md#what-you-need)
- [Install and run](user-guide/getting-started.md#install-and-run) · [Where your data lives](user-guide/getting-started.md#where-your-data-lives) · [Choosing the port](user-guide/getting-started.md#choosing-the-port)
- [Set up your vault](user-guide/getting-started.md#set-up-your-vault)
- [Unlock](user-guide/getting-started.md#unlock)
- [How the pieces fit together](user-guide/getting-started.md#how-the-pieces-fit-together)
- The tour: [The top bar](user-guide/everyday-use.md#the-top-bar) · [Overview](user-guide/everyday-use.md#overview) · [Activity](user-guide/everyday-use.md#activity) ([Privacy notes](user-guide/everyday-use.md#privacy-notes)) · [Coins](user-guide/everyday-use.md#coins) ([Coin privacy](user-guide/everyday-use.md#coin-privacy)) · [Lightning](user-guide/lightning.md#lightning) ([Lightning payments](user-guide/lightning.md#lightning-payments)) · [Privacy](user-guide/privacy.md#privacy) ([History of a coin](user-guide/privacy.md#history-of-a-coin)) · [Receive](user-guide/everyday-use.md#receive) · [Labels](user-guide/everyday-use.md#labels) ([Origin](user-guide/everyday-use.md#origin-kyc-or-non-kyc))
- [Settings](user-guide/settings.md#settings): [Wallets](user-guide/settings.md#settings--wallets) · [Node](user-guide/settings.md#settings--node) ([Connect your Lightning node](user-guide/settings.md#connect-your-lightning-node)) · [Privacy](user-guide/settings.md#settings--privacy) · [Security](user-guide/settings.md#settings--security) · [Data](user-guide/settings.md#settings--data) ([Labels](user-guide/settings.md#labels-export-and-import) · [Rescan](user-guide/settings.md#rescan-from-scratch))
- [Staying in sync](user-guide/maintenance.md#staying-in-sync) · [The status pill](user-guide/maintenance.md#the-status-pill)
- [Locking and auto-lock](user-guide/maintenance.md#locking-and-auto-lock)
- [Backup and restore](user-guide/maintenance.md#backup-and-restore)
- [What stays private — and what doesn't](user-guide/privacy.md#what-stays-private--and-what-doesnt)
- [Troubleshooting](user-guide/maintenance.md#troubleshooting)

</details>

---

*How it works inside: [`architecture.md`](architecture.md). Why it works that way:
[the decision records](adr/README.md).*
