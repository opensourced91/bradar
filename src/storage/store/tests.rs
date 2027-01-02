use super::*;

// D47: a hot journal — the app stopped mid-write — no longer locks the user out. The
// read-only check alone can't read the DB (that was the lockout); `open` lets SQLite roll
// the unfinished write back: committed rows stay, the uncommitted ones are gone, so is the
// journal, and the DB is intact.
#[test]
fn a_hot_journal_is_rolled_back_at_open() {
    let src = temp_path("hot_src");
    let dir = crate::util::TempPath::dir("hot_copy");
    let conn = open(&src, &DbKey::test()).unwrap();
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('committed', 'yes')",
        [],
    )
    .unwrap();
    let copy = hot_journal_copy(&conn, &src, &dir);
    drop(conn);
    assert_ne!(bytes(&copy), bytes(&src), "the copy holds unfinished pages");
    assert!(journal_of(&copy).exists());
    let refused = read_version(&copy, &DbKey::test(), OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect_err("a read-only connection can't roll a hot journal back");
    assert!(needs_rollback(refused.as_ref()), "{refused}");

    let conn = open(&copy, &DbKey::test()).unwrap();
    assert!(!journal_of(&copy).exists());
    let committed: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'committed'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(committed, "yes");
    let unfinished: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key LIKE 'uncommitted-%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unfinished, 0);
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    assert_eq!(user_version(&conn), latest_version());
}

// D47: SQLCipher journals the *encrypted* page images and the rollback copies them back as
// they are — it decrypts nothing, so it can't depend on the key. A key that doesn't fit still
// can't open the DB, but the rollback it triggers restores exactly the last committed bytes:
// nothing is lost or garbled, and the right key then opens it as usual.
#[test]
fn a_hot_journal_with_a_wrong_key_rolls_back_to_the_committed_bytes() {
    let src = temp_path("hot_src_wrong");
    let dir = crate::util::TempPath::dir("hot_copy_wrong");
    let conn = open(&src, &DbKey::test()).unwrap();
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('committed', 'yes')",
        [],
    )
    .unwrap();
    let copy = hot_journal_copy(&conn, &src, &dir);
    drop(conn); // `src` is now the committed state, byte for byte
    let other = DbKey::generate().unwrap();
    assert!(open(&copy, &other).is_err());
    assert_eq!(bytes(&copy), bytes(&src));
    assert!(!journal_of(&copy).exists());
    let conn = open(&copy, &DbKey::test()).unwrap();
    let committed: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = 'committed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(committed, 1);
}

/// A tx row from loose values (version 2, locktime 0), as the older tests write them.
fn put_tx(
    conn: &Connection,
    txid: &str,
    height: i64,
    block_time: u32,
    fee: Option<i64>,
    vsize: i64,
) -> Result<(), Box<dyn Error>> {
    let rec = TxRecord {
        txid: txid.into(),
        height,
        block_time,
        fee,
        vsize,
        version: 2,
        locktime: 0,
        outputs: Vec::new(),
        inputs: Vec::new(),
    };
    insert_tx(conn, &rec)
}

/// An input row from loose values (sequence final, low-R unknown).
fn put_input(
    conn: &Connection,
    txid: &str,
    vin: i64,
    prev_txid: &str,
    prev_vout: i64,
    value: Option<i64>,
    address: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let row = InputRow {
        vin,
        prev_txid: prev_txid.into(),
        prev_vout,
        spent: value.map(|v| (v, address.map(str::to_string))),
        sequence: u32::MAX,
        low_r: None,
    };
    insert_input(conn, txid, &row)
}

/// A scratch DB path, removed (with its journal) when the guard drops — even if the test fails.
fn temp_path(tag: &str) -> crate::util::TempPath {
    crate::util::TempPath::db(&format!("test_{tag}"))
}

#[test]
fn open_creates_schema_at_latest_version() {
    let path = temp_path("schema");
    let conn = open(&path, &DbKey::test()).unwrap();
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, MIGRATIONS.len() as i64);
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' \
             AND name IN ('txs','outputs','inputs')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 3);
    drop(conn);
}

#[test]
fn wrong_key_fails_to_open() {
    let path = temp_path("wrongkey");
    {
        let _c = open(&path, &DbKey::test()).unwrap(); // create + key the DB
    }
    let other = DbKey::generate().unwrap();
    assert!(open(&path, &other).is_err()); // wrong key can't decrypt
}

// D23: a raw-keyed DB is NOT openable with a passphrase — not even the hex of its own key
// typed as a passphrase (that would go through SQLCipher's PBKDF2 and derive another key).
#[test]
fn raw_keyed_db_cannot_be_opened_with_a_passphrase() {
    let path = temp_path("rawonly");
    drop(open(&path, &DbKey::test()).unwrap());
    let read_with = |passphrase: &str| {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "key", passphrase).unwrap();
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
    };
    assert!(read_with("correct horse battery").is_err());
    assert!(read_with(&DbKey::test().to_hex()).is_err());
    assert!(open(&path, &DbKey::test()).is_ok());
}

/// The DB file's bytes, or a marker if it is gone.
fn bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|_| b"<missing>".to_vec())
}

// D38: an existing DB below the baseline is refused — through the read-only peek, so the
// file keeps its bytes and mode, and no journal appears. One at the baseline opens.
#[test]
fn a_db_below_the_baseline_is_refused_untouched() {
    use std::os::unix::fs::PermissionsExt;
    for version in [1, 3, 5, 7] {
        let path = temp_path(&format!("below_{version}"));
        drop(create_at_version(&path, &DbKey::test(), version));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let before = bytes(&path);
        let err = open(&path, &DbKey::test()).err().unwrap();
        assert_eq!(
            err.downcast_ref::<SchemaRefusal>(),
            Some(&SchemaRefusal::TooOld {
                found: i64::try_from(version).unwrap()
            })
        );
        assert_eq!(bytes(&path), before);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644); // not even re-permissioned
        assert!(!path.with_extension("db-journal").exists());
    }
    let at_baseline = temp_path("at_baseline");
    drop(create_at_version(
        &at_baseline,
        &DbKey::test(),
        usize::try_from(BASELINE_VERSION).unwrap(),
    ));
    assert_eq!(
        user_version(&open(&at_baseline, &DbKey::test()).unwrap()),
        latest_version()
    );
}

