# Architecture: Data

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## Data at rest

### Location (D22)

Both files live in one **data directory**, resolved once at startup and carried in
`AppState.paths` (`paths::Paths`) — never a global constant, never the working directory.

- **Default:** `dirs::data_dir()` + `bradar` — macOS
  `~/Library/Application Support/bradar`, Linux `$XDG_DATA_HOME/bradar` or
  `~/.local/share/bradar`. `--data-dir <path>` overrides it (made absolute). Arg parsing is
  a few dozen lines (`cli::parse_args`, `OsString`-based): `--data-dir`, `--port`, `--open`,
  `-h`/`--help` and `-V`/`--version`; unknown args or bad values → usage + exit 2, before
  anything touches the disk. `--version` prints `bradar <version>` (`CARGO_PKG_VERSION`) and
  returns, like `--help`, before the data directory is prepared. `--open` opens the dashboard
  in the browser after the listener is bound, or the running instance on this folder (below).
- **Private:** `ensure_private_dir` creates it `0700` (`DirBuilderExt::mode`) or tightens a
  looser existing one to `0700` with a warning. Both files are `0600` on Unix. Startup prints
  the data dir path — paths only.
- **One-time move (D60):** before the default folder is used, `paths::move_legacy_dir` renames
  `<base>/btc_tracker` to `<base>/bradar` — the same parent, so atomic — while holding the old
  folder's lock (D44); a running copy therefore refuses the move. If both folders exist, the new
  one is used and the old one is left untouched with a warning. A failed lock or rename stops
  startup: the app never starts on an empty new folder, which would look like a first run.
  `--data-dir` never triggers the move. The move is temporary: it goes once every
  existing folder has had a release to pass through it (D38).
