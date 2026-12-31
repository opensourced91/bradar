//! Getting at the data at rest with a passphrase (D23): the key hierarchy, and which data this
//! app agrees to open (D38).
//!
//! ```text
//! passphrase ──scrypt (age)──► vault.age = { config, db_key }
//!                                             │
//!                                   db_key (256 random bits, raw)
//!                                             ▼
//!                                   history.db (SQLCipher, no KDF)
//! ```
//!
//! The passphrase only ever unlocks the vault; the vault holds the database's random key. So an
//! offline attack on `history.db` alone faces a 256-bit key, and on the vault, scrypt.
//!
//! **Refused, never changed (D38).** Unlock opens only what this version can use as it is: a
//! vault in the current format whose descriptors have mainnet extended keys and whose connection
//! settings pass the onion/proxy rules (D29), and a `history.db` at a schema it can migrate
//! ([`store::BASELINE_VERSION`] or later, not newer than it knows). Anything else is answered with
//! a [`AccessError::Conflict`] that says what to do — and the files are only read, so they stay
//! byte-identical. Setup likewise refuses a data directory that already holds a `history.db`
//! without a vault to open it. A history that holds wallets or Lightning rows the vault doesn't
//! list is refused too ([`check_listed`], [`AccessError::Unlisted`]) unless a pending-removal
//! mark explains them ([`store::pending_forget`]): the check reads the file through a read-only
//! connection **before** any migration, so a vault older than `history.db`, or a removal begun
//! under an earlier version, changes nothing and says what to do (D21, D44).
//!
//! Every function here is blocking (scrypt, SQLCipher); `main` runs them in `spawn_blocking`
//! inside the KDF single-flight and maps [`AccessError`] to HTTP.

use crate::storage::db_key::DbKey;
use crate::storage::paths::Paths;
use crate::storage::store::{self, SchemaRefusal};
use crate::storage::vault::{self, OldFormat, TooMuchWork, VaultContents, WrongPassphrase};
use crate::util::locked;
use crate::wallet::config::Config;
use rusqlite::Connection;
use std::error::Error;
use std::sync::Mutex;

/// Minimum length, in characters, of a new vault passphrase. The vault is only as strong as
/// this passphrase against offline guessing; the setup page and the change-passphrase form
/// enforce the same rule.
pub const MIN_PASSPHRASE_CHARS: usize = 12;

/// Shown when the vault is in the old format ([`OldFormat`]). Nothing was changed.
pub const OLD_VAULT_MSG: &str = "This vault.age is in an old format that this app no longer \
     opens. Nothing was changed. To continue: move vault.age and history.db out of the data \
     folder (keep them as a backup), reload this page and set up again with your descriptors — \
     the history is rebuilt from your node, but your labels come back only from a labels export \
     or the old vault.age and history.db files you kept.";

/// Shown when the vault asks for more scrypt work than this app allows ([`TooMuchWork`]).
pub const HEAVY_VAULT_MSG: &str = "This vault needs more work to open than this app allows \
     (its encryption was made with a higher scrypt cost than any version of this app writes). \
     Nothing was changed, and the passphrase was not checked. To continue: move vault.age and \
     history.db out of the data folder (keep them as a backup), reload this page and set up \
     again with your descriptors — the history is rebuilt from your node, but your labels come \
     back only from a labels export or the old vault.age and history.db files you kept.";

/// Shown when Setup finds a `history.db` but no vault. Nothing was changed.
pub const ORPHAN_DB_MSG: &str = "The data folder already holds a history.db, but no vault.age \
     to open it. Nothing was changed. To continue: move history.db (and any history.db-… file \
     next to it) out of the data folder, then set up again — or put back the vault.age that \
     belongs to it and unlock.";

/// Why a passphrase operation failed; `main` turns each into a status code.
#[derive(Debug)]
pub enum AccessError {
    /// The vault didn't decrypt (401 at unlock, 403 for a signed-in check).
    WrongPassphrase,
    /// Bad input, e.g. a too-short new passphrase (400). The text is shown to the user.
    Invalid(String),
    /// The current state forbids it — a vault already exists, or data this app refuses to open
    /// (409). The text is shown to the user and says what to do.
    Conflict(String),
    /// The history holds wallets or Lightning rows this vault doesn't list and no pending-removal
    /// mark explains them (428): unlocking would delete them with their labels, so it refuses and
    /// changes nothing. The text is shown to the user and says what to do.
    Unlisted(String),
    /// Anything else (500).
    Failed(String),
}

