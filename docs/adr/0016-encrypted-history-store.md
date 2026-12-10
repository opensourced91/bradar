# D16 — Persistent, encrypted transaction-history store + a "control" (enter/exit) model
Status: Accepted · Date: 2026-09 · Revised by D23 · Supersedes —

## Context

Balance snapshots alone cannot show how a balance changed or where coins came from. The app needs a stateful ledger, not a series of point-in-time readings.

## Decision

The app becomes a **stateful ledger**: it stores each wallet's full **transaction graph** (transactions with inputs and outputs), synced from the node, as the shared foundation for both **balance-over-time graphs** and the **on-chain privacy / provenance** analysis.

- **Storage**: SQLite via `rusqlite`, encrypted at rest with **SQLCipher keyed from the vault passphrase** — one unlock covers both the vault and the history DB. The history is the user's entire financial timeline, so encryption is mandatory (extends D15).
- **Depth**: the **full tx graph** (not just balance snapshots) — required by the control model, and fetched once. Sync: `blockchain.scripthash.get_history` → `blockchain.transaction.get` (+ block times), incremental.
- **Control model**: the meaningful events are a coin **entering** and **exiting** the user's *control* — where "control" is the whole ownership sphere across **multiple wallets, tracked and untracked**, not a single wallet. "Under the user's control" = the union of all tracked-descriptor addresses **∪** destinations the user manually flags as owned but untracked (hardware wallet / exchange / coinjoin postmix). A spend whose outputs land in the control set = internal (still the user's); otherwise = exit. Each coin gets an enter event (when/source/provenance label, e.g. KYC) and an exit event (when/dest, or "still held"). This bounds provenance analysis to the ownership window and mirrors how an observer clusters the user.
- **Steps**: (1) encrypted storage + sync foundation; (2) control layer (auto internal-detection via the tracked union + manual flags → enter/exit events + KYC/private labels); (3) views (balance-over-time graph, then the provenance view). Lightning moves later.

## Alternatives considered

- Storing only balance snapshots was rejected: the control model requires the full transaction graph, which is fetched once.
- Leaving the history database unencrypted was rejected: the history is the user's entire financial timeline, so encryption is mandatory (extends D15).

## Consequences

The app keeps a ledger as the shared foundation for balance-over-time graphs and provenance analysis. Encryption is mandatory and the full graph is stored, so the store is larger than a set of balance snapshots.

Storage and sync were built first; the control layer and provenance views were left for later work. D23 revised the storage key: SQLCipher is keyed by a random 256-bit key held in the vault, not by the passphrase.
