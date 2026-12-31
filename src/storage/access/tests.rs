use super::*;
use crate::storage::ownership;
use crate::storage::store::OwnedAddress;
use crate::wallet::config::Wallet;
use bitcoin::hashes::{Hash, sha256};

const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
const PASS: &str = "correct horse battery";

fn wallet(name: &str, descriptor: String) -> Wallet {
    Wallet {
        name: name.into(),
        descriptor,
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    }
}

fn config_with(wallets: Vec<Wallet>) -> Config {
    Config::for_tests(wallets)
}

fn config() -> Config {
    config_with(vec![wallet(
        "Test",
        format!("wpkh([73c5da0a/84'/0'/0']{XPUB}/<0;1>/*)"),
    )])
}

/// A scratch data directory under the OS temp dir (never the real one), removed when the
/// guard drops — even if the test fails. Derefs to its [`Paths`].
struct Scratch {
    paths: Paths,
    _dir: crate::util::TempPath,
}
impl std::ops::Deref for Scratch {
    type Target = Paths;
    fn deref(&self) -> &Paths {
        &self.paths
    }
}
fn scratch(tag: &str) -> Scratch {
    let dir = crate::util::TempPath::dir(&format!("access_{tag}"));
    Scratch {
        paths: Paths::in_dir(dir.to_path_buf()),
        _dir: dir,
    }
}

fn owned(address: &str, wallet: &Wallet) -> OwnedAddress {
    OwnedAddress {
        address: address.into(),
        wallet_id: wallet.id().unwrap(),
        chain: 0,
        index: 0,
    }
}

/// A current vault (keyed to [`DbKey::test`]) over a DB built up to schema `version`,
/// holding one owned address — `version` 8 is the data the one existing install has.
fn data_at_version(tag: &str, version: usize) -> Scratch {
    let paths = scratch(tag);
    vault::save(
        &paths.vault,
        &VaultContents::new(config(), DbKey::test()),
        PASS,
    )
    .unwrap();
    let db = store::create_at_version(&paths.db, &DbKey::test(), version);
    db.execute(
        "INSERT INTO addresses (address, wallet_id, chain, addr_index) VALUES (?1, ?2, 0, 0)",
        [&"bc1qmine".to_string(), &config().wallets[0].id().unwrap()],
    )
    .unwrap();
    paths
}

