//! The on-disk compatibility check: `tests/vectors/history_v9_sqlcipher.db` is a schema-v9
//! history DB **written by an older build** (rusqlite 0.40.2, SQLCipher 4.x) — test data only:
//! a made-up wallet id, the public BIP84 test addresses, invented txids. Every build must open
//! it with the normal [`open`] path — which migrates a copy of it to the latest schema (v16,
//! D62) — and read back every row unchanged. A dependency upgrade
//! that changes SQLCipher's file format (or how a raw key is applied) fails here, before it
//! can lock anyone out of their real `history.db`.
//!
//! The file is never regenerated: rewriting it with the current build would only prove that
//! the current build reads its own files. [`write_v9_fixture`] is how it was made, kept so the
//! contents are reviewable; it refuses to overwrite.

use super::*;
use crate::labels;
use crate::labels::LabelType;
use rusqlite::types::Value;

/// The fixture's raw SQLCipher key (test data, never a real key).
const FIXTURE_KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// Where the fixture lives in the repo.
fn fixture_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/history_v9_sqlcipher.db")
}

const WALLET: &str = "fx9test0";
/// BIP84 test vector: the first receive address (0/0) …
const RECEIVE: &str = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
/// … and the first change address (1/0).
const CHANGE: &str = "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el";
/// BIP84 test vector 0/1, standing in for an address of someone else.
const EXTERNAL: &str = "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g";
const TX_LABEL: &str = "Salary (test)";
const ADDR_LABEL: &str = "Pizza 🍕 fund";

fn txid(byte: &str) -> String {
    byte.repeat(32)
}

/// Writes the fixture with the build it runs on. Run once, deliberately, with the old
/// dependencies: `cargo test write_v9_fixture -- --ignored`.
#[test]
#[ignore = "writes tests/vectors/history_v9_sqlcipher.db; run once, never regenerate"]
fn write_v9_fixture() {
    let path = fixture_path();
    assert!(
        !path.exists(),
        "the fixture exists: it must never be regenerated"
    );
    let key = DbKey::from_hex(FIXTURE_KEY_HEX).unwrap();
    let mut conn = open(&path, &key).unwrap();
    let own = |address: &str, chain, index| OwnedAddress {
        address: address.into(),
        wallet_id: WALLET.into(),
        chain,
        index,
    };
    record_addresses(&mut conn, &[own(RECEIVE, 0, 0), own(CHANGE, 1, 0)]).unwrap();
    // A payment in: 100 000 sats to RECEIVE (RBF-signalling input, low-R signature).
    insert_tx_atomic(
        &mut conn,
        &TxRecord {
            txid: txid("aa"),
            height: 800_000,
            block_time: 1_700_000_000,
            fee: Some(141),
            vsize: 141,
            version: 2,
            locktime: 799_999,
            outputs: vec![
                OutputRow {
                    vout: 0,
                    value: 100_000,
                    address: Some(RECEIVE.into()),
                },
                OutputRow {
                    vout: 1,
                    value: 50_000,
                    address: Some(EXTERNAL.into()),
                },
            ],
            inputs: vec![InputRow {
                vin: 0,
                prev_txid: txid("11"),
                prev_vout: 0,
                spent: Some((150_141, Some(EXTERNAL.into()))),
                sequence: 0xffff_fffd,
                low_r: Some(true),
            }],
        },
    )
    .unwrap();
    // A spend of it: 60 000 out, the rest back to CHANGE (version 1, final input, low-R unknown).
    insert_tx_atomic(
        &mut conn,
        &TxRecord {
            txid: txid("bb"),
            height: 800_010,
            block_time: 1_700_006_000,
            fee: Some(110),
            vsize: 110,
            version: 1,
            locktime: 0,
            outputs: vec![
                OutputRow {
                    vout: 0,
                    value: 60_000,
                    address: Some(EXTERNAL.into()),
                },
                OutputRow {
                    vout: 1,
                    value: 39_890,
                    address: Some(CHANGE.into()),
                },
            ],
            inputs: vec![InputRow {
                vin: 0,
                prev_txid: txid("aa"),
                prev_vout: 0,
                spent: Some((100_000, Some(RECEIVE.into()))),
                sequence: u32::MAX,
                low_r: None,
            }],
        },
    )
    .unwrap();
    labels::store::save(&mut conn, LabelType::Tx, &txid("aa"), TX_LABEL, None).unwrap();
    labels::store::save(
        &mut conn,
        LabelType::Addr,
        RECEIVE,
        ADDR_LABEL,
        Some(WALLET),
    )
    .unwrap();
    // A rescan begun and not finished: every status cleared and the mark written (D44) …
    clear_statuses(&conn).unwrap();
    // … then one address processed again.
    conn.execute(
        "UPDATE addresses SET status = ?1 WHERE address = ?2",
        params!["ab".repeat(32), RECEIVE],
    )
    .unwrap();
}

