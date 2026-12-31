//! The labels' routes: saving, inheriting and searching labels, export and import, their guards and bounds.

use super::*;

/// Made-up passphrase and path for the labels export fixture written by age 0.12.
const AGE_0_12_PASSPHRASE: &str = "made-up fixture passphrase";
const AGE_0_12_LABELS_FIXTURE: &str = "tests/vectors/labels_age_0_12.age";

fn age_0_12_labels_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(AGE_0_12_LABELS_FIXTURE)
}

/// Fake BIP329 records (test data only), kept identical by the fixture's writer and reader.
fn age_0_12_labels_plaintext() -> Vec<u8> {
    format!(
        "{{\"type\":\"tx\",\"ref\":\"{}\",\"label\":\"Fixture label\"}}\n\
         {{\"type\":\"addr\",\"ref\":\"bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu\",\"label\":\"Fixture address\"}}\n",
        "aa".repeat(32)
    )
    .into_bytes()
}

/// An encrypted labels export written by age 0.12 still decrypts after the crate update.
#[test]
fn labels_fixture_written_by_age_0_12_decrypts() {
    let bytes = std::fs::read(age_0_12_labels_path()).unwrap();
    let plain = age_0_12_labels_plaintext();
    let opened = server::routes::labels::decrypt(AGE_0_12_PASSPHRASE, &bytes).unwrap();
    assert_eq!(opened.as_slice(), plain.as_slice());
    assert_eq!(
        server::routes::labels::decrypt("not the fixture passphrase", &bytes).unwrap_err(),
        server::routes::labels::AgeFail::WrongPassphrase
    );
}

/// Writes the fixture with age 0.12.1 and the test work factor. Run once:
/// `cargo test write_labels_age_0_12_fixture -- --ignored`.
#[test]
#[ignore = "writes tests/vectors/labels_age_0_12.age; run once, never regenerate"]
fn write_labels_age_0_12_fixture() {
    let path = age_0_12_labels_path();
    assert!(
        !path.exists(),
        "the fixture exists: it must never be regenerated"
    );
    let sealed =
        server::routes::labels::encrypt(AGE_0_12_PASSPHRASE, &age_0_12_labels_plaintext()).unwrap();
    std::fs::write(&path, sealed).unwrap();
}

/// The list (as JSON) for a label search `q` (and no other filter).
async fn search(state: &Arc<AppState>, jar: &Creds, q: Option<&str>) -> Value {
    let p = TxListParams {
        q: q.map(str::to_string),
        ..params(None, None, None)
    };
    serde_json::to_value(body(state, jar, p).await.ok().unwrap()).unwrap()
}

/// The label JSON of the row for `txid` in a list.
fn row_label<'a>(list: &'a Value, txid: &str) -> &'a Value {
    let items = list["items"].as_array().unwrap();
    &items.iter().find(|t| t["txid"] == txid).unwrap()["label"]
}

/// `GET /api/labels/sources`: distinct valid source names from the shown labels and wallet
/// defaults (D67 §1, §6), sorted; labels without a tag or with an invalid name are ignored, a
/// bad stored wallet name reads as not named, and a locked session is refused.
#[tokio::test]
async fn label_sources_are_distinct_sorted_and_session_gated() {
    let path = TempPath::db("main_labels_sources");
    let mut cfg = demo_config("127.0.0.1:9".into());
    cfg.wallets[0].origin = Some(labels::Origin::Kyc);
    cfg.wallets[0].origin_source = Some("Exchange-A".into());
    cfg.wallets[1].origin = Some(labels::Origin::Kyc);
    cfg.wallets[1].origin_source = Some("bad!".into());
    let (state, jar) = unlocked(cfg, &path);
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    for (kind, reference, label) in [
        (
            labels::LabelType::Tx,
            "aa".repeat(32),
            "Rent #kyc:Exchange-B #kyc:alpha",
        ),
        (labels::LabelType::Tx, "bb".repeat(32), "Salary #kyc:alpha"),
        (
            labels::LabelType::Addr,
            "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".to_string(),
            "Savings",
        ),
        (
            labels::LabelType::Output,
            format!("{}:0", "cc".repeat(32)),
            "#kyc:",
        ),
    ] {
        let mut conn = locked(&db);
        labels::store::save(&mut conn, kind, &reference, label, None).unwrap();
    }
    let Json(sources) = server::routes::labels::sources(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&sources).unwrap(),
        json!({ "sources": ["alpha", "exchange-a", "exchange-b"] }),
        "the wallet's default source is suggested too (lower-cased); a bad stored one is not"
    );
    lock_session(&state).await;
    assert_eq!(
        status(server::routes::labels::sources(State(Arc::clone(&state)), jar.clone()).await),
        StatusCode::UNAUTHORIZED
    );
}