// D38 + D43 + D46: the previous version's DB (v8, the baseline) is migrated to v9 and v10
// on a real keyed file — its rows kept, the new columns added and NULL (unknown: no
// fill-in), the Lightning tables empty — while
// v7 stays refused (above) and nothing newer than v9 opens (below).
#[test]
fn a_v8_db_migrates_to_v15_keeping_its_rows_and_leaving_the_new_columns_null() {
    let path = temp_path("v8_to_v9");
    let conn = create_at_version(&path, &DbKey::test(), 8);
    conn.execute_batch(
        "INSERT INTO txs (txid, height, block_time, fee, vsize) VALUES ('t', 100, 1, 10, 141);
             INSERT INTO inputs (txid, vin, prev_txid, prev_vout, value, address)
                  VALUES ('t', 0, 'p', 0, 1000, 'bc1qa');
             INSERT INTO labels (type, ref, label) VALUES ('tx', 't', 'Rent');",
    )
    .unwrap();
    drop(conn);
    assert_eq!(BASELINE_VERSION, 8);
    assert_eq!(latest_version(), 16);
    let conn = open(&path, &DbKey::test()).unwrap();
    assert_eq!(user_version(&conn), 16);
    // v12 (D48): the channel txs' table and its txid index, empty; v13 (D50) adds what the
    // node says of a channel while it is open.
    assert_eq!(
        columns(&conn, "ln_channel_txs"),
        [
            "node_pubkey",
            "txid",
            "role",
            "channel_point",
            "peer_pubkey",
            "capacity",
            "public",
            "taproot"
        ]
    );
    // v13 (D50): the invoices' route hints, last.
    assert_eq!(
        columns(&conn, "ln_invoices").last().map(String::as_str),
        Some("route_hints")
    );
    assert!(indexes(&conn, "ln_channel_txs").contains(&"idx_ln_channel_txs_txid".to_string()));
    assert!(
        indexes(&conn, "ln_channel_txs").contains(&"idx_ln_channel_txs_node_point".to_string())
    );
    // v11 (D47): the memo lookup's index replaces the hash-only one.
    assert_eq!(
        indexes(&conn, "ln_invoices"),
        [
            "idx_ln_invoices_hash_idx",
            "idx_ln_invoices_status",
            "idx_ln_invoices_time"
        ]
    );
    // v10 (D46): the Lightning tables are there, and empty.
    for table in ["ln_payments", "ln_invoices", "ln_channel_txs"] {
        let n: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    assert!(columns(&conn, "txs").contains(&"version".to_string()));
    assert!(columns(&conn, "txs").contains(&"locktime".to_string()));
    assert!(columns(&conn, "inputs").contains(&"sequence".to_string()));
    assert!(columns(&conn, "inputs").contains(&"low_r".to_string()));
    let tx: (i64, Option<i32>, Option<u32>) = conn
        .query_row(
            "SELECT vsize, version, locktime FROM txs WHERE txid = 't'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(tx, (141, None, None));
    let input: (i64, Option<u32>, Option<bool>) = conn
        .query_row(
            "SELECT value, sequence, low_r FROM inputs WHERE txid = 't'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(input, (1000, None, None));
    let label: String = conn
        .query_row("SELECT label FROM labels", [], |r| r.get(0))
        .unwrap();
    assert_eq!(label, "Rent");
}

/// The channel-history fixture at v14 gains the node/channel-point index without losing a row.
#[test]
fn a_v14_db_migrates_to_v15_with_the_channel_point_index_and_its_history() {
    let path = temp_path("v14_channel_history");
    let conn = create_at_version(&path, &DbKey::test(), 14);
    conn.execute_batch(
        "INSERT INTO ln_channel_txs (node_pubkey, txid, role, channel_point, peer_pubkey, \
             capacity, public, taproot) VALUES \
             ('node', 'open-tx', 'open', 'open-tx:0', 'peer', 1000, 1, 0), \
             ('node', 'close-tx', 'close', 'open-tx:0', 'peer', 1000, NULL, NULL);",
    )
    .unwrap();
    drop(conn);

    let conn = open(&path, &DbKey::test()).unwrap();
    assert_eq!(user_version(&conn), 16);
    assert!(
        indexes(&conn, "ln_channel_txs").contains(&"idx_ln_channel_txs_node_point".to_string())
    );
    let rows: Vec<(String, Option<bool>, Option<bool>)> = conn
        .prepare("SELECT txid, public, taproot FROM ln_channel_txs ORDER BY txid")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            ("close-tx".to_string(), None, None),
            ("open-tx".to_string(), Some(true), Some(false)),
        ]
    );
}

/// The Lightning fixture at v15 gains Core Lightning's payment columns and parts table
/// without touching a single LND row (D62): `groupid` stays NULL, `compacted` 0 and
/// `sealed_upto` NULL, and the old hash index becomes the three-column head lookup.
#[test]
fn a_v15_db_migrates_to_v16_keeping_lnd_payments_and_invoices_unchanged() {
    let path = temp_path("v15_cln_history");
    let conn = create_at_version(&path, &DbKey::test(), 15);
    conn.execute_batch(
        "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
             status, created, settled, destination) VALUES \
             ('node', 1, 'hash-one', 1200, 7, 'succeeded', 1700000000, 1700000001, 'peer'), \
             ('node', 2, 'hash-two', 500, 0, 'in_flight', 1700000002, NULL, NULL); \
         INSERT INTO ln_invoices (node_pubkey, idx, payment_hash, amount_msat, status, \
             created, settled, expires, memo, keysend, route_hints) VALUES \
             ('node', 3, 'hash-three', 2000, 'settled', 1700000003, 1700000004, 1700003603, \
              'Coffee', 0, 1), \
             ('node', 4, 'hash-four', 3000, 'open', 1700000005, NULL, 1700003605, NULL, 0, 0);",
    )
    .unwrap();
    drop(conn);

    let conn = open(&path, &DbKey::test()).unwrap();
    assert_eq!(user_version(&conn), 16);
    type StoredPayment = (
        i64,
        String,
        i64,
        i64,
        String,
        Option<String>,
        i64,
        Option<i64>,
    );
    let payments: Vec<StoredPayment> = conn
        .prepare(
            "SELECT idx, payment_hash, amount_msat, fee_msat, status, groupid, compacted, \
                    sealed_upto FROM ln_payments ORDER BY idx",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        payments,
        [
            (
                1,
                "hash-one".into(),
                1200,
                7,
                "succeeded".into(),
                None,
                0,
                None
            ),
            (
                2,
                "hash-two".into(),
                500,
                0,
                "in_flight".into(),
                None,
                0,
                None
            ),
        ]
    );
    let invoices: Vec<(i64, i64, String, Option<String>)> = conn
        .prepare("SELECT idx, amount_msat, status, memo FROM ln_invoices ORDER BY idx")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        invoices,
        [
            (3, 2000, "settled".into(), Some("Coffee".into())),
            (4, 3000, "open".into(), None),
        ]
    );
    let parts: i64 = conn
        .query_row("SELECT COUNT(*) FROM ln_payment_parts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(parts, 0, "parts start empty");
    assert_eq!(
        indexes(&conn, "ln_payments"),
        [
            "idx_ln_payments_hash",
            "idx_ln_payments_status",
            "idx_ln_payments_time"
        ]
    );
    let head_lookup: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'idx_ln_payments_hash'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        head_lookup
            .replace(char::is_whitespace, "")
            .contains("(node_pubkey,payment_hash,groupid)"),
        "{head_lookup}"
    );
}