/// Everything a refusal must leave as it was: each file's name, SHA-256, size, mode and
/// modification time, in name order.
fn fingerprint(paths: &Paths) -> Vec<(String, String, u64, u32, std::time::SystemTime)> {
    use std::os::unix::fs::PermissionsExt;
    let mut files: Vec<_> = std::fs::read_dir(&paths.dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let meta = e.metadata().unwrap();
            let bytes = std::fs::read(e.path()).unwrap();
            (
                e.file_name().into_string().unwrap(),
                sha256::Hash::hash(&bytes).to_string(),
                meta.len(),
                meta.permissions().mode(),
                meta.modified().unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

/// `open` refuses with a 409 whose text contains `needle`, and every file is unchanged.
fn assert_refused_untouched(paths: &Paths, needle: &str) {
    let before = fingerprint(paths);
    match open(paths, PASS) {
        Err(AccessError::Conflict(m)) => {
            assert!(m.contains(needle), "{m}");
            assert!(m.contains("Nothing was changed"), "{m}");
        }
        Err(e) => panic!("expected a refusal, got {e:?}"),
        Ok(_) => panic!("expected a refusal, but it opened"),
    }
    assert_eq!(fingerprint(paths), before);
}

#[test]
fn passphrase_minimum_counts_characters() {
    assert!(check_new_passphrase("elevenchars").is_err()); // 11
    assert!(check_new_passphrase("twelve chars").is_ok()); // 12
    // 12 bytes but only 6 characters: still too short.
    assert!(check_new_passphrase("éééééé").is_err());
}

#[test]
fn setup_creates_a_raw_keyed_db_with_a_fresh_key() {
    let paths = scratch("setup");
    let (_, db) = create(&paths, config(), PASS).unwrap();
    drop(db);
    let contents = vault::load(&paths.vault, PASS).unwrap();
    assert_ne!(contents.db_key, DbKey::test()); // a fresh random key
    assert!(store::open(&paths.db, &contents.db_key).is_ok());
    assert!(matches!(
        create(&paths, config(), PASS),
        Err(AccessError::Conflict(_))
    ));
}

// D38: a history.db with no vault can't be opened by anyone — Setup refuses to start next
// to it rather than overwrite or move it, and saves no vault.
#[test]
fn setup_next_to_a_history_db_without_a_vault_changes_nothing() {
    let paths = data_at_version("setup_orphan", 8);
    vault::remove(&paths.vault).unwrap();
    let before = fingerprint(&paths);
    let err = create(&paths, config(), PASS).err().unwrap();
    assert!(
        matches!(&err, AccessError::Conflict(m) if m == ORPHAN_DB_MSG),
        "{err:?}"
    );
    assert_eq!(fingerprint(&paths), before);
    assert!(!paths.vault.exists());
}

// The data the previous version leaves (a current vault over a v8 DB) opens, and its DB is
// migrated to v11 (D43, D46, D47): the new columns and tables are there, empty, and the data is
// kept.
#[test]
fn unlock_opens_a_current_vault_over_a_baseline_db() {
    let paths = data_at_version("current", 8);
    let (config, db) = open(&paths, PASS).unwrap();
    assert_eq!(config.wallets[0].name, "Test");
    assert_eq!(
        store::recorded_wallet_ids(&db).unwrap(),
        vec![config.wallets[0].id().unwrap()]
    );
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 16);
    let has = |table: &str, column: &str| -> bool {
        db.query_row(
            &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
            [column],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    };
    assert!(has("txs", "version") && has("txs", "locktime"));
    assert!(has("inputs", "sequence") && has("inputs", "low_r"));
}

#[test]
fn unlock_with_a_wrong_passphrase_changes_nothing() {
    let paths = data_at_version("wrong", 8);
    let before = fingerprint(&paths);
    assert!(matches!(
        open(&paths, "not the passphrase"),
        Err(AccessError::WrongPassphrase)
    ));
    assert_eq!(fingerprint(&paths), before);
}

// D38: a DB below the baseline (here v7, the schema just before labels) is refused, not
// migrated — same bytes, size, mode and time afterwards; no journal or other file appears.
#[test]
fn unlock_refuses_a_db_below_the_baseline_and_changes_nothing() {
    let paths = data_at_version("too_old", 7);
    assert_refused_untouched(&paths, "older version of this app (schema 7)");
}

// D38: a DB from a newer app is refused too: this one can't know what its schema means.
#[test]
fn unlock_refuses_a_db_newer_than_this_app_and_changes_nothing() {
    let paths = data_at_version("too_new", 8);
    let db = store::open(&paths.db, &DbKey::test()).unwrap();
    db.pragma_update(None, "user_version", 17).unwrap();
    drop(db);
    assert_refused_untouched(
        &paths,
        "newer version of this app (schema 17; this one knows up to 16)",
    );
}

// D38: a vault in the old format — a bare config, next to a DB keyed by the passphrase — is
// refused before anything touches either file.
#[test]
fn unlock_refuses_an_old_format_vault_and_changes_nothing() {
    let paths = scratch("old_vault");
    vault::save_old_format(&paths.vault, &config(), PASS);
    let db = rusqlite::Connection::open(&paths.db).unwrap();
    db.pragma_update(None, "key", PASS).unwrap();
    db.execute_batch("CREATE TABLE t (x); PRAGMA user_version = 3;")
        .unwrap();
    drop(db);
    assert_refused_untouched(&paths, "old format");
    // The same refusal for the other passphrase routes: nothing re-encrypted.
    let before = fingerprint(&paths);
    assert!(matches!(
        change_passphrase(&paths, PASS, "a brand new passphrase"),
        Err(AccessError::Conflict(m)) if m == OLD_VAULT_MSG
    ));
    assert_eq!(fingerprint(&paths), before);
}

// ... and so is a vault left half-way through the old key move.
#[test]
fn unlock_refuses_a_vault_left_mid_migration() {
    let paths = data_at_version("mid_migration", 8);
    vault::save_mid_migration(&paths.vault, config(), PASS);
    assert_refused_untouched(&paths, "old format");
}

// D38 + D29: a stored config that breaks the onion/proxy rule is refused at unlock — the
// live engine never gets a config it must not connect with.
#[test]
fn unlock_refuses_a_stored_config_breaking_the_connection_rules() {
    for (tag, edit, needle) in [
        (
            "clearnet",
            (|c: &mut Config| c.electrum_onion = "electrum.example.com".into()) as fn(&mut Config),
            "v3 onion",
        ),
        (
            "lan_proxy",
            |c: &mut Config| c.tor_proxy = "10.0.0.5:9050".into(),
            "this machine",
        ),
        (
            "zero_electrum_port",
            |c: &mut Config| c.electrum_port = 0,
            "the Electrum server's port must be between 1 and 65535",
        ),
    ] {
        let paths = data_at_version(tag, 8);
        let mut bad = config();
        edit(&mut bad);
        vault::save(&paths.vault, &VaultContents::new(bad, DbKey::test()), PASS).unwrap();
        assert_refused_untouched(&paths, needle);
    }
}

#[test]
fn unlock_refuses_a_non_mainnet_descriptor_and_changes_nothing() {
    let paths = data_at_version("testnet_descriptor", 8);
    let mut key = XPUB.parse::<bitcoin::bip32::Xpub>().unwrap();
    key.network = bitcoin::NetworkKind::Test;
    let bad = config_with(vec![wallet("Testnet", format!("wpkh({key}/<0;1>/*)"))]);
    vault::save(&paths.vault, &VaultContents::new(bad, DbKey::test()), PASS).unwrap();
    assert_refused_untouched(&paths, "mainnet only");
}

#[test]
fn change_passphrase_reencrypts_only_the_vault() {
    let paths = data_at_version("chpw", 8);
    drop(open(&paths, PASS).unwrap()); // migrated to the latest, as a real session would
    let db_before = std::fs::read(&paths.db).unwrap();
    let new = "a brand new passphrase";

    assert!(matches!(
        change_passphrase(&paths, "not the passphrase", new),
        Err(AccessError::WrongPassphrase)
    ));
    assert!(matches!(
        change_passphrase(&paths, PASS, "too short"),
        Err(AccessError::Invalid(_))
    ));
    assert!(vault::load(&paths.vault, PASS).is_ok()); // both refusals changed nothing

    change_passphrase(&paths, PASS, new).unwrap();
    assert!(matches!(
        open(&paths, PASS),
        Err(AccessError::WrongPassphrase)
    ));
    let (config, db) = open(&paths, new).unwrap();
    assert_eq!(config.wallets[0].name, "Test");
    assert_eq!(
        store::recorded_wallet_ids(&db).unwrap(),
        vec![config.wallets[0].id().unwrap()]
    );
    drop(db);
    assert_eq!(
        vault::load(&paths.vault, new).unwrap().db_key,
        DbKey::test()
    ); // same key
    assert_eq!(std::fs::read(&paths.db).unwrap(), db_before); // DB file byte-identical
}

// D21 save order: a wrong passphrase purges nothing; the right one forgets the removed
// wallet's history, keeps the remaining wallet's, then saves the new vault — same DB key.
#[test]
fn saving_a_config_without_a_wallet_forgets_it_only_after_the_passphrase_check() {
    let keep = wallet("Keep", format!("wpkh({XPUB}/<0;1>/*)"));
    let drop_me = wallet("Drop", format!("tr({XPUB}/<0;1>/*)"));
    let old = config_with(vec![keep.clone(), drop_me.clone()]);
    let new = config_with(vec![keep.clone()]);

    let paths = scratch("save");
    let (_, mut conn) = create(&paths, old.clone(), PASS).unwrap();
    let key_before = vault::load(&paths.vault, PASS).unwrap().db_key;
    store::record_addresses(&mut conn, &[owned("k1", &keep), owned("d1", &drop_me)]).unwrap();
    let db = Mutex::new(conn);
    let forgotten = ownership::forgotten_ids(&old, &new).unwrap();
    assert_eq!(forgotten, vec![drop_me.id().unwrap()]);

    let wrong = save_config(&paths, &db, new.clone(), &forgotten, "not the passphrase");
    assert!(matches!(wrong, Err(AccessError::WrongPassphrase)));
    assert_eq!(store::recorded_wallet_ids(&locked(&db)).unwrap().len(), 2); // untouched
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());

    save_config(&paths, &db, new, &forgotten, PASS).unwrap();
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());
    let contents = vault::load(&paths.vault, PASS).unwrap();
    assert_eq!(contents.config.wallets.len(), 1);
    assert_eq!(contents.db_key, key_before);
}

/// An old config with a kept and a removed wallet, a DB holding an address of each, one
/// `addr` label per wallet and a tx label; the new config keeps only the first wallet.
fn save_fixture(tag: &str) -> (Scratch, Mutex<Connection>, Config, Vec<String>, Wallet) {
    let keep = wallet("Keep", format!("wpkh({XPUB}/<0;1>/*)"));
    let drop_me = wallet("Drop", format!("tr({XPUB}/<0;1>/*)"));
    let old = config_with(vec![keep.clone(), drop_me.clone()]);
    let new = config_with(vec![keep.clone()]);
    let paths = scratch(tag);
    let (_, mut conn) = create(&paths, old.clone(), PASS).unwrap();
    store::record_addresses(&mut conn, &[owned("k1", &keep), owned("d1", &drop_me)]).unwrap();
    conn.execute(
        "INSERT INTO labels (type, ref, label, wallet_id) VALUES \
         ('addr', 'k1', 'kept', ?1), ('addr', 'd1', 'dropped', ?2), ('tx', 't', 'Rent', NULL)",
        [keep.id().unwrap(), drop_me.id().unwrap()],
    )
    .unwrap();
    let forgotten = ownership::forgotten_ids(&old, &new).unwrap();
    (paths, Mutex::new(conn), new, forgotten, keep)
}

fn labels(db: &Mutex<Connection>) -> Vec<String> {
    let conn = locked(db);
    let mut stmt = conn
        .prepare("SELECT label FROM labels ORDER BY label")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

// D44: the vault write comes first. If it fails, nothing was purged: every label and
// both wallets' rows are still there, and the vault still holds the old config.
#[test]
fn a_failed_vault_write_deletes_nothing() {
    let (paths, db, new, forgotten, _) = save_fixture("save_vault_fails");
    // A directory where the atomic write wants its temp file: the write must fail.
    std::fs::create_dir(paths.dir.join("vault.age.tmp")).unwrap();
    let saved = save_config(&paths, &db, new, &forgotten, PASS);
    assert!(
        matches!(saved, Err(AccessError::Failed(_))),
        "{:?}",
        saved.err()
    );
    assert_eq!(labels(&db), ["Rent", "dropped", "kept"]);
    assert_eq!(store::recorded_wallet_ids(&locked(&db)).unwrap().len(), 2);
    assert_eq!(
        vault::load(&paths.vault, PASS)
            .unwrap()
            .config
            .wallets
            .len(),
        2
    );
}

// D44: a purge that fails after the vault write doesn't fail the save — the new config
// is saved, the kept wallet's labels are intact — and the next unlock's reconcile forgets
// the removed wallet.
#[test]
fn a_failed_purge_keeps_the_save_and_reconcile_finishes_it() {
    let (paths, db, new, forgotten, keep) = save_fixture("save_purge_fails");
    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_purge BEFORE DELETE ON addresses \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    let saved = save_config(&paths, &db, new.clone(), &forgotten, PASS)
        .ok()
        .unwrap();
    assert_eq!(saved.wallets.len(), 1);
    assert_eq!(
        vault::load(&paths.vault, PASS)
            .unwrap()
            .config
            .wallets
            .len(),
        1
    );
    assert_eq!(labels(&db), ["Rent", "dropped", "kept"]); // rolled back: nothing half-done
    assert!(
        store::pending_forget(&locked(&db))
            .unwrap()
            .contains(&forgotten[0])
    );
    locked(&db).execute_batch("DROP TRIGGER no_purge").unwrap();
    ownership::reconcile(&mut locked(&db), &new).unwrap(); // what the next unlock runs
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert_eq!(labels(&db), ["Rent", "kept"]);
}

/// One stored Lightning payment (D46), as the sync would leave it.
fn put_ln_row(db: &Mutex<Connection>) {
    locked(db)
        .execute(
            "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
             status, created) VALUES ('02aa', 1, 'ab', 1000, 0, 'succeeded', 1700000000)",
            [],
        )
        .unwrap();
}

fn ln_rows(db: &Mutex<Connection>) -> i64 {
    locked(db)
        .query_row("SELECT COUNT(*) FROM ln_payments", [], |r| r.get(0))
        .unwrap()
}

// D46 in D44's order: a config without a Lightning node deletes the stored payments only
// after the vault write — a failed write keeps them; a failed purge keeps the save, and the
// next unlock's reconcile finishes it.
#[test]
fn the_lightning_history_goes_only_after_the_vault_write() {
    let (paths, db, new, forgotten, _) = save_fixture("save_ln_vault_fails");
    put_ln_row(&db);
    std::fs::create_dir(paths.dir.join("vault.age.tmp")).unwrap();
    assert!(save_config(&paths, &db, new.clone(), &forgotten, PASS).is_err());
    assert_eq!(ln_rows(&db), 1, "the vault write failed: nothing deleted");
    assert!(
        store::pending_forget(&locked(&db)).unwrap().is_empty(),
        "a failed vault write leaves no mark"
    );
    std::fs::remove_dir(paths.dir.join("vault.age.tmp")).unwrap();

    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_ln_purge BEFORE DELETE ON ln_payments \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    assert!(save_config(&paths, &db, new.clone(), &forgotten, PASS).is_ok());
    assert_eq!(ln_rows(&db), 1, "the purge failed, the save stands");
    locked(&db)
        .execute_batch("DROP TRIGGER no_ln_purge")
        .unwrap();
    crate::lightning::store::reconcile(&mut locked(&db), new.lightning.is_some()).unwrap();
    assert_eq!(ln_rows(&db), 0, "the next unlock finishes it");
}

// D44: VACUUM is best effort — a compaction that fails after the purge committed
// neither fails the save nor touches the kept labels.
#[test]
fn a_failed_vacuum_keeps_the_save() {
    let (paths, db, new, forgotten, keep) = save_fixture("save_vacuum_fails");
    store::FAIL_VACUUM.with(|f| f.set(true));
    let saved = save_config(&paths, &db, new, &forgotten, PASS);
    store::FAIL_VACUUM.with(|f| f.set(false));
    assert_eq!(saved.ok().unwrap().wallets.len(), 1);
    assert_eq!(
        vault::load(&paths.vault, PASS)
            .unwrap()
            .config
            .wallets
            .len(),
        1
    );
    assert_eq!(labels(&db), ["Rent", "kept"]);
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
}

// D44: a vault above the scrypt ceiling is a 409 with its own message.
#[test]
fn a_too_heavy_vault_is_a_conflict_not_a_wrong_passphrase() {
    let paths = scratch("heavy");
    vault::save(
        &paths.vault,
        &VaultContents::new(config(), DbKey::test()),
        PASS,
    )
    .unwrap();
    let file = std::fs::read(&paths.vault).unwrap();
    let text = String::from_utf8_lossy(&file).into_owned();
    let stanza = text.lines().find(|l| l.starts_with("-> scrypt ")).unwrap();
    let heavy = stanza.replace(&format!(" {}", vault::VAULT_WORK_FACTOR), " 30");
    std::fs::write(&paths.vault, text.replacen(stanza, &heavy, 1)).unwrap();
    match open(&paths, PASS) {
        Err(AccessError::Conflict(m)) => assert_eq!(m, HEAVY_VAULT_MSG),
        other => panic!("expected the heavy-vault refusal, got {:?}", other.err()),
    }
}

// Both messages about an unusable vault say that the history rebuilds from the node, but labels
// come back only from a labels export or the old files they tell the user to keep.
#[test]
fn refused_vault_messages_say_where_labels_come_back_from() {
    for msg in [OLD_VAULT_MSG, HEAVY_VAULT_MSG] {
        assert!(
            msg.contains(
                "the history is rebuilt from your node, but your labels come back only from a \
                 labels export or the old vault.age and history.db files you kept"
            ),
            "{msg}"
        );
    }
}

fn mark(ids: &[&str]) -> std::collections::BTreeSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

// An older vault (without the wallet added later) beside a newer history is refused unchanged
// before any migration or write, with a message true for the three causes and full steps. A
// pending removal mark explains the unlisted wallet instead.
#[test]
fn an_older_vault_is_refused_without_changing_the_history() {
    let (paths, db, new, forgotten, _) = save_fixture("older_refused");
    let key = vault::load(&paths.vault, PASS).unwrap().db_key;
    vault::save(
        &paths.vault,
        &VaultContents::new(new.clone(), key.clone()),
        PASS,
    )
    .unwrap();
    drop(db);
    let before = std::fs::read(&paths.db).unwrap();
    let err = open(&paths, PASS).err().unwrap();
    let AccessError::Unlisted(msg) = err else {
        panic!("expected the unlisted-history refusal, got {err:?}");
    };
    for needle in [
        "Nothing was changed",
        "Backup and restore",
        "older vault.age",
        "this vault beside an older history.db",
        "earlier version",
        "1 wallet",
        "same moment as the other",
        "stop the app",
        "delete the new history.db",
        "remove it again in Settings",
    ] {
        assert!(msg.contains(needle), "{needle:?} not in {msg:?}");
    }
    assert_eq!(
        std::fs::read(&paths.db).unwrap(),
        before,
        "the refusal changed history.db"
    );
    let conn = store::open(&paths.db, &key).unwrap();
    assert_eq!(store::recorded_wallet_ids(&conn).unwrap().len(), 2);
    let db = Mutex::new(conn);
    assert_eq!(labels(&db), ["Rent", "dropped", "kept"]);
    // A pending mark for the wallet lets the same history open; a fresh mark would be cleared
    // by an unlock's reconcile, not here.
    store::set_pending_forget(&locked(&db), &mark(&[&forgotten[0]])).unwrap();
    drop(db);
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    assert_eq!(
        store::recorded_wallet_ids(&conn).unwrap(),
        vec![config.wallets[0].id().unwrap()]
    );
}

// A confirmed removal whose purge finished but whose mark wasn't cleared (a crash right after
// the purge) is harmless at unlock: nothing is refused and nothing else is deleted.
#[test]
fn a_mark_left_after_a_finished_purge_is_harmless() {
    let (paths, db, new, forgotten, keep) = save_fixture("mark_after_purge");
    let key = vault::load(&paths.vault, PASS).unwrap().db_key;
    vault::save(&paths.vault, &VaultContents::new(new.clone(), key), PASS).unwrap();
    let keep_xpubs = crate::labels::store::config_xpubs(&new);
    store::forget_wallets(&mut locked(&db), &forgotten, &keep_xpubs).unwrap();
    store::set_pending_forget(
        &locked(&db),
        &mark(&[&forgotten[0], store::FORGET_LIGHTNING]),
    )
    .unwrap();
    drop(db);
    // The purge had already committed: only the kept wallet's address and label remain.
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    crate::lightning::store::reconcile(&mut conn, config.lightning.is_some()).unwrap();
    assert_eq!(
        store::recorded_wallet_ids(&conn).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "kept"]);
}