// Save, sanitize, show (rows, coins, detail, receive), inherit, search, refuse what isn't
// yours, and the lock.
#[tokio::test]
async fn labels_are_saved_shown_inherited_and_searched() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_labels");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let txid_paying = |chain, index| {
        data.outpoint_paying(&fake::address(&seg, chain, index))
            .unwrap()
            .txid
            .to_string()
    };
    let (spend, salary) = (txid_paying(1, 0), txid_paying(0, 1));
    let salary_addr = fake::address(&seg, 0, 1).to_string();
    let change = format!("{spend}:1");

    assert_eq!(
        put_label(
            &state,
            &jar,
            "tx",
            &spend.to_uppercase(),
            " Rent split\n— October "
        )
        .await,
        Ok(Some("Rent split — October".into())),
        "sanitized, txid canonicalized"
    );
    put_label(&state, &jar, "addr", &salary_addr, "Salary")
        .await
        .unwrap();
    put_label(&state, &jar, "output", &change, "Change from rent")
        .await
        .unwrap();
    let hostile = put_label(
        &state,
        &jar,
        "tx",
        &txid_paying(0, 3),
        "<img src=x onerror=alert(1)>\u{202E}gpj.exe",
    )
    .await
    .unwrap();
    assert_eq!(
        hostile.as_deref(),
        Some("<img src=x onerror=alert(1)>gpj.exe"),
        "bidi gone"
    );
    // Not yours / not editable / malformed.
    for (kind, reference, want) in [
        ("tx", "ab".repeat(32), StatusCode::NOT_FOUND),
        ("output", format!("{spend}:0"), StatusCode::NOT_FOUND), // the payee's coin
        (
            "addr",
            fake::foreign_address(0xaa).to_string(),
            StatusCode::NOT_FOUND,
        ),
        (
            "addr",
            fake::address(&seg, 0, 40).to_string(),
            StatusCode::NOT_FOUND,
        ), // past the gap
        ("xpub", fake::TEST_XPUB.to_string(), StatusCode::BAD_REQUEST),
        ("tx", "nope".to_string(), StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(
            put_label(&state, &jar, kind, &reference, "x").await,
            Err(want),
            "{kind} {reference}"
        );
    }

    // Activity rows: own label, inherited from the receiving address, none.
    let all = search(&state, &jar, None).await;
    assert_eq!(
        row_label(&all, &spend),
        &json!({ "text": "Rent split — October", "inherited": false })
    );
    assert_eq!(
        row_label(&all, &salary),
        &json!({ "text": "Salary", "inherited": true })
    );
    assert_eq!(row_label(&all, &txid_paying(0, 0)), &Value::Null);
    assert!(all.get("match_count").is_none(), "no search, no count");
    // Search: case-insensitive, through inherited and coin labels; with a count.
    let hit = search(&state, &jar, Some("SALARY")).await;
    let ids: Vec<&str> = hit["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["txid"].as_str().unwrap())
        .collect();
    assert_eq!(
        (ids, hit["match_count"].as_u64()),
        (vec![salary.as_str()], Some(1))
    );
    let hit = search(&state, &jar, Some("from rent")).await;
    assert_eq!(
        hit["match_count"].as_u64(),
        Some(1),
        "a coin label finds its tx"
    );
    let none = search(&state, &jar, Some("zzz")).await;
    assert_eq!(
        (
            none["items"].as_array().unwrap().len(),
            none["match_count"].as_u64()
        ),
        (0, Some(0))
    );
    let long = TxListParams {
        q: Some("x".repeat(256)),
        ..params(None, None, None)
    };
    assert_eq!(
        status(body(&state, &jar, long).await),
        StatusCode::BAD_REQUEST
    );

    // Detail: the tx label, and each of your rows' coin label (own, else address).
    let d = any_detail_json(&state, &jar, &spend).await;
    assert_eq!(d["labels"]["tx"], "Rent split — October");
    assert_eq!(
        d["labels"]["outputs"][1],
        json!({ "text": "Change from rent", "from": "coin" })
    );
    assert_eq!(d["labels"]["outputs"][0], Value::Null, "the payee's output");
    assert_eq!(
        d["type"], "sent",
        "the detail itself is unchanged (flattened)"
    );

    // Coins: own, else address, else transaction.
    let coin_label = |p: &wallet::portfolio::Portfolio, txid: &str, vout: u32| {
        let u = p
            .utxos
            .iter()
            .find(|u| u.txid == txid && u.vout == vout)
            .unwrap();
        serde_json::to_value(&u.label).unwrap()
    };
    let p = portfolio_stored(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap()
        .0;
    assert_eq!(
        coin_label(&p, &spend, 1),
        json!({ "text": "Change from rent", "from": "coin" })
    );
    assert_eq!(
        coin_label(&p, &salary, 0),
        json!({ "text": "Salary", "from": "address" })
    );
    put_label(&state, &jar, "output", &change, "  ")
        .await
        .unwrap(); // empty = remove
    let p = portfolio_stored(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap()
        .0;
    assert_eq!(
        coin_label(&p, &spend, 1),
        json!({ "text": "Rent split — October", "from": "transaction" })
    );
    let coins = |q: &str| {
        let state = Arc::clone(&state);
        let jar = jar.clone();
        let q = q.to_string();
        async move {
            let Json(m) = server::routes::labels::search_coins(
                State(state),
                jar,
                Ok(Query(serde_json::from_value(json!({ "q": q })).unwrap())),
            )
            .await
            .ok()
            .unwrap();
            serde_json::to_value(&m).unwrap()["matches"].clone()
        }
    };
    assert_eq!(coins("rent").await, json!([change]));
    assert_eq!(coins("salary").await, json!([format!("{salary}:0")]));

    // Receive: label the shown (unused) address; it comes back with it.
    let seg_id = wallet::config::wallet_id(&seg).unwrap();
    let shown = receive(&state, &jar, rparams(Some(&seg_id), None))
        .await
        .ok()
        .unwrap();
    assert_eq!(shown.label, None);
    put_label(&state, &jar, "addr", &shown.address, "Alice — invoice 12")
        .await
        .unwrap();
    let again = receive(&state, &jar, rparams(Some(&seg_id), None))
        .await
        .ok()
        .unwrap();
    assert_eq!(again.label.as_deref(), Some("Alice — invoice 12"));

    // Counts, and what removing the segwit wallet would delete (nothing is deleted).
    let Json(c) = server::routes::labels::counts(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({ "total": 4, "transactions": 2, "coins": 0, "addresses": 2 })
    );
    let preview = server::routes::labels::forget_preview(
        State(Arc::clone(&state)),
        jar.clone(),
        Ok(Query(
            serde_json::from_value(json!({ "wallet": seg_id })).unwrap(),
        )),
    )
    .await
    .ok()
    .unwrap();
    assert_eq!(
        serde_json::to_value(&preview.0).unwrap(),
        json!({ "transactions": 4, "labels": 4 })
    );
    let Json(c) = server::routes::labels::counts(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(c.total, 4);

    // Locked: every label route answers 401.
    lock_session(&state).await;
    assert_eq!(
        put_label(&state, &jar, "tx", &spend, "x").await,
        Err(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        status(server::routes::labels::counts(State(Arc::clone(&state)), jar.clone()).await),
        StatusCode::UNAUTHORIZED
    );
}

/// `POST /api/labels/export` as the handler: (status, headers, body).
async fn export(
    state: &Arc<AppState>,
    jar: &Creds,
    pass: &str,
    format: &str,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let body = serde_json::from_value(json!({ "passphrase": pass, "format": format })).unwrap();
    match server::routes::labels::export(State(Arc::clone(state)), jar.clone(), Ok(Json(body)))
        .await
    {
        Ok(r) => {
            let (parts, body) = r.into_parts();
            let bytes = axum::body::to_bytes(body, usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (parts.status, parts.headers, bytes)
        }
        Err(AppError(code, _)) => (code, Default::default(), Vec::new()),
    }
}

/// `POST /api/labels/import/confirm` as the handler: how many were imported, or the status.
async fn confirm(state: &Arc<AppState>, jar: &Creds, token: &str) -> Result<u64, StatusCode> {
    let body = serde_json::from_value(json!({ "token": token })).unwrap();
    server::routes::labels::import_confirm(State(Arc::clone(state)), jar.clone(), Ok(Json(body)))
        .await
        .map(|Json(i)| {
            serde_json::to_value(i).unwrap()["imported"]
                .as_u64()
                .unwrap()
        })
        .map_err(|AppError(code, _)| code)
}

/// `txid` made from a number (test data).
fn bulk_txid(n: usize) -> String {
    format!("{:064x}", 0xabc0_0000_0000usize + n)
}

/// Seed `n` stored txs paying 1,000 derived addresses of the segwit wallet, each with a label.
fn seed_many_labelled_txs(conn: &mut Connection, n: usize) {
    use bitcoin::secp256k1::Secp256k1;
    use miniscript::{Descriptor, DescriptorPublicKey};
    use std::str::FromStr;
    let descriptor = fake::segwit_descriptor();
    let parsed = Descriptor::<DescriptorPublicKey>::from_str(&descriptor).unwrap();
    let single = parsed.into_single_descriptors().unwrap().remove(0);
    let secp = Secp256k1::new();
    let addrs: Vec<String> = (0..1_000u32)
        .map(|i| {
            crate::wallet::derivation::descriptor_address(&single, &secp, i)
                .unwrap()
                .to_string()
        })
        .collect();
    let wallet_id = crate::wallet::config::wallet_id(&descriptor).unwrap();
    let sql = conn.transaction().unwrap();
    for (i, a) in addrs.iter().enumerate() {
        sql.execute(
            "INSERT OR IGNORE INTO addresses (address, wallet_id, chain, addr_index) \
             VALUES (?1, ?2, 0, ?3)",
            rusqlite::params![a, wallet_id, i as i64],
        )
        .unwrap();
    }
    for i in 0..n {
        let txid = bulk_txid(i);
        let address = &addrs[i % addrs.len()];
        sql.execute(
            "INSERT INTO txs (txid, height, block_time, fee, vsize, version, locktime) \
             VALUES (?1, ?2, ?3, 4321, 141, 2, 0)",
            rusqlite::params![txid, 700_000 + i as i64, 1_630_000_000 + i as i64 * 600],
        )
        .unwrap();
        sql.execute(
            "INSERT INTO outputs (txid, vout, value, address) VALUES (?1, 0, ?2, ?3)",
            rusqlite::params![txid, 1_234_567 + i as i64, address],
        )
        .unwrap();
        sql.execute(
            "INSERT INTO inputs (txid, vin, prev_txid, prev_vout, value, address, sequence) \
             VALUES (?1, 0, ?2, 0, ?3, 'bc1qstranger', 0)",
            rusqlite::params![txid, "ee".repeat(32), 1_234_567 + i as i64 + 4321],
        )
        .unwrap();
        sql.execute(
            "INSERT INTO labels (type, ref, label) VALUES ('tx', ?1, ?2)",
            rusqlite::params![txid, format!("Invoice 2024-{i:05} Acme")],
        )
        .unwrap();
    }
    sql.commit().unwrap();
}

// 60,000 labels export to more than the old 10 MB import limit; they import back plain and
// encrypted, with no warning on the export.
#[tokio::test]
async fn labels_export_over_the_old_limit_imports_back_plain_and_encrypted() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_big_round_trip");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    seed_many_labelled_txs(&mut locked(&db), 60_000);
    for format in ["jsonl", "age"] {
        let (code, headers, bytes) = export(&state, &jar, PASS, format).await;
        assert_eq!(code, StatusCode::OK, "{format}");
        assert!(
            !headers.contains_key("x-labels-export-warning"),
            "{format}: within the import limits, no warning"
        );
        assert!(
            bytes.len() > 10 * 1024 * 1024,
            "{format}: over the old 10 MB limit ({} bytes)",
            bytes.len()
        );
        let p = preview(&state, &jar, bytes, (format == "age").then_some(PASS))
            .await
            .unwrap_or_else(|e| panic!("{format}: {e:?}"));
        assert_eq!(p["new"], json!(0), "{format}");
        assert_eq!(p["replace"], json!(0), "{format}");
        assert_eq!(p["ignored"], json!(0), "{format}");
        assert_eq!(
            p["details"].as_u64().unwrap() + p["unchanged"].as_u64().unwrap(),
            60_000,
            "{format}: all 60,000 labels accepted"
        );
    }
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// 499,999 exported records stay within the line cap (the trailing newline leaves a final
// empty line) and import; a 500,000th record warns on export and is refused by the import.
#[tokio::test]
async fn labels_export_and_import_at_the_line_limit() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_line_limit");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    let under = labels::bip329::MAX_IMPORT_LINES - 1;
    {
        let mut conn = locked(&db);
        let sql = conn.transaction().unwrap();
        let mut stmt = sql
            .prepare("INSERT INTO labels (type, ref, label) VALUES ('pubkey', ?1, 'L')")
            .unwrap();
        for i in 0..under {
            stmt.execute(rusqlite::params![format!("x{i}")]).unwrap();
        }
        drop(stmt);
        sql.commit().unwrap();
    }
    let (code, headers, bytes) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        bytes.split(|&b| b == b'\n').count(),
        labels::bip329::MAX_IMPORT_LINES,
        "499,999 records leave exactly the allowed last empty line"
    );
    assert!(
        !headers.contains_key("x-labels-export-warning"),
        "499,999 records: no warning"
    );
    let p = preview(&state, &jar, bytes, None).await.unwrap();
    assert_eq!(
        p["ignored"],
        json!(under),
        "499,999 records: accepted (unknown refs ignored)"
    );

    locked(&db)
        .execute(
            "INSERT INTO labels (type, ref, label) VALUES ('pubkey', ?1, 'L')",
            rusqlite::params![format!("x{under}")],
        )
        .unwrap();
    let (code, headers, bytes) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK, "an export is never refused");
    assert_eq!(
        bytes.split(|&b| b == b'\n').count(),
        labels::bip329::MAX_IMPORT_LINES + 1
    );
    assert_eq!(
        headers
            .get("x-labels-export-warning")
            .and_then(|v| v.to_str().ok()),
        Some("1"),
        "500,000 records: the download carries the warning"
    );
    let (code, why) = preview(&state, &jar, bytes, None).await.unwrap_err();
    assert_eq!(code, StatusCode::BAD_REQUEST, "{why}");
    assert!(why.contains("too many lines"), "{why}");
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

/// Replace the stored labels with 4,000 `pubkey` records whose exported lines total
/// `total_bytes` exactly (cheap rows whose refs are ignored on import).
fn seed_labels_of_total_export_bytes(conn: &mut Connection, total_bytes: usize) -> usize {
    let rows = 4_000usize;
    let base = labels::bip329::to_line(&labels::bip329::ExportRecord {
        kind: "pubkey",
        reference: "r00000",
        label: Some(""),
        ..Default::default()
    })
    .unwrap()
    .len();
    let label_bytes = total_bytes - rows * base;
    let per = label_bytes / rows;
    let rem = label_bytes % rows;
    let sql = conn.transaction().unwrap();
    sql.execute("DELETE FROM labels", []).unwrap();
    let mut stmt = sql
        .prepare("INSERT INTO labels (type, ref, label) VALUES ('pubkey', ?1, ?2)")
        .unwrap();
    for i in 0..rows {
        let len = if i + 1 == rows { per + rem } else { per };
        stmt.execute(rusqlite::params![format!("r{i:05}"), "x".repeat(len)])
            .unwrap();
    }
    drop(stmt);
    sql.commit().unwrap();
    rows
}

// Files just under and over the byte limit: plain, encrypted, and a plaintext under the limit
// whose encrypted file is over it. The export always downloads in full; the warning and the
// import's 413 follow the file as sent.
#[tokio::test]
async fn labels_export_and_import_at_the_byte_limit_plain_and_encrypted() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_byte_limit");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    let limit = labels::bip329::MAX_IMPORT_BYTES;

    let rows = seed_labels_of_total_export_bytes(&mut locked(&db), limit - 1);
    let (code, headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(plain.len(), limit - 1);
    assert!(
        !headers.contains_key("x-labels-export-warning"),
        "plain just under: no warning"
    );
    let p = preview(&state, &jar, plain, None).await.unwrap();
    assert_eq!(p["ignored"], json!(rows), "plain just under: imports");

    seed_labels_of_total_export_bytes(&mut locked(&db), limit + 1);
    let (code, headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK, "plain over: still downloads");
    assert_eq!(plain.len(), limit + 1);
    assert_eq!(
        headers
            .get("x-labels-export-warning")
            .and_then(|v| v.to_str().ok()),
        Some("1"),
        "plain over: warning"
    );
    assert_eq!(
        preview(&state, &jar, plain, None).await.unwrap_err().0,
        StatusCode::PAYLOAD_TOO_LARGE,
        "plain over: import refuses 413"
    );

    let rows = seed_labels_of_total_export_bytes(&mut locked(&db), limit - 64 * 1024);
    let (code, headers, sealed) = export(&state, &jar, PASS, "age").await;
    assert_eq!(code, StatusCode::OK);
    assert!(sealed.len() <= limit, "sealed {} bytes", sealed.len());
    assert!(
        !headers.contains_key("x-labels-export-warning"),
        "encrypted just under: no warning"
    );
    let p = preview(&state, &jar, sealed, Some(PASS)).await.unwrap();
    assert_eq!(p["ignored"], json!(rows), "encrypted just under: imports");

    let rows = seed_labels_of_total_export_bytes(&mut locked(&db), limit - 1024);
    let (code, headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    assert!(plain.len() < limit);
    assert!(
        !headers.contains_key("x-labels-export-warning"),
        "plaintext under the limit: no warning"
    );
    let p = preview(&state, &jar, plain, None).await.unwrap();
    assert_eq!(p["ignored"], json!(rows), "plaintext under: imports");
    let (code, headers, sealed) = export(&state, &jar, PASS, "age").await;
    assert_eq!(code, StatusCode::OK, "encrypted over: still downloads");
    assert!(sealed.len() > limit, "sealed {} bytes", sealed.len());
    assert_eq!(
        headers
            .get("x-labels-export-warning")
            .and_then(|v| v.to_str().ok()),
        Some("1"),
        "plaintext under, encrypted over: warning"
    );
    assert_eq!(
        preview(&state, &jar, sealed, Some(PASS))
            .await
            .unwrap_err()
            .0,
        StatusCode::PAYLOAD_TOO_LARGE,
        "encrypted over: import refuses 413"
    );
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// Export: passphrase required (wrong → 403), plain and age, a download that is never
// cached; the age file decrypts with the passphrase to the same records. Import: preview
// (counts, replacements), confirm once, refusals (no/wrong passphrase, too much scrypt
// work, too many lines, too big), expiry, and a lock clears the pending import.
#[tokio::test]
async fn labels_export_and_import_round_trip() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_io");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let spend = data
        .outpoint_paying(&fake::address(&seg, 1, 0))
        .unwrap()
        .txid
        .to_string();
    let salary_addr = fake::address(&seg, 0, 1).to_string();
    put_label(&state, &jar, "tx", &spend, "Rent").await.unwrap();
    put_label(&state, &jar, "addr", &salary_addr, "salary")
        .await
        .unwrap();

    assert_eq!(
        export(&state, &jar, "wrong passphrase!", "age").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        export(&state, &jar, PASS, "zip").await.0,
        StatusCode::BAD_REQUEST
    );
    let (code, headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    let disposition = headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"bradar-labels-")
            && disposition.ends_with(".jsonl\""),
        "{disposition}"
    );
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let records = labels::bip329::parse(&plain).unwrap().records;
    assert_eq!(records.len(), 2);
    let (code, headers, sealed) = export(&state, &jar, PASS, "age").await;
    assert_eq!(code, StatusCode::OK);
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .ends_with(".jsonl.age\"")
    );
    assert!(
        labels::bip329::is_age(&sealed) && !sealed.windows(4).any(|w| w == b"Rent"),
        "encrypted"
    );
    let opened = server::routes::labels::decrypt(PASS, &sealed).unwrap();
    assert_eq!(labels::bip329::parse(&opened).unwrap().records, records);

    // Remove both; nothing to export then.
    put_label(&state, &jar, "tx", &spend, "").await.unwrap();
    put_label(&state, &jar, "addr", &salary_addr, "")
        .await
        .unwrap();
    assert_eq!(
        export(&state, &jar, PASS, "jsonl").await.0,
        StatusCode::CONFLICT
    );

    // Import the encrypted file back: passphrase needed and checked.
    assert_eq!(
        preview(&state, &jar, sealed.clone(), None)
            .await
            .unwrap_err()
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        preview(&state, &jar, sealed.clone(), Some("not it at all"))
            .await
            .unwrap_err()
            .0,
        StatusCode::FORBIDDEN
    );
    let p = preview(&state, &jar, sealed.clone(), Some(PASS))
        .await
        .unwrap();
    assert_eq!(
        (
            p["new"].as_u64(),
            p["replace"].as_u64(),
            p["ignored"].as_u64()
        ),
        (Some(2), Some(0), Some(0))
    );
    let token = p["token"].as_str().unwrap().to_string();
    assert_eq!(
        confirm(&state, &jar, &"0".repeat(64)).await,
        Err(StatusCode::NOT_FOUND)
    );
    assert_eq!(confirm(&state, &jar, &token).await, Ok(2));
    assert_eq!(
        confirm(&state, &jar, &token).await,
        Err(StatusCode::NOT_FOUND),
        "single use"
    );
    assert_eq!(
        search(&state, &jar, Some("rent")).await["match_count"].as_u64(),
        Some(1)
    );

    // A Sparrow-style plain file: a replacement, a long label, records that aren't yours.
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{spend}\",\"label\":\"Rent split with flatmates\"}}\n\
         {{\"type\":\"addr\",\"ref\":\"{salary_addr}\",\"label\":\"salary\"}}\n\
         {{\"type\":\"output\",\"ref\":\"{spend}:1\",\"label\":\"{}\",\"spendable\":false}}\n\
         {{\"type\":\"tx\",\"ref\":\"{}\",\"label\":\"someone else's\"}}\n\
         {{\"type\":\"pubkey\",\"ref\":\"{}\",\"label\":\"can't check\"}}\n\
         {{\"type\":\"future\",\"ref\":\"x\",\"label\":\"unknown type\"}}\n",
        "c".repeat(300),
        "ab".repeat(32),
        "02".repeat(33),
    );
    let p = preview(&state, &jar, file.clone().into_bytes(), None)
        .await
        .unwrap();
    assert_eq!(
        [
            &p["new"],
            &p["replace"],
            &p["unchanged"],
            &p["ignored"],
            &p["shortened"]
        ],
        [&json!(1), &json!(1), &json!(1), &json!(3), &json!(1)]
    );
    assert_eq!(
        p["replacements"],
        json!([{ "type": "tx", "old": "Rent", "new": "Rent split with flatmates" }])
    );
    // Expired: 410, and gone.
    locked(&state.unlocked)
        .as_mut()
        .unwrap()
        .pending_import
        .as_mut()
        .unwrap()
        .created = Instant::now() - server::routes::labels::IMPORT_TTL - Duration::from_secs(1);
    let token = p["token"].as_str().unwrap();
    assert_eq!(confirm(&state, &jar, token).await, Err(StatusCode::GONE));
    assert_eq!(
        confirm(&state, &jar, token).await,
        Err(StatusCode::NOT_FOUND)
    );

    // Refusals.
    let lines = format!("{{\"type\":\"tx\",\"ref\":\"{spend}\"}}\n")
        .repeat(labels::bip329::MAX_IMPORT_LINES + 1);
    let (code, why) = preview(&state, &jar, lines.into_bytes(), None)
        .await
        .unwrap_err();
    assert!(
        code == StatusCode::BAD_REQUEST && why.contains("too many lines"),
        "{why}"
    );
    let (code, why) = preview(&state, &jar, b"{\"type\":\"tx\"\n".to_vec(), None)
        .await
        .unwrap_err();
    assert!(
        code == StatusCode::BAD_REQUEST && why.starts_with("line 1"),
        "{why}"
    );
    let too_big = vec![b' '; labels::bip329::MAX_IMPORT_BYTES + 1];
    assert_eq!(
        preview(&state, &jar, too_big, None).await.unwrap_err().0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let text = String::from_utf8_lossy(&sealed).into_owned();
    let stanza = text.lines().find(|l| l.starts_with("-> scrypt ")).unwrap();
    let heavy = stanza.replace(
        &format!(" {}", server::routes::labels::EXPORT_WORK_FACTOR),
        " 24",
    );
    let at = text.find(stanza).unwrap();
    let mut hostile = sealed.clone();
    hostile.splice(at..at + stanza.len(), heavy.bytes());
    let (code, why) = preview(&state, &jar, hostile, Some(PASS))
        .await
        .unwrap_err();
    assert!(
        code == StatusCode::BAD_REQUEST && why.contains("2^24"),
        "{why}"
    );

    // A pending import ends with the session (Lock): after a new unlock its token is dead.
    let p = preview(&state, &jar, file.into_bytes(), None)
        .await
        .unwrap();
    let token = p["token"].as_str().unwrap().to_string();
    lock_session(&state).await;
    assert_eq!(
        confirm(&state, &jar, &token).await,
        Err(StatusCode::UNAUTHORIZED)
    );
    let (config, db) = tokio::task::spawn_blocking(move || storage::access::open(&paths, PASS))
        .await
        .unwrap()
        .ok()
        .unwrap();
    let jar = test_session(&state, config, db);
    assert_eq!(
        confirm(&state, &jar, &token).await,
        Err(StatusCode::NOT_FOUND)
    );
    lock_session(&state).await;
}

// Importing before the history is complete still works, but the preview says so: walking,
// processing, offline and live each report whether the history is complete.
#[tokio::test]
async fn label_import_preview_reports_whether_history_is_complete() {
    let descriptor = format!("wpkh({}/0/*)", fake::TEST_XPUB);
    let mut chain = fake::FakeChain::new(140);
    let funded = chain.fund(&fake::address(&descriptor, 0, 0), 50_000, 100);
    let txid = funded.txid.to_string();
    chain.trickle(Duration::from_millis(1));
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("labels_import_history_live");
    let config = Config {
        tor_proxy: node.proxy(),
        gap_limit: 1,
        ..Config::for_tests(vec![Wallet::new("Single", descriptor)])
    };
    let (state, jar) = unlocked(config, &path);
    let file = format!("{{\"type\":\"tx\",\"ref\":\"{txid}\",\"label\":\"Rent\"}}\n").into_bytes();
    wait_view(&state, "walking", |v| {
        v.phase == "catching_up"
            && matches!(v.progress, Some(chain::live::Progress::Walking { .. }))
    })
    .await;
    let p = preview(&state, &jar, file.clone(), None).await.unwrap();
    assert_eq!(
        p["history_complete"],
        json!(false),
        "walking is not complete"
    );
    wait_view(&state, "processing", |v| {
        v.phase == "catching_up"
            && matches!(v.progress, Some(chain::live::Progress::Processing { .. }))
    })
    .await;
    let p = preview(&state, &jar, file.clone(), None).await.unwrap();
    assert_eq!(
        p["history_complete"],
        json!(false),
        "processing is not complete"
    );
    wait_view(&state, "live", |v| v.phase == "live").await;
    let p = preview(&state, &jar, file, None).await.unwrap();
    assert_eq!(
        [&p["history_complete"], &p["new"], &p["ignored"],],
        [&json!(true), &json!(1), &json!(0)],
        "live: complete, and the label is for a known transaction"
    );
    lock_session(&state).await;

    let path = TempPath::db("labels_import_history_offline");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    wait_view(&state, "offline", |v| v.phase == "offline").await;
    let file = format!("{{\"type\":\"tx\",\"ref\":\"{txid}\",\"label\":\"Rent\"}}\n").into_bytes();
    let p = preview(&state, &jar, file, None).await.unwrap();
    assert_eq!(
        p["history_complete"],
        json!(false),
        "offline is not complete"
    );
    lock_session(&state).await;
}

// The file is compared while the engine is still catching up; the engine becomes live before
// the answer is built. The ignored own label must still report incomplete history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn label_import_preview_compared_before_live_is_not_complete() {
    let descriptor = format!("wpkh({}/0/*)", fake::TEST_XPUB);
    let mut chain = fake::FakeChain::new(140);
    let funded = chain.fund(&fake::address(&descriptor, 0, 0), 50_000, 100);
    let txid = funded.txid.to_string();
    let node = FakeElectrum::start(chain).unwrap();
    // Hold the walk's first subscribe reply so the engine stays in Walking until the preview
    // reaches its pause; releasing it lets the engine finish and go Live without a sleep.
    let release = node.hold_next("blockchain.scripthash.subscribe");
    let path = TempPath::db("labels_import_live_race");
    let config = Config {
        tor_proxy: node.proxy(),
        gap_limit: 1,
        ..Config::for_tests(vec![Wallet::new("Single", descriptor)])
    };
    let (state, jar) = unlocked(config, &path);
    let file = format!("{{\"type\":\"tx\",\"ref\":\"{txid}\",\"label\":\"Rent\"}}\n").into_bytes();
    wait_view(&state, "walking", |v| {
        matches!(v.progress, Some(chain::live::Progress::Walking { .. }))
    })
    .await;
    let pause = Arc::new(server::routes::labels::ImportPause {
        reached: tokio::sync::Barrier::new(2),
        resume: tokio::sync::Barrier::new(2),
    });
    let request = {
        let (state, jar, pause) = (Arc::clone(&state), jar.clone(), Arc::clone(&pause));
        tokio::spawn(async move {
            server::routes::labels::import_preview_paused(
                State(state),
                jar,
                axum::http::HeaderMap::new(),
                file.into(),
                pause,
            )
            .await
        })
    };
    tokio::time::timeout(Duration::from_secs(20), pause.reached.wait())
        .await
        .expect("the import preview reached its pause");
    release.send(()).unwrap();
    wait_view(&state, "live", |v| v.phase == "live").await;
    tokio::time::timeout(Duration::from_secs(20), pause.resume.wait())
        .await
        .expect("the import preview resumed");
    let Json(p) = tokio::time::timeout(Duration::from_secs(20), request)
        .await
        .expect("the import preview finished")
        .unwrap()
        .ok()
        .unwrap();
    let p = serde_json::to_value(&p).unwrap();
    assert_eq!(p["ignored"], json!(1), "your own label was ignored");
    assert_eq!(
        p["history_complete"],
        json!(false),
        "it was ignored before Live"
    );
    lock_session(&state).await;
}

// Two lines for one item merge field by field: a later line without a label keeps the earlier
// label, and the label is stored and exported.
#[tokio::test]
async fn label_import_keeps_a_label_omitted_by_a_later_line() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_duplicate_lines");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let spend = data
        .outpoint_paying(&fake::address(&seg, 1, 0))
        .unwrap()
        .txid
        .to_string();
    let origin = "wpkh([01020304/84'/0'/0'])";
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{spend}\",\"label\":\"Rent\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{spend}\",\"origin\":\"{origin}\"}}\n"
    );
    let p = preview(&state, &jar, file.into_bytes(), None)
        .await
        .unwrap();
    assert_eq!(
        [
            &p["new"],
            &p["replace"],
            &p["details"],
            &p["unchanged"],
            &p["ignored"]
        ],
        [&json!(1), &json!(0), &json!(0), &json!(0), &json!(0)],
        "a label with an origin on the same item is one new label"
    );
    let token = p["token"].as_str().unwrap();
    assert_eq!(
        confirm_outcome(&state, &jar, token).await,
        Ok(json!({ "imported": 1, "dropped": 0 }))
    );
    let (code, _headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    let records = labels::bip329::parse(&plain).unwrap().records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].label.as_deref(), Some("Rent"));
    assert_eq!(records[0].origin.as_deref(), Some(origin));
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