// Storing a tx fills v9's columns, and storing it again (a rescan, D43) rewrites the row
// in place — a pre-v9 row's NULLs become the facts; outputs and labels are untouched.
#[test]
fn storing_fills_the_v9_columns_and_storing_again_rewrites_them() {
    let path = temp_path("v9_store");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    let mut rec = record("t", 100, "bc1qa", Some(("p", "bc1qb")));
    rec.fee = Some(250);
    rec.version = 2;
    rec.locktime = 99;
    rec.inputs[0].sequence = 0xffff_fffd;
    rec.inputs[0].low_r = Some(true);
    insert_tx_atomic(&mut conn, &rec).unwrap();
    let money = |conn: &Connection| -> (Option<i64>, Option<i64>, Option<String>) {
        conn.query_row(
            "SELECT t.fee, i.value, i.address FROM txs t JOIN inputs i ON i.txid = t.txid",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let read = |conn: &Connection| -> (Option<i32>, Option<u32>, Option<u32>, Option<bool>) {
        conn.query_row(
            "SELECT t.version, t.locktime, i.sequence, i.low_r FROM txs t \
             JOIN inputs i ON i.txid = t.txid WHERE t.txid = 't'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    assert_eq!(
        read(&conn),
        (Some(2), Some(99), Some(0xffff_fffd), Some(true))
    );
    // As a pre-v9 row would be, with a wrong fee and an input that was never resolved.
    conn.execute_batch(
        "UPDATE txs SET version = NULL, locktime = NULL, fee = 999;
             UPDATE inputs SET sequence = NULL, low_r = NULL, value = NULL, address = NULL;",
    )
    .unwrap();
    assert_eq!(read(&conn), (None, None, None, None));
    insert_tx_atomic(&mut conn, &rec).unwrap();
    assert_eq!(money(&conn), (Some(250), Some(1_000), Some("bc1qb".into())));
    assert_eq!(
        read(&conn),
        (Some(2), Some(99), Some(0xffff_fffd), Some(true))
    );
    assert_eq!(
        (
            rows(&conn, "txs"),
            rows(&conn, "inputs"),
            rows(&conn, "outputs")
        ),
        (1, 1, 1)
    );
}

// D38: a DB from a newer app (a schema this one doesn't know) is refused untouched as well.
#[test]
fn a_db_newer_than_this_app_is_refused_untouched() {
    let path = temp_path("newer");
    drop(open(&path, &DbKey::test()).unwrap());
    let conn = create_at_version_reopen(&path);
    conn.pragma_update(None, "user_version", latest_version() + 1)
        .unwrap();
    drop(conn);
    let before = bytes(&path);
    let err = open(&path, &DbKey::test()).err().unwrap();
    assert_eq!(
        err.downcast_ref::<SchemaRefusal>(),
        Some(&SchemaRefusal::TooNew {
            found: latest_version() + 1,
            known: latest_version()
        })
    );
    assert_eq!(bytes(&path), before);
}

// A wrong key fails in the read-only peek, before anything is written (not a refusal).
#[test]
fn a_wrong_key_writes_nothing() {
    let path = temp_path("wrongkey_peek");
    drop(open(&path, &DbKey::test()).unwrap());
    let before = bytes(&path);
    let err = open(&path, &DbKey::generate().unwrap()).err().unwrap();
    assert!(err.downcast_ref::<SchemaRefusal>().is_none());
    assert_eq!(bytes(&path), before);
}

// A zero-length file (a crash before the first migration committed) holds no data: it is
// set up like a new DB.
#[test]
fn an_empty_db_file_is_set_up_like_a_new_one() {
    let path = temp_path("empty");
    std::fs::write(&path, b"").unwrap();
    assert_eq!(
        user_version(&open(&path, &DbKey::test()).unwrap()),
        latest_version()
    );
}

fn user_version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

/// The column names of `table`, in order.
/// The names of `table`'s own indexes (not the primary key's), sorted.
fn indexes(conn: &Connection, table: &str) -> Vec<String> {
    conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = ?1 \
         AND sql IS NOT NULL ORDER BY name",
    )
    .unwrap()
    .query_map([table], |r| r.get(0))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// v4's `ALTER TABLE … DROP COLUMN` needs SQLite >= 3.35; pin the bundled SQLCipher to that,
// so a dependency downgrade fails here instead of at a user's unlock.
#[test]
fn bundled_sqlite_supports_drop_column() {
    let conn = Connection::open_in_memory().unwrap();
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .unwrap();
    let parts: Vec<u32> = version.split('.').map(|p| p.parse().unwrap()).collect();
    assert!(
        (parts[0], parts[1]) >= (3, 35),
        "SQLite {version} is too old"
    );
}

#[test]
fn open_reaches_the_latest_version_with_ownership_tables_and_no_legacy_columns() {
    let path = temp_path("v7");
    let conn = open(&path, &DbKey::test()).unwrap();
    assert_eq!(user_version(&conn), 16);
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN \
             ('addresses','meta','idx_addresses_wallet','idx_outputs_address', \
              'idx_txs_height_txid')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 5);
    assert_eq!(
        columns(&conn, "outputs"),
        vec!["txid", "vout", "value", "address"]
    );
    assert_eq!(
        columns(&conn, "txs"),
        vec![
            "txid",
            "height",
            "block_time",
            "fee",
            "vsize",
            "version",
            "locktime"
        ]
    );
    assert_eq!(
        columns(&conn, "inputs"),
        vec![
            "txid",
            "vin",
            "prev_txid",
            "prev_vout",
            "value",
            "address",
            "sequence",
            "low_r"
        ]
    );
    assert_eq!(
        columns(&conn, "addresses"),
        vec!["address", "wallet_id", "chain", "addr_index", "status"]
    );
    drop(conn);
}

fn vsize_of(conn: &Connection, txid: &str) -> Option<i64> {
    conn.query_row("SELECT vsize FROM txs WHERE txid = ?1", [txid], |r| {
        r.get(0)
    })
    .unwrap()
}

// D21 real erasure: every open turns secure_delete on.
#[test]
fn secure_delete_is_on_after_open() {
    let path = temp_path("secdel");
    drop(open(&path, &DbKey::test()).unwrap()); // create
    let conn = open(&path, &DbKey::test()).unwrap(); // reopen: still on
    let on: i64 = conn
        .query_row("PRAGMA secure_delete", [], |r| r.get(0))
        .unwrap();
    assert_eq!(on, 1);
    drop(conn);
}

// D47: every open sets the 64 MiB page cache (SQLite's default is 2 MB).
#[test]
fn the_page_cache_is_64_mib_after_open() {
    let path = temp_path("cache");
    drop(open(&path, &DbKey::test()).unwrap()); // create
    let conn = open(&path, &DbKey::test()).unwrap(); // reopen: set again
    let size: i64 = conn
        .query_row("PRAGMA cache_size", [], |r| r.get(0))
        .unwrap();
    assert_eq!(size, -CACHE_KIB);
    assert_eq!(CACHE_KIB, 65_536);
}

fn own(address: &str, wallet_id: &str) -> OwnedAddress {
    OwnedAddress {
        address: address.into(),
        wallet_id: wallet_id.into(),
        chain: 0,
        index: 0,
    }
}

#[test]
fn record_addresses_is_idempotent_and_refuses_a_second_owner() {
    let path = temp_path("record");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "walletA")]).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "walletA")]).unwrap(); // same owner: no-op
    assert_eq!(rows(&conn, "addresses"), 1);

    let err = record_addresses(
        &mut conn,
        &[own("bc1qnew", "walletB"), own("bc1qa", "walletB")],
    )
    .unwrap_err();
    let conflict = err.downcast_ref::<AddressConflict>().unwrap();
    assert_eq!(
        (conflict.existing.as_str(), conflict.claimed.as_str()),
        ("walletA", "walletB")
    );
    assert_eq!(rows(&conn, "addresses"), 1); // the whole batch rolled back
    drop(conn);
}