// A crash before the vault write leaves the mark but the vault still lists both wallets: unlock
// keeps everything and purges nothing.
#[test]
fn a_crash_before_the_vault_write_keeps_everything() {
    let (paths, db, _new, forgotten, _) = save_fixture("crash_before_vault");
    store::set_pending_forget(&locked(&db), &mark(&[&forgotten[0]])).unwrap();
    drop(db);
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    assert_eq!(store::recorded_wallet_ids(&conn).unwrap().len(), 2);
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "dropped", "kept"]);
}

// A removal marked and vaulted but not yet purged (a crash after the vault write) is finished
// at the next unlock without a question.
#[test]
fn a_marked_removal_is_finished_at_the_next_unlock_without_a_question() {
    let (paths, db, new, forgotten, keep) = save_fixture("crash_after_vault");
    let key = vault::load(&paths.vault, PASS).unwrap().db_key;
    vault::save(&paths.vault, &VaultContents::new(new.clone(), key), PASS).unwrap();
    store::set_pending_forget(&locked(&db), &mark(&[&forgotten[0]])).unwrap();
    drop(db);
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    assert_eq!(
        store::recorded_wallet_ids(&conn).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "kept"]);
}

// A save whose removal mark can't be written is refused before the vault or anything else
// changes.
#[test]
fn a_save_whose_removal_mark_cannot_be_written_is_refused() {
    let (paths, db, new, forgotten, _) = save_fixture("pending_mark_fails");
    let vault_before = std::fs::read(&paths.vault).unwrap();
    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_mark BEFORE INSERT ON meta \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    let saved = save_config(&paths, &db, new, &forgotten, PASS);
    assert!(
        matches!(saved, Err(AccessError::Failed(_))),
        "{:?}",
        saved.err()
    );
    assert_eq!(std::fs::read(&paths.vault).unwrap(), vault_before);
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());
    assert_eq!(labels(&db), ["Rent", "dropped", "kept"]);
    assert_eq!(store::recorded_wallet_ids(&locked(&db)).unwrap().len(), 2);
}

