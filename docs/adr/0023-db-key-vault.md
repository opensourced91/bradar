# D23 — Random DB key held in the vault; raw-key SQLCipher; automatic migration; passphrase change re-encrypts only the vault
Status: Accepted · Date: 2026-11-01 · Revised by D38 · Supersedes —

## Context

`history.db` was keyed directly by the passphrase (`PRAGMA key`), i.e. through SQLCipher's own
PBKDF2 — far cheaper to brute-force offline than the vault's scrypt, so the DB was the weak link.

## Decision

- **Key hierarchy.** The passphrase only unlocks the vault (age/scrypt). The vault plaintext
  becomes `VaultContents { format = 2, migration_pending, db_key, config }`; `db_key` is 256 bits
  from the OS CSPRNG (`rand::rngs::SysRng`, no new dependency). `Config` itself is unchanged, so
  the key can't reach `GET /api/config` (tested). The key is never kept in memory between
  requests: routes that rewrite the vault decrypt it anyway to verify the passphrase and take the
  key from there.
- **Raw key.** `PRAGMA key = "x'<64 hex>'"` — SQLCipher uses it as the AES key, no KDF; the
  passphrase never reaches SQLCipher. Key bytes, hex, SQL text and vault plaintext live in
  `Zeroizing` buffers (best effort).
- **Change passphrase** (`POST /passphrase`, session + Origin + KDF slot + throttle): decrypt with
  the current one → check the new one (≥ 12 chars) → re-encrypt the same contents. The DB is not
  touched and the session stays.
- **Why.** One strong KDF (scrypt) guarding everything, and a passphrase that can be changed
  without rewriting the history.

## Alternatives considered

- **Key the DB directly by the passphrase.** Rejected: SQLCipher's PBKDF2 is far cheaper to
  brute-force offline than the vault's scrypt, so the DB would be the weak link.
- **In-place `PRAGMA rekey`.** Rejected for the migration: it goes through a rollback journal of
  passphrase-keyed pages, while a new file plus an atomic `rename` keeps the DB as one whole
  database under exactly one key, so recovery is just "which key opens it".
- **Re-encrypt the history on a passphrase change.** Rejected: the DB key is independent of the
  passphrase, so only the vault needs re-encrypting.

## Consequences

One strong KDF guards everything, and a passphrase can be changed without rewriting the history.
The cost is that `vault.age` is required to read `history.db`; without it the history is rebuilt
by syncing (it is a cache). Key material is zeroized on a best-effort basis. A format-1 vault is
no longer migrated: D38 refuses it unchanged (see Amendments).

## Amendments

- **2026-11-10 — D38 removed the automatic migration.** The format-1 vault path (a bare `Config`,
  which still parsed), `rekey_from_passphrase` and the `history.db.rekey` crash recovery are gone;
  such a vault is refused unchanged. D38 removed it as an upgrade path for data no longer present,
  and a refusal keeps the old file byte-identical. The original mechanism was: at the first unlock
  of a format-1 vault, (a) save the vault with a new key and `migration_pending = true` → (b)
  re-key the DB → (c) save without the flag. Opening tried the vault's key first; only if that failed and
  the flag was set did it redo (b) with the same key. Setup reused the path when it found an
  existing `history.db` that opened with the passphrase, and it was tested at every crash point.
  The re-key used `sqlcipher_export` into a new file + atomic `rename`, not in-place
  `PRAGMA rekey`: the DB file was always one whole database under exactly one key, so recovery was
  just "which key opens it"; in-place rekey went through a rollback journal of passphrase-keyed
  pages. No journal, temp or passphrase-keyed copy remained after success. On SSD/APFS the
  unlinked old file's blocks could not be guaranteed erased — residue was the old *encrypted*
  file, no weaker than before. The change-passphrase route also refused a vault not fully
  migrated (409) rather than migrating there, because unlock always finished the migration first
  and migrating mid-session would have replaced the DB file under the open connection; that
  refusal no longer arises because such a vault is refused at unlock.