fn txids(conn: &Connection) -> Vec<String> {
    let mut stmt = conn.prepare("SELECT txid FROM txs ORDER BY txid").unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// D21 forget: A's own txs go (incl. ones touching A only through an input, by address or by outpoint),
// a tx shared with B stays, and so does a tx touching B only through an address-less input.
#[test]
fn forget_wallets_deletes_only_what_no_remaining_wallet_touches() {
    let path = temp_path("forget");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("a1", "A"), own("a2", "A"), own("b1", "B")]).unwrap();
    for t in ["tx1", "tx2", "tx3", "tx4", "tx5"] {
        put_tx(&conn, t, 1, 1, None, 100).unwrap();
    }
    insert_output(&conn, "tx1", 0, 100, Some("a1")).unwrap(); // A only
    insert_output(&conn, "tx2", 0, 200, Some("b1")).unwrap(); // shared A + B
    insert_output(&conn, "tx2", 1, 300, Some("a2")).unwrap();
    // tx3: v2 input spending A's tx1:0 (address persisted) → A only.
    put_input(&conn, "tx3", 0, "tx1", 0, Some(100), Some("a1")).unwrap();
    insert_output(&conn, "tx3", 0, 90, Some("foreign")).unwrap();
    // tx4: input with a NULL address spending A's tx2:1 → A only, via the outpoint link.
    put_input(&conn, "tx4", 0, "tx2", 1, None, None).unwrap();
    // tx5: address-less input spending B's tx2:0 → touches B, must be kept.
    put_input(&conn, "tx5", 0, "tx2", 0, None, None).unwrap();
    insert_output(&conn, "tx5", 0, 190, Some("foreign")).unwrap();

    forget_wallets(&mut conn, &["A".to_string()], &Default::default()).unwrap();

    assert_eq!(txids(&conn), vec!["tx2", "tx5"]);
    assert_eq!(recorded_wallet_ids(&conn).unwrap(), vec!["B"]);
    let orphans: i64 = conn
        .query_row(
            "SELECT (SELECT count(*) FROM outputs WHERE txid NOT IN ('tx2','tx5')) + \
                    (SELECT count(*) FROM inputs  WHERE txid NOT IN ('tx2','tx5'))",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0); // the deleted txs' outputs and inputs went with them
    assert_eq!((rows(&conn, "outputs"), rows(&conn, "inputs")), (3, 1));
    // A's coin in the shared tx is no longer ours; B's was spent by tx5 → nothing left.
    assert!(current_utxos(&conn).unwrap().is_empty());
    drop(conn);
}