// A purge interrupted in its middle (the wallet purge committed, the Lightning purge failed)
// keeps both in the mark; the next unlock finishes the rest.
#[test]
fn a_mid_purge_failure_keeps_the_mark_until_the_rest_is_finished() {
    let (paths, db, new, forgotten, keep) = save_fixture("middle_purge");
    put_ln_row(&db);
    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_ln_purge BEFORE DELETE ON ln_payments \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    assert!(save_config(&paths, &db, new.clone(), &forgotten, PASS).is_ok());
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert_eq!(labels(&db), ["Rent", "kept"]);
    assert_eq!(ln_rows(&db), 1);
    let pending = store::pending_forget(&locked(&db)).unwrap();
    assert!(
        pending.contains(&forgotten[0]) && pending.contains(store::FORGET_LIGHTNING),
        "{pending:?}"
    );
    locked(&db)
        .execute_batch("DROP TRIGGER no_ln_purge")
        .unwrap();
    drop(db);
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    crate::lightning::store::reconcile(&mut conn, config.lightning.is_some()).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "kept"]);
}

// A wallet removed (its purge failing) and then added back before the next unlock is not
// purged: adding it to the config drops it from the pending mark.
#[test]
fn a_wallet_removed_and_then_added_again_is_not_purged() {
    let (paths, db, new, forgotten, _keep) = save_fixture("removed_then_added");
    let old = vault::load(&paths.vault, PASS).unwrap().config;
    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_purge BEFORE DELETE ON addresses \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    assert!(save_config(&paths, &db, new.clone(), &forgotten, PASS).is_ok());
    locked(&db).execute_batch("DROP TRIGGER no_purge").unwrap();
    assert!(
        store::pending_forget(&locked(&db))
            .unwrap()
            .contains(&forgotten[0])
    );
    assert!(save_config(&paths, &db, old.clone(), &[], PASS).is_ok());
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());
    assert_eq!(store::recorded_wallet_ids(&locked(&db)).unwrap().len(), 2);
    assert_eq!(labels(&db), ["Rent", "dropped", "kept"]);
    drop(db);
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    assert_eq!(store::recorded_wallet_ids(&conn).unwrap().len(), 2);
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "dropped", "kept"]);
    assert_eq!(config.wallets.len(), 2);
}