/// Origin changes count as import details, including records without a label, and round-trip.
#[tokio::test]
async fn label_import_applies_and_exports_origin_only_changes() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_origins");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let spend = data
        .outpoint_paying(&fake::address(&seg, 1, 0))
        .unwrap()
        .txid
        .to_string();
    let salary_addr = fake::address(&seg, 0, 1).to_string();
    put_label(&state, &jar, "tx", &spend, "Rent").await.unwrap();
    put_label(&state, &jar, "addr", &salary_addr, "salary")
        .await
        .unwrap();
    let tx_origin = "wpkh([01020304/84'/0'/0'])";
    let addr_origin = "wpkh([05060708/84'/0'/0'])";
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{spend}\",\"label\":\"Rent\",\"origin\":\"{tx_origin}\"}}\n\
         {{\"type\":\"addr\",\"ref\":\"{salary_addr}\",\"origin\":\"{addr_origin}\"}}\n"
    );

    let p = preview(&state, &jar, file.into_bytes(), None)
        .await
        .unwrap();
    assert_eq!(
        [
            &p["new"],
            &p["replace"],
            &p["details"],
            &p["unchanged"],
            &p["ignored"]
        ],
        [&json!(0), &json!(0), &json!(2), &json!(0), &json!(0)]
    );
    let token = p["token"].as_str().unwrap();
    assert_eq!(confirm(&state, &jar, token).await, Ok(2));

    let (code, _headers, plain) = export(&state, &jar, PASS, "jsonl").await;
    assert_eq!(code, StatusCode::OK);
    let records = labels::bip329::parse(&plain).unwrap().records;
    for (kind, reference, label, origin) in [
        (labels::LabelType::Tx, &spend, "Rent", tx_origin),
        (labels::LabelType::Addr, &salary_addr, "salary", addr_origin),
    ] {
        let record = records
            .iter()
            .find(|r| r.kind == kind && r.reference == *reference)
            .unwrap();
        assert_eq!(record.label.as_deref(), Some(label));
        assert_eq!(record.origin.as_deref(), Some(origin));
    }
    lock_session(&state).await;
}

