use super::*;
use crate::storage::db_key::DbKey;
use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
use crate::util::TempPath;

/// A distinct, valid txid per `n`: its two hex digits repeated 32 times.
fn id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

fn known() -> Vec<String> {
    vec!["A".into(), "B".into()]
}

// ---- validation (every 400 case of the list; the txid's) ----

#[test]
fn list_query_defaults_and_accepts_good_input() {
    let q = parse_list_query(None, None, None, None, &known()).unwrap();
    assert_eq!(
        q,
        ListQuery {
            wallet: None,
            tx_type: None,
            before: None,
            limit: DEFAULT_LIMIT
        }
    );
    let cursor = format!("812345:{}", id(7));
    let q = parse_list_query(Some("B"), None, Some(&cursor), Some("200"), &known()).unwrap();
    assert_eq!(q.wallet.as_deref(), Some("B"));
    assert_eq!(q.limit, 200);
    let c = q.before.unwrap();
    assert_eq!((c.height, c.txid.as_str()), (812_345, id(7).as_str()));
    assert_eq!(c.to_string(), cursor); // round-trips
}

#[test]
fn list_query_rejects_an_unknown_wallet() {
    for bad in ["C", "", "a"] {
        assert!(
            parse_list_query(Some(bad), None, None, None, &known()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn list_query_rejects_a_limit_outside_1_to_200() {
    for bad in [
        "0",
        "201",
        "-1",
        "+5",
        " 5",
        "5 ",
        "",
        "abc",
        "1.5",
        "99999999999",
    ] {
        assert!(
            parse_list_query(None, None, None, Some(bad), &known()).is_err(),
            "{bad:?}"
        );
    }
    assert_eq!(
        parse_list_query(None, None, None, Some("1"), &known())
            .unwrap()
            .limit,
        1
    );
}

#[test]
fn list_query_rejects_a_malformed_cursor() {
    let txid = id(0xab); // has hex letters, so uppercasing changes it
    for bad in [
        String::new(),
        txid.clone(),                         // no height
        format!(":{txid}"),                   // empty height
        "12:".to_string(),                    // no txid
        format!("-1:{txid}"),                 // negative
        format!("+1:{txid}"),                 // sign
        format!(" 1:{txid}"),                 // space
        format!("4294967296:{txid}"),         // past u32
        format!("1:{}", txid.to_uppercase()), // not lowercase
        format!("1:{}", &txid[1..]),          // 63 hex
        format!("1:{txid}:2"),                // trailing junk
    ] {
        assert!(
            parse_list_query(None, None, Some(&bad), None, &known()).is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn txid_must_be_64_lowercase_hex() {
    assert!(parse_txid(&id(1)).is_ok());
    for bad in ["", "abc", "../../etc", &id(0xab).to_uppercase()] {
        assert!(parse_txid(bad).is_err(), "{bad}");
    }
}

// ---- queries over a real (temp) DB ----

struct Db {
    conn: Connection,
    _path: TempPath, // dropped after `conn` (declared after it): the file goes last
}

fn db(tag: &str) -> Db {
    let path = TempPath::db(&format!("transactions_{tag}"));
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let own = |address: &str, wallet_id: &str, chain| OwnedAddress {
        address: address.into(),
        wallet_id: wallet_id.into(),
        chain,
        index: 0,
    };
    store::record_addresses(
        &mut conn,
        &[
            own("a_recv", "A", 0),
            own("a_chg", "A", 1),
            own("b_recv", "B", 0),
        ],
    )
    .unwrap();
    Db { conn, _path: path }
}

fn out(vout: i64, value: i64, address: &str) -> OutputRow {
    OutputRow {
        vout,
        value,
        address: Some(address.into()),
    }
}

fn spend(vin: i64, prev: &str, prev_vout: i64, value: i64, address: &str) -> InputRow {
    InputRow {
        vin,
        prev_txid: prev.into(),
        prev_vout,
        spent: Some((value, Some(address.into()))),
        sequence: u32::MAX,
        low_r: None,
    }
}

/// Every tx `put` stores has this vsize.
const VSIZE: i64 = 141;

/// Store a tx at `height` (fee 1 000 unless it has no inputs; vsize [`VSIZE`]).
fn put(db: &mut Db, txid: &str, height: i64, inputs: Vec<InputRow>, outputs: Vec<OutputRow>) {
    let fee = (!inputs.is_empty()).then_some(1_000);
    store::insert_tx_atomic(
        &mut db.conn,
        &TxRecord {
            txid: txid.into(),
            height,
            block_time: 1_600_000_000 + u32::try_from(height).unwrap(),
            fee,
            vsize: VSIZE,
            version: 2,
            locktime: 0,
            outputs,
            inputs,
        },
    )
    .unwrap();
}

fn all(db: &Db, wallet: Option<&str>, limit: u32) -> Vec<TxSummary> {
    all_of(db, wallet, None, limit)
}

/// Every page of the list under a wallet and a type filter, concatenated.
fn all_of(
    db: &Db,
    wallet: Option<&str>,
    tx_type: Option<TypeFilter>,
    limit: u32,
) -> Vec<TxSummary> {
    let mut items = Vec::new();
    let mut before = None;
    loop {
        let q = ListQuery {
            wallet: wallet.map(str::to_string),
            tx_type,
            before: before.take(),
            limit,
        };
        let page = list(&db.conn, &known(), &q, &LabelIndex::default(), None).unwrap();
        assert!(page.items.len() <= limit as usize);
        items.extend(page.items);
        match page.next_cursor {
            Some(c) => before = Some(Cursor::parse(&c).unwrap()),
            None => return items,
        }
    }
}

// Several txs share a height: every page size walks the same order, with no duplicate and
// no skip; the last page says so (no cursor).
#[test]
fn pagination_is_stable_across_pages_and_equal_heights() {
    let mut db = db("pages");
    let mut expected = Vec::new();
    for (n, height) in [
        (1, 100),
        (2, 105),
        (3, 105),
        (4, 105),
        (5, 110),
        (6, 90),
        (7, 105),
    ] {
        let txid = id(n);
        put(
            &mut db,
            &txid,
            height,
            vec![],
            vec![out(0, 1_000, "a_recv")],
        );
        expected.push((height as u32, txid));
    }
    put(&mut db, &id(8), 120, vec![], vec![out(0, 5, "stranger")]); // touches nobody
    expected.sort_by(|x, y| y.cmp(x)); // height DESC, then txid DESC
    let full: Vec<(u32, String)> = all(&db, None, 200)
        .into_iter()
        .map(|t| (t.height, t.txid))
        .collect();
    assert_eq!(full, expected);
    for limit in 1..=8 {
        let paged: Vec<(u32, String)> = all(&db, None, limit)
            .into_iter()
            .map(|t| (t.height, t.txid))
            .collect();
        assert_eq!(paged, expected, "limit {limit}");
    }
    let exact = list(
        &db.conn,
        &known(),
        &ListQuery {
            wallet: None,
            tx_type: None,
            before: None,
            limit: 7,
        },
        &LabelIndex::default(),
        None,
    )
    .unwrap();
    assert_eq!((exact.items.len(), exact.next_cursor), (7, None)); // no empty extra page
}

#[test]
fn the_type_filter_accepts_exactly_three_words() {
    for (text, f) in [
        ("received", TypeFilter::Received),
        ("sent", TypeFilter::Sent),
        ("internal", TypeFilter::Internal),
    ] {
        let q = parse_list_query(None, Some(text), None, None, &known()).unwrap();
        assert_eq!(q.tx_type, Some(f));
    }
    for bad in [
        "",
        "all",
        "Received",
        "SENT",
        "sent ",
        " sent",
        "to_yourself",
        "between_wallets",
        "internal,sent",
        "%73ent",
    ] {
        assert!(
            parse_list_query(None, Some(bad), None, None, &known()).is_err(),
            "{bad:?}"
        );
    }
    assert!(TypeFilter::Internal.matches(TxType::ToYourself));
    assert!(TypeFilter::Internal.matches(TxType::BetweenWallets));
    assert!(!TypeFilter::Internal.matches(TxType::Sent));
    assert!(!TypeFilter::Received.matches(TxType::Sent));
}

/// A distinct, valid txid for any `n` (64 hex digits).
fn big_id(n: u32) -> String {
    format!("{n:064x}")
}

// A filtered page reads past non-matching rows — across several internal batches — and its
// cursor still walks every match exactly once, for every page size.
#[test]
fn a_type_filtered_list_pages_over_sparse_matches() {
    let mut db = db("typed_pages");
    let mut sent = Vec::new();
    let mut received = Vec::new();
    for n in 1..=230u32 {
        let funding = big_id(n);
        put(
            &mut db,
            &funding,
            i64::from(n),
            vec![],
            vec![out(0, 10_000, "a_recv")],
        );
        received.push(funding.clone());
        if n % 45 == 0 {
            let spend_id = big_id(10_000 + n);
            put(
                &mut db,
                &spend_id,
                i64::from(n),
                vec![spend(0, &funding, 0, 10_000, "a_recv")],
                vec![out(0, 9_000, "payee")],
            );
            sent.push((n, spend_id));
        }
    }
    // Newest first: (height DESC, txid DESC).
    let mut expected_sent = sent.clone();
    expected_sent.sort_by(|x, y| y.cmp(x));
    let expected_sent: Vec<String> = expected_sent.into_iter().map(|(_, t)| t).collect();
    received.reverse();
    for limit in [1, 2, 3, 5, 50, 200] {
        let got: Vec<String> = all_of(&db, None, Some(TypeFilter::Sent), limit)
            .into_iter()
            .map(|t| t.txid)
            .collect();
        assert_eq!(got, expected_sent, "sent, limit {limit}");
    }
    for limit in [7, 99, 100, 101, 200] {
        let got: Vec<String> = all_of(&db, None, Some(TypeFilter::Received), limit)
            .into_iter()
            .map(|t| t.txid)
            .collect();
        assert_eq!(got.len(), 230, "received, limit {limit}");
        assert_eq!(got, received, "received, limit {limit}");
    }
    assert!(all_of(&db, None, Some(TypeFilter::Internal), 10).is_empty());
    // An exact fit: 5 matches, limit 5 → one page, no cursor (no empty extra page).
    let q = ListQuery {
        wallet: None,
        tx_type: Some(TypeFilter::Sent),
        before: None,
        limit: 5,
    };
    let page = list(&db.conn, &known(), &q, &LabelIndex::default(), None).unwrap();
    assert_eq!((page.items.len(), page.next_cursor), (5, None));
}

// A tx stored between two page loads (newer than the cursor) doesn't shift the next page.
#[test]
fn a_new_tx_between_pages_does_not_duplicate_or_skip() {
    let mut db = db("insert_between");
    for n in 1..=4 {
        put(
            &mut db,
            &id(n),
            100 + i64::from(n),
            vec![],
            vec![out(0, 1, "a_recv")],
        );
    }
    let q = |before| ListQuery {
        wallet: None,
        tx_type: None,
        before,
        limit: 2,
    };
    let first = list(&db.conn, &known(), &q(None), &LabelIndex::default(), None).unwrap();
    put(&mut db, &id(9), 200, vec![], vec![out(0, 1, "a_recv")]); // a sync lands
    let cursor = Cursor::parse(&first.next_cursor.unwrap()).unwrap();
    let second = list(
        &db.conn,
        &known(),
        &q(Some(cursor)),
        &LabelIndex::default(),
        None,
    )
    .unwrap();
    let txids: Vec<String> = first
        .items
        .into_iter()
        .chain(second.items)
        .map(|t| t.txid)
        .collect();
    assert_eq!(txids, vec![id(4), id(3), id(2), id(1)]);
}

// The page is chosen on the (height, txid) index, walked newest first — no full sort of
// the history per page (bounded cost).
#[test]
fn the_page_query_walks_the_height_txid_index() {
    let db = db("plan");
    let plan: Vec<String> = db
        .conn
        .prepare(&format!("EXPLAIN QUERY PLAN {PAGE_SQL}"))
        .unwrap()
        .query_map(params![i64::MAX, "", None::<String>, 51], |r| r.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let plan = plan.join(" | ");
    assert!(plan.contains("idx_txs_height_txid"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}"); // no sort step
}

// D47: a label search that matched nothing answers an empty page without reading the
// history — shown on a connection with no tables at all, where any read would fail. With a
// match, the same call reads (and here fails), so the shortcut is only for the empty set.
#[test]
fn a_search_matching_nothing_reads_nothing() {
    let bare = Connection::open_in_memory().unwrap();
    let q = ListQuery {
        wallet: None,
        tx_type: Some(TypeFilter::Received),
        before: None,
        limit: 50,
    };
    let none = HashSet::new();
    let page = list(&bare, &known(), &q, &LabelIndex::default(), Some(&none)).unwrap();
    assert!(page.items.is_empty() && page.next_cursor.is_none());
    let one = HashSet::from([id(1)]);
    assert!(list(&bare, &known(), &q, &LabelIndex::default(), Some(&one)).is_err());
}

// The scenario of D25 in one DB: a coinbase to A, a payment from A with change to B,
// A → B, a consolidation within A, and a payjoin. Types never follow the filter; the
// amount does; a wallet filter lists only txs touching it.
#[test]
fn list_classifies_each_tx_and_filters_by_wallet() {
    let mut db = db("classify");
    let (coinbase, sent, between, consolidate, payjoin) = (id(1), id(2), id(3), id(4), id(5));
    put(
        &mut db,
        &coinbase,
        100,
        vec![],
        vec![out(0, 50_000, "a_recv")],
    );
    put(
        &mut db,
        &sent,
        101,
        vec![spend(0, &coinbase, 0, 50_000, "a_recv")],
        vec![out(0, 30_000, "payee"), out(1, 19_000, "b_recv")],
    );
    put(
        &mut db,
        &between,
        102,
        vec![spend(0, &sent, 1, 19_000, "b_recv")],
        vec![out(0, 18_000, "a_chg")],
    );
    put(
        &mut db,
        &consolidate,
        103,
        vec![spend(0, &between, 0, 18_000, "a_chg")],
        vec![out(0, 17_000, "a_recv")],
    );
    put(
        &mut db,
        &payjoin,
        104,
        vec![
            spend(0, &consolidate, 0, 17_000, "a_recv"),
            spend(1, &id(99), 0, 40_000, "sender"),
        ],
        vec![out(0, 27_000, "a_recv"), out(1, 29_000, "sender_change")],
    );

    /// (txid, type, net, fee, fee_shared, wallets) of one listed tx.
    type Row = (String, TxType, i64, Option<i64>, bool, Vec<String>);
    let rows = |wallet| -> Vec<Row> {
        all(&db, wallet, 50)
            .into_iter()
            .map(|t| (t.txid, t.tx_type, t.net, t.fee, t.fee_shared, t.wallets))
            .collect()
    };
    let w = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        rows(None),
        vec![
            (
                payjoin.clone(),
                TxType::Received,
                10_000,
                Some(1_000),
                true,
                w(&["A"])
            ),
            (
                consolidate.clone(),
                TxType::ToYourself,
                -1_000,
                Some(1_000),
                false,
                w(&["A"])
            ),
            (
                between.clone(),
                TxType::BetweenWallets,
                -1_000,
                Some(1_000),
                false,
                w(&["A", "B"])
            ),
            (
                sent.clone(),
                TxType::Sent,
                -31_000,
                Some(1_000),
                false,
                w(&["A", "B"])
            ),
            (
                coinbase.clone(),
                TxType::Received,
                50_000,
                None,
                false,
                w(&["A"])
            ),
        ]
    );
    // The type filter (D32), alone and with a wallet filter; Internal = to yourself +
    // between wallets.
    let typed = |wallet, f| -> Vec<String> {
        all_of(&db, wallet, Some(f), 1)
            .into_iter()
            .map(|t| t.txid)
            .collect()
    };
    assert_eq!(
        typed(None, TypeFilter::Received),
        vec![payjoin.clone(), coinbase.clone()]
    );
    assert_eq!(typed(None, TypeFilter::Sent), vec![sent.clone()]);
    assert_eq!(
        typed(None, TypeFilter::Internal),
        vec![consolidate.clone(), between.clone()]
    );
    assert_eq!(
        typed(Some("B"), TypeFilter::Internal),
        vec![between.clone()]
    );
    assert!(typed(Some("B"), TypeFilter::Received).is_empty());
    // Filtered to B: only B's txs, B's amount, the same types.
    assert_eq!(
        rows(Some("B")),
        vec![
            (
                between,
                TxType::BetweenWallets,
                -19_000,
                Some(1_000),
                false,
                w(&["A", "B"])
            ),
            (
                sent,
                TxType::Sent,
                19_000,
                Some(1_000),
                false,
                w(&["A", "B"])
            ),
        ]
    );
}

// An input row with NULL value/address is still recognised as yours through the stored
// output it spends (and takes that output's value); an external one stays unknown.
#[test]
fn an_input_without_its_value_is_resolved_through_the_spent_output() {
    let mut db = db("prev2");
    let (parent, child) = (id(1), id(2));
    put(&mut db, &parent, 100, vec![], vec![out(0, 8_000, "a_chg")]);
    put(&mut db, &child, 101, vec![], vec![out(0, 5_000, "payee")]);
    db.conn
        .execute_batch(&format!(
            "INSERT INTO inputs (txid, vin, prev_txid, prev_vout, value, address) VALUES
                     ('{child}', 0, '{parent}', 0, NULL, NULL),
                     ('{child}', 1, '{}', 3, NULL, NULL);",
            id(50)
        ))
        .unwrap();

    // Listed under A although no row of it names an address of A.
    let listed = all(&db, Some("A"), 10);
    assert_eq!(listed.len(), 2);
    assert_eq!((listed[0].tx_type, listed[0].net), (TxType::Sent, -8_000));

    let d = detail(&db.conn, &known(), &child).unwrap().unwrap();
    assert_eq!(d.inputs[0].value, Some(8_000));
    assert_eq!(d.inputs[0].address.as_deref(), Some("a_chg"));
    assert_eq!(d.inputs[0].owner.as_deref(), Some("A"));
    // On the change chain, but a stranger paid it (the parent spends nothing of yours): not
    // change, by the one rule (D25, D44).
    assert!(!d.inputs[0].change);
    assert_eq!(
        (d.inputs[1].value, d.inputs[1].owner.as_deref()),
        (None, None)
    ); // unknown
    assert_eq!((d.fee, d.fee_shared), (None, true)); // fee unknown, inputs shared
}

// D44: an input is change when the coin it spends was change — on your change chain
// AND made by a tx spending your coins; the same coin from a stranger is not.
#[test]
fn an_input_is_change_only_when_its_coin_was_change() {
    let mut db = db("input_change");
    let second_change = OwnedAddress {
        address: "a_chg2".into(),
        wallet_id: "A".into(),
        chain: 1,
        index: 1,
    };
    store::record_addresses(&mut db.conn, &[second_change]).unwrap();
    let (coin, payment, stranger, spend_all) = (id(1), id(2), id(3), id(4));
    put(&mut db, &coin, 100, vec![], vec![out(0, 50_000, "a_recv")]);
    put(
        &mut db,
        &payment,
        101,
        vec![spend(0, &coin, 0, 50_000, "a_recv")],
        vec![out(0, 30_000, "payee"), out(1, 19_000, "a_chg")],
    );
    put(
        &mut db,
        &stranger,
        102,
        vec![],
        vec![out(0, 7_000, "a_chg2")],
    );
    put(
        &mut db,
        &spend_all,
        103,
        vec![
            spend(0, &payment, 1, 19_000, "a_chg"),
            spend(1, &stranger, 0, 7_000, "a_chg2"),
        ],
        vec![out(0, 25_000, "payee")],
    );
    let d = detail(&db.conn, &known(), &spend_all).unwrap().unwrap();
    assert_eq!((d.inputs[0].change, d.inputs[1].change), (true, false));
    let p = detail(&db.conn, &known(), &payment).unwrap().unwrap();
    assert!(p.outputs[1].change && !p.outputs[0].change);
}

#[test]
fn detail_shows_owners_change_and_nets_and_none_when_not_stored() {
    let mut db = db("detail");
    let (coin, sent) = (id(1), id(2));
    put(&mut db, &coin, 100, vec![], vec![out(0, 50_000, "a_recv")]);
    put(
        &mut db,
        &sent,
        101,
        vec![spend(0, &coin, 0, 50_000, "a_recv")],
        vec![out(0, 30_000, "payee"), out(1, 19_000, "a_chg")],
    );
    let d = detail(&db.conn, &known(), &sent).unwrap().unwrap();
    assert_eq!(
        (d.tx_type, d.net, d.fee, d.fee_shared),
        (TxType::Sent, -31_000, Some(1_000), false)
    );
    assert_eq!((d.height, d.time), (101, Some(1_600_000_101)));
    assert_eq!(
        d.nets,
        vec![WalletNet {
            wallet: "A".into(),
            net: -31_000
        }]
    );
    assert_eq!(d.inputs.len(), 1);
    assert_eq!(
        (d.inputs[0].prev_txid.as_str(), d.inputs[0].prev_vout),
        (coin.as_str(), 0)
    );
    let outs: Vec<(Option<&str>, Option<&str>, bool)> = d
        .outputs
        .iter()
        .map(|o| (o.address.as_deref(), o.owner.as_deref(), o.change))
        .collect();
    assert_eq!(
        outs,
        vec![
            (Some("payee"), None, false),
            (Some("a_chg"), Some("A"), true)
        ]
    );
    // JSON: `type` in snake_case, the internal chain not serialized.
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["type"], "sent");
    assert!(json["outputs"][1].get("chain").is_none());

    assert!(detail(&db.conn, &known(), &id(77)).unwrap().is_none());
}

// D26: list rows and the detail carry `vsize` (JSON `null` when it isn't stored). The
// detail's `tx_fee` is the fee whoever paid it — also on a received tx, where the
// row's `fee` stays hidden.
#[test]
fn vsize_and_the_tx_fee_are_returned_and_null_when_unknown() {
    let mut db = db("vsize");
    let (coin, received) = (id(1), id(2));
    put(&mut db, &coin, 100, vec![], vec![out(0, 50_000, "a_recv")]);
    put(
        &mut db,
        &received,
        101,
        vec![spend(0, &id(90), 0, 9_000, "stranger")],
        vec![out(0, 8_000, "b_recv")],
    );
    let rows = all(&db, None, 10);
    assert_eq!(
        rows.iter().map(|t| (t.fee, t.vsize)).collect::<Vec<_>>(),
        vec![(None, Some(VSIZE)), (None, Some(VSIZE))] // nobody's fee to show in a row
    );
    let d = detail(&db.conn, &known(), &received).unwrap().unwrap();
    assert_eq!(
        (d.tx_type, d.fee, d.tx_fee, d.vsize),
        (TxType::Received, None, Some(1_000), Some(VSIZE))
    );
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(
        (json["tx_fee"].as_i64(), json["vsize"].as_i64()),
        (Some(1_000), Some(VSIZE))
    );
    let cb = detail(&db.conn, &known(), &coin).unwrap().unwrap();
    assert_eq!((cb.tx_fee, cb.vsize), (None, Some(VSIZE))); // a coinbase has no fee

    // A NULL vsize → JSON null in both views; everything else as is.
    db.conn
        .execute("UPDATE txs SET vsize = NULL WHERE txid = ?1", [&received])
        .unwrap();
    let row = list(
        &db.conn,
        &known(),
        &ListQuery {
            wallet: None,
            tx_type: None,
            before: None,
            limit: 1,
        },
        &LabelIndex::default(),
        None,
    )
    .unwrap();
    let json = serde_json::to_value(&row).unwrap();
    assert_eq!(json["items"][0]["txid"], received.as_str());
    assert!(json["items"][0]["vsize"].is_null(), "{json}");
    let json = serde_json::to_value(detail(&db.conn, &known(), &received).unwrap()).unwrap();
    assert!(json["vsize"].is_null(), "{json}");
    assert_eq!(json["tx_fee"], 1_000);
}

/// Channel txs in Activity (D48): the funding tx of yours reads "Channel open", the
/// cooperative close "Channel close", a tx sweeping a force close's output (that close isn't
/// yours, so not stored) "Channel close · swept". The amounts are the classifier's, the type
/// filter keeps its three words (open = sent, close and sweep = received), the detail's
/// channel point is the funding outpoint.
#[test]
fn channel_txs_are_tagged_and_filtered_by_their_direction() {
    use crate::lightning::channels::{self, ChannelTx, Role};
    let mut db = db("channels");
    put(
        &mut db,
        &id(1),
        100,
        vec![],
        vec![out(0, 1_000_000, "a_recv")],
    );
    // Open: your coin → the funding output (someone else's script) + your change.
    put(
        &mut db,
        &id(2),
        110,
        vec![spend(0, &id(1), 0, 1_000_000, "a_recv")],
        vec![out(0, 500_000, "funding"), out(1, 499_000, "a_chg")],
    );
    // Cooperative close: the funding output → you and the peer.
    put(
        &mut db,
        &id(3),
        120,
        vec![spend(0, &id(2), 0, 500_000, "funding")],
        vec![out(0, 400_000, "b_recv"), out(1, 99_000, "peer")],
    );
    // A sweep of a force close (id 4, not stored: none of its outputs is yours).
    put(
        &mut db,
        &id(5),
        130,
        vec![spend(0, &id(4), 0, 300_000, "to_local")],
        vec![out(0, 299_000, "a_recv")],
    );
    put(&mut db, &id(6), 140, vec![], vec![out(0, 5_000, "a_recv")]); // an ordinary receive
    let peer = format!("02{}", "a1".repeat(32));
    let row = |txid: String, role, point: String| ChannelTx {
        txid,
        role,
        channel_point: point,
        peer: peer.clone(),
        capacity: 500_000,
        public: None,
        taproot: None,
    };
    let point = format!("{}:0", id(2));
    channels::store(
        &mut db.conn,
        &format!("02{}", "11".repeat(32)),
        &[
            row(id(2), Role::Open, point.clone()),
            row(id(3), Role::Close, point.clone()),
            row(id(4), Role::Close, format!("{}:0", id(7))),
        ],
    )
    .unwrap();
    let rows = all(&db, None, 50);
    let tags: Vec<_> = rows
        .iter()
        .map(|t| {
            (
                t.txid.clone(),
                t.channel.as_ref().map(|c| c.role),
                t.tx_type,
                t.net,
            )
        })
        .collect();
    assert_eq!(
        tags,
        [
            (id(6), None, TxType::Received, 5_000),
            (id(5), Some(Role::Sweep), TxType::Received, 299_000),
            (id(3), Some(Role::Close), TxType::Received, 400_000),
            (id(2), Some(Role::Open), TxType::Sent, -501_000),
            (id(1), None, TxType::Received, 1_000_000),
        ]
    );
    assert_eq!(rows[2].channel.as_ref().unwrap().channel_point, point);
    let ids = |f| {
        all_of(&db, None, Some(f), 50)
            .into_iter()
            .map(|t| t.txid)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(TypeFilter::Sent), [id(2)]);
    assert_eq!(ids(TypeFilter::Received), [id(6), id(5), id(3), id(1)]);
    assert!(ids(TypeFilter::Internal).is_empty());
    // The detail's tag, from the same rows.
    let d = detail(&db.conn, &["A".into(), "B".into()], &id(3))
        .unwrap()
        .unwrap();
    let tag = channel_of(&db.conn, &d.txid, &d.inputs).unwrap().unwrap();
    assert_eq!(
        (tag.role, tag.channel_point.as_str(), tag.capacity),
        (Role::Close, point.as_str(), 500_000)
    );
    // The JSON: `channel` only on channel rows.
    let json = serde_json::to_value(&rows).unwrap();
    assert!(json[0].get("channel").is_none());
    assert_eq!(json[1]["channel"]["role"], "sweep");
}

/// Only a close's output that isn't yours is a sweep: the coin a cooperative close paid you
/// is an ordinary coin, so spending it with another coin of yours is a payment — no tag, listed
/// under Sent, counted so by a label search, the detail's lookup agrees — while a force close's
/// output, not yours, is still swept.
#[test]
fn spending_a_close_coin_that_is_yours_is_an_ordinary_payment() {
    use crate::lightning::channels::{self, ChannelTx, Role};
    let mut db = db("close_coin");
    put(
        &mut db,
        &id(1),
        100,
        vec![],
        vec![out(0, 1_000_000, "a_recv")],
    );
    // Open: your coin → the channel's funding output + your change.
    put(
        &mut db,
        &id(2),
        110,
        vec![spend(0, &id(1), 0, 1_000_000, "a_recv")],
        vec![out(0, 500_000, "funding"), out(1, 499_000, "a_chg")],
    );
    // Cooperative close: its output 0 pays your address, an ordinary coin of yours.
    put(
        &mut db,
        &id(3),
        120,
        vec![spend(0, &id(2), 0, 500_000, "funding")],
        vec![out(0, 400_000, "a_recv"), out(1, 99_000, "peer")],
    );
    // A second coin of yours, spent with the close's coin.
    put(
        &mut db,
        &id(6),
        125,
        vec![],
        vec![out(0, 300_000, "a_recv")],
    );
    // The payment: the cooperative close's coin + your other coin → a shop and your change.
    put(
        &mut db,
        &id(8),
        140,
        vec![
            spend(0, &id(3), 0, 400_000, "a_recv"),
            spend(1, &id(6), 0, 300_000, "a_recv"),
        ],
        vec![out(0, 550_000, "shop"), out(1, 149_000, "a_chg")],
    );
    // A sweep of a force close (id 4, not stored: its output isn't yours).
    put(
        &mut db,
        &id(5),
        130,
        vec![spend(0, &id(4), 0, 300_000, "to_local")],
        vec![out(0, 299_000, "a_recv")],
    );
    let peer = format!("02{}", "a1".repeat(32));
    let row = |txid: String, role, point: String| ChannelTx {
        txid,
        role,
        channel_point: point,
        peer: peer.clone(),
        capacity: 500_000,
        public: None,
        taproot: None,
    };
    let point = format!("{}:0", id(2));
    channels::store(
        &mut db.conn,
        &format!("02{}", "11".repeat(32)),
        &[
            row(id(2), Role::Open, point.clone()),
            row(id(3), Role::Close, point.clone()),
            row(id(4), Role::Close, format!("{}:0", id(7))),
        ],
    )
    .unwrap();
    let rows = all(&db, None, 50);
    let of = |txid: &str| rows.iter().find(|t| t.txid == txid).unwrap();
    let pay = of(&id(8));
    assert_eq!(
        (pay.tx_type, pay.net, pay.fee),
        (TxType::Sent, -551_000, Some(1_000))
    );
    assert!(
        pay.channel.is_none(),
        "a payment tagged as a sweep: {:?}",
        pay.channel
    );
    let sweep = of(&id(5));
    assert_eq!(
        (sweep.tx_type, sweep.channel.as_ref().map(|c| c.role)),
        (TxType::Received, Some(Role::Sweep)),
        "a close output that isn't yours is still swept"
    );
    assert_eq!(
        of(&id(3)).channel.as_ref().map(|c| c.role),
        Some(Role::Close)
    );
    let ids = |f| {
        all_of(&db, None, Some(f), 50)
            .into_iter()
            .map(|t| t.txid)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(TypeFilter::Sent), [id(8), id(2)]);
    assert_eq!(ids(TypeFilter::Received), [id(5), id(6), id(3), id(1)]);
    assert!(ids(TypeFilter::Internal).is_empty());
    // The detail's single lookup agrees with the list's tag.
    let d = detail(&db.conn, &known(), &id(8)).unwrap().unwrap();
    assert_eq!(channel_of(&db.conn, &d.txid, &d.inputs).unwrap(), None);
    let d = detail(&db.conn, &known(), &id(5)).unwrap().unwrap();
    assert_eq!(
        channel_of(&db.conn, &d.txid, &d.inputs)
            .unwrap()
            .map(|t| t.role),
        Some(Role::Sweep)
    );
    // A label search over the same rows: the payment is listed and counted under Sent, not
    // under Received.
    let only: HashSet<String> = rows.iter().map(|t| t.txid.clone()).collect();
    let sent = ListQuery {
        wallet: None,
        tx_type: Some(TypeFilter::Sent),
        before: None,
        limit: 50,
    };
    let page = list(
        &db.conn,
        &known(),
        &sent,
        &LabelIndex::default(),
        Some(&only),
    )
    .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|t| t.txid.clone())
            .collect::<Vec<_>>(),
        [id(8), id(2)]
    );
    assert_eq!(
        count_matching(&db.conn, &sent, &only, &page.candidates).unwrap(),
        2
    );
    let received = ListQuery {
        tx_type: Some(TypeFilter::Received),
        ..sent
    };
    let page = list(
        &db.conn,
        &known(),
        &received,
        &LabelIndex::default(),
        Some(&only),
    )
    .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|t| t.txid.clone())
            .collect::<Vec<_>>(),
        [id(5), id(6), id(3), id(1)]
    );
    assert_eq!(
        count_matching(&db.conn, &received, &only, &page.candidates).unwrap(),
        4
    );
}

/// The unified total's on-chain part never counts a funding output (D48): it pays the
/// channel's 2-of-2 script, not an address of yours — your coins are the change and what a
/// close or a sweep paid you.
#[test]
fn a_funding_output_is_never_a_coin_of_yours() {
    let mut db = db("funding");
    put(
        &mut db,
        &id(1),
        100,
        vec![],
        vec![out(0, 1_000_000, "a_recv")],
    );
    put(
        &mut db,
        &id(2),
        110,
        vec![spend(0, &id(1), 0, 1_000_000, "a_recv")],
        vec![out(0, 500_000, "funding"), out(1, 499_000, "a_chg")],
    );
    let utxos = store::current_utxos(&db.conn).unwrap();
    let coins: Vec<_> = utxos
        .iter()
        .map(|u| (u.txid.clone(), u.vout, u.value))
        .collect();
    assert_eq!(coins, [(id(2), 1, 499_000)]);
}

// D59: a label search pages from its matches, so cursors and gaps must be
// exactly the list's own order for every match distribution — and a match added between pages
// must not slip behind the cursor.
#[test]
fn a_label_search_pages_from_its_matches_across_distributions_and_live_inserts() {
    let mut d = db("search_pages");
    let ids: Vec<String> = (0..40u8).map(id).collect();
    for (n, txid) in ids.iter().enumerate() {
        let address = if n % 2 == 0 { "a_recv" } else { "b_recv" };
        put(
            &mut d,
            txid,
            i64::try_from(n).unwrap() + 100,
            Vec::new(),
            vec![out(0, 1_000, address)],
        );
    }
    let distributions: Vec<Vec<usize>> = vec![
        Vec::new(),
        (0..40).collect(),
        (0..40).step_by(7).collect(),
        (10..20).collect(),
        vec![0, 39],
    ];
    for picked in distributions {
        let only: HashSet<String> = picked.iter().map(|&n| ids[n].clone()).collect();
        let expected: Vec<String> = ids
            .iter()
            .rev()
            .filter(|txid| only.contains(*txid))
            .cloned()
            .collect();
        for limit in 1..=5u32 {
            let mut got = Vec::new();
            let mut before: Option<Cursor> = None;
            loop {
                let q = ListQuery {
                    wallet: None,
                    tx_type: None,
                    before: before.clone(),
                    limit,
                };
                let page =
                    list(&d.conn, &known(), &q, &LabelIndex::default(), Some(&only)).unwrap();
                got.extend(page.items.iter().map(|i| i.txid.clone()));
                if let Some(c) = page.next_cursor {
                    before = Some(Cursor::parse(&c).unwrap());
                } else {
                    // The count sees the same matches; with no filter it is the stored set.
                    let n = count_matching(&d.conn, &q, &only, &page.candidates).unwrap();
                    assert_eq!(n, expected.len(), "{picked:?} limit {limit}");
                    break;
                }
            }
            assert_eq!(got, expected, "{picked:?} limit {limit}");
        }
        // A wallet filter applies to the matches, and a type filter too.
        let q = ListQuery {
            wallet: Some("A".into()),
            tx_type: None,
            before: None,
            limit: 200,
        };
        let page = list(&d.conn, &known(), &q, &LabelIndex::default(), Some(&only)).unwrap();
        let a_expected: Vec<String> = expected
            .iter()
            .filter(|txid| {
                ids.iter()
                    .position(|i| i == *txid)
                    .is_some_and(|n| n % 2 == 0)
            })
            .cloned()
            .collect();
        assert_eq!(
            page.items
                .iter()
                .map(|i| i.txid.clone())
                .collect::<Vec<_>>(),
            a_expected
        );
        assert_eq!(
            count_matching(&d.conn, &q, &only, &page.candidates).unwrap(),
            a_expected.len()
        );
        let sent = ListQuery {
            tx_type: Some(TypeFilter::Sent),
            ..q
        };
        let page = list(
            &d.conn,
            &known(),
            &sent,
            &LabelIndex::default(),
            Some(&only),
        )
        .unwrap();
        assert!(page.items.is_empty(), "every fixture tx receives");
    }

    // A wallet filter whose matches span several loader chunks: the page scans past one
    // chunk to fill, its cache stops at LOAD_TXS_MAX, and the count streams the rest.
    let all: HashSet<String> = ids.iter().cloned().collect();
    let q = ListQuery {
        wallet: Some("A".into()),
        tx_type: None,
        before: None,
        limit: 5,
    };
    let page = list(&d.conn, &known(), &q, &LabelIndex::default(), Some(&all)).unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|i| i.txid.clone())
            .collect::<Vec<_>>(),
        vec![id(38), id(36), id(34), id(32), id(30)]
    );
    assert!(page.next_cursor.is_some(), "a sixth match follows the page");
    assert!(
        page.candidates.len() <= LOAD_TXS_MAX,
        "the page cache is capped ({} candidates)",
        page.candidates.len()
    );
    let rest = all.len() - page.candidates.len();
    assert!(
        rest > LOAD_TXS_MAX,
        "the count must span more than one chunk (rest {rest})"
    );
    assert_eq!(
        count_matching(&d.conn, &q, &all, &page.candidates).unwrap(),
        20,
        "every even fixture tx is in wallet A"
    );

    // A label match stored between two pages is newer than either cursor: never listed.
    let only: HashSet<String> = ids.iter().cloned().collect();
    let first = list(
        &d.conn,
        &known(),
        &ListQuery {
            wallet: None,
            tx_type: None,
            before: None,
            limit: 10,
        },
        &LabelIndex::default(),
        Some(&only),
    )
    .unwrap();
    let new_id = id(200);
    put(
        &mut d,
        &new_id,
        9_000,
        Vec::new(),
        vec![out(0, 1_000, "a_recv")],
    );
    let after = Cursor::parse(&first.next_cursor.unwrap()).unwrap();
    let second = list(
        &d.conn,
        &known(),
        &ListQuery {
            wallet: None,
            tx_type: None,
            before: Some(after),
            limit: 10,
        },
        &LabelIndex::default(),
        Some(&only.into_iter().chain([new_id]).collect()),
    )
    .unwrap();
    assert!(second.items.iter().all(|i| i.height < 9_000));
}

// A label search under a wallet filter shows that wallet's own amount, and its pages lose no
// match when several share one block.
#[test]
fn a_label_search_keeps_the_wallets_net_and_pages_within_a_block() {
    let mut d = db("search_net_and_ties");
    // One tx pays both wallets; four more sit in the same block.
    let outs = vec![out(0, 1_000, "a_recv"), out(1, 7_000, "b_recv")];
    put(&mut d, &id(1), 100, Vec::new(), outs);
    for n in 2..=5 {
        let outs = vec![out(0, i64::from(n), "a_recv")];
        put(&mut d, &id(n), 100, Vec::new(), outs);
    }
    let only: HashSet<String> = (1..=5).map(id).collect();
    for limit in 1..=3 {
        let (mut got, mut before) = (Vec::new(), None);
        loop {
            let q = ListQuery {
                wallet: Some("A".into()),
                tx_type: None,
                before: before.take(),
                limit,
            };
            let page = list(&d.conn, &known(), &q, &LabelIndex::default(), Some(&only)).unwrap();
            got.extend(page.items.into_iter().map(|i| (i.txid, i.net)));
            match page.next_cursor {
                Some(c) => before = Some(Cursor::parse(&c).unwrap()),
                None => break,
            }
        }
        let expected = [(5, 5), (4, 4), (3, 3), (2, 2), (1, 1_000)];
        assert_eq!(got, expected.map(|(n, net)| (id(n), net)), "limit {limit}");
    }
}
