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

    save_config(&paths, &db, new, &forgotten, PASS).unwrap();
    assert_eq!(
        store::recorded_wallet_ids(&locked(&db)).unwrap(),
        vec![keep.id().unwrap()]
    );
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