// An origin-only line for an item with no stored row is ignored; an origin change on a stored
// label is written, and an empty row left by an earlier import is not touched.
#[tokio::test]
async fn label_import_ignores_origin_only_records_without_a_stored_item() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_origin_unknown");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let spend = data
        .outpoint_paying(&fake::address(&seg, 1, 0))
        .unwrap()
        .txid
        .to_string();
    let unlabelled = data
        .outpoint_paying(&fake::address(&seg, 0, 1))
        .unwrap()
        .txid
        .to_string();
    let old_empty = data
        .outpoint_paying(&fake::address(&seg, 0, 0))
        .unwrap()
        .txid
        .to_string();
    put_label(&state, &jar, "tx", &spend, "Rent").await.unwrap();
    let old_origin = "wpkh([09090909/84'/0'/0'])";
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    locked(&db)
        .execute(
            "INSERT INTO labels (type, ref, label, origin, spendable, wallet_id) \
             VALUES ('tx', ?1, NULL, ?2, NULL, NULL)",
            rusqlite::params![old_empty, old_origin],
        )
        .unwrap();
    let known_origin = "wpkh([01020304/84'/0'/0'])";
    let unknown_origin = "wpkh([05060708/84'/0'/0'])";
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{spend}\",\"origin\":\"{known_origin}\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{unlabelled}\",\"origin\":\"{unknown_origin}\"}}\n"
    );
    let p = preview(&state, &jar, file.into_bytes(), None)
        .await
        .unwrap();
    assert_eq!(
        [
            &p["new"],
            &p["replace"],
            &p["details"],
            &p["unchanged"],
            &p["ignored"]
        ],
        [&json!(0), &json!(0), &json!(1), &json!(0), &json!(1)],
        "origin change on a stored label is a detail; on an unstored item it is ignored"
    );
    let token = p["token"].as_str().unwrap();
    assert_eq!(
        confirm_outcome(&state, &jar, token).await,
        Ok(json!({ "imported": 1, "dropped": 0 }))
    );
    {
        let conn = locked(&db);
        let known = labels::store::get(&conn, labels::LabelType::Tx, &spend)
            .unwrap()
            .unwrap();
        assert_eq!(
            (known.label.as_deref(), known.origin.as_deref()),
            (Some("Rent"), Some(known_origin)),
            "the stored label stays and its origin is updated"
        );
        assert!(
            labels::store::get(&conn, labels::LabelType::Tx, &unlabelled)
                .unwrap()
                .is_none(),
            "nothing is stored for the origin-only item"
        );
        let old = labels::store::get(&conn, labels::LabelType::Tx, &old_empty)
            .unwrap()
            .unwrap();
        assert_eq!(
            (old.label.as_deref(), old.origin.as_deref()),
            (None, Some(old_origin)),
            "an empty row from an earlier import is untouched"
        );
    }
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// A Sparrow-shaped file: 1,000 transactions × (tx, output, input) = 3,000 lines, 50 of them
// labelled and the rest origin-only. The preview offers 50, confirm stores 50, and export holds
// 50 lines.
#[tokio::test]
async fn label_import_offers_and_stores_only_labelled_sparrow_lines() {
    use std::fmt::Write as _;
    let path = TempPath::db("labels_import_sparrow_shape");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let seg = fake::segwit_descriptor();
    let wallet_id = wallet::config::wallet_id(&seg).unwrap();
    let address = fake::address(&seg, 0, 0).to_string();
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    {
        let mut conn = locked(&db);
        let sql = conn.transaction().unwrap();
        sql.execute(
            "INSERT INTO addresses (address, wallet_id, chain, addr_index) VALUES (?1, ?2, 0, 0)",
            rusqlite::params![address, wallet_id],
        )
        .unwrap();
        for i in 0..1_000u32 {
            let txid = format!("{i:064x}");
            let parent = format!("{:064x}", 1_000 + i);
            sql.execute(
                "INSERT INTO txs (txid, height, block_time, fee, vsize, version, locktime) \
                 VALUES (?1, 100, 1600000000, 1000, 141, 2, 0)",
                rusqlite::params![txid],
            )
            .unwrap();
            sql.execute(
                "INSERT INTO outputs (txid, vout, value, address) VALUES (?1, 0, 1000, ?2)",
                rusqlite::params![txid, address],
            )
            .unwrap();
            sql.execute(
                "INSERT INTO inputs (txid, vin, prev_txid, prev_vout, value, address) \
                 VALUES (?1, 0, ?2, 0, 1000, ?3)",
                rusqlite::params![txid, parent, address],
            )
            .unwrap();
        }
        sql.commit().unwrap();
    }
    let origin = "wpkh([01020304/84'/0'/0'])";
    let mut file = String::new();
    for i in 0..1_000u32 {
        let txid = format!("{i:064x}");
        if i < 50 {
            writeln!(
                file,
                "{{\"type\":\"tx\",\"ref\":\"{txid}\",\"label\":\"Label {i}\",\"origin\":\"{origin}\"}}"
            )
            .unwrap();
        } else {
            writeln!(
                file,
                "{{\"type\":\"tx\",\"ref\":\"{txid}\",\"origin\":\"{origin}\"}}"
            )
            .unwrap();
        }
        writeln!(
            file,
            "{{\"type\":\"output\",\"ref\":\"{txid}:0\",\"origin\":\"{origin}\"}}"
        )
        .unwrap();
        writeln!(
            file,
            "{{\"type\":\"input\",\"ref\":\"{txid}:0\",\"origin\":\"{origin}\"}}"
        )
        .unwrap();
    }
    let p = preview(&state, &jar, file.into_bytes(), None)
        .await
        .unwrap();
    assert_eq!(
        [
            &p["new"],
            &p["replace"],
            &p["details"],
            &p["unchanged"],
            &p["ignored"],
            &p["shortened"]
        ],
        [
            &json!(50),
            &json!(0),
            &json!(0),
            &json!(0),
            &json!(2_950),
            &json!(0)
        ],
        "50 labels are offered and 2,950 origin-only lines are ignored"
    );
    let token = p["token"].as_str().unwrap();
    assert_eq!(
        confirm_outcome(&state, &jar, token).await,
        Ok(json!({ "imported": 50, "dropped": 0 }))
    );
    let Json(c) = server::routes::labels::counts(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({ "total": 50, "transactions": 50, "coins": 0, "addresses": 0 })
    );
    let config = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().config);
    let bytes = labels::store::export(&locked(&db), &config, None).unwrap();
    let lines = bytes
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .count();
    assert_eq!(lines, 50, "the export holds only the 50 labelled rows");
    drop(config);
    lock_session(&state).await;
}