#[test]
fn spent_output_reads_value_and_address() {
    let path = temp_path("spent");
    let conn = open(&path, &DbKey::test()).unwrap();

    // store one output: txid "abc", vout 0, worth 5000 sats, with an address
    insert_output(&conn, "abc", 0, 5000, Some("bc1qexample")).unwrap();

    // 1) the one we stored → Some((value, address))
    assert_eq!(
        spent_output(&conn, "abc", 0).unwrap(),
        Some((5000i64, Some("bc1qexample".to_string())))
    );
    // 2) same txid, a vout we didn't store → None
    assert_eq!(spent_output(&conn, "abc", 1).unwrap(), None);
    // 3) a txid we never stored → None
    assert_eq!(spent_output(&conn, "nope", 0).unwrap(), None);

    drop(conn);
}

#[test]
fn insert_input_persists_value_and_address() {
    let path = temp_path("inval");
    let conn = open(&path, &DbKey::test()).unwrap();

    // a real spend carries the value+address of the output it spends…
    put_input(&conn, "tx2", 0, "tx1", 0, Some(7000), Some("bc1qspent")).unwrap();
    // …a coinbase input carries neither.
    put_input(
        &conn,
        "cb",
        0,
        "0".repeat(64).as_str(),
        4_294_967_295,
        None,
        None,
    )
    .unwrap();

    let (value, address): (Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT value, address FROM inputs WHERE txid = 'tx2' AND vin = 0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(value, Some(7000));
    assert_eq!(address.as_deref(), Some("bc1qspent"));

    let (cb_value, cb_address): (Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT value, address FROM inputs WHERE txid = 'cb' AND vin = 0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(cb_value, None);
    assert_eq!(cb_address, None);

    drop(conn);
}

fn sample_record() -> TxRecord {
    TxRecord {
        txid: "tx9".into(),
        height: 100,
        block_time: 1_700_000_000,
        fee: Some(200),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs: vec![OutputRow {
            vout: 0,
            value: 4800,
            address: Some("bc1qout".into()),
        }],
        inputs: vec![InputRow {
            vin: 0,
            prev_txid: "tx8".into(),
            prev_vout: 1,
            spent: Some((5000, Some("bc1qin".into()))),
            sequence: u32::MAX,
            low_r: None,
        }],
    }
}

fn rows(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn insert_tx_atomic_stores_everything() {
    let path = temp_path("atomic_ok");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    insert_tx_atomic(&mut conn, &sample_record()).unwrap();
    assert_eq!(
        (
            rows(&conn, "txs"),
            rows(&conn, "outputs"),
            rows(&conn, "inputs")
        ),
        (1, 1, 1)
    );
    assert_eq!(vsize_of(&conn, "tx9"), Some(141)); // part of the same atomic write
    assert_eq!(
        spent_output(&conn, "tx9", 0).unwrap(),
        Some((4800, Some("bc1qout".into())))
    );
    drop(conn);
}

// A failure on the LAST insert (an input) must roll back the tx row and its outputs too.
#[test]
fn insert_tx_atomic_leaves_no_partial_tx_on_failure() {
    let path = temp_path("atomic_fail");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    // Inject a failure: any input insert aborts.
    conn.execute_batch(
        "CREATE TRIGGER fail_inputs BEFORE INSERT ON inputs \
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    )
    .unwrap();
    assert!(insert_tx_atomic(&mut conn, &sample_record()).is_err());
    assert_eq!(
        (
            rows(&conn, "txs"),
            rows(&conn, "outputs"),
            rows(&conn, "inputs")
        ),
        (0, 0, 0)
    );
    assert!(!tx_exists(&conn, "tx9").unwrap()); // so the next sync retries it
    drop(conn);
}

#[test]
fn current_utxos_returns_only_owned_unspent() {
    let path = temp_path("utxos");
    let conn = open(&path, &DbKey::test()).unwrap();

    // one confirmed tx with three outputs
    put_tx(&conn, "tx1", 100, 1_700_000_000, None, 100).unwrap();
    insert_output(&conn, "tx1", 0, 5000, Some("bc1qaaa")).unwrap(); // ours — will be spent
    insert_output(&conn, "tx1", 1, 7000, Some("bc1qbbb")).unwrap(); // ours — unspent
    insert_output(&conn, "tx1", 2, 999, Some("bc1qccc")).unwrap(); // NOT ours
    let mut conn = conn;
    record_addresses(
        &mut conn,
        &[
            own("bc1qaaa", "w0"),
            OwnedAddress {
                index: 1,
                ..own("bc1qbbb", "w0")
            },
        ],
    )
    .unwrap();

    // a later tx spends our first output (tx1 vout 0), carrying its value+address
    put_input(&conn, "tx2", 0, "tx1", 0, Some(5000), Some("bc1qaaa")).unwrap();

    let utxos = current_utxos(&conn).unwrap();

    // only tx1:1 survives — tx1:0 is spent, tx1:2 isn't ours
    assert_eq!(utxos.len(), 1);
    let u = &utxos[0];
    assert_eq!(u.txid, "tx1");
    assert_eq!(u.vout, 1);
    assert_eq!(u.value, 7000);
    assert_eq!(u.address.as_deref(), Some("bc1qbbb"));
    assert_eq!((u.wallet_id.as_str(), u.chain, u.addr_index), ("w0", 0, 1));
    assert_eq!(u.height, 100); // the confirming block, for live confirmation counts

    drop(conn);
}

// ---- v7: statuses and the live engine's change set (D27) ----

// The migration mechanism itself (kept for future steps, D38): a failing step leaves the
// DB at its old version with nothing half-applied. Driven through `migrate` directly, since
// `open` refuses a v6 DB before any step.
#[test]
fn a_failed_migration_step_keeps_the_old_version() {
    let path = temp_path("v7fail");
    let conn = create_at_version(&path, &DbKey::test(), 6);
    // Make the v7 step fail half-way: the index name is already taken.
    conn.execute_batch("CREATE INDEX idx_inputs_address ON inputs(txid);")
        .unwrap();
    assert!(migrate(&conn).is_err());
    drop(conn);
    let conn = create_at_version_reopen(&path);
    assert_eq!(user_version(&conn), 6);
    assert_eq!(columns(&conn, "addresses").len(), 4); // no `status` column
    drop(conn);
}

/// Reopen a test DB without migrating (to inspect it as it is).
fn create_at_version_reopen(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    apply_raw_key(&conn, None, &DbKey::test()).unwrap();
    conn
}

/// A record of `txid` at `height` paying `pays` (output 0) and spending `spends` (input 0).
fn record(txid: &str, height: i64, pays: &str, spends: Option<(&str, &str)>) -> TxRecord {
    TxRecord {
        txid: txid.into(),
        height,
        block_time: 1_700_000_000,
        fee: None,
        vsize: 100,
        version: 2,
        locktime: 0,
        outputs: vec![OutputRow {
            vout: 0,
            value: 1000,
            address: Some(pays.into()),
        }],
        inputs: spends
            .map(|(prev, address)| InputRow {
                vin: 0,
                prev_txid: prev.into(),
                prev_vout: 0,
                spent: Some((1000, Some(address.into()))),
                sequence: u32::MAX,
                low_r: None,
            })
            .into_iter()
            .collect(),
    }
}

#[test]
fn balance_history_aggregates_credits_and_spends_at_the_same_timestamp() {
    let path = temp_path("balance_same_timestamp");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "W")]).unwrap();
    let changes = Changes {
        inserts: vec![
            record("fund", 100, "bc1qa", None),
            record("spend", 100, "elsewhere", Some(("fund", "bc1qa"))),
        ],
        ..Changes::default()
    };
    apply_changes(&mut conn, &changes).unwrap();

    assert_eq!(
        balance_over_time(&conn).unwrap(),
        [(1_700_000_000, 0)],
        "one net point, with no artificial intermediate balance"
    );
}

// A block may carry an earlier time than its parent. The balance follows height and block
// times never go back on the chart: a backward or equal time joins the point before it, while
// a later time starts a new one.
#[test]
fn balance_history_follows_height_when_block_times_go_back() {
    let path = temp_path("balance_going_back");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("mine", "W")]).unwrap();
    let mut fund = record("fund", 100, "mine", None);
    fund.block_time = 1_000;
    fund.outputs[0].value = 100_000_000;
    let mut spend = record("spend", 101, "mine", Some(("fund", "mine")));
    spend.block_time = 990; // earlier than its parent block
    spend.outputs[0].value = 39_999_700;
    spend.inputs[0].spent = Some((100_000_000, Some("mine".into())));
    let mut equal = record("equal", 102, "mine", None);
    equal.block_time = 1_000; // equal to the point before it
    equal.outputs[0].value = 5_000;
    let mut forward = record("forward", 103, "mine", None);
    forward.block_time = 1_010; // later: its own point
    forward.outputs[0].value = 2_000;
    let changes = Changes {
        inserts: vec![fund, spend, equal, forward],
        ..Changes::default()
    };
    apply_changes(&mut conn, &changes).unwrap();

    assert_eq!(
        balance_over_time(&conn).unwrap(),
        [(1_000, 40_004_700), (1_010, 40_006_700)]
    );
}

