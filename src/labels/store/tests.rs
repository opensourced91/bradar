use super::*;
use crate::storage::db_key::DbKey;
use crate::storage::store::{InputRow, OutputRow, OwnedAddress, TxRecord};
use crate::testing::fake_electrum as fake;
use crate::util::TempPath;
use crate::wallet::config::Wallet;

fn id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

fn addr(d: &str, chain: usize, index: u32) -> String {
    fake::address(d, chain, index).to_string()
}

/// A pending tx the node reports, with no rows (enough for a `tx` label to be yours).
fn pending(txid: String) -> PendingTx {
    PendingTx {
        txid,
        height: 0,
        first_seen: 0,
        replaceable: false,
        vsize: 141,
        fee: None,
        inputs: Vec::new(),
        outputs: Vec::new(),
        version: 2,
        locktime: 0,
        tip: 140,
    }
}

fn config() -> Config {
    Config {
        gap_limit: 5,
        ..Config::for_tests(vec![
            Wallet {
                name: "Segwit".into(),
                descriptor: fake::segwit_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
            Wallet {
                name: "Taproot".into(),
                descriptor: fake::taproot_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
        ])
    }
}

/// A DB with: tx 1 funds segwit 0/0 (50 000) at 100; tx 2 funds taproot 0/2 at 105; tx 3
/// spends tx 1's coin, paying a foreign address and segwit change 1/0, at 130.
fn db(path: &TempPath) -> (Connection, String, String) {
    let mut conn = store::open(path, &DbKey::test()).unwrap();
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let (seg_id, tap_id) = (
        crate::wallet::config::wallet_id(&seg).unwrap(),
        crate::wallet::config::wallet_id(&tap).unwrap(),
    );
    let owned = |a: String, w: &str, chain, index| OwnedAddress {
        address: a,
        wallet_id: w.into(),
        chain,
        index,
    };
    store::record_addresses(
        &mut conn,
        &[
            owned(addr(&seg, 0, 0), &seg_id, 0, 0),
            owned(addr(&seg, 1, 0), &seg_id, 1, 0),
            owned(addr(&tap, 0, 2), &tap_id, 0, 2),
        ],
    )
    .unwrap();
    let fund = |txid: String, to: String, value, height| TxRecord {
        txid,
        height,
        block_time: fake::block_time(height as u32),
        fee: Some(100),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs: vec![OutputRow {
            vout: 0,
            value,
            address: Some(to),
        }],
        inputs: vec![InputRow {
            vin: 0,
            prev_txid: id(0xee),
            prev_vout: 0,
            spent: Some((value + 100, Some(fake::foreign_address(1).to_string()))),
            sequence: u32::MAX,
            low_r: None,
        }],
    };
    store::insert_tx_atomic(&mut conn, &fund(id(1), addr(&seg, 0, 0), 50_000, 100)).unwrap();
    store::insert_tx_atomic(&mut conn, &fund(id(2), addr(&tap, 0, 2), 1_500, 105)).unwrap();
    store::insert_tx_atomic(
        &mut conn,
        &TxRecord {
            txid: id(3),
            height: 130,
            block_time: fake::block_time(130),
            fee: Some(1_000),
            vsize: 141,
            version: 2,
            locktime: 0,
            outputs: vec![
                OutputRow {
                    vout: 0,
                    value: 30_000,
                    address: Some(fake::foreign_address(0xaa).to_string()),
                },
                OutputRow {
                    vout: 1,
                    value: 19_000,
                    address: Some(addr(&seg, 1, 0)),
                },
            ],
            inputs: vec![InputRow {
                vin: 0,
                prev_txid: id(1),
                prev_vout: 0,
                spent: Some((50_000, Some(addr(&seg, 0, 0)))),
                sequence: u32::MAX,
                low_r: None,
            }],
        },
    )
    .unwrap();
    (conn, seg_id, tap_id)
}

#[test]
fn a_new_db_has_an_empty_labels_table() {
    let path = TempPath::db("labels_v8");
    let conn = store::open(&path, &DbKey::test()).unwrap();
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 16);
    assert_eq!(counts(&conn).unwrap(), Counts::default());
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('labels')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        cols,
        ["type", "ref", "label", "origin", "spendable", "wallet_id"]
    );
}