/// `POST /api/labels/import/confirm` as the handler: the whole `{ imported, dropped }`.
async fn confirm_outcome(
    state: &Arc<AppState>,
    jar: &Creds,
    token: &str,
) -> Result<Value, StatusCode> {
    let body = serde_json::from_value(json!({ "token": token })).unwrap();
    server::routes::labels::import_confirm(State(Arc::clone(state)), jar.clone(), Ok(Json(body)))
        .await
        .map(|Json(i)| serde_json::to_value(i).unwrap())
        .map_err(|AppError(code, _)| code)
}

// A labels import previewed before a wallet is removed in Settings must not bring that
// wallet's labels back. (a) A successful config save drops the waiting import (404 at its
// confirm). (b) Even an import that survived (put back by hand here) is checked again at
// the confirm: the removed wallet's records are dropped, counted, and never written. A
// confirm while the KDF slot is busy is refused (429) and keeps the import.
#[tokio::test]
async fn an_import_confirmed_after_a_wallet_removal_never_resurrects_its_labels() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_labels_stale_import");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let data = fake::demo_chain();
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let spend = data
        .outpoint_paying(&fake::address(&seg, 1, 0))
        .unwrap()
        .txid
        .to_string();
    let tap_funding = data
        .outpoint_paying(&fake::address(&tap, 0, 2))
        .unwrap()
        .txid
        .to_string();
    let line = |kind: &str, reference: &str| {
        format!("{{\"type\":\"{kind}\",\"ref\":\"{reference}\",\"label\":\"imported\"}}\n")
    };
    let file = [
        line("tx", &spend),
        line("output", &format!("{spend}:1")),
        line("addr", &fake::address(&seg, 0, 1).to_string()),
        line("addr", &fake::address(&tap, 0, 2).to_string()),
        line("tx", &tap_funding),
    ]
    .concat()
    .into_bytes();
    let taproot_only = |pass: &str| {
        let cfg = demo_config(node.proxy());
        ConfigPayload {
            passphrase: pass.into(),
            wallets: vec![cfg.wallets[1].clone()],
            tor_proxy: cfg.tor_proxy,
            electrum_onion: cfg.electrum_onion,
            electrum_port: cfg.electrum_port,
            gap_limit: cfg.gap_limit,
            auto_lock_minutes: cfg.auto_lock_minutes,
            dust_threshold_sats: cfg.dust_threshold_sats,
            check_next_spends: cfg.check_next_spends,
            lightning: None,
            revision: None,
        }
    };
    let token_of = |p: &Value| p["token"].as_str().unwrap().to_string();

    // Busy KDF slot: 429, and the import is still there afterwards.
    let p = preview(&state, &jar, file.clone(), None).await.unwrap();
    assert_eq!(p["new"].as_u64(), Some(5), "all five are yours now");
    let held = kdf_permit(&state).ok().unwrap();
    assert_eq!(
        confirm_outcome(&state, &jar, &token_of(&p)).await,
        Err(StatusCode::TOO_MANY_REQUESTS)
    );
    drop(held);
    assert!(
        locked(&state.unlocked)
            .as_ref()
            .unwrap()
            .pending_import
            .is_some()
    );

    // (a) Removing the segwit wallet drops the waiting import.
    let wrong = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only("wrong passphrase!")),
    )
    .await;
    assert_eq!(status(wrong), StatusCode::FORBIDDEN);
    assert!(
        locked(&state.unlocked)
            .as_ref()
            .unwrap()
            .pending_import
            .is_some(),
        "a failed save keeps it"
    );
    let saved = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(PASS)),
    )
    .await;
    assert_eq!(status(saved), StatusCode::OK);
    assert_eq!(
        confirm_outcome(&state, &jar, &token_of(&p)).await,
        Err(StatusCode::NOT_FOUND)
    );
    assert_eq!(
        serde_json::to_value(
            server::routes::labels::counts(State(Arc::clone(&state)), jar.clone())
                .await
                .ok()
                .unwrap()
                .0
        )
        .unwrap()["total"],
        0
    );

    // (b) Put both wallets back, preview again, then remove segwit with the import held
    // aside (as if (a) had missed it) and put it back before the confirm.
    let both = {
        let cfg = demo_config(node.proxy());
        ConfigPayload {
            wallets: cfg.wallets.clone(),
            ..taproot_only(PASS)
        }
    };
    assert_eq!(
        status(save_config_current(State(Arc::clone(&state)), jar.clone(), Json(both)).await),
        StatusCode::OK
    );
    wait_view(&state, "segwit synced again", |v| v.phase == "live").await;
    let p = preview(&state, &jar, file, None).await.unwrap();
    assert_eq!(p["new"].as_u64(), Some(5));
    let aside = locked(&state.unlocked)
        .as_mut()
        .unwrap()
        .pending_import
        .take();
    assert_eq!(
        status(
            save_config_current(
                State(Arc::clone(&state)),
                jar.clone(),
                Json(taproot_only(PASS))
            )
            .await
        ),
        StatusCode::OK
    );
    locked(&state.unlocked).as_mut().unwrap().pending_import = aside;
    assert_eq!(
        confirm_outcome(&state, &jar, &token_of(&p)).await,
        Ok(json!({ "imported": 2, "dropped": 3 }))
    );
    let Json(c) = server::routes::labels::counts(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({ "total": 2, "transactions": 1, "coins": 0, "addresses": 1 }),
        "only taproot's labels were written"
    );
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// ---- POST /config is not cancelled with its request ----