/// Map an internal error to [`AccessError::Failed`] with a leading context.
fn failed(context: &str) -> impl FnOnce(Box<dyn Error>) -> AccessError + '_ {
    move |e| AccessError::Failed(format!("{context}: {e}"))
}

/// A new passphrase must have at least [`MIN_PASSPHRASE_CHARS`] characters (Unicode scalar
/// values, matching the pages' `[...s].length`).
pub fn check_new_passphrase(passphrase: &str) -> Result<(), AccessError> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(AccessError::Invalid(format!(
            "the passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
        )));
    }
    Ok(())
}

/// Decrypt the vault: a decryption failure is [`AccessError::WrongPassphrase`], a vault in the
/// old format the [`OLD_VAULT_MSG`] conflict, one above the scrypt ceiling [`HEAVY_VAULT_MSG`].
fn load(paths: &Paths, passphrase: &str) -> Result<VaultContents, AccessError> {
    vault::load(&paths.vault, passphrase).map_err(|e| {
        if e.downcast_ref::<WrongPassphrase>().is_some() {
            AccessError::WrongPassphrase
        } else if e.downcast_ref::<OldFormat>().is_some() {
            AccessError::Conflict(OLD_VAULT_MSG.into())
        } else if e.downcast_ref::<TooMuchWork>().is_some() {
            AccessError::Conflict(HEAVY_VAULT_MSG.into())
        } else {
            AccessError::Failed(format!("could not read the vault: {e}"))
        }
    })
}

/// What the user reads when `history.db` is refused ([`SchemaRefusal`]). Nothing was changed.
fn refusal_message(refusal: &SchemaRefusal) -> String {
    match refusal {
        SchemaRefusal::TooOld { found } => format!(
            "history.db was written by an older version of this app (schema {found}) that this \
             one can't upgrade. Nothing was changed. To continue: move history.db (and any \
             history.db-… file next to it) out of the data folder, keeping it as a backup, and \
             unlock again — the history is rebuilt from your node; then import your labels \
             export in Settings → Data."
        ),
        SchemaRefusal::TooNew { found, known } => format!(
            "history.db was written by a newer version of this app (schema {found}; this one \
             knows up to {known}). Nothing was changed. To continue: run that newer version \
             again, or put back the copy of the data folder you made before it."
        ),
    }
}

/// Open the DB with the vault's key: a [`SchemaRefusal`] becomes its [`AccessError::Conflict`],
/// any other failure (e.g. a key that doesn't fit) [`AccessError::Failed`].
fn open_db(paths: &Paths, key: &DbKey) -> Result<Connection, AccessError> {
    store::open(&paths.db, key).map_err(|e| match e.downcast_ref::<SchemaRefusal>() {
        Some(refusal) => AccessError::Conflict(refusal_message(refusal)),
        None => history_open_failed(e),
    })
}

/// What any failure to read or open `history.db` says: the vault opened, the history didn't.
fn history_open_failed(e: Box<dyn Error>) -> AccessError {
    AccessError::Failed(format!(
        "the vault opened but the history database didn't: {e}"
    ))
}

/// Setup's all-or-nothing core: a fresh random DB key, the vault, then a new DB under that key.
/// Refuses to overwrite an existing vault (409), and to start next to a `history.db` that has no
/// vault ([`ORPHAN_DB_MSG`], 409) — that file is left alone. If the DB can't be created, the
/// vault just written (and the DB file this call created) is deleted so a retry starts clean.
pub fn create(
    paths: &Paths,
    config: Config,
    passphrase: &str,
) -> Result<(Config, Connection), AccessError> {
    if vault::exists(&paths.vault) {
        return Err(AccessError::Conflict(
            "A vault already exists — unlock it instead.".into(),
        ));
    }
    if paths.db.exists() {
        return Err(AccessError::Conflict(ORPHAN_DB_MSG.into()));
    }
    let key = DbKey::generate().map_err(failed("could not generate the database key"))?;
    let contents = VaultContents::new(config, key);
    vault::save(&paths.vault, &contents, passphrase).map_err(failed("could not save the vault"))?;
    let db = store::open(&paths.db, &contents.db_key).map_err(|e| {
        let _ = vault::remove(&paths.vault);
        let _ = std::fs::remove_file(&paths.db);
        AccessError::Failed(format!(
            "could not open the history database ({e}). Nothing was saved."
        ))
    })?;
    Ok((contents.config, db))
}