// D21/D34: forgetting finds a removed tx's outpoint labels by their `ref` range, not by
// reading every coin label for every removed tx under the database lock. 10,000 removed
// transactions with 20,000 coin labels kept took 11-17 s with the old prefix scan and well
// under a second with the range alone. The 5 s limit is wide on purpose: it only has to
// separate the two conditions on a slow, busy runner;
// `outpoint_label_purge_searches_the_label_key_range` pins the query plan itself.
#[test]
fn forgetting_is_fast_with_many_kept_coin_labels() {
    let path = temp_path("forget_many_labels");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(
        &mut conn,
        &[own("gone_address", "gone"), own("kept_address", "kept")],
    )
    .unwrap();
    // Spread txids like real ones, so insertion order is not the primary key's order.
    let tid = |n: usize| {
        format!(
            "{:016x}{:048x}",
            (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15),
            n
        )
    };
    let sql = conn.transaction().unwrap();
    {
        let mut tx = sql
            .prepare_cached(
                "INSERT INTO txs (txid, height, block_time, fee, vsize, version, locktime) \
                 VALUES (?1, ?2, ?3, 400, 141, 2, 0)",
            )
            .unwrap();
        let mut out = sql
            .prepare_cached(
                "INSERT INTO outputs (txid, vout, value, address) VALUES (?1, 0, 50000, ?2)",
            )
            .unwrap();
        for n in 0..10_000 {
            tx.execute(params![
                tid(n),
                1 + n as i64,
                1_500_000_000 + n as i64 * 600
            ])
            .unwrap();
            out.execute(params![tid(n), "gone_address"]).unwrap();
        }
        for n in 0..10_000 {
            let txid = tid(1_000_000 + n);
            tx.execute(params![
                txid,
                1_000_001 + n as i64,
                1_600_000_000 + n as i64 * 600
            ])
            .unwrap();
            out.execute(params![txid, "kept_address"]).unwrap();
        }
        let mut label = sql
            .prepare_cached("INSERT INTO labels (type, ref, label) VALUES (?1, ?2, 'Invoice 12')")
            .unwrap();
        for i in 0..20_000 {
            let kind = if i % 2 == 0 { "output" } else { "input" };
            label
                .execute(params![kind, format!("{}:0", tid(1_000_000 + i / 2))])
                .unwrap();
        }
    }
    sql.commit().unwrap();

    let started = std::time::Instant::now();
    let would = forget_preview(&mut conn, &["gone".to_string()], &Default::default()).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(
        would,
        Forgotten {
            txs: 10_000,
            labels: 0
        }
    );
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "forget_preview took {elapsed:?}"
    );
    drop(conn);
}