// A transaction shared by a removed wallet and a kept one stays, with its tx label and the
// kept wallet's labels; the removed wallet's own tx and labels go.
#[test]
fn forgetting_a_wallet_keeps_a_transaction_shared_with_another() {
    let (paths, db, new, forgotten, _) = save_fixture("shared_tx");
    locked(&db)
        .execute_batch(
            "INSERT INTO txs (txid, height, block_time, fee, vsize, version, locktime) VALUES \
                 ('txk', 1, 100, 0, 100, 2, 0), \
                 ('txs', 1, 100, 0, 100, 2, 0), \
                 ('txd', 1, 100, 0, 100, 2, 0); \
             INSERT INTO outputs (txid, vout, value, address) VALUES \
                 ('txk', 0, 100, 'k1'), \
                 ('txs', 0, 100, 'k1'), \
                 ('txs', 1, 100, 'd1'), \
                 ('txd', 0, 100, 'd1'); \
             INSERT INTO labels (type, ref, label, wallet_id) VALUES \
                 ('tx', 'txk', 'kept tx', NULL), \
                 ('tx', 'txs', 'shared tx', NULL), \
                 ('tx', 'txd', 'dropped tx', NULL), \
                 ('output', 'txs:0', 'keep output', NULL), \
                 ('output', 'txs:1', 'drop output', NULL);",
        )
        .unwrap();
    assert!(save_config(&paths, &db, new, &forgotten, PASS).is_ok());
    let conn = locked(&db);
    let txids: Vec<String> = conn
        .prepare("SELECT txid FROM txs ORDER BY txid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(txids, ["txk", "txs"]);
    drop(conn);
    assert_eq!(
        labels(&db),
        ["Rent", "keep output", "kept", "kept tx", "shared tx"]
    );
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());
}