- **The lock and `--open` (D22, D44):** `<data-dir>/.lock` is the single-instance lock
  (`paths::lock_data_dir`, `0600`). Taking it empties the file, so a port from an earlier run
  never survives; after the listener is bound the running instance writes its port there
  (`paths::write_lock_port`, decimal text only — no path, key or token). `--open` starts the
  browser only after bind (`browser::open`: `open` on macOS, `xdg-open` on Linux, the loopback
  URL as its only argument, never through a shell, in its own process group with null stdio,
  reaped in the background — a terminal Ctrl-C stops B-Radar, not the browser; if the opener
  cannot start, the first start keeps serving and prints the address, and a second start
  prints the running instance's address and exits non-zero). A second start with `--open`
  that gets `LockError::Held` reads the port (`paths::read_lock_port`, bounded to 6 bytes,
  validated by `util::parse_port_text`), prints `Dashboard: http://127.0.0.1:<port>`, opens
  that address and exits 0; an empty or malformed port (still starting, or an older version)
  keeps the "already running" error and exit code. Without `--open`, a second start is
  unchanged.

### `vault.age` — config + DB key (D15, D23)

`toml::to_string(&VaultContents)` → `age` passphrase encryption (scrypt KDF + AEAD, salt
embedded). The passphrase *is* the key: no hash or copy of it is stored, and a wrong passphrase
simply fails to decrypt. The vault is written via `vault.age.tmp` next to it (created `0600`,
`sync_all`, then `rename` over the target, then the containing directory is opened and `sync_all`
called), so a crash mid-save never leaves a truncated vault and the replacement's directory entry
is persisted. A directory-sync failure after the rename is logged and the save still succeeds:
the new vault has already replaced the old one.
Format 2:

```toml
format = 2
migration_pending = false       # always false; true is refused (see below)
db_key = "<64 lowercase hex>"   # 256 bits from the OS CSPRNG
[config]                        # the unchanged Config: wallets, tor_proxy, …, gap_limit
```

`vault::load` returns the `VaultContents` or a typed error: `WrongPassphrase` (didn't decrypt),
`OldFormat` (a plaintext with no `format` field — a bare `Config` from before D23 — or with
`migration_pending = true`, a vault left half-way through that era's key move), or a plain error
for a higher `format` (a newer app wrote it). None of them touches the file; unlock turns them
into the refusals of [Which data opens](#which-data-opens-d38). `migration_pending` is kept so
the on-disk format stays exactly as it is. `gap_limit`, `auto_lock_minutes` and `dust_threshold_sats` have
serde defaults, so a stored config without them still loads (D38). A wallet's default origin
(D40) and, for a KYC default, its optional source name (`origin` / `origin_source`, D67 §1, §6)
are optional and left out when absent, so a config without one is written as before:
`origin_source` passes `labels::source_name` (1–32 ASCII letters, digits, `-` or `_`, stored
lower-cased), validation drops it on any non-KYC origin, and an older version ignores the field
— it reads the wallet as KYC and drops the name if it saves (D67 §6). A bad stored name reads
as not named rather than refusing unlock. The plaintext is held in `Zeroizing`
buffers (decrypt output, TOML text); copies inside `age`/`toml` are out of reach (best
effort). Ciphertext and decrypted plaintext are each capped at 1 MiB: an oversized file is refused
from its metadata before its contents are read, a take bound covers growth during the read, and the
plaintext reader has the same ceiling. Fifty maximum-length descriptors need about 200 KiB, so
this leaves ample room for the remaining config and age overhead.

The config's single `[config.lightning]` object holds one node (D45, D62): `kind` (`lnd`, or
`cln`; left out for `lnd`), `onion`, `port`, the optional `cert` pin, and **exactly one**
credential valid for that kind — `macaroon` (hex) for LND or `rune` (URL-safe base64) for Core
Lightning; the other kind's field is absent and left out. An LND node written before the kind
and rune fields existed (`kind` and `rune` have serde defaults) opens and round-trips
byte-identical, with no vault `FORMAT` bump (D62 §Seams). Both credentials are checked before
storage (LND's calls and caveats, Core Lightning's seven read methods) and held in `Zeroizing`
memory; neither is ever logged or returned to the page.

### `history.db` — the transaction graph and your labels (D16, D34)

SQLite via `rusqlite` with bundled SQLCipher (4.x: the file format is SQLCipher 4's), keyed
with the vault's **raw key**:
`PRAGMA key = "x'<64 hex>'"` (the SQL text in a `Zeroizing` buffer), so SQLCipher uses the 256
bits directly and runs no KDF — the passphrase never reaches SQLCipher. The first read after
keying (the schema-version check) is what verifies the key. Every open also sets
`PRAGMA secure_delete = ON` (per connection), so deleted rows are overwritten with zeros rather
than just unlinked, and **`PRAGMA cache_size = -65536`: a 64 MiB page cache** (D47). Every page
read from the file is decrypted and its HMAC checked, and the OS file cache only holds
ciphertext, so with SQLite's default 2 MB a whole-history query (privacy, the chart, the coins)
decrypted the same pages again and again — 4–7× slower from about 10,000 transactions up. The
cache fills only as pages are read (a small DB takes a few MB) and is freed when the connection
closes at Lock.

**The file format is pinned by a fixture.** `tests/vectors/history_v9_sqlcipher.db` is a
schema-v9 DB (test key, test data) written by an older build — rusqlite 0.40.2, SQLCipher
4.14.0. Every build must open it through `store::open` (migrating a copy to the latest schema,
v16) and read every row back
(`storage/store/fixture_tests.rs`), and the test asserts SQLCipher's major version is 4. A dependency
upgrade that changed the encryption format or how the raw key is applied fails there, not on
someone's real `history.db`. The fixture is never regenerated.

**Not only a cache any more (v8, D34).** Since the `labels` table, `history.db` holds data the
node can't give back. The transaction graph is still rebuilt by the live engine; the labels are
backed up by a labels export (age-encrypted BIP329). That is why the user guide's backup advice
is *`vault.age` + a labels export*, and every "move `history.db` away" step says to export
labels first.

### Key hierarchy (D23)

```mermaid
flowchart LR
  pass["Your passphrase"] -- "scrypt (age)" --> vault["vault.age<br/>config + db_key"]
  vault -- "db_key: 256 random bits" --> key["SQLCipher raw key<br/>x'64 hex' — no PBKDF2"]
  key --> db["history.db"]
```

The DB is never keyed by the passphrase through SQLCipher's PBKDF2, which is far cheaper to
brute-force offline than the vault's scrypt: an attacker holding only
`history.db` faces a random 256-bit key; one holding both files must still go through scrypt.
Consequences: `vault.age` is needed to read `history.db` (lose the vault → rebuild the history
by syncing, and the labels from an export), and changing the passphrase re-encrypts only the
vault. Rationale: [D23](../adr/0023-db-key-vault.md).

```mermaid
sequenceDiagram
  autonumber
  participant P as Page
  participant H as server/
  participant A as storage/access.rs
  participant V as vault.age
  participant S as history.db
  Note over P,S: Setup — POST /setup
  P->>H: config + passphrase (JSON, Origin checked)
  H->>H: validate config (400), passphrase at least 12 chars (400), take the KDF slot (429)
  H->>A: create — on the blocking pool
  A->>A: DbKey::generate — 32 bytes from the OS CSPRNG
  A->>V: age-encrypt format 2 with config + db_key — scrypt, 0600 temp file, fsync, rename, fsync folder
  A->>A: a history.db already there without a vault? → 409, nothing written
  A->>S: open with the raw key, run the migrations up to v16
  H->>H: reconcile ownership, open the session, start the live engine
  H-->>P: 200 + session cookie
  Note over P,S: Unlock — POST /unlock
  P->>H: passphrase (form, sent by fetch)
  H->>A: open — on the blocking pool, in the KDF slot
  A->>V: age-decrypt — scrypt
  alt wrong passphrase
    H-->>P: 401 after a 1 s throttle
  else old-format vault, a non-mainnet descriptor key, or a config breaking the onion/proxy rule
    H-->>P: 409 with what to do — both files unchanged
  else right passphrase
    A->>S: read-only peek — PRAGMA key = x'…', user_version (verifies the key)
    opt a hot journal (the app stopped mid-write, D47)
      A->>S: the same read through a read-write open (no CREATE) — SQLite rolls the journal back
    end
    alt schema below v8, or newer than this app
      H-->>P: 409 with what to do — history.db unchanged
    else v8 (up to v16)
      A->>S: store::listing_at read-only (hot-journal fallback): recorded wallets, pending mark, Lightning row presence (tables present at this schema)
      H->>H: check_listed decides — recorded wallets or Lightning rows the config doesn't list, with no pending-removal mark explaining them?
      alt unlisted history no mark explains
        H-->>P: 428 AccessError::Unlisted with what to do — history.db unchanged
      else
        A->>S: open read-write, run any pending migration (v8 → v9 → v10 → v11 → v12 → v13 → v14 → v15 → v16)
        H->>H: reconcile the marked removals, clear the mark, open the session, start the live engine
        H-->>P: 200 + session cookie
      end
    end
  end
  Note over P,S: Change passphrase — POST /passphrase
  P->>H: current + new
  H->>A: change_passphrase
  A->>V: decrypt with current, re-encrypt the same contents under new
  Note right of S: history.db is not touched
```

#### Which data opens (D38)

Unlock (`access::open`: `store::listing_at` reads the ownership listing through a read-only
connection before any migration, and `access::check_listed` decides from it) and Setup
(`access::create`) open only what this version can use as it is;
everything else is answered with **409** (or **428** for an unlisted history,
`AccessError::Unlisted`) and a message saying what to do, and the files are only **read** —
byte-identical afterwards (tested: SHA-256, size, mode and mtime of every file in the data dir,
and a schema-15 history refused for an unlisted wallet stays at 15 and byte-identical).

| Found | Answer |
|---|---|
| A current vault (format 2, flag off) whose descriptors have mainnet extended keys and whose config passes the onion/proxy rules, over a `history.db` at schema **8** (`store::BASELINE_VERSION`) up to the latest | Opens; any pending migration runs |
| A current vault and **no** `history.db` | Opens; a new DB is created through every migration |
| The vault's config doesn't list recorded wallets or stored Lightning rows, and no pending-removal mark (`meta.pending_forget`) explains them | 428 `AccessError::Unlisted` from `access::check_listed` on the listing `store::listing_at` read through a read-only connection before any migration: what is there, that nothing changed, the three causes (older vault, older history, a removal begun under an earlier version) and the guide's Backup and restore steps |
| `vault.age` in the old format (`vault::OldFormat`) | 409 `OLD_VAULT_MSG`: move `vault.age` and `history.db` aside, set up again |
| A stored descriptor with a non-mainnet extended key | 409: move both aside, set up again with mainnet descriptors |
| A stored config that breaks D29 | 409: move both aside, set up again with an onion host, an Electrum port from 1 to 65535 and a local proxy |
| `history.db` below schema 8 (`SchemaRefusal::TooOld`) | 409: move `history.db` aside, unlock again (rebuilt from the node), import a labels export |
| `history.db` newer than this app knows (`SchemaRefusal::TooNew`) | 409: run that newer version, or restore the copy made before it |
| Setup next to a `history.db` with no `vault.age` | 409 `ORPHAN_DB_MSG`: move it aside, or put its vault back |

The DB check is `store::check_version`: a connection opened with
`SQLITE_OPEN_READ_ONLY`, keyed, reading `PRAGMA user_version` — which also verifies the key —
before `connect` creates, writes or re-permissions anything. Version 0 is treated as new: each
migration commits together with its version bump, so a version-0 file holds no data (e.g. a
zero-length file left by a crash during setup). A wrong key fails in the same peek, also without
writing.

#### Crash recovery: a hot journal (D47)

`history.db` runs in SQLite's default **rollback-journal** mode (`journal_mode=delete`): before a
write changes a page of the DB file, the page's original is copied to `history.db-journal`; a
commit deletes the journal. If the app stops mid-write (killed, a crash, a power cut), the
journal stays behind — a **hot journal** — and the DB file may hold half of that write. The next
connection that reads must first copy the originals back (the *rollback*): that is SQLite's own
crash recovery, and it returns the file to its last committed state.

A read-only connection is not allowed to do it: its first read fails with
`SQLITE_READONLY_ROLLBACK` (extended code 776), which used to make every unlock answer 500
("attempt to write a readonly database") until the journal was dealt with by hand.
`check_version` now keeps the read-only peek and, **only on that error**, reads the version
again through a connection opened `SQLITE_OPEN_READ_WRITE` **without** `SQLITE_OPEN_CREATE`;
its first read performs the rollback. Then the same checks apply — a schema outside 8…latest is
still refused with its 409, the file being in its last committed state. Every other error is
answered as before.

The rollback copies the journal's page images back **as they are**: SQLCipher journals the
*encrypted* pages, so the rollback decrypts nothing and doesn't depend on the key — a wrong key
(which can't happen with the vault's own key, but is tested) still fails to open, after
restoring exactly the committed bytes. Tested with a real hot journal made deterministically
(`store::hot_journal_copy`: a write larger than an 8-page cache, the DB and its journal copied
before the commit): the read-only peek fails with 776, `open` succeeds, committed rows stay,
uncommitted ones are gone, the journal is gone, `integrity_check` is `ok`; a wrong key leaves
the committed bytes; and `POST /unlock` on such a data folder answers 200.

**Changing the passphrase** (`access::change_passphrase`) decrypts the vault with the current
passphrase, checks the new one, and re-encrypts the same `VaultContents` under it (atomic
write). The DB file is not touched (tested byte-for-byte). A vault in the old format is refused
with the same 409 as at unlock.

### Schema (v16)

Current `user_version` = **16**. Ownership and label references are logical links (JOINs on a
column's value), not SQL foreign keys — dotted lines below.

```mermaid
erDiagram
  txs ||--o{ outputs : "has every output"
  txs ||--o{ inputs : "has every input"
  outputs |o..o| inputs : "spent by (prev_txid, prev_vout)"
  addresses |o..o{ outputs : "owns, by address"
  addresses |o..o{ inputs : "spends from, by address"
  labels }o..o| txs : "type tx: ref = txid"
  labels }o..o| outputs : "type output or input: ref = txid:vout"
  labels }o..o| addresses : "type addr: ref = address"
  txs ||..o{ next_spends : "your spend: txid"
  txs {
    TEXT txid PK
    INTEGER height "1 confirmation or more"
    INTEGER block_time
    INTEGER fee "NULL for a coinbase"
    INTEGER vsize "v6"
    INTEGER version "v9, nVersion"
    INTEGER locktime "v9, nLockTime"
  }
  outputs {
    TEXT txid PK
    INTEGER vout PK
    INTEGER value
    TEXT address "indexed, v3"
  }
  inputs {
    TEXT txid PK
    INTEGER vin PK
    TEXT prev_txid "indexed with prev_vout"
    INTEGER prev_vout
    INTEGER value "v2"
    TEXT address "v2, indexed v7"
    INTEGER sequence "v9, nSequence"
    INTEGER low_r "v9, 0/1, NULL unknown"
  }
  addresses {
    TEXT address PK
    TEXT wallet_id "descriptor checksum"
    INTEGER chain
    INTEGER addr_index
    TEXT status "v7, Electrum status"
  }
  meta {
    TEXT key PK
    TEXT value
  }
  labels {
    TEXT type PK
    TEXT ref PK
    TEXT label "NULL = spendable only"
    TEXT origin
    INTEGER spendable
    TEXT wallet_id "addr labels"
  }
  next_spends {
    TEXT txid PK "your spend"
    INTEGER vout PK "the payment"
    TEXT state "v14"
    INTEGER checked_height
  }
```

| Table | Columns | Notes |
|-------|---------|-------|
| `txs` | `txid` PK, `height`, `block_time`, `fee`, **v6:** `vsize` | Only confirmed txs are stored (D18), from 1 confirmation; the live engine moves a row whose height a reorg changed and deletes one no longer confirmed (D27); `fee` is `NULL` for coinbase. `vsize` = virtual size in vB (`bitcoin`'s `Transaction::vsize`, weight/4 rounded up), set by every insert (D26); the API still reads a `NULL` as unknown. Index on (`height`, `txid`) (**v5**, the transaction list's order). **v9:** `version` (`nVersion`, signed) and `locktime` (`nLockTime`), set by every insert from the decoded tx; `NULL` = a row stored before v9, read as unknown — no fingerprint (D43). |
| `outputs` | (`txid`, `vout`) PK, `value`, `address` | **Every** output of a stored tx. Whether it is ours is never stored (D21). Index on `address` (**v3**, the ownership JOIN). **v4** dropped the legacy positional stamps `wallet`/`chain`/`addr_index` and their index. |
| `inputs` | (`txid`, `vin`) PK, `prev_txid`, `prev_vout`, **v2:** `value`, `address` | The spent outpoint plus its resolved value/address (both `NULL` for a coinbase; `address` alone `NULL` for a non-standard script); the API reads any other `NULL` as unknown. Index on (`prev_txid`, `prev_vout`); **v7:** on `address` ("which stored txs spend from this address?"). **v9:** `sequence` (`nSequence`, a `u32` in an INTEGER) and `low_r` (1 = every ECDSA signature low-R, 0 = not, `NULL` = Taproot, unknown script, unparseable, or stored before v9 — `privacy::fingerprint::low_r`, D43). |
| **v3** `addresses` | `address` PK, `wallet_id`, `chain`, `addr_index`, **v7:** `status` | Every **used** address of every configured wallet, under the wallet's id. The ownership source of truth. Index on (`wallet_id`, `chain`, `addr_index`). `status` = the Electrum status of the history the store last mirrored for it (`NULL` = not processed yet, or cleared by a rescan); saved only together with the store changes it stands for (D27). An address whose history becomes empty (every tx it had vanished in a reorg) has its row removed — it is unused again. |
| **v3** `meta` | `key` PK, `value` | Key/value flags. `pending_forget` = what a config save is removing: space-separated wallet ids and/or `lightning`; written before the vault write and cleared after the purge (D21/D44), so an unlock can finish a confirmed removal and refuse any other unlisted history. `rescan_refetch` = a rescan from scratch began (written with `clear_statuses`, in one transaction) and its catch-up hasn't completed; removed when it does (D44). `ln_node` = the node pubkey the Lightning rows belong to; `ln_older_payments` / `ln_older_invoices` = `done` or `capped` once the older entries were all fetched (D46); **v16:** `ln_cln_payments_seen` = the highest Core Lightning created index ever processed, in or out of storage (D62). All `ln_` keys and the part rows are purged together with the node's rows. |
| **v10** `ln_payments` | (`node_pubkey`, `idx`) PK, `payment_hash`, `amount_msat`, `fee_msat`, `status`, `created`, `settled`, `destination`, **v16:** `groupid`, `compacted`, `sealed_upto` | Your node's payments (D46): `idx` = LND's `payment_index` (for a Core Lightning head, its first part's created index); `status` `in_flight` \| `succeeded` \| `failed`, plus the internal `not_stored` tombstone for a Core Lightning group that became not stored (filtered from every list, count and summary; **v16**, D62); `destination` = the last hop of the succeeded attempt. **v16** (D62): `groupid` = Core Lightning's 64-bit group id as decimal text (`NULL` = LND row), `compacted` = 1 once a Core Lightning head is final and its parts are gone (0 for LND rows), `sealed_upto` = a failed Core Lightning group's `ln_cln_payments_seen` at the seal (`NULL` otherwise). Indexes on (`node_pubkey`, `created`, `idx`), (`node_pubkey`, `status`, `idx`), and **v16:** (`node_pubkey`, `payment_hash`, `groupid`) for the head lookup. See [Lightning payments](lightning.md#lightning-payments-d46). |
| **v10** `ln_invoices` | (`node_pubkey`, `idx`) PK, `payment_hash`, `amount_msat`, `status`, `created`, `settled`, `expires`, `memo`, `keysend`, **v13:** `route_hints` | Your node's invoices: `idx` = `add_index` (for Core Lightning, `created_index`); `payment_hash` is 64 hex, or empty when LND knows no hash (a spontaneous AMP receipt, or a stored request it can no longer decode) and never equals a payment's; `status` `open` \| `settled` \| `canceled`, plus **v16** `deleted_unknown` (D62 choice 6: an open Core Lightning invoice a checked reread proved absent — its final state is unknown, never canceled); `amount_msat` = paid when settled, asked otherwise; `memo` ≤ 1,024 bytes, `NULL` when there is none (LND keysend / AMP receipts have none; a Core Lightning keysend receipt keeps the sender's text without the plugin's `keysend: ` prefix); `route_hints` = how many route hints it carried (`NULL` = stored before v13, refilled by a rescan from scratch, D50). Indexes on (`node_pubkey`, `settled`, `idx`), **v11:** (`node_pubkey`, `payment_hash`, `idx`) — the hash lookups, the Payments memo in `idx` order —, (`node_pubkey`, `status`, `idx`). |
| **v16** `ln_payment_parts` | (`node_pubkey`, `payment_hash`, `groupid`, `idx`) PK, `amount_msat`, `fee_msat`, `status`, `created`, `settled`, `destination` | Core Lightning's live sendpay attempt / MPP parts while a payment group is open (D62 choice 5): every lookup is by (`node_pubkey`, `payment_hash`, `groupid`) and each part row carries its hash; `idx` = `created_index`; `groupid` is decimal text. Parts are deleted when their group compacts, is tombstoned, or is deleted whole at either cap, and purged with the node's rows. Bounds: `CLN_PARTS_PER_GROUP` live parts per group, `CLN_MAX_PART_ROWS` rows in all ([Lightning payments](lightning.md#core-lightnings-grouped-payments-d62-choice-5)). |
| **v12** `ln_channel_txs` | (`node_pubkey`, `txid`, `role`, `channel_point`) PK, `peer_pubkey`, `capacity`, **v13:** `public`, `taproot` | Your node's channel transactions (D48): `role` `open` \| `close` \| `sweep`; `channel_point` = the funding outpoint. Filled each poll round from the channel lists; purged with the payments. Indexes on (`txid`) and, **v15**, (`node_pubkey`, `channel_point`) for learning channel facts. `public` / `taproot` (D50): 1 / 0 as the node said while the channel was open, `NULL` = not known (never read as private). See [Channel transactions](lightning.md#channel-transactions-d48). |
| **v14** `next_spends` | (`txid`, `vout`) PK, `state`, `spender_txid`, `version`, `rbf`, `locktime_kind`, `segwit`, `spender_height`, `checked_height` | What your server said of each payment output of your spends (D53, [Change found by its next spend](privacy.md#change-found-by-its-next-spend-privacynext_spendrs-d53)): `state` `unspent` \| `spent` \| `unknown_busy` \| `error`; for `spent`, the spender's id and its four settings (`locktime_kind` `zero` \| `height` \| `time`) and block (`NULL` in the mempool); `checked_height` = the tip when asked. Written only while `txid` is stored; deleted with its spend (a vanished tx, a wallet removal's purge `purge_next_spends`, the reconcile at unlock) and cleared by a rescan from scratch. |
| **v8** `labels` | (`type`, `ref`) PK, `label`, `origin`, `spendable`, `wallet_id` | Your BIP329 labels (D34). `ref` canonical per type; `label` NULL = a row that only carries an imported `spendable`; `wallet_id` = the owner of an `addr` label (for an address not used yet). See [Labels](page.md#labels-d34). |

**Migrations** are an append-only array `MIGRATIONS` in `storage/store/migrations.rs`: entry *i* upgrades version
*i* → *i+1*; `migrate()` runs every entry above the DB's `PRAGMA user_version`, each in its own
transaction together with its version bump. Never edit a shipped entry — add a new one.
Migrations run at open, after `store::listing_at` has read the file through a read-only
connection and `access::check_listed` has decided, and before `reconcile`. **Baseline (D38):** an *existing* DB opens only at
`BASELINE_VERSION` = **8** or later — older and newer ones are refused untouched
([Which data opens](#which-data-opens-d38)) — so an existing DB runs at most the v9 to v16 steps (the
previous version's v8 → v9 → v10 → v11 → v12 → v13 → v14 → v15 → v16), and the earlier steps only ever run in full, on a new DB. Before 1.0 they are squashed into one baseline schema
([D38](../adr/0038-pre-release-compatibility.md)).

| Version | Change | Why |
|---|---|---|
| v1 | `txs`, `outputs` (with `wallet`/`chain`/`addr_index` stamps), `inputs`; indexes `idx_inputs_prev`, `idx_outputs_owned` | The initial transaction graph. |
| v2 | `inputs.value`, `inputs.address` | Fees *and* future privacy analysis read input provenance from the store without refetching. |
| v3 | `addresses`, `meta`, `idx_addresses_wallet`, `idx_outputs_address` | Wallet identity by descriptor id; ownership derived (D21). |
| v4 | drops `idx_outputs_owned`, then `outputs.wallet`, `outputs.chain`, `outputs.addr_index` (`ALTER TABLE … DROP COLUMN`) | Nothing after v4 can read the stamps even by mistake. Needs SQLite ≥ 3.35; the bundled SQLCipher builds SQLite 3.54.1 (`Cargo.lock`), and the test `bundled_sqlite_supports_drop_column` fails if a dependency downgrade drops below 3.35. |
| v5 | `idx_txs_height_txid` on `txs(height, txid)` | The transaction list's order (D25); additive. |
| v6 | `txs.vsize INTEGER` | Fee rate (D26). |
| v7 | `addresses.status`, `idx_inputs_address` | The live engine (D27): a `NULL` status means "process this address at the next catch-up". |
| v8 | `labels` | Your labels (D34) — the first data the node can't give back. |
| v9 | `txs.version`, `txs.locktime`, `inputs.sequence`, `inputs.low_r` | The wallet fingerprint (D43). No fill-in: older rows stay `NULL` until a rescan from scratch stores every tx again. |
| v10 | `ln_payments`, `ln_invoices` + their indexes | Your Lightning payments and invoices (D46); additive. The committed v9 fixture is migrated on a copy by its test. |
| v11 | `idx_ln_invoices_hash_idx` on `ln_invoices(node_pubkey, payment_hash, idx)`; drops `idx_ln_invoices_hash` | The Payments list's memo lookup ("the first invoice with this hash", in `idx` order) walked the primary key — every invoice for every payment row, 1–2 s a page at 100,000 payments; now one index search (D47). Its first two columns serve every lookup the dropped index served (`EXPLAIN QUERY PLAN` asserted by `lightning::store`'s `the_hash_lookups_use_the_memo_index`). The v9 fixture migrates on a copy to v11. |
| v12 | `ln_channel_txs` + `idx_ln_channel_txs_txid` | Your channels' opens, closes and sweeps (D48), so Activity and a coin's history can name them; additive. The v9 fixture migrates on a copy to v12. |
| v13 | `ln_channel_txs.public`, `ln_channel_txs.taproot`, `ln_invoices.route_hints` (three `ALTER TABLE … ADD COLUMN`, one transaction) | What your node shows an observer (D50): publicity and Taproot are only readable while a channel is open, so they are kept; route hints counted. Older rows stay `NULL` (unknown); a rescan from scratch refetches the invoices. The v9 fixture migrates on a copy to v13. |
| v14 | `next_spends` (one `CREATE TABLE`, one transaction) | Change found by its next spend (D53): your server's answers, kept so each payment is asked once (re-asked only when it can still change). Additive. The v9 fixture migrates on a copy to v14. |
| v15 | `idx_ln_channel_txs_node_point` on `ln_channel_txs(node_pubkey, channel_point)` | Channel facts (D50) spread with one set-based update: the index serves both the per-channel aggregate and the rows that can learn a fact. No channel history is pruned. Additive. The v9 fixture and a populated v14 fixture migrate on copies to v15. |
| v16 | `ln_payments.groupid`, `.compacted`, `.sealed_upto`; `idx_ln_payments_hash` → (`node_pubkey`, `payment_hash`, `groupid`); `ln_payment_parts`; `deleted_unknown` invoice status; `meta.ln_cln_payments_seen` | Core Lightning's grouped payment heads and parts and deleted invoices (D62 choices 5–6). Additive: LND rows keep `groupid` NULL, `compacted` 0 and `sealed_upto` NULL and every existing LND behaviour and test name is unchanged. The v9 fixture and a populated v15 fixture migrate on copies to v16. |

### Wallet identity and ownership (D21)

A wallet's **id** is the 8-character BIP-380 checksum of its canonical descriptor
(`config::wallet_id`: parse as `Descriptor<DescriptorPublicKey>`, print with miniscript's
`Display`, take the part after `#`). Re-printing normalizes `h`/`'`, an optional pasted checksum
and hex case, so one wallet = one id; names and list order play no part.

**Mainnet keys at every input boundary.** `Config::validate` walks every key of every parsed
descriptor at setup and config save: each extended key must have `NetworkKind::Main`, including
every cosigner and both single-path and multipath forms. Raw public keys have no network marker
and stay accepted. `Config::check_connection` repeats the key check when a vault opens and before
the live worker connects. This keeps `descriptor_address`'s mainnet derivation from ever receiving
a testnet extended key.

**Ownership is derived, never stamped.** An output is ours iff its `address` is in `addresses`;
the queries JOIN on it:

- **UTXOs** (`current_utxos`): owned outputs that no stored input spends, each with its
  `wallet_id`, `chain`, `addr_index`.
- **Balance over time** (`balance_over_time`): +value at each owned output, −value when spent.
  Deltas at one block height are netted; points follow height, and a block whose time is not
  later than the previous point's joins it (a block's time can be earlier than its parent's),
  so the balance never dips before the receipt that funds a spend.
- **Store-first portfolio** (`portfolio::portfolio_from_stored`): maps `wallet_id` → the
  wallet's position in the **current** config at render time (positions are never stored), so
  renaming/reordering is harmless.

**Invariant:** `addresses` only holds wallets present in the current config, so no query needs
an extra filter. It is kept by:

1. **Validation** — `Config::validate` rejects duplicate ids and any address shared by two
   wallets in indices 0..20 of every chain (400 on `/setup` and `/config`).
2. **Discovery** (the live engine's catch-up and gap extension) records only used addresses
   (`store::record_addresses`, one transaction). Same id → no-op; a different id →
   `AddressConflict`, which sync turns into an error naming both wallets (the overlap backstop
   beyond index 20).
3. **Forget on remove** (`store::forget_wallets`), on `/config` save for every id in the old
   config but not the new one (editing a descriptor = remove + add), and any id a previous save
   left in the pending-removal mark (`meta.pending_forget`). ONE transaction: delete
   those wallets' `addresses` rows, then every tx that no longer touches a remaining owned
   address — no output paying an owned address, no input whose `address` is owned, and no input
   whose `(prev_txid, prev_vout)` leads to a stored output paying an owned address (the path
   for an input row with a `NULL` `address`) — with its outputs and inputs, and the labels
   that go with them (`LabelPurge`, D34). Txs shared with a remaining wallet stay. Then `VACUUM`
   outside the transaction (best effort, D44). **Order** in `/config` (D44): verify the
   passphrase → record what is removed in the pending-removal mark in `meta` (the forgotten
   wallet ids, and `lightning` when no node remains and rows are stored; joining any earlier
   mark, written only when it changes, and if it can't be written the save is refused) → save
   the vault atomically → purge the marked wallets still absent from the config (and
   `lightning::store::forget` when no node remains) → clear the mark once both purges succeeded.
   A failed vault write puts the earlier mark back and deletes nothing — no label is lost. A
   crash leaves the new mark: beside the old vault the next unlock keeps everything and clears
   it; beside the new vault a purge that fails, or a crash before the mark clear, leaves the
   mark over the remaining rows, which step 4 finishes at the next unlock (only what the mark
   names).
4. **Finish marked removals, refuse any other unlisted history at unlock**
   (`store::listing_at`, `access::check_listed`, `ownership::reconcile`,
   `lightning::store::reconcile`; the reconciles also run at setup, where a fresh DB has nothing
   to refuse): before any migration or reconcile, `access::open` calls `store::listing_at`,
   which reads the recorded wallet ids, the `pending_forget` mark and whether Lightning rows
   exist through a read-only connection (with the hot-journal fallback; missing later tables are
   skipped), and `access::check_listed` decides from that listing. Any recorded wallet or stored
   Lightning rows the config lacks and the mark doesn't name — an older `vault.age` beside a
   newer `history.db`, this vault beside an older `history.db`, or a removal begun under an
   earlier version, which has no mark — is refused unchanged (**428** `AccessError::Unlisted`:
   what is there, that nothing changed, the three causes and the guide's Backup and restore
   steps, including removing the wallet or node again in Settings). Then `ownership::reconcile`
   forgets only recorded ids the config lacks and the mark names, aligns the chains (step 5) and
   drops orphan next-spend rows; `lightning::store::reconcile` deletes the Lightning history
   only when no node is configured and the mark names `lightning`. Both successes clear the
   mark. A reconcile failure is logged (`history: ownership check failed …`) but doesn't block
   unlocking, keeps the mark, and retries at the next unlock, so the config can still be fixed.
5. **A wallet's chain follows its marker** (D49, `ownership::align_chains`): a single-path
   wallet's addresses all sit on its one chain, numbered by `Wallet::chains` (its `chain`
   marker, absent = 0). When a save changes the marker — the node's change wallet marked
   `change` after it synced as chain 0 — the same save, after the vault write, rewrites that
   wallet's `addresses.chain` in one transaction (`store::set_chains`). Nothing else is keyed by
   chain (outputs, inputs and labels name an address; the engine's cursors and pending overlay
   are rebuilt by its restart) and statuses stay, so nothing is fetched again. A failure is
   logged; the next unlock's reconcile finishes it.