#[test]
fn save_upserts_removes_and_keeps_spendable_rows() {
    let path = TempPath::db("labels_save");
    let (mut conn, _, _) = db(&path);
    save(&mut conn, LabelType::Tx, &id(3), "Rent", None).unwrap();
    save(&mut conn, LabelType::Tx, &id(3), "Rent split", None).unwrap();
    assert_eq!(
        get(&conn, LabelType::Tx, &id(3))
            .unwrap()
            .unwrap()
            .label
            .as_deref(),
        Some("Rent split")
    );
    save(&mut conn, LabelType::Tx, &id(3), "", None).unwrap();
    assert_eq!(
        get(&conn, LabelType::Tx, &id(3)).unwrap(),
        None,
        "removed = row gone"
    );
    // An imported output with `spendable` keeps its row when its label is removed.
    let out = format!("{}:1", id(3));
    let rec = Record {
        kind: LabelType::Output,
        reference: out.clone(),
        label: Some("Change".into()),
        origin: Some("wpkh([73c5da0a])".into()),
        spendable: Some(false),
    };
    import(&mut conn, &config(), &[], &[rec]).unwrap();
    save(&mut conn, LabelType::Output, &out, "", None).unwrap();
    let kept = get(&conn, LabelType::Output, &out).unwrap().unwrap();
    assert_eq!((kept.label, kept.spendable), (None, Some(false)));
    // A record without a label leaves the label alone.
    save(&mut conn, LabelType::Output, &out, "Mine", None).unwrap();
    let rec = Record {
        kind: LabelType::Output,
        reference: out.clone(),
        label: None,
        origin: None,
        spendable: Some(true),
    };
    import(&mut conn, &config(), &[], &[rec]).unwrap();
    let row = get(&conn, LabelType::Output, &out).unwrap().unwrap();
    assert_eq!(
        (row.label.as_deref(), row.spendable),
        (Some("Mine"), Some(true))
    );
    assert_eq!(
        counts(&conn).unwrap(),
        Counts {
            total: 1,
            transactions: 0,
            coins: 1,
            addresses: 0
        }
    );
}

#[test]
fn import_ignores_origin_only_records_with_no_stored_row() {
    let path = TempPath::db("labels_origin_only");
    let (mut conn, _, _) = db(&path);
    let origin_only = |reference: String, origin: &str| Record {
        kind: LabelType::Tx,
        reference,
        label: None,
        origin: Some(origin.to_string()),
        spendable: None,
    };
    let outcome = import(
        &mut conn,
        &config(),
        &[],
        &[origin_only(id(2), "wpkh([01020304])")],
    )
    .unwrap();
    assert_eq!(
        outcome,
        ImportOutcome {
            imported: 0,
            dropped: 0
        },
        "an origin-only record creates no row"
    );
    assert!(get(&conn, LabelType::Tx, &id(2)).unwrap().is_none());
    save(&mut conn, LabelType::Tx, &id(3), "Rent", None).unwrap();
    let outcome = import(
        &mut conn,
        &config(),
        &[],
        &[origin_only(id(3), "wpkh([05060708])")],
    )
    .unwrap();
    assert_eq!(
        outcome,
        ImportOutcome {
            imported: 1,
            dropped: 0
        }
    );
    let row = get(&conn, LabelType::Tx, &id(3)).unwrap().unwrap();
    assert_eq!(
        (row.label.as_deref(), row.origin.as_deref()),
        (Some("Rent"), Some("wpkh([05060708])")),
        "the stored label stays and its origin changes"
    );
}