/// Every row of `table` in a stable order, each one as `col|col|…` with SQL-literal-like
/// values, so the expected rows below read like the table itself.
fn dump(conn: &Connection, table: &str, order: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))
        .unwrap();
    let columns = stmt.column_count();
    stmt.query_map([], |r| {
        let cells = (0..columns)
            .map(|i| {
                Ok(match r.get::<_, Value>(i)? {
                    Value::Null => "NULL".to_string(),
                    Value::Integer(n) => n.to_string(),
                    Value::Real(x) => x.to_string(),
                    Value::Text(s) => format!("'{s}'"),
                    Value::Blob(b) => format!("blob({})", b.len()),
                })
            })
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(cells.join("|"))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

#[test]
fn the_v9_fixture_written_by_an_older_build_opens_and_reads_back() {
    // A copy: `open` re-permissions the file and may touch it; the committed bytes stay as made.
    let path = crate::util::TempPath::db("v9_fixture");
    std::fs::copy(fixture_path(), &path).unwrap();
    let key = DbKey::from_hex(FIXTURE_KEY_HEX).unwrap();
    let conn = open(&path, &key).unwrap();

    // SQLCipher 4's file format: a major-version change would need a `cipher_migrate` plan.
    let cipher: String = conn
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .unwrap();
    assert!(cipher.starts_with("4."), "SQLCipher {cipher}");
    // Written at v9; this build migrates the copy to v10 (D46), v11 (D47), v12 (D48), v13
    // (D50), v14 (D53), v15 (D59) and v16 (D62) on open.
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 16);
    // v16's Core Lightning payment parts and the widened head lookup: there, and empty.
    assert!(
        dump(
            &conn,
            "ln_payment_parts",
            "node_pubkey, payment_hash, groupid, idx"
        )
        .is_empty()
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
    for column in ["groupid", "compacted", "sealed_upto"] {
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('ln_payments') WHERE name = ?1",
                [column],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "ln_payments.{column}");
    }
    // v14's next-spend results (D53): there, and empty.
    assert!(dump(&conn, "next_spends", "txid, vout").is_empty());
    let memo_index: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_ln_invoices_hash_idx'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(memo_index, 1);
    // v10's Lightning tables: there, and empty — the old rows below are untouched by the step.
    for table in ["ln_payments", "ln_invoices"] {
        assert!(dump(&conn, table, "node_pubkey, idx").is_empty(), "{table}");
    }
    // v12's channel txs: there, and empty; v15's node/channel-point index is present.
    assert!(dump(&conn, "ln_channel_txs", "node_pubkey, txid").is_empty());
    let channel_point_index: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_ln_channel_txs_node_point'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(channel_point_index, 1);
    // v13's columns (D50): the channels' publicity and Taproot, the invoices' route hints.
    for (table, column) in [
        ("ln_channel_txs", "public"),
        ("ln_channel_txs", "taproot"),
        ("ln_invoices", "route_hints"),
    ] {
        let n: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
                [column],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{table}.{column}");
    }

    let (aa, bb, prev) = (txid("aa"), txid("bb"), txid("11"));
    let status = "ab".repeat(32);
    assert_eq!(
        dump(&conn, "addresses", "address"),
        [
            format!("'{CHANGE}'|'{WALLET}'|1|0|NULL"),
            format!("'{RECEIVE}'|'{WALLET}'|0|0|'{status}'"),
        ]
    );
    // txid, height, block_time, fee, vsize, version, locktime
    assert_eq!(
        dump(&conn, "txs", "txid"),
        [
            format!("'{aa}'|800000|1700000000|141|141|2|799999"),
            format!("'{bb}'|800010|1700006000|110|110|1|0"),
        ]
    );
    // txid, vout, value, address
    assert_eq!(
        dump(&conn, "outputs", "txid, vout"),
        [
            format!("'{aa}'|0|100000|'{RECEIVE}'"),
            format!("'{aa}'|1|50000|'{EXTERNAL}'"),
            format!("'{bb}'|0|60000|'{EXTERNAL}'"),
            format!("'{bb}'|1|39890|'{CHANGE}'"),
        ]
    );
    // txid, vin, prev_txid, prev_vout, value, address, sequence, low_r
    assert_eq!(
        dump(&conn, "inputs", "txid, vin"),
        [
            format!("'{aa}'|0|'{prev}'|0|150141|'{EXTERNAL}'|4294967293|1"),
            format!("'{bb}'|0|'{aa}'|0|100000|'{RECEIVE}'|4294967295|NULL"),
        ]
    );
    // type, ref, label, origin, spendable, wallet_id
    assert_eq!(
        dump(&conn, "labels", "type, ref"),
        [
            format!("'addr'|'{RECEIVE}'|'{ADDR_LABEL}'|NULL|NULL|'{WALLET}'"),
            format!("'tx'|'{aa}'|'{TX_LABEL}'|NULL|NULL|NULL"),
        ]
    );
    assert_eq!(
        dump(&conn, "meta", "key"),
        [format!("'{RESCAN_REFETCH}'|'1'")]
    );

    // And through the app's own readers.
    assert!(rescan_pending(&conn).unwrap());
    let labels = labels::store::all(&conn).unwrap();
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].kind, LabelType::Addr);
    assert_eq!(labels[0].label.as_deref(), Some(ADDR_LABEL));
    let utxos = current_utxos(&conn).unwrap();
    assert_eq!(utxos.len(), 1); // the change; the received coin is spent
    assert_eq!((utxos[0].txid.as_str(), utxos[0].vout), (bb.as_str(), 1));
    assert!(utxos[0].made_by_your_spend);
}