/// Unlock: decrypt the vault (wrong passphrase → [`AccessError::WrongPassphrase`]), check that
/// it and its config are ones this app opens, check through a read-only connection **before any
/// migration or write** that the history lists nothing the vault doesn't (or a pending-removal
/// mark explains it; [`AccessError::Unlisted`], D38), and only then open the DB with the
/// vault-held key. Every refusal leaves both files as they were.
pub fn open(paths: &Paths, passphrase: &str) -> Result<(Config, Connection), AccessError> {
    let contents = load(paths, passphrase)?;
    contents.config.check_connection().map_err(|e| {
        AccessError::Conflict(format!(
            "The wallet or connection settings saved in this vault aren't accepted: {e}. Nothing \
             was changed. To continue: move vault.age and history.db out of the data folder (keep \
             them as a backup), reload this page and set up again with mainnet wallet descriptors, \
             a .onion Electrum host, an Electrum port from 1 to 65535 and a Tor proxy on this \
             machine."
        ))
    })?;
    if let Some(listing) =
        store::listing_at(&paths.db, &contents.db_key).map_err(history_open_failed)?
    {
        check_listed(&listing, &contents.config)?;
    }
    let db = open_db(paths, &contents.db_key)?;
    Ok((contents.config, db))
}

/// `POST /config`'s blocking core, in crash-safe order (D44): prove the passphrase opens the
/// current vault → mark in `meta` what this save removes (the forgotten wallet ids, and the
/// Lightning history when no node remains; [`store::pending_forget`]) → re-encrypt the vault with
/// the new config and the SAME DB key (taken from this decryption, never from memory) → only
/// then forget the removed wallets in the DB, give single-path wallets the stored chain their
/// marker says (D49, [`crate::storage::ownership::align_chains`]) — and, with no Lightning node
/// left in the config, forget its payments and invoices (D46) → clear the mark once both purges
/// succeeded. The vault write is the commit point: if it fails, nothing was deleted — in
/// particular no label, the one thing a rescan can't bring back — and the earlier mark is put
/// back, best effort. If the process dies before or around it, the new mark stays: beside the
/// old vault the next unlock keeps everything and clears the mark, beside the new vault it
/// finishes the removal. If the mark can't be written the save is refused before anything is
/// changed. If a purge then fails, the save still stands (the new config is in force) and the
/// mark stays: the error is logged, and the next unlock finishes only what the mark names
/// ([`crate::storage::ownership::reconcile`], [`crate::lightning::store::reconcile`]).
pub fn save_config(
    paths: &Paths,
    db: &Mutex<Connection>,
    config: Config,
    forgotten: &[String],
    passphrase: &str,
) -> Result<Config, AccessError> {
    let mut contents = load(paths, passphrase)?;
    contents.config = config;
    let ids = contents
        .config
        .wallet_ids()
        .map_err(failed("could not save the settings"))?;
    // Before the vault write: add what this save removes to the pending mark, so an unlock can
    // finish it or tell it from an older vault. Entries already pending stay until the save
    // succeeds and both purges finish — the vault still lacks them until then — and are only
    // purged if the new config still lacks them (a wallet added back is left alone).
    let (before, pending) = {
        let conn = locked(db);
        let marked = (|| {
            let before = store::pending_forget(&conn)?;
            let mut pending = before.clone();
            pending.extend(forgotten.iter().cloned());
            if contents.config.lightning.is_none() && crate::lightning::store::has_rows(&conn)? {
                pending.insert(store::FORGET_LIGHTNING.into());
            }
            if pending != before {
                store::set_pending_forget(&conn, &pending)?;
            }
            Ok::<_, Box<dyn Error>>((before, pending))
        })();
        marked.map_err(failed("could not prepare the removal; nothing was saved"))?
    };
    if let Err(e) = vault::save(&paths.vault, &contents, passphrase) {
        // The vault still lists everything: put the earlier mark back (best effort).
        if before != pending {
            let _ = store::set_pending_forget(&locked(db), &before);
        }
        return Err(failed("could not save the vault")(e));
    }
    let listed: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    let removing: Vec<String> = pending
        .iter()
        .filter(|id| id.as_str() != store::FORGET_LIGHTNING && !listed.contains(id.as_str()))
        .cloned()
        .collect();
    let keep = crate::labels::store::config_xpubs(&contents.config);
    let mut conn = locked(db);
    let mut done = true;
    if let Err(e) = store::forget_wallets(&mut conn, &removing, &keep) {
        done = false;
        eprintln!(
            "config: saved, but the removed wallets' history could not be deleted yet \
             (retried at next unlock): {e}"
        );
    }
    // D49: a wallet's chain marker changed (say, marked as the node's change) → its stored
    // addresses take the chain it now says; the engine restarted after the save reads them so.
    if let Err(e) = crate::storage::ownership::align_chains(&mut conn, &contents.config) {
        eprintln!(
            "config: saved, but the wallets' stored chains could not be updated yet (retried at \
             next unlock): {e}"
        );
    }
    if contents.config.lightning.is_none()
        && let Err(e) = crate::lightning::store::forget(&mut conn)
    {
        done = false;
        eprintln!(
            "config: saved, but the removed Lightning node's payments could not be deleted yet \
             (retried at next unlock): {e}"
        );
    }
    if done
        && !pending.is_empty()
        && let Err(e) = store::set_pending_forget(&conn, &Default::default())
    {
        eprintln!("config: saved; the removal's mark could not be cleared yet: {e}");
    }
    drop(conn);
    Ok(contents.config)
}