// D47: only the indexes `addresses` doesn't list are derived, and the answer is the
// one deriving every index gave: used addresses, unused ones below the last used (taproot
// 0/0 and 0/1 here: Receive may hand them out) and the gap window are yours, with their
// wallet; the first index past the window isn't.
#[test]
fn address_ownership_covers_used_holes_and_the_window_and_stops_after_it() {
    let path = TempPath::db("labels_window");
    let (conn, seg_id, tap_id) = db(&path);
    let cfg = config();
    let own = Ownership::new(&conn, &cfg, &[], true).unwrap();
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let gap = cfg.gap_limit; // 5
    // (descriptor, wallet, chain, last index that is yours): used + gap, or gap - 1 if none.
    let chains = [
        (&seg, &seg_id, 0, gap),     // 0/0 used
        (&seg, &seg_id, 1, gap),     // 1/0 used
        (&tap, &tap_id, 0, 2 + gap), // 0/2 used; 0/0 and 0/1 unused
        (&tap, &tap_id, 1, gap - 1), // none used
    ];
    for (descriptor, wallet, chain, last) in chains {
        for index in 0..=last {
            assert_eq!(
                own.tie(&conn, LabelType::Addr, &addr(descriptor, chain, index))
                    .unwrap(),
                Some(Some(wallet.clone())),
                "{chain}/{index} of {wallet}"
            );
        }
        let beyond = addr(descriptor, chain, last + 1);
        assert_eq!(own.tie(&conn, LabelType::Addr, &beyond).unwrap(), None);
    }
}

#[test]
fn tie_accepts_only_what_is_yours() {
    let path = TempPath::db("labels_tie");
    let (conn, seg_id, _) = db(&path);
    let cfg = config();
    let seg = fake::segwit_descriptor();
    let own = Ownership::new(&conn, &cfg, &[], true).unwrap();
    let tie = |k, r: &str| own.tie(&conn, k, r).unwrap();
    assert_eq!(tie(LabelType::Tx, &id(3)), Some(None));
    assert_eq!(tie(LabelType::Tx, &id(4)), None);
    assert_eq!(
        tie(LabelType::Output, &format!("{}:1", id(3))),
        Some(None),
        "your change"
    );
    assert_eq!(
        tie(LabelType::Output, &format!("{}:0", id(3))),
        None,
        "the payee's"
    );
    assert_eq!(
        tie(LabelType::Input, &format!("{}:0", id(3))),
        Some(None),
        "spends yours"
    );
    assert_eq!(
        tie(LabelType::Input, &format!("{}:0", id(1))),
        None,
        "spends a stranger's"
    );
    assert_eq!(
        tie(LabelType::Addr, &addr(&seg, 0, 0)),
        Some(Some(seg_id.clone()))
    );
    // Not used yet but inside the gap window (last used 0/0, gap 5 → up to 0/5): yours.
    assert_eq!(
        tie(LabelType::Addr, &addr(&seg, 0, 5)),
        Some(Some(seg_id.clone()))
    );
    assert_eq!(
        tie(LabelType::Addr, &addr(&seg, 0, 6)),
        None,
        "past the gap window"
    );
    assert_eq!(
        tie(LabelType::Addr, &fake::foreign_address(0xaa).to_string()),
        None
    );
    assert_eq!(tie(LabelType::Xpub, fake::TEST_XPUB), Some(None));
    assert_eq!(
        tie(LabelType::Pubkey, &"02".repeat(33)),
        None,
        "can't be checked"
    );
}