// Over real HTTP: every state-changing label route is Origin-guarded (403) and
// session-gated (401); reads are session-gated; the body limits hold (413).
#[tokio::test]
async fn label_routes_are_guarded_and_bounded_over_http() {
    let path = TempPath::db("main_labels_http");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let session_hdr = session_headers(&state, &jar);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let head = |method: &str, path: &str, extra: &str, len: usize| {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Type: application/json\r\n\
             Content-Length: {len}\r\nConnection: close\r\n\r\n"
        )
    };
    let origin = format!("Origin: http://{host}\r\n");
    let cookie = session_hdr.clone();
    let both = format!("{origin}{cookie}");
    for route in [
        "/api/labels",
        "/api/labels/export",
        "/api/labels/import",
        "/api/labels/import/confirm",
        "/api/labels/import/cancel",
    ] {
        let r = http(addr, &head("POST", route, &cookie, 0), "\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{route} without Origin: {r}");
        let r = http(
            addr,
            &format!("{}{{}}", head("POST", route, &origin, 2)),
            "\r\n\r\n",
        )
        .await;
        assert!(
            r.starts_with("HTTP/1.1 401"),
            "{route} without a session: {r}"
        );
    }
    for route in [
        "/api/labels",
        "/api/labels/coins?q=x",
        "/api/labels/sources",
        "/api/labels/forget-preview?wallet=x",
    ] {
        let r = http(addr, &head("GET", route, "", 0), "\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 401"), "{route}: {r}");
    }
    let r = http(addr, &head("GET", "/api/labels", &cookie, 0), "}").await;
    assert!(
        r.starts_with("HTTP/1.1 200") && r.contains("\"total\":0"),
        "{r}"
    );
    let small = vec![b' '; server::routes::labels::SMALL_BODY_LIMIT + 1];
    let r = http_with_body(addr, head("POST", "/api/labels", &both, small.len()), small).await;
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    let big = vec![b' '; labels::bip329::MAX_IMPORT_BYTES + 1];
    let r = http_with_body(
        addr,
        head("POST", "/api/labels/import", &both, big.len()),
        big,
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    lock_session(&state).await;
}