// The chart debits exactly the output that was spent, not its siblings of the same tx.
#[test]
fn balance_history_debits_only_the_output_that_was_spent() {
    let path = temp_path("balance_siblings");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "W"), own("bc1qb", "W")]).unwrap();
    let mut fund = record("fund", 100, "bc1qa", None);
    fund.outputs.push(OutputRow {
        vout: 1,
        value: 5_000,
        address: Some("bc1qb".into()),
    });
    let mut spend = record("spend", 101, "elsewhere", Some(("fund", "bc1qa")));
    spend.block_time += 600;
    for r in [&fund, &spend] {
        insert_tx_atomic(&mut conn, r).unwrap();
    }
    assert_eq!(
        balance_over_time(&conn).unwrap(),
        [(1_700_000_000, 6_000), (1_700_000_600, 5_000)]
    );
}

// "Touches" per address is the same definition as the purge: paying it, or spending from
// it (by `inputs.address`, or, for an address-less row, through the stored parent output).
#[test]
fn txs_touching_follows_the_one_definition() {
    let path = temp_path("touching");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "W"), own("bc1qb", "W")]).unwrap();
    let changes = Changes {
        inserts: vec![
            record("fund", 100, "bc1qa", None),
            record("spend", 101, "elsewhere", Some(("fund", "bc1qa"))),
            record("other", 102, "bc1qb", None),
        ],
        ..Changes::default()
    };
    apply_changes(&mut conn, &changes).unwrap();
    // An address-less spend: no address on the input; found through the parent output.
    conn.execute_batch(
        "INSERT INTO txs (txid, height, block_time) VALUES ('old', 103, 1);
             INSERT INTO inputs (txid, vin, prev_txid, prev_vout) VALUES ('old', 0, 'other', 0);",
    )
    .unwrap();
    let mut a: Vec<_> = txs_touching(&conn, "bc1qa").unwrap().into_iter().collect();
    a.sort();
    assert_eq!(a, vec![("fund".into(), 100), ("spend".into(), 101)]);
    let mut b: Vec<_> = txs_touching(&conn, "bc1qb").unwrap().into_iter().collect();
    b.sort();
    assert_eq!(b, vec![("old".into(), 103), ("other".into(), 102)]);
    assert!(txs_touching(&conn, "bc1qnobody").unwrap().is_empty());
    let known = stored_heights(&conn, &["fund".into(), "nope".into()]).unwrap();
    assert_eq!(
        known.into_iter().collect::<Vec<_>>(),
        vec![("fund".into(), 100)]
    );
    drop(conn);
}

// One change set: inserts, a height move, a delete with its rows, a status saved and an
// emptied address removed — all visible together.
#[test]
fn apply_changes_moves_deletes_and_saves_statuses() {
    let path = temp_path("apply");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "W"), own("bc1qgone", "W")]).unwrap();
    apply_changes(
        &mut conn,
        &Changes {
            inserts: vec![
                record("keep", 100, "bc1qa", None),
                record("drop", 101, "bc1qa", None),
            ],
            ..Changes::default()
        },
    )
    .unwrap();
    let changes = Changes {
        moves: vec![("keep".into(), 105, 1_700_009_000)],
        deletes: vec!["drop".into()],
        statuses: vec![
            ("bc1qa".into(), Some("f".repeat(64))),
            ("bc1qgone".into(), None),
        ],
        ..Changes::default()
    };
    assert!(changes.touches_txs());
    apply_changes(&mut conn, &changes).unwrap();
    let (height, time): (i64, i64) = conn
        .query_row(
            "SELECT height, block_time FROM txs WHERE txid = 'keep'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((height, time), (105, 1_700_009_000));
    assert!(!tx_exists(&conn, "drop").unwrap());
    assert_eq!((rows(&conn, "outputs"), rows(&conn, "txs")), (1, 1));
    let statuses = address_statuses(&conn).unwrap();
    assert_eq!(statuses.len(), 1); // the emptied address is unused again
    assert_eq!(statuses["bc1qa"], Some("f".repeat(64)));
    clear_statuses(&conn).unwrap();
    assert_eq!(address_statuses(&conn).unwrap()["bc1qa"], None);
    drop(conn);
}