// Stored Lightning rows beside a vault with no node are refused like an unlisted wallet,
// unchanged; a pending mark naming Lightning lets the next unlock delete them.
#[test]
fn lightning_history_alone_is_refused_unless_a_removal_marks_it() {
    let (paths, db, _new, _forgotten, _) = save_fixture("lightning_only");
    put_ln_row(&db);
    let config = vault::load(&paths.vault, PASS).unwrap().config;
    let err = check_listed(&store::listing_in(&locked(&db)).unwrap(), &config).unwrap_err();
    let AccessError::Unlisted(msg) = err else {
        panic!("expected the unlisted-history refusal, got {err:?}");
    };
    for needle in [
        "Lightning history",
        "Nothing was changed",
        "Backup and restore",
        "remove it again in Settings",
    ] {
        assert!(msg.contains(needle), "{needle:?} not in {msg:?}");
    }
    assert_eq!(ln_rows(&db), 1, "the refusal deleted Lightning rows");
    store::set_pending_forget(&locked(&db), &mark(&[store::FORGET_LIGHTNING])).unwrap();
    check_listed(&store::listing_in(&locked(&db)).unwrap(), &config).unwrap();
    crate::lightning::store::reconcile(&mut locked(&db), config.lightning.is_some()).unwrap();
    assert_eq!(ln_rows(&db), 0);
}