#[test]
fn labels_survive_a_rescan() {
    let path = TempPath::db("labels_rescan");
    let (mut conn, _, _) = db(&path);
    save(&mut conn, LabelType::Tx, &id(3), "Rent", None).unwrap();
    store::clear_statuses(&conn).unwrap(); // what "Rescan from scratch" does to the store
    store::apply_changes(
        &mut conn,
        &store::Changes {
            deletes: vec![id(3)], // a reorg drops the tx for a while…
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        index(&conn).unwrap().tx.get(&id(3)).map(String::as_str),
        Some("Rent")
    );
}

#[test]
fn forgetting_a_wallet_purges_only_labels_no_remaining_wallet_is_tied_to() {
    let path = TempPath::db("labels_forget");
    let (mut conn, seg_id, tap_id) = db(&path);
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    save(&mut conn, LabelType::Tx, &id(1), "Segwit funding", None).unwrap();
    save(&mut conn, LabelType::Tx, &id(2), "Taproot funding", None).unwrap();
    save(
        &mut conn,
        LabelType::Output,
        &format!("{}:1", id(3)),
        "Seg change",
        None,
    )
    .unwrap();
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&seg, 0, 0),
        "Seg addr",
        Some(&seg_id),
    )
    .unwrap();
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&seg, 0, 9),
        "Seg unused",
        Some(&seg_id),
    )
    .unwrap();
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&tap, 0, 2),
        "Tap addr",
        Some(&tap_id),
    )
    .unwrap();
    let rec = |kind, reference: String| Record {
        kind,
        reference,
        label: Some("x".into()),
        origin: None,
        spendable: None,
    };
    import(
        &mut conn,
        &config(),
        &[pending(id(7))],
        &[
            rec(LabelType::Input, format!("{}:0", id(3))),
            rec(LabelType::Xpub, fake::TEST_XPUB.into()),
            rec(LabelType::Tx, id(7)), // a pending tx not stored yet: no wallet removal touches it
        ],
    )
    .unwrap();
    // Removing the segwit wallet: its txs, coins, addresses go; the xpub stays (taproot
    // uses it too). A dry run first says the same without changing anything.
    let keep: HashSet<String> = [fake::TEST_XPUB.to_string()].into();
    let ids = [seg_id.clone()];
    let would = store::forget_preview(&mut conn, &ids, &keep).unwrap();
    assert_eq!((would.txs, would.labels), (2, 5));
    assert_eq!(
        counts(&conn).unwrap().total,
        9,
        "the preview changed nothing"
    );
    let done = store::forget_wallets(&mut conn, &ids, &keep).unwrap();
    assert_eq!(done, would);
    let left: Vec<(String, String)> = all(&conn)
        .unwrap()
        .into_iter()
        .map(|r| (r.kind.as_str().to_string(), r.label.unwrap()))
        .collect();
    let left: Vec<(&str, &str)> = left.iter().map(|(k, l)| (k.as_str(), l.as_str())).collect();
    assert_eq!(
        left,
        [
            ("addr", "Tap addr"),
            ("tx", "Taproot funding"),
            ("tx", "x"),
            ("xpub", "x")
        ]
    );
    // Then the taproot wallet, with no key kept: everything tied to it goes.
    store::forget_wallets(&mut conn, &[tap_id], &HashSet::new()).unwrap();
    let left: Vec<String> = all(&conn)
        .unwrap()
        .into_iter()
        .map(|r| r.reference)
        .collect();
    assert_eq!(left, [id(7)], "only the pending tx's label is left");
}

