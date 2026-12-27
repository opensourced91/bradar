# D34 — Labels: BIP329 records in `history.db` (v8), inherited for display, searchable, exported encrypted by default and imported in two steps
Status: Accepted · Date: 2026-11-02 · Supersedes —

## Context

Labels are the user's own words on what the app shows. This is the
first data in `history.db` that the node can't give back. Seven product decisions were taken on
2026-11-02 from the UI mockup.

## Decision

1. **What is labelled.** In the UI: transactions (`tx`, ref = txid), coins (`output`, ref =
   `txid:vout`) and addresses (`addr`). The other BIP329 types are never shown: `input` and `xpub`
   records are kept from an import and written back at export; `pubkey` and `spscan` are ignored
   (the app can't prove such a key is yours).
2. **Inheritance is display-only, never written.** A coin shows its own label, else its address's,
   else its transaction's (inherited = muted, "from address/transaction"). An Activity row's title
   is the tx label, else the labels of your receiving (non-change) addresses in it; with a label
   the type moves to the second line; unlabelled rows look exactly as before. In a detail, each of
   your inputs/outputs shows its coin's own or address label (the tx label is at the top).
3. **Storage.** A `labels` table (schema v8, PK `(type, ref)`, `ref` canonical per type) with
   `label`, `origin` and `spendable` as given, plus `wallet_id` for `addr` labels — the wallet for
   an address not used yet (Receive labels unused addresses, which `addresses` doesn't list).
   Editing needs an unlocked session, no passphrase. Labels survive a rescan and a reorg.
   Forgetting a wallet deletes, in the same transaction as its history, the labels no remaining
   wallet ties to (its coins, inputs and addresses; the txs that went; `xpub` labels for keys no
   remaining wallet has); a tx shared with a remaining wallet keeps its label; a pending tx's
   label (not stored yet) is not touched. The confirmation shows the exact counts from a
   rolled-back dry run. **Backup is `vault.age` + a labels export**; every doc step that moved
   `history.db` away says to export first.
4. **Export** (Settings → Labels): BIP329 JSONL, **age-encrypted (scrypt) with the vault
   passphrase by default** → `btc-tracker-labels-YYYY-MM-DD.jsonl.age`; plain `.jsonl` on request,
   behind a warning. The passphrase is required for both and checked against the vault in the
   throttled single-flight KDF slot. Optional fields known to the app are written (`height` only
   with ≥ 6 confirmations, so only while Live; `time`, `fee`, `value`, `keypath`, `heights`);
   `origin` = the stored one, else the wallet's abbreviated descriptor (key origins only).
   Round-tripped records keep their type, ref, label, origin and spendable. The response is the
   file (`attachment`, `no-store`); nothing on disk.
5. **Import**, plain or `.age` (told by its header, decrypted with the passphrase the user types).
   Strict JSONL; caps 10 MB and 100 000 lines; refs validated per type (txid, `txid:index`, mainnet
   address, mainnet xpub…); labels sanitized, > 255 characters cut and counted; **only records
   provably tied to your wallets** are kept, the rest ignored and counted; a record without a label
   — or whose label is empty after cleaning — leaves yours unchanged (an import never deletes a
   label). Two steps: a preview (new · replace · ignored · shortened, plus old → new) held in the
   session behind a single-use token (10 min, gone at Lock/auto-lock, one at a time), then confirm
   — one SQL transaction. The age scrypt work factor is capped at 2^18 (`set_max_work_factor`,
   refused before any work), in the KDF slot.
6. **Search**: a *Search labels* box on Activity and Coins, server-side, Unicode lowercase (accents
   kept), over own and inherited labels; Activity says "N transactions match “q”". Debounced
   (300 ms) in the page.
7. **Hide amounts hides labels** (`••••`, sr-only "label hidden"); the type stays; editors are not
   shown.

**Security (Definition of Done).** One sanitizer for every write — line breaks/tabs → one space,
C0/C1 controls removed, bidi embeddings/overrides/isolates and direction marks (Trojan Source) and
invisible characters removed, trimmed, ≤ 255 Unicode scalar values, empty = delete; the page
escapes every label, isolates it in `<bdi>` and strips bidi controls again; labels never reach the
node, a URL or a log. All new POSTs are behind the Origin guard and the session; body limits
(16 KiB, the import 10 MB); every write is one SQL transaction. A label on Receive sits behind an
**Add label** button (the screen is shown to payers) — the one change from the mockup.

## Alternatives considered

- **Labels in the vault.** Rejected: it would rewrite the vault on every edit and need the
  passphrase.
- **Storing inherited labels.** Rejected: stale copies on every change.
- **Client-side search.** Rejected: the server already has the index, and one rule serves both
  views.
- **A plain export by default.** Rejected: BIP329 itself recommends encryption.
- **Importing every record.** Rejected: a file could fill the DB with strangers' data, and they
  could never be purged by a wallet removal.
- **One-step import.** Rejected: no chance to see what gets replaced.
- **Passing the import's passphrase in the body.** Rejected: the body is the raw file, so the
  passphrase travels percent-encoded in an `x-labels-passphrase` header instead.
- **A search folding accents.** Rejected: it needs Unicode normalization tables — a new dependency
  for little gain.

## Consequences

Labels are the first data the node can't restore, so backup becomes `vault.age` plus a labels
export, and a wallet removal deletes the labels no remaining wallet ties to in the same transaction
as its history. Labels survive a rescan and a reorg; inheritance never writes a copy, so a change
to a parent label is reflected everywhere. Export is encrypted by default and import is a two-step
preview, so a file cannot silently replace or delete labels; only records tied to the user's
wallets are kept. The sanitizer and the `<bdi>` isolation keep a label from becoming markup or
direction tricks. The cost is a schema v8 table, a single-use import token and the documented
export-before-moving step. Tests use a 2^10 export work factor (`cfg!(test)`) so the suite doesn't
spend seconds in unoptimized scrypt; optimizing scrypt in the dev profile was tried and backfired
(age picks the vault's work factor to take ~1 s, so faster scrypt meant a larger N).

## Amendments

- **2026-12-25 — duplicate lines merge field by field.** When a file has more than one line for
  the same `(type, ref)`, the fields are merged in file order instead of the last line replacing
  the whole record: a later non-empty `label`, valid `origin` or `spendable` value replaces the
  earlier one, and an omitted or empty field leaves the earlier value. This follows BIP329's rule
  that an omitted `label` or `spendable` must not alter the existing value, and keeps a label from
  one account's line when a later account line for the same item carries none (Sparrow writes a
  line per account, labelled or not).
- **2026-12-25 — an origin alone never stores a row.** An import record that carries only
  `origin`, with no `label` or `spendable`, is ignored unless a row is already stored for that
  item; when one is, the origin change is still imported and the existing label stays. Rows
  stored by earlier imports are left alone. A file with 1,000 transactions in Sparrow's shape
  (50 labelled lines among 3,000) therefore offers and stores 50 labels instead of creating 3,000
  rows.
- **2026-12-26 — higher import limits; an export over them still downloads with a warning.**
  The import caps are 64 MiB and 500,000 lines: a release preview of a 310,000-label wallet
  export (64,070,000 bytes, 310,001 lines as parsed) took 2.26 s plain (+118 MiB RSS) and 2.68 s
  encrypted as a 64,085,814-byte `.age` file (+178 MiB RSS), with a 0.78 s confirm. Unknown JSON
  fields are skipped without building them, so a crafted line does not multiply the memory. The
  whole file is still read into memory before it can be checked, so a cap stays. An export that
  is over an import limit is never refused or shortened — it is the user's only backup: it
  downloads in full with the `X-Labels-Export-Warning: 1` response header, and the page says to
  split it into smaller files (after decrypting it, if encrypted) to import it back.
- **2026-12-26 — `keypath` follows each descriptor's own path.** BIP329's `keypath` is the
  descriptor's path steps after the xkey plus the address index, not the chain number: `/1/7`
  for `…/<0;1>/*`'s chain 1, `/3/7` for `…/<2;3>/*`, `/1/7` for `…/1/*`, `/7` for `…/*` and
  `/5/1/7` for `…/5/<0;1>/*`. A multisig whose keys take different steps, or that has a key
  without a wildcard, writes no `keypath`.
- **2026-12-26 — an address's `heights` holds only settled blocks and needs the tip.** Like a
  transaction's `height`, an `addr` record's `heights` includes only blocks with at least 6
  confirmations (BIP329 asks to omit unconfirmed transactions), and the field is omitted while
  the tip is unknown, because BIP329's empty array means the address is unused for confirmed
  transactions.