// Stored Lightning rows of any kind beside a vault with no node are refused like an unlisted
// wallet, unchanged; without them the refusal disappears.
#[test]
fn lightning_history_of_every_kind_is_refused() {
    let rows = [
        (
            "invoices",
            "INSERT INTO ln_invoices (node_pubkey, idx, payment_hash, amount_msat, status, \
             created, expires, keysend) VALUES ('02aa', 1, 'ab', 1000, 'open', 1700000000, \
             1700003600, 0)",
        ),
        (
            "channel_txs",
            "INSERT INTO ln_channel_txs (node_pubkey, txid, role, channel_point, peer_pubkey, \
             capacity) VALUES ('02aa', 'ab', 'open', 'ab:0', '03aa', 1000)",
        ),
        (
            "parts",
            "INSERT INTO ln_payment_parts (node_pubkey, payment_hash, groupid, idx, amount_msat, \
             fee_msat, status, created) VALUES ('02aa', 'ab', '1', 1, 1000, 0, 'in_flight', \
             1700000000)",
        ),
    ];
    for (tag, sql) in rows {
        let (paths, db, _new, _forgotten, _) = save_fixture(&format!("ln_only_{tag}"));
        let config = vault::load(&paths.vault, PASS).unwrap().config;
        locked(&db).execute(sql, []).unwrap();
        let before = std::fs::read(&paths.db).unwrap();
        let err = check_listed(&store::listing_in(&locked(&db)).unwrap(), &config).unwrap_err();
        assert!(
            matches!(&err, AccessError::Unlisted(msg) if msg.contains("Lightning history")),
            "{tag}: {err:?}"
        );
        assert_eq!(std::fs::read(&paths.db).unwrap(), before, "{tag}");
    }
}