// The removal's outpoint-label range (`txid:` inclusive to `txid;` exclusive) matches the
// same rows as the old 65-character prefix test, over odd refs and all label types.
#[test]
fn outpoint_label_purge_range_matches_the_prefix_over_unusual_refs() {
    let path = TempPath::db("labels_purge_range");
    let conn = store::open(&path, &DbKey::test()).unwrap();
    let old = "(type = 'tx' AND ref = ?1) OR \
        (type IN ('output', 'input') AND substr(ref, 1, 65) = ?1 || ':')";
    let ids = [id(1), id(2), "f".repeat(64), "0".repeat(64)];
    let tails = [
        "",
        ":",
        ":0",
        ":1",
        ":4294967295",
        ":0:0",
        ";",
        ";0",
        "/0",
        "9:0",
        ":é",
        ":\u{10FFFF}",
        " :0",
        ":;",
    ];
    for kind in ["tx", "output", "input", "addr", "xpub"] {
        for txid in &ids {
            for tail in tails {
                for reference in [
                    format!("{txid}{tail}"),
                    format!("{}{tail}", txid.to_uppercase()),
                    format!("{}{tail}", &txid[..63]),
                ] {
                    conn.execute(
                        "INSERT OR IGNORE INTO labels (type, ref, label) VALUES (?1, ?2, 'x')",
                        params![kind, reference],
                    )
                    .unwrap();
                }
            }
        }
    }
    let matches = |condition: &str, txid: &str| -> Vec<i64> {
        conn.prepare(&format!(
            "SELECT rowid FROM labels WHERE {condition} ORDER BY rowid"
        ))
        .unwrap()
        .query_map([txid], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let mut hits = 0;
    for txid in &ids {
        let before = matches(old, txid);
        let now = matches(TX_AND_OUTPOINT_LABELS, txid);
        assert_eq!(now, before, "{txid}");
        hits += now.len();
    }
    assert!(hits > 0, "the grid must match some labels");
}

// The purge of a removed tx's labels searches the `(type, ref)` primary key over the
// `txid:`..`txid;` range instead of reading every `output`/`input` row for every removed tx.
#[test]
fn outpoint_label_purge_searches_the_label_key_range() {
    let path = TempPath::db("labels_purge_plan");
    let conn = store::open(&path, &DbKey::test()).unwrap();
    let sql = format!("DELETE FROM labels WHERE {TX_AND_OUTPOINT_LABELS}");
    let steps: Vec<String> = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map(["x"], |r| r.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let plan = steps.join(" | ");
    assert!(
        plan.contains(
            "SEARCH labels USING COVERING INDEX sqlite_autoindex_labels_1 \
             (type=? AND ref>? AND ref<?)"
        ),
        "the purge should search the label key range: {plan}"
    );
    assert!(!plan.contains("SCAN labels"), "{plan}");
}

// An import previewed while a wallet was configured, confirmed after that wallet was
// removed, must not bring its labels back — the purge already ran, so nothing would ever
// remove them. The confirm re-checks ownership against the DB and config of the moment.
#[test]
fn import_rechecks_ownership_and_drops_a_removed_wallets_records() {
    let path = TempPath::db("labels_import_recheck");
    let (mut conn, seg_id, tap_id) = db(&path);
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let rec = |kind, reference: String| Record {
        kind,
        reference,
        label: Some("from the file".into()),
        origin: None,
        spendable: None,
    };
    let records = [
        rec(LabelType::Addr, addr(&seg, 0, 0)),         // segwit, used
        rec(LabelType::Addr, addr(&seg, 0, 3)),         // segwit, derivable only
        rec(LabelType::Tx, id(3)),                      // segwit's spend
        rec(LabelType::Output, format!("{}:1", id(3))), // segwit's change
        rec(LabelType::Addr, addr(&tap, 0, 2)),         // taproot
        rec(LabelType::Tx, id(2)),                      // taproot's funding
    ];
    // The preview's view: all six are yours.
    let before = Ownership::new(&conn, &config(), &[], true).unwrap();
    for r in &records {
        assert!(before.tie(&conn, r.kind, &r.reference).unwrap().is_some());
    }
    // Then the segwit wallet is removed in Settings (history and labels purged)…
    let keep: HashSet<String> = [fake::TEST_XPUB.to_string()].into();
    store::forget_wallets(&mut conn, std::slice::from_ref(&seg_id), &keep).unwrap();
    let mut taproot_only = config();
    taproot_only.wallets.retain(|w| w.id().unwrap() == tap_id);
    // …and the old preview is confirmed: only taproot's two records are written.
    let outcome = import(&mut conn, &taproot_only, &[], &records).unwrap();
    assert_eq!(
        outcome,
        ImportOutcome {
            imported: 2,
            dropped: 4
        }
    );
    let mut written: Vec<(String, String)> = all(&conn)
        .unwrap()
        .into_iter()
        .map(|r| (r.kind.as_str().to_string(), r.reference))
        .collect();
    written.sort();
    assert_eq!(
        written,
        [
            ("addr".to_string(), addr(&tap, 0, 2)),
            ("tx".to_string(), id(2))
        ]
    );
    let tap_label = get(&conn, LabelType::Addr, &addr(&tap, 0, 2))
        .unwrap()
        .unwrap();
    assert_eq!(
        tap_label.wallet_id.as_deref(),
        Some(tap_id.as_str()),
        "the owner found at confirm time"
    );
}

#[test]
fn export_writes_bip329_with_the_fields_we_know() {
    let path = TempPath::db("labels_export");
    let (mut conn, seg_id, _) = db(&path);
    let seg = fake::segwit_descriptor();
    save(&mut conn, LabelType::Tx, &id(3), "Rent \"split\"", None).unwrap();
    save(
        &mut conn,
        LabelType::Output,
        &format!("{}:1", id(3)),
        "Change",
        None,
    )
    .unwrap();
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&seg, 0, 0),
        "Salary",
        Some(&seg_id),
    )
    .unwrap();
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&seg, 0, 4),
        "Unused yet",
        Some(&seg_id),
    )
    .unwrap();
    let rec = |kind, reference: String, origin: Option<&str>| Record {
        kind,
        reference,
        label: Some("kept".into()),
        origin: origin.map(str::to_string),
        spendable: None,
    };
    import(
        &mut conn,
        &config(),
        &[],
        &[
            rec(
                LabelType::Input,
                format!("{}:0", id(3)),
                Some("wpkh([deadbeef/84'/0'/1'])"),
            ),
            rec(LabelType::Xpub, fake::TEST_XPUB.into(), None),
        ],
    )
    .unwrap();
    let bytes = export(&conn, &config(), Some(140)).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 6);
    let find = |t: &str, r: &str| {
        lines
            .iter()
            .find(|v| v["type"] == t && v["ref"] == r)
            .unwrap()
    };
    let fp = "wpkh([";
    let tx = find("tx", &id(3));
    assert_eq!(tx["label"], "Rent \"split\"");
    assert_eq!(
        (
            tx["height"].as_u64(),
            tx["fee"].as_i64(),
            tx["value"].as_i64()
        ),
        (Some(130), Some(1_000), Some(-31_000))
    );
    assert_eq!(
        tx["time"],
        bip329::iso_time(i64::from(fake::block_time(130)))
    );
    assert!(
        tx["origin"].as_str().unwrap().starts_with(fp)
            && !tx["origin"].as_str().unwrap().contains("xpub")
    );
    let coin = find("output", &format!("{}:1", id(3)));
    assert_eq!(
        (coin["value"].as_i64(), coin["keypath"].as_str()),
        (Some(19_000), Some("/1/0"))
    );
    let a = find("addr", &addr(&seg, 0, 0));
    assert_eq!(
        (a["keypath"].as_str(), a["heights"].clone()),
        (Some("/0/0"), serde_json::json!([100, 130]))
    );
    let unused = find("addr", &addr(&seg, 0, 4));
    assert_eq!(
        (unused["keypath"].as_str(), unused["heights"].clone()),
        (Some("/0/4"), serde_json::json!([]))
    );
    let input = find("input", &format!("{}:0", id(3)));
    assert_eq!(
        input["origin"], "wpkh([deadbeef/84'/0'/1'])",
        "an imported origin is kept"
    );
    assert_eq!(input["value"].as_i64(), Some(50_000));
    assert_eq!(find("xpub", fake::TEST_XPUB)["label"], "kept");
    // Without a tip (not live), no height: BIP329 wants it only once settled.
    let offline = export(&conn, &config(), None).unwrap();
    assert!(
        !std::str::from_utf8(&offline)
            .unwrap()
            .contains("\"height\"")
    );
    // And it parses back as the same records.
    let back = bip329::parse(&bytes).unwrap();
    assert_eq!((back.records.len(), back.ignored), (6, 0));
}