// All or nothing: a failure on the last statement leaves no change and no status saved.
#[test]
fn apply_changes_is_all_or_nothing() {
    let path = temp_path("apply_fail");
    let mut conn = open(&path, &DbKey::test()).unwrap();
    record_addresses(&mut conn, &[own("bc1qa", "W")]).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_status BEFORE UPDATE OF status ON addresses \
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    )
    .unwrap();
    let changes = Changes {
        inserts: vec![record("new", 100, "bc1qa", None)],
        statuses: vec![("bc1qa".into(), Some("f".repeat(64)))],
        ..Changes::default()
    };
    assert!(apply_changes(&mut conn, &changes).is_err());
    assert!(!tx_exists(&conn, "new").unwrap());
    assert_eq!(address_statuses(&conn).unwrap()["bc1qa"], None);
    drop(conn);
}

// A history at schema 15 (older than this app) with an unlisted wallet is refused before any
// migration: `user_version` stays 15 and the file is byte-identical. With the wallet listed it
// opens and migrates to the latest schema.
#[test]
fn the_refusal_leaves_an_older_schema_unchanged() {
    use crate::storage::{access, paths::Paths, vault};
    use crate::testing::fake_electrum as fake;
    use crate::wallet::config::{Config, Wallet};

    fn schema_15_db(paths: &Paths, key: &DbKey, wallet_id: &str) {
        let conn = connect(&paths.db).unwrap();
        apply_raw_key(&conn, None, key).unwrap();
        for (i, sql) in MIGRATIONS.iter().enumerate().take(15) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", i as i64 + 1)
                .unwrap();
        }
        conn.execute(
            "INSERT INTO addresses (address, wallet_id, chain, addr_index) \
             VALUES ('x', ?1, 0, 0)",
            [wallet_id],
        )
        .unwrap();
    }

    let pass = "correct horse battery";
    let cfg = Config::for_tests(vec![Wallet::new("A", fake::taproot_descriptor())]);
    let key = DbKey::test();
    let dir = crate::util::TempPath::dir("refused_old_schema");
    let paths = Paths::in_dir(dir.to_path_buf());
    vault::save(
        &paths.vault,
        &vault::VaultContents::new(cfg.clone(), key.clone()),
        pass,
    )
    .unwrap();
    schema_15_db(&paths, &key, "aaaaaaaa");
    let before = std::fs::read(&paths.db).unwrap();
    let err = access::open(&paths, pass).err().unwrap();
    assert!(
        matches!(err, access::AccessError::Unlisted(_)),
        "expected the unlisted-history refusal, got {err:?}"
    );
    assert_eq!(std::fs::read(&paths.db).unwrap(), before);

    let dir = crate::util::TempPath::dir("listed_old_schema");
    let paths = Paths::in_dir(dir.to_path_buf());
    vault::save(
        &paths.vault,
        &vault::VaultContents::new(cfg.clone(), key.clone()),
        pass,
    )
    .unwrap();
    let listed = cfg.wallets[0].id().unwrap();
    schema_15_db(&paths, &key, &listed);
    let (_, conn) = access::open(&paths, pass).unwrap();
    assert_eq!(user_version(&conn), latest_version());
}

// A history whose schema this app doesn't open keeps its own answer even when the vault doesn't
// list its wallets, and a version-0 file (a creation that never committed) is set up like new.
#[test]
fn the_listing_leaves_other_schemas_to_the_version_check() {
    use crate::storage::{access, paths::Paths, vault};
    use crate::testing::fake_electrum as fake;
    use crate::wallet::config::{Config, Wallet};

    let pass = "correct horse battery";
    let cfg = Config::for_tests(vec![Wallet::new("A", fake::taproot_descriptor())]);
    let key = DbKey::test();
    for version in [0, BASELINE_VERSION - 1, latest_version() + 1] {
        let dir = crate::util::TempPath::dir(&format!("listing_schema_{version}"));
        let paths = Paths::in_dir(dir.to_path_buf());
        vault::save(
            &paths.vault,
            &vault::VaultContents::new(cfg.clone(), key.clone()),
            pass,
        )
        .unwrap();
        if version == 0 {
            // An encrypted file with no tables: only its header page was written.
            let conn = connect(&paths.db).unwrap();
            apply_raw_key(&conn, None, &key).unwrap();
            conn.execute_batch("VACUUM").unwrap();
            drop(conn);
            let (_, conn) = access::open(&paths, pass).unwrap();
            assert_eq!(user_version(&conn), latest_version());
            continue;
        }
        let conn = open(&paths.db, &key).unwrap();
        conn.execute(
            "INSERT INTO addresses (address, wallet_id, chain, addr_index) \
             VALUES ('x', 'aaaaaaaa', 0, 0)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", version).unwrap();
        drop(conn);
        let err = access::open(&paths, pass).err().unwrap();
        assert!(
            matches!(err, access::AccessError::Conflict(_)),
            "schema {version}: {err:?}"
        );
    }
}

// Each step commits together with its version number: a stop between the two would run the step
// again at the next start. An unencrypted file, so SQLite's count of writes can be read from it.
#[test]
fn a_migration_step_and_its_version_are_one_write() {
    let path = temp_path("one_write");
    let conn = Connection::open(&*path).unwrap();
    migrate(&conn).unwrap();
    drop(conn);
    let header = std::fs::read(&*path).unwrap();
    let writes = u32::from_be_bytes(header[24..28].try_into().unwrap());
    assert!(i64::from(writes) <= latest_version(), "{writes} writes");
}
