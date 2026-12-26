# D21 — Wallet identity = canonical descriptor checksum; ownership derived via `addresses`; removing a wallet forgets it
Status: Accepted · Date: 2026-11-01 · Revised by D38, D44 · Supersedes —

## Context

The history DB stamped each owned output with its wallet's **position** in the config
(`outputs.wallet`), and sync never revisited a stored tx. Reordering or removing wallets therefore
misattributed coins, a removed wallet's coins stayed counted, and a newly added wallet (or a larger
gap limit) missed its coins in already-stored txs.

## Decision

- **Identity.** A wallet's id is the 8-char BIP-380 checksum of its **canonical** descriptor
  (parse as `Descriptor<DescriptorPublicKey>`, re-print — normalizes `h`/`'`, an optional pasted
  `#checksum`, hex case). Names and order play no part. Validation rejects duplicate ids and two
  wallets sharing an address (indices 0..20 of every chain), so every address belongs to one
  wallet.
- **Derived ownership** (schema v3). An `addresses` table holds every *used* address under its
  wallet id, filled by sync discovery (a second wallet claiming it is an error naming both
  wallets). An output
  is ours iff its address is there — a JOIN, never a stamp; the display position is looked up in
  the current config at render time. Invariant: `addresses` only holds configured wallets.
- **Forget on remove.** On `/config` save, every id that disappears (removal, or a descriptor
  edit = remove + add) is forgotten in ONE SQL transaction — its `addresses` rows, then every tx
  no remaining owned address touches (outputs, `inputs.address`, or the `(prev_txid, prev_vout)`
  link for pre-v2 rows), with outputs and inputs; shared txs stay. The order is: verify passphrase
  → save the vault → purge (commit) (D44; see Amendments). Real erasure: `secure_delete = ON` on
  every open + `VACUUM` after each forget. The UI confirms first ("Your coins are not affected —
  only this app's record of them"). Unlock self-heals: it forgets ids the config lacks.
- **Why.** Identity must survive what users actually do (rename, reorder, edit), and a viewer that
  keeps or miscounts a removed wallet's history betrays both correctness and the "leak nothing"
  north star.

## Alternatives considered

- **Keep the positional wallet stamp on each output.** Rejected: sync never revisits a stored tx,
  so a reorder or removal misattributes coins and a new wallet or larger gap limit misses old
  history.
- **Keep a removed wallet's rows until a full rebuild.** Rejected: keeping a removed wallet's
  history is not acceptable under "leak nothing".

## Consequences

Every address belongs to exactly one wallet, and a wallet keeps its identity across a rename, a
reorder, an equivalent descriptor re-typing or a descriptor edit. Removal is real erasure, and a purge that
fails is completed by the unlock self-heal. The cost is a JOIN on every ownership question and a
purge that must find every tx no remaining address touches; a tx shared with a remaining wallet
stays. A database from before schema v3 is no longer upgraded in place: D38 refuses it unchanged,
and the history is rebuilt by syncing (it is a cache).

## Amendments

- **2026-11-10 — D38 removed the one-time upgrade path.** The backfill of `addresses` for pre-v3
  DBs and the guarded purge of pre-D21 leftovers (`meta.legacy_purged`) are gone. In the original
  refinement (2026-11-01), schema **v4** dropped the positional stamps
  (`outputs.wallet/chain/addr_index` + their index; `ALTER TABLE … DROP COLUMN`, bundled SQLite
  3.51.3) so nothing could read them again.
  Because the stamps were gone, the backfill no longer bounded itself by the max legacy index: it
  was a **local gap walk** per wallet chain against the stored outputs (stop after `gap_limit`
  consecutive addresses no stored output pays; capped by `MAX_ADDRESS_INDEX`; no network). Then,
  once (`meta.legacy_purged`), every tx touching no owned address was purged + `VACUUM`, reusing
  `forget_wallets`' GC step, so "touches" had exactly one definition. The purge refused unless the
  backfill flag was set (checked inside its own transaction), because before a successful backfill
  `addresses` could be empty and the purge would erase the whole history. The
  accepted trade-off was that the local walk could stop short of sync's (an address used only by an
  unconfirmed tx, or a lowered gap limit); anything then purged was re-fetched by the next sync —
  the history is a rebuildable cache, while keeping a removed wallet's data is not acceptable
  under "leak nothing". D38 removed the path because it was code, tests and docs for data no
  longer present, and a refusal keeps old data byte-identical.
- **2026-11-16 — D44 changed the order of a config save.** The vault is written **before** the
  purge (not after); a purge that fails is left to the unlock self-heal.
- **2026-12-26 — a removal mark, and unlock refuses an unlisted history it doesn't explain.**
  `meta.pending_forget` names what a config save removes (the forgotten wallet ids, and
  `lightning` when no node remains); it is written **before** the vault write and cleared after
  both purges succeeded (a mark that can't be written refuses the save; a failed vault write
  puts the earlier mark back; a crash leaves it, and beside the old vault the next unlock keeps
  everything and clears it). Unlock has `store::listing_at` read the recorded wallet ids, the
  pending mark and whether Lightning rows exist through a read-only connection before any
  migration, and `access::check_listed` compares them with the decrypted config: any the config
  lacks and the mark doesn't name — an older `vault.age` beside a newer `history.db`, this vault
  beside an older `history.db`, or a removal begun under an earlier version, which has no mark —
  is refused unchanged (428 `AccessError::Unlisted`) with what is there, that nothing was
  changed, the causes, the full guide Backup and restore steps and removing the wallet or node
  again in Settings if it was removed. The unlocks' `ownership::reconcile` and
  `lightning::store::reconcile` forget only what the mark names, then clear it. Setup and a
  fresh history have nothing to refuse. The original "unlock forgets ids the config lacks" is
  replaced by this rule.