/// Export index 7 of each descriptor form: `keypath` is the descriptor's own path steps, not
/// the chain number; a multisig whose keys take different steps or has a key without a
/// wildcard writes no `keypath`.
#[test]
fn export_keypath_follows_each_descriptors_own_steps() {
    use bitcoin::secp256k1::Secp256k1;
    use miniscript::{Descriptor, DescriptorPublicKey};
    use std::str::FromStr;
    let secp = Secp256k1::new();
    let cases = [
        ("<0;1>/*", 1, Some("/1/7")),
        ("<2;3>/*", 1, Some("/3/7")),
        ("1/*", 0, Some("/1/7")),
        ("*", 0, Some("/7")),
        ("5/<0;1>/*", 1, Some("/5/1/7")),
    ];
    for (i, (suffix, chain, want)) in cases.into_iter().enumerate() {
        let descriptor = format!("wpkh({}/{suffix})", fake::TEST_XPUB);
        let parsed = Descriptor::<DescriptorPublicKey>::from_str(&descriptor).unwrap();
        let singles = parsed.into_single_descriptors().unwrap();
        let single = &singles[chain as usize];
        let address = crate::wallet::derivation::descriptor_address(single, &secp, 7)
            .unwrap()
            .to_string();
        let wallet = Wallet {
            name: "W".into(),
            descriptor: descriptor.clone(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        };
        let cfg = Config {
            gap_limit: 0,
            ..Config::for_tests(vec![wallet])
        };
        let id = crate::wallet::config::wallet_id(&descriptor).unwrap();
        let path = TempPath::db(&format!("labels_keypath_{i}"));
        let mut conn = store::open(&path, &DbKey::test()).unwrap();
        store::record_addresses(
            &mut conn,
            &[OwnedAddress {
                address: address.clone(),
                wallet_id: id.clone(),
                chain,
                index: 7,
            }],
        )
        .unwrap();
        save(&mut conn, LabelType::Addr, &address, "Seven", Some(&id)).unwrap();
        let bytes = export(&conn, &cfg, Some(1_000)).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            v.get("keypath").and_then(serde_json::Value::as_str),
            want,
            "{descriptor}"
        );
    }

    for (i, (desc, why)) in [
        (
            format!(
                "wsh(sortedmulti(1,{}/0/*,{}/1/*))",
                fake::TEST_XPUB,
                fake::TEST_XPUB
            ),
            "different steps",
        ),
        (
            format!(
                "wsh(sortedmulti(1,{}/0/*,{}/0))",
                fake::TEST_XPUB,
                fake::TEST_XPUB
            ),
            "a key without a wildcard",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let parsed = Descriptor::<DescriptorPublicKey>::from_str(&desc).unwrap();
        let singles = parsed.into_single_descriptors().unwrap();
        let address = crate::wallet::derivation::descriptor_address(&singles[0], &secp, 7)
            .unwrap()
            .to_string();
        let wallet = Wallet {
            name: "M".into(),
            descriptor: desc.clone(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        };
        let cfg = Config {
            gap_limit: 0,
            ..Config::for_tests(vec![wallet])
        };
        let id = crate::wallet::config::wallet_id(&desc).unwrap();
        let path = TempPath::db(&format!("labels_keypath_multisig_{i}"));
        let mut conn = store::open(&path, &DbKey::test()).unwrap();
        store::record_addresses(
            &mut conn,
            &[OwnedAddress {
                address: address.clone(),
                wallet_id: id.clone(),
                chain: 0,
                index: 7,
            }],
        )
        .unwrap();
        save(&mut conn, LabelType::Addr, &address, "M", Some(&id)).unwrap();
        let bytes = export(&conn, &cfg, Some(1_000)).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("keypath").is_none(), "{why}: no keypath ({desc})");
    }
}

/// An `addr` record's `heights` holds only settled heights (as `settled_height`), and the field
/// is absent when the tip is unknown (an empty list means "unused for confirmed transactions").
#[test]
fn export_omits_unsettled_heights_and_unknown_tip() {
    let path = TempPath::db("labels_heights");
    let seg = fake::segwit_descriptor();
    let (mut conn, seg_id, _) = db(&path);
    save(
        &mut conn,
        LabelType::Addr,
        &addr(&seg, 0, 0),
        "Salary",
        Some(&seg_id),
    )
    .unwrap();
    let record = |tip| {
        let bytes = export(&conn, &config(), tip).unwrap();
        let line = std::str::from_utf8(&bytes).unwrap().lines().next().unwrap();
        serde_json::from_str::<serde_json::Value>(line).unwrap()
    };
    // Tip at the block of tx 3 (height 130): height 100 is settled, 130 is not (needs 135).
    assert_eq!(
        record(Some(130))["heights"],
        serde_json::json!([100]),
        "only settled heights"
    );
    assert!(
        record(None).get("heights").is_none(),
        "no tip: no heights field at all"
    );
    assert_eq!(
        record(Some(100))["heights"],
        serde_json::json!([]),
        "known tip, none settled: empty list"
    );
    assert_eq!(
        record(Some(135))["heights"],
        serde_json::json!([100, 130]),
        "six confirmations: both settled"
    );
}

// Naming a frozen coin keeps it frozen: a save or an import without `spendable` leaves it.
#[test]
fn a_new_label_keeps_a_coins_frozen_mark() {
    let path = TempPath::db("labels_frozen");
    let (mut conn, _, _) = db(&path);
    let coin = format!("{}:1", id(3));
    let frozen = Record {
        kind: LabelType::Output,
        reference: coin.clone(),
        label: Some("old".into()),
        origin: None,
        spendable: Some(false),
    };
    import(&mut conn, &config(), &[], &[frozen]).unwrap();
    save(&mut conn, LabelType::Output, &coin, "new", None).unwrap();
    let row = all(&conn).unwrap().remove(0);
    assert_eq!(
        (row.label.as_deref(), row.spendable),
        (Some("new"), Some(false))
    );
}