// A save after a failed purge finishes the earlier removal from the mark, not only the ids of
// its own edit.
#[test]
fn a_later_save_finishes_a_removal_whose_purge_failed() {
    let (paths, db, new, forgotten, keep) = save_fixture("later_save");
    locked(&db)
        .execute_batch(
            "CREATE TEMP TRIGGER no_purge BEFORE DELETE ON addresses \
             BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
    assert!(save_config(&paths, &db, new.clone(), &forgotten, PASS).is_ok());
    locked(&db).execute_batch("DROP TRIGGER no_purge").unwrap();
    assert!(save_config(&paths, &db, new, &[], PASS).is_ok());
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
    assert!(store::pending_forget(&locked(&db)).unwrap().is_empty());
    assert_eq!(labels(&db), ["Rent", "kept"]);
}

// The guide's steps for an older vault that is all you have (no newer vault): move history.db
// aside, unlock, add the missing wallet again, put the old history.db back — every label stays.
#[test]
fn an_older_vault_keeps_every_label_after_the_guide_steps() {
    let (paths, db, older, _, _) = save_fixture("older_way_out");
    let full = vault::load(&paths.vault, PASS).unwrap();
    let both = full.config.clone();
    vault::save(&paths.vault, &VaultContents::new(older, full.db_key), PASS).unwrap();
    drop(db);
    let aside = paths.dir.join("history.db.aside");
    std::fs::rename(&paths.db, &aside).unwrap();
    let (_, conn) = open(&paths, PASS).unwrap();
    let empty = Mutex::new(conn);
    save_config(&paths, &empty, both, &[], PASS).unwrap();
    drop(empty);
    std::fs::rename(&aside, &paths.db).unwrap();
    let (config, mut conn) = open(&paths, PASS).unwrap();
    check_listed(&store::listing_in(&conn).unwrap(), &config).unwrap();
    ownership::reconcile(&mut conn, &config).unwrap();
    assert_eq!(labels(&Mutex::new(conn)), ["Rent", "dropped", "kept"]);
}