/// Refuse ([`AccessError::Unlisted`]) when the history holds wallets, or a Lightning history,
/// that `config` doesn't list and no pending-removal mark explains ([`store::pending_forget`]):
/// the vault is then older or newer than the history, or a removal began under an earlier
/// version and didn't finish, and the reconcile that follows would delete them with their
/// labels. Deletes nothing: [`open`] calls it with the listing read through a read-only
/// connection before any migration. The message is true for every cause — an older vault, an
/// older history, or a removal begun under an earlier version — says nothing was changed, gives
/// the full steps (and removing the wallet or node again in Settings for someone who removed
/// it), and names the guide's section.
pub fn check_listed(listing: &store::Listing, config: &Config) -> Result<(), AccessError> {
    let ids: std::collections::HashSet<String> = config
        .wallet_ids()
        .map_err(failed("could not check the history"))?
        .into_iter()
        .collect();
    let wallets = listing
        .wallet_ids
        .iter()
        .filter(|id| !ids.contains(*id) && !listing.pending_forget.contains(*id))
        .count();
    let lightning = config.lightning.is_none()
        && !listing.pending_forget.contains(store::FORGET_LIGHTNING)
        && listing.lightning_rows;
    if wallets == 0 && !lightning {
        return Ok(());
    }
    let mut what = Vec::new();
    if wallets == 1 {
        what.push("1 wallet with its transactions and labels".to_string());
    } else if wallets > 1 {
        what.push(format!(
            "{wallets} wallets with their transactions and labels"
        ));
    }
    if lightning {
        what.push("a Lightning history".into());
    }
    Err(AccessError::Unlisted(format!(
        "The history holds data this vault.age doesn't list: {}. Nothing was changed. This can \
         be an older vault.age beside a newer history.db, this vault beside an older history.db, \
         or a removal begun under an earlier version that didn't finish. If you restored one \
         file from an older backup, put that file back from the same moment as the other to use \
         the history as it is. To keep this history with this vault, follow Backup and restore in \
         the user guide: stop the app; move history.db and any history.db-… file next to it \
         aside; start the app and unlock; add the missing wallets and Lightning node again in \
         Settings; stop the app; delete the new history.db and its history.db-… files; put the \
         old history.db back; start the app and unlock. If you removed a wallet or the Lightning \
         node yourself, remove it again in Settings afterwards.",
        what.join(" and ")
    )))
}

/// Check `passphrase` against the vault — it decrypts, or it is
/// [`AccessError::WrongPassphrase`] — and nothing else (D34: a labels export asks for it). Runs
/// the vault's scrypt KDF, so callers hold the KDF single-flight slot.
pub fn verify_passphrase(paths: &Paths, passphrase: &str) -> Result<(), AccessError> {
    load(paths, passphrase).map(|_| ())
}

/// `POST /passphrase`'s blocking core: decrypt the vault with `current` (that IS the check;
/// wrong → [`AccessError::WrongPassphrase`]) → validate `new` (400) → re-encrypt the very same
/// contents under `new`, atomically. The DB is not touched: its key lives inside the vault.
pub fn change_passphrase(paths: &Paths, current: &str, new: &str) -> Result<(), AccessError> {
    let contents = load(paths, current)?;
    check_new_passphrase(new)?;
    vault::save(&paths.vault, &contents, new).map_err(failed("could not save the vault"))
}

#[cfg(test)]
mod tests;
