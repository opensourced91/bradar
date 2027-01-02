use super::*;
use crate::lightning::history::{Invoice, InvoiceStatus, Payment, PaymentStatus};
use crate::storage::db_key::DbKey;
use crate::util::TempPath;

const NODE: &str = "02aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CAP: u64 = 1_000;

fn open(tag: &str) -> (TempPath, Connection) {
    let path = TempPath::db(&format!("ln_store_{tag}"));
    let conn = crate::storage::store::open(&path, &DbKey::test()).unwrap();
    (path, conn)
}

/// SQLite's plan for `sql` with `params`: one `detail` line per step.
fn plan(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Vec<String> {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map(params, |r| r.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

// D47 (v11): every invoice lookup by a payment's hash — the memo and "to yourself", in the
// page and in the failed count — searches `idx_ln_invoices_hash_idx` on both columns.
// Before, the memo walked the primary key: every invoice for every payment row (1-2 s a
// page at 100,000 payments).
#[test]
fn the_hash_lookups_use_the_memo_index() {
    let (_path, conn) = open("plan");
    let by_hash = "idx_ln_invoices_hash_idx (node_pubkey=? AND payment_hash=?)";
    for filter in [Filter::All, Filter::Sent, Filter::ToYourself] {
        let page = plan(&conn, &payments_sql(filter), params![NODE, 0, 0, false, 10]);
        let failed = plan(&conn, &failed_count_sql(filter), [NODE]);
        for steps in [&page, &failed] {
            assert!(
                !steps
                    .iter()
                    .any(|s| s.contains("sqlite_autoindex_ln_invoices")),
                "{filter:?}: {steps:#?}"
            );
        }
        // The memo: a search on both columns (it reads `memo`, so not a covering one).
        assert!(
            page.iter()
                .any(|s| s.contains(&format!("SEARCH s USING INDEX {by_hash}"))),
            "{filter:?}: {page:#?}"
        );
        // "To yourself": the same index, covering (`SEARCH s [EXISTS] USING …`).
        let covering = format!("USING COVERING INDEX {by_hash}");
        assert!(
            page.iter().any(|s| s.contains(&covering)),
            "{filter:?}: {page:#?}"
        );
        if filter != Filter::All {
            assert!(
                failed.iter().any(|s| s.contains(&covering)),
                "{filter:?}: {failed:#?}"
            );
        }
    }
}

/// A Core Lightning payment-head lookup by `(node_pubkey, payment_hash, groupid)` searches
/// `idx_ln_payments_hash` instead of walking the node's primary key for every entry read.
#[test]
fn the_cln_head_lookup_uses_the_payment_hash_index() {
    let (_path, conn) = open("cln_head_plan");
    let steps = plan(&conn, CLN_HEAD_SQL, params![NODE, hash(1), "0"]);
    assert!(
        steps.iter().any(|s| s.contains(
            "SEARCH ln_payments USING INDEX idx_ln_payments_hash \
             (node_pubkey=? AND payment_hash=? AND groupid=?)"
        )),
        "the payment-head lookup should use the hash index: {steps:#?}"
    );
    assert!(
        !steps
            .iter()
            .any(|s| s.contains("sqlite_autoindex_ln_payments")),
        "never walk the node's primary key: {steps:#?}"
    );
}

fn hash(tag: u64) -> String {
    format!("{tag:064x}")
}

pub fn payment(index: u64, created: i64, status: PaymentStatus, hash_tag: u64) -> Payment {
    Payment {
        index,
        hash: hash(hash_tag),
        amount_msat: 1_000 * index,
        fee_msat: 7,
        status,
        created,
        settled: (status == PaymentStatus::Succeeded).then_some(created + 1),
        destination: None,
        groupid: None,
    }
}

pub fn invoice(index: u64, time: i64, status: InvoiceStatus, hash_tag: u64) -> Invoice {
    Invoice {
        index,
        hash: hash(hash_tag),
        amount_msat: 2_000 * index,
        status,
        created: time - 10,
        settled: (status == InvoiceStatus::Settled).then_some(time),
        expires: time + 3_600,
        memo: Some(format!("invoice {index}")),
        keysend: false,
        route_hints: 0,
    }
}

fn put(conn: &mut Connection, batch: Batch) -> Progress {
    store(conn, NODE, &batch, Mark::Newer, CAP).unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// D50: the invoices' route hints — how many carried one and the newest; keysend left out;
/// an invoice stored before v13 (NULL) counted as unchecked, and an upsert fills it in.
#[test]
fn invoice_hints_count_invoices_with_hints_and_the_unchecked_ones() {
    let (_p, mut conn) = open("hints");
    let with = |index, time, hints| Invoice {
        route_hints: hints,
        ..invoice(index, time, InvoiceStatus::Settled, index)
    };
    let keysend = Invoice {
        keysend: true,
        ..with(4, 4_000, 3)
    };
    let page = vec![
        with(1, 1_000, 1),
        with(2, 2_000, 0),
        with(3, 3_000, 2),
        keysend,
    ];
    put(&mut conn, Batch::Invoices(page.clone()));
    assert_eq!(
        invoice_hints(&conn, NODE).unwrap(),
        InvoiceHints {
            with_hints: 2,
            latest: Some(2_990),
            unchecked: 0
        }
    );
    assert_eq!(
        invoice_hints(&conn, "another").unwrap(),
        InvoiceHints::default()
    );
    // As if stored before v13: not known.
    conn.execute(
        "UPDATE ln_invoices SET route_hints = NULL WHERE idx >= 3",
        [],
    )
    .unwrap();
    assert_eq!(
        invoice_hints(&conn, NODE).unwrap(),
        InvoiceHints {
            with_hints: 1,
            latest: Some(990),
            unchecked: 1
        }
    );
    put(&mut conn, Batch::Invoices(page));
    assert_eq!(
        invoice_hints(&conn, NODE).unwrap().unchecked,
        0,
        "refetched"
    );
}

#[test]
fn upserts_change_a_status_in_place() {
    let (_p, mut conn) = open("upsert");
    let p = put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::InFlight, 1)]),
    );
    assert_eq!((p.count, p.max_index, p.min_index), (1, 1, 1));
    assert_eq!(
        next_unfinished(&conn, NODE, Kind::Payments, 0).unwrap(),
        Some(1)
    );
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::Succeeded, 1)]),
    );
    assert_eq!(count(&conn, "ln_payments"), 1);
    assert_eq!(
        next_unfinished(&conn, NODE, Kind::Payments, 0).unwrap(),
        None
    );
    let status: String = conn
        .query_row("SELECT status FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "succeeded");
    // An open invoice stays unfinished after expiry: LND can still settle or cancel it.
    let open = invoice(5, 1_700_000_000, InvoiceStatus::Open, 9);
    put(&mut conn, Batch::Invoices(vec![open]));
    assert_eq!(
        next_unfinished(&conn, NODE, Kind::Invoices, 0).unwrap(),
        Some(5),
        "expiry is a presentation rule, not a terminal state"
    );
    assert_eq!(
        next_unfinished(&conn, NODE, Kind::Invoices, 5).unwrap(),
        None,
        "after 5"
    );
}

/// The cap keeps the newest `max_rows`, marks the older entries capped; the marks of the
/// beginning are kept.
#[test]
fn the_row_cap_drops_the_oldest_and_marks_it() {
    let (_p, mut conn) = open("cap");
    let rows: Vec<_> = (1..=10)
        .map(|i| payment(i, 1_700_000_000 + i as i64, PaymentStatus::Succeeded, i))
        .collect();
    let p = store(&mut conn, NODE, &Batch::Payments(rows), Mark::Older, 6).unwrap();
    assert_eq!((p.count, p.min_index, p.max_index), (6, 5, 10));
    assert!(p.backfilled);
    assert!(summary(&conn, NODE).unwrap().capped);
    let p = store(
        &mut conn,
        NODE,
        &Batch::Invoices(vec![]),
        Mark::Beginning,
        6,
    )
    .unwrap();
    assert!(p.backfilled && p.count == 0);
}

/// A reread can include fresh indexes, even below the high-water mark after SQLite reuse. They
/// fill the remaining room, known rows still update at the cap, and anything beyond it is left
/// out with the history marked as capped.
#[test]
fn a_reread_fills_the_cap_updates_known_rows_and_reports_full() {
    let (_p, mut conn) = open("reread_cap");
    store(
        &mut conn,
        NODE,
        &Batch::Payments(vec![
            payment(1, 1_700_000_001, PaymentStatus::InFlight, 1),
            payment(3, 1_700_000_003, PaymentStatus::InFlight, 3),
        ]),
        Mark::Newer,
        3,
    )
    .unwrap();
    store(
        &mut conn,
        NODE,
        &Batch::Invoices(vec![
            invoice(1, 1_700_000_001, InvoiceStatus::Open, 1),
            invoice(3, 1_700_000_003, InvoiceStatus::Open, 3),
        ]),
        Mark::Newer,
        3,
    )
    .unwrap();

    let payments = store(
        &mut conn,
        NODE,
        &Batch::Payments(vec![
            payment(2, 1_700_000_002, PaymentStatus::InFlight, 2),
            payment(3, 1_700_000_003, PaymentStatus::Succeeded, 3),
            payment(4, 1_700_000_004, PaymentStatus::InFlight, 4),
        ]),
        Mark::Reread,
        3,
    )
    .unwrap();
    let invoices = store(
        &mut conn,
        NODE,
        &Batch::Invoices(vec![
            invoice(2, 1_700_000_002, InvoiceStatus::Open, 2),
            invoice(3, 1_700_000_003, InvoiceStatus::Settled, 3),
            invoice(4, 1_700_000_004, InvoiceStatus::Open, 4),
        ]),
        Mark::Reread,
        3,
    )
    .unwrap();

    assert_eq!((payments.count, payments.max_index), (3, 3));
    assert_eq!((invoices.count, invoices.max_index), (3, 3));
    assert!(summary(&conn, NODE).unwrap().capped, "history full");
    for table in ["ln_payments", "ln_invoices"] {
        assert_eq!(count(&conn, table), 3, "{table}");
        let status: String = conn
            .query_row(
                &format!("SELECT status FROM {table} WHERE idx = 3"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            status,
            if table == "ln_payments" {
                "succeeded"
            } else {
                "settled"
            }
        );
        let fresh_lower: u64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE idx = 2"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fresh_lower, 1, "{table}: reused lower index accepted");
        let fresh_over_cap: u64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE idx = 4"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fresh_over_cap, 0, "{table}");
    }
}

/// Another node's rows go when a new pubkey is bound; the same pubkey keeps them.
#[test]
fn binding_another_node_purges_and_forget_clears_everything() {
    let (_p, mut conn) = open("bind");
    assert_eq!(bind_node(&mut conn, NODE).unwrap(), 0);
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::Succeeded, 1)]),
    );
    put(
        &mut conn,
        Batch::Invoices(vec![invoice(1, 1_700_000_000, InvoiceStatus::Settled, 2)]),
    );
    mark_backfilled(&conn, Kind::Payments, false).unwrap();
    assert_eq!(bind_node(&mut conn, NODE).unwrap(), 0, "the same node");
    assert_eq!(count(&conn, "ln_payments"), 1);
    let other = format!("03{}", "b".repeat(64));
    assert_eq!(bind_node(&mut conn, &other).unwrap(), 2);
    assert_eq!(count(&conn, "ln_payments") + count(&conn, "ln_invoices"), 0);
    assert_eq!(node(&conn).unwrap().as_deref(), Some(other.as_str()));
    assert!(!progress(&conn, &other, Kind::Payments).unwrap().backfilled);
    // forget: rows, marks and the node's name.
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::Succeeded, 1)]),
    );
    assert_eq!(forget(&mut conn).unwrap(), 1);
    assert_eq!(node(&conn).unwrap(), None);
    let ln_meta: i64 = conn
        .query_row("SELECT COUNT(*) FROM meta WHERE key LIKE 'ln_%'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ln_meta, 0);
    // reconcile: nothing to do with a node configured; without one it forgets only what a
    // pending-removal mark names.
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::Succeeded, 1)]),
    );
    reconcile(&mut conn, true).unwrap();
    assert_eq!(count(&conn, "ln_payments"), 1);
    reconcile(&mut conn, false).unwrap();
    assert_eq!(count(&conn, "ln_payments"), 1, "unmarked: kept");
    let mut marked = std::collections::BTreeSet::new();
    marked.insert(crate::storage::store::FORGET_LIGHTNING.to_string());
    crate::storage::store::set_pending_forget(&conn, &marked).unwrap();
    reconcile(&mut conn, false).unwrap();
    assert_eq!(count(&conn, "ln_payments"), 0);
}

// `has_rows` (used by a save to decide whether Lightning goes into the pending-removal mark)
// must see every Lightning table, not only payments: invoices, channel transactions and open
// payment parts are history too.
#[test]
fn has_rows_sees_every_lightning_table() {
    let inserts = [
        (
            "payments",
            "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
             status, created) VALUES ('02aa', 1, 'ab', 1000, 0, 'succeeded', 1700000000)",
        ),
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
    for (tag, sql) in inserts {
        let (_p, conn) = open(&format!("has_rows_{tag}"));
        assert!(!has_rows(&conn).unwrap(), "{tag}: empty");
        conn.execute(sql, []).unwrap();
        assert!(has_rows(&conn).unwrap(), "{tag}: stored");
    }
}

/// A mixed history: sent, received, to yourself (one row, the invoice's memo), a failed
/// payment hidden unless asked, a canceled and an open invoice never listed.
fn mixed(conn: &mut Connection) {
    let t = 1_700_000_000;
    put(
        conn,
        Batch::Payments(vec![
            payment(1, t + 10, PaymentStatus::Succeeded, 101),
            payment(2, t + 20, PaymentStatus::Failed, 102),
            payment(3, t + 30, PaymentStatus::Succeeded, 500), // pays invoice 3: to yourself
            payment(4, t + 40, PaymentStatus::InFlight, 104),
            payment(5, t + 50, PaymentStatus::Succeeded, 105),
        ]),
    );
    put(
        conn,
        Batch::Invoices(vec![
            invoice(1, t + 15, InvoiceStatus::Settled, 201),
            invoice(2, t + 30, InvoiceStatus::Settled, 202), // same second as payment 3
            invoice(3, t + 31, InvoiceStatus::Settled, 500),
            invoice(4, t + 45, InvoiceStatus::Canceled, 204),
            invoice(5, t + 60, InvoiceStatus::Open, 205),
        ]),
    );
}

fn kinds(page: &Page) -> Vec<String> {
    page.rows
        .iter()
        .map(|r| format!("{}{}", &r.kind[..1], r.cursor.rsplit(':').next().unwrap()))
        .collect()
}

fn query(filter: Filter, cursor: Option<&str>, limit: u32, failed: bool) -> ListQuery {
    ListQuery {
        filter,
        cursor: cursor.map(|c| LnCursor::parse(c).unwrap()),
        limit,
        failed,
    }
}

#[test]
fn the_list_classifies_filters_and_hides_failed() {
    let (_p, mut conn) = open("list");
    mixed(&mut conn);
    let all = list(&conn, NODE, &query(Filter::All, None, 50, false)).unwrap();
    // newest first; payment 3 (to yourself) before invoice 2 at the same second.
    assert_eq!(kinds(&all), ["s5", "s4", "s3", "r2", "r1", "s1"]);
    assert_eq!(all.rows[2].kind, "self");
    assert_eq!(all.rows[2].memo.as_deref(), Some("invoice 3"));
    assert_eq!(all.rows[2].fee_msat, Some(7));
    assert_eq!(all.rows[1].status, "in_flight");
    assert_eq!(all.rows[3].memo.as_deref(), Some("invoice 2"));
    assert_eq!((all.failed_count, all.next_cursor.as_deref()), (1, None));
    let with_failed = list(&conn, NODE, &query(Filter::All, None, 50, true)).unwrap();
    assert_eq!(
        kinds(&with_failed),
        ["s5", "s4", "s3", "r2", "s2", "r1", "s1"]
    );
    assert_eq!(with_failed.rows[4].status, "failed");
    let sent = list(&conn, NODE, &query(Filter::Sent, None, 50, false)).unwrap();
    assert_eq!(kinds(&sent), ["s5", "s4", "s1"]);
    let received = list(&conn, NODE, &query(Filter::Received, None, 50, true)).unwrap();
    assert_eq!(
        (kinds(&received), received.failed_count),
        (vec!["r2".to_string(), "r1".into()], 0)
    );
    let me = list(&conn, NODE, &query(Filter::ToYourself, None, 50, false)).unwrap();
    assert_eq!((kinds(&me), me.failed_count), (vec!["s3".to_string()], 0));
    // Another node's view: nothing.
    let other = format!("03{}", "c".repeat(64));
    assert!(
        list(&conn, &other, &query(Filter::All, None, 50, true))
            .unwrap()
            .rows
            .is_empty()
    );
}

/// A payment whose destination is your own node is "to yourself" even when no invoice of
/// yours has its hash (a circular rebalance); a missing destination stays "sent" (`IS`, not
/// `=`), in rows, filters and counts.
#[test]
fn a_payment_to_the_nodes_own_key_is_to_yourself_and_unknown_destinations_stay_sent() {
    let (_p, mut conn) = open("self_destination");
    let t = 1_700_000_000;
    let other = format!("03{}", "b".repeat(64));
    let mut own = payment(1, t + 10, PaymentStatus::Succeeded, 101);
    own.destination = Some(NODE.to_string());
    let mut to_other = payment(2, t + 20, PaymentStatus::Succeeded, 102);
    to_other.destination = Some(other);
    let mut unknown = payment(3, t + 30, PaymentStatus::Succeeded, 103);
    unknown.destination = None;
    let mut failed_unknown = payment(4, t + 40, PaymentStatus::Failed, 104);
    failed_unknown.destination = None;
    let mut pending_unknown = payment(5, t + 50, PaymentStatus::InFlight, 105);
    pending_unknown.destination = None;
    put(
        &mut conn,
        Batch::Payments(vec![
            own,
            to_other,
            unknown,
            failed_unknown,
            pending_unknown,
        ]),
    );
    let all = list(&conn, NODE, &query(Filter::All, None, 50, true)).unwrap();
    assert_eq!(kinds(&all), ["s5", "s4", "s3", "s2", "s1"]);
    assert_eq!(
        all.rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
        ["sent", "sent", "sent", "sent", "self"],
        "own destination is self; other and missing stay sent"
    );
    assert_eq!(all.rows[4].destination.as_deref(), Some(NODE));
    assert_eq!(all.failed_count, 1, "the failed sent payment is counted");

    let sent = list(&conn, NODE, &query(Filter::Sent, None, 50, true)).unwrap();
    assert_eq!(kinds(&sent), ["s5", "s4", "s3", "s2"]);
    assert_eq!(sent.failed_count, 1);
    assert!(
        sent.rows.iter().any(|r| r.cursor.ends_with(":p:3")),
        "a missing destination stays under Sent, never vanishes"
    );

    let me = list(&conn, NODE, &query(Filter::ToYourself, None, 50, true)).unwrap();
    assert_eq!((kinds(&me), me.failed_count), (vec!["s1".to_string()], 0));

    let received = list(&conn, NODE, &query(Filter::Received, None, 50, true)).unwrap();
    assert!(received.rows.is_empty());
}

/// Paging over both tables: every row exactly once, in order, at every page size.
// D59: the Overview's latest rows are the same page without the failed count.
#[test]
fn latest_keeps_the_same_rows_without_counting_failed() {
    let (_p, mut conn) = open("latest");
    mixed(&mut conn);
    let latest_rows = latest(&conn, NODE, 50).unwrap();
    let all = list(&conn, NODE, &query(Filter::All, None, 50, false)).unwrap();
    assert_eq!(latest_rows, all.rows);
    assert_eq!(all.failed_count, 1, "the HTTP list still counts failed");
    let hidden = page(&conn, NODE, &query(Filter::All, None, 50, false), false).unwrap();
    assert_eq!(hidden.rows, latest_rows);
    assert_eq!(hidden.failed_count, 0, "latest asked for no count");
}

#[test]
fn cursor_paging_over_mixed_kinds_is_exact() {
    let (_p, mut conn) = open("paging");
    mixed(&mut conn);
    let whole = kinds(&list(&conn, NODE, &query(Filter::All, None, 50, true)).unwrap());
    for size in 1..=4 {
        let mut seen = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = list(
                &conn,
                NODE,
                &query(Filter::All, cursor.as_deref(), size, true),
            )
            .unwrap();
            seen.extend(kinds(&page));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, whole, "page size {size}");
    }
}

#[test]
fn waiting_lists_open_invoices_not_expired() {
    let (_p, mut conn) = open("waiting");
    mixed(&mut conn);
    let mut keysend = invoice(6, 1_700_000_100, InvoiceStatus::Open, 206);
    keysend.keysend = true;
    put(&mut conn, Batch::Invoices(vec![keysend]));
    let open = waiting(&conn, NODE, 1_700_000_000).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].memo.as_deref(), Some("invoice 5"));
    assert!(
        waiting(&conn, NODE, open[0].expires).unwrap().is_empty(),
        "expired"
    );
}

#[test]
fn the_cursor_is_parsed_strictly() {
    let c = LnCursor::parse("1700000000:p:42").unwrap();
    assert_eq!(
        c,
        LnCursor {
            time: 1_700_000_000,
            payment: true,
            index: 42
        }
    );
    assert_eq!(c.to_string(), "1700000000:p:42");
    for bad in [
        "1:x:1",
        "1:p:0",
        "-1:p:1",
        "1:p:1:2",
        "1:p",
        " 1:p:1",
        "99999999999999999:p:1",
        "",
    ] {
        assert!(LnCursor::parse(bad).is_err(), "{bad:?}");
    }
}

// ---------- Core Lightning payment parts, compaction and bounds (D62) ----------

#[allow(clippy::too_many_arguments)]
fn cln_part(
    index: u64,
    status: PaymentStatus,
    hash_tag: u64,
    groupid: u64,
    amount_msat: u64,
    fee_msat: u64,
    created: i64,
    settled: Option<i64>,
    destination: Option<&str>,
) -> Payment {
    Payment {
        index,
        hash: hash(hash_tag),
        amount_msat,
        fee_msat,
        status,
        created,
        settled,
        destination: destination.map(str::to_string),
        groupid: Some(groupid),
    }
}

fn cln_progress(
    conn: &mut Connection,
    rows: &[Payment],
    mark: Mark,
    max_rows: u64,
    end_reached: bool,
) -> ClnProgress {
    let seen = rows.iter().map(|p| p.index).max().unwrap_or(0);
    store_cln_payments(
        conn,
        NODE,
        rows,
        rows.len() as u32,
        seen,
        mark,
        max_rows,
        end_reached,
    )
    .unwrap()
}

/// One Core Lightning group per char, oldest first: `F` failed, `S` succeeded, `P` pending;
/// each group has one part at its 1-based position as index and hash tag, created 10 apart.
fn cln_groups(kinds: &str) -> Vec<Payment> {
    kinds
        .chars()
        .enumerate()
        .map(|(i, k)| {
            let i = i as u64 + 1;
            let created = 1_000 + 10 * i as i64;
            let (status, settled) = match k {
                'S' => (PaymentStatus::Succeeded, Some(created + 1)),
                'F' => (PaymentStatus::Failed, None),
                _ => (PaymentStatus::InFlight, None),
            };
            cln_part(i, status, i, 0, 1_000, 1, created, settled, None)
        })
        .collect()
}

/// Store `kinds` in pages of `page` during catch-up: every full page continues the pass and a
/// short page (or the empty page after a last full one) reaches the end, then seal.
fn cln_catch_up(conn: &mut Connection, kinds: &str, page: usize, max_rows: u64) {
    let parts = cln_groups(kinds);
    let mut from = 0;
    loop {
        let slice = &parts[from..(from + page).min(parts.len())];
        let end = slice.len() < page;
        cln_progress(conn, slice, Mark::Newer, max_rows, end);
        if end {
            break;
        }
        from += page;
    }
    seal_cln_payments(conn, NODE).unwrap();
}

/// Every stored head in index order with its status, tombstones included.
fn cln_heads(conn: &Connection) -> Vec<(u64, String)> {
    conn.prepare("SELECT idx, status FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_cln_history_bounds_are_the_documented_caps() {
    assert_eq!(CLN_PARTS_PER_GROUP, 4_096);
    assert_eq!(CLN_MAX_PART_ROWS, 100_000);
}

/// Parts of one group are summed over complete parts only, failed attempts collapse to one
/// stored part, the earliest attempt keeps `created`, the earliest completion keeps `settled`,
/// the group compacts only once the newer pass reached the end of the node's list, and re-seen
/// compacted indexes or a later part for a compacted group change nothing and never move the
/// cursor backwards.
#[test]
fn cln_groups_parts_and_compacts_only_at_the_end_without_double_counting() {
    let (_p, mut conn) = open("cln_group");
    let t = 1_700_000_000;
    let dest_a = format!("02{}", "aa".repeat(32));
    let dest_b = format!("02{}", "bb".repeat(32));
    let rows = vec![
        cln_part(
            1,
            PaymentStatus::Failed,
            1,
            0,
            50,
            0,
            t,
            None,
            Some(dest_a.as_str()),
        ),
        cln_part(
            2,
            PaymentStatus::Failed,
            1,
            0,
            60,
            0,
            t + 1,
            None,
            Some(dest_a.as_str()),
        ),
        cln_part(
            3,
            PaymentStatus::Succeeded,
            1,
            0,
            100,
            5,
            t + 2,
            Some(t + 8),
            Some(dest_a.as_str()),
        ),
        cln_part(
            4,
            PaymentStatus::Succeeded,
            1,
            0,
            200,
            7,
            t + 3,
            Some(t + 6),
            Some(dest_b.as_str()),
        ),
    ];
    // Not at the end yet: the group is succeeded but stays open with its parts and one failed part.
    let progress = cln_progress(&mut conn, &rows, Mark::Newer, 100, false);
    assert_eq!((progress.count, progress.seen), (1, 4));
    let head: (String, u64, u64, i64, Option<i64>, Option<String>, i64) = conn
        .query_row(
            "SELECT status, amount_msat, fee_msat, created, settled, destination, compacted \
             FROM ln_payments WHERE idx = 1",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        head,
        ("succeeded".into(), 300, 12, t, Some(t + 6), Some(dest_b), 0),
        "sums over complete parts; earliest completion's destination; one failed part kept"
    );
    assert_eq!(count(&conn, "ln_payment_parts"), 3);
    assert_eq!(
        next_unfinished_cln_payments(&conn, NODE, 0).unwrap(),
        Some(1),
        "an open succeeded group is still revisited"
    );

    // Re-reading the same parts before compaction changes nothing.
    let again = cln_progress(&mut conn, &rows, Mark::Reread, 100, false);
    assert_eq!(again.seen, 4);
    assert_eq!(count(&conn, "ln_payment_parts"), 3);
    let amount: u64 = conn
        .query_row(
            "SELECT amount_msat FROM ln_payments WHERE idx = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(amount, 300, "re-seeing a part never double-counts");

    // The newer pass reached the end: the final succeeded group compacts and its parts go.
    seal_cln_payments(&mut conn, NODE).unwrap();
    let (status, compacted, sealed): (String, i64, Option<i64>) = conn
        .query_row(
            "SELECT status, compacted, sealed_upto FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((status.as_str(), compacted, sealed), ("succeeded", 1, None));
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(next_unfinished_cln_payments(&conn, NODE, 0).unwrap(), None);

    // Later entries for a compacted group are ignored even above the cursor; the cursor only
    // moves forwards to the highest index processed.
    let later = vec![cln_part(
        9,
        PaymentStatus::Succeeded,
        1,
        0,
        999,
        99,
        t + 20,
        Some(t + 21),
        Some(dest_a.as_str()),
    )];
    let progress = cln_progress(&mut conn, &later, Mark::Newer, 100, true);
    assert_eq!(progress.seen, 9);
    let totals: (u64, u64, String, i64) = conn
        .query_row(
            "SELECT amount_msat, fee_msat, status, compacted FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(totals, (300, 12, "succeeded".into(), 1));
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    // A stale page at or below the cursor never moves it back.
    let stale = vec![cln_part(
        2,
        PaymentStatus::Failed,
        1,
        0,
        60,
        0,
        t + 1,
        None,
        None,
    )];
    assert_eq!(
        cln_progress(&mut conn, &stale, Mark::Reread, 100, true).seen,
        9
    );
}

/// A Core Lightning payment in flight shows the sum of its pending parts, never retried
/// failures; once the pending parts complete it keeps the completed sums as before.
#[test]
fn cln_in_flight_payment_amount_sums_pending_parts_not_retried_failures() {
    let (_p, mut conn) = open("cln_pending_amount");
    let t = 1_700_000_000;
    let part = |i, status, amount, fee, settled| {
        cln_part(i, status, 7, 1, amount, fee, t + i as i64, settled, None)
    };
    let rows = [
        part(1, PaymentStatus::Failed, 30_000, 0, None),
        part(2, PaymentStatus::InFlight, 10_000, 0, None),
        part(3, PaymentStatus::InFlight, 20_000, 0, None),
    ];
    cln_progress(&mut conn, &rows, Mark::Newer, 100, false);
    let page = list(&conn, NODE, &query(Filter::All, None, 10, false)).unwrap();
    assert_eq!(page.rows.len(), 1);
    let row = &page.rows[0];
    assert_eq!(
        (
            row.status,
            serde_json::to_value(row).unwrap()["amount_msat"].clone()
        ),
        ("in_flight", serde_json::json!(30_000)),
        "the two pending parts (10,000 + 20,000), not the 30,000 failed retry"
    );
    // Both pending parts complete: the succeeded head sums the complete parts and fees.
    let done = [
        part(2, PaymentStatus::Succeeded, 10_000, 10, Some(t + 5)),
        part(3, PaymentStatus::Succeeded, 20_000, 10, Some(t + 5)),
    ];
    cln_progress(&mut conn, &done, Mark::Reread, 100, true);
    let page = list(&conn, NODE, &query(Filter::All, None, 10, false)).unwrap();
    let row = &page.rows[0];
    let json = serde_json::to_value(row).unwrap();
    assert_eq!(
        (row.status, &json["amount_msat"], &json["fee_msat"]),
        (
            "succeeded",
            &serde_json::json!(30_000),
            &serde_json::json!(20)
        ),
        "completed sums stay over the complete parts"
    );
}

/// A Core Lightning group with no pending part — all failed, whether waiting for its seal or
/// sealed — has no known amount; a pending zero is a real zero, so the page can tell them apart.
#[test]
fn cln_payment_without_a_pending_part_has_an_unknown_amount() {
    let (_p, mut conn) = open("cln_unknown_amount");
    let t = 1_700_000_000;
    let failed = [
        cln_part(1, PaymentStatus::Failed, 8, 1, 30_000, 0, t, None, None),
        cln_part(2, PaymentStatus::Failed, 8, 1, 40_000, 0, t + 1, None, None),
    ];
    cln_progress(&mut conn, &failed, Mark::Newer, 100, false);
    let page = list(&conn, NODE, &query(Filter::All, None, 10, true)).unwrap();
    let row = &page.rows[0];
    assert_eq!(row.status, "in_flight", "provisional until sealed");
    assert!(
        serde_json::to_value(row).unwrap()["amount_msat"].is_null(),
        "an all-failed group waiting for its seal has no amount, never 0"
    );
    seal_cln_payments(&mut conn, NODE).unwrap();
    let page = list(&conn, NODE, &query(Filter::All, None, 10, true)).unwrap();
    let row = &page.rows[0];
    assert_eq!(row.status, "failed");
    assert!(
        serde_json::to_value(row).unwrap()["amount_msat"].is_null(),
        "a sealed failed payment has no amount, never 0"
    );
    // A pending part of 0 msat is a known zero, not an unknown amount.
    let (_p2, mut conn) = open("cln_zero_pending");
    let zero = [cln_part(
        1,
        PaymentStatus::InFlight,
        9,
        1,
        0,
        0,
        t,
        None,
        None,
    )];
    cln_progress(&mut conn, &zero, Mark::Newer, 100, false);
    let page = list(&conn, NODE, &query(Filter::All, None, 10, false)).unwrap();
    let row = &page.rows[0];
    assert_eq!(row.status, "in_flight");
    assert_eq!(
        serde_json::to_value(row).unwrap()["amount_msat"],
        serde_json::json!(0),
        "a pending zero stays a known zero"
    );
}

/// The persisted cursor: an entry at or below it whose group has no stored head is ignored, and
/// a fresh node starts from 0; a fresh group after the cursor creates one head.
#[test]
fn cln_newness_is_above_the_cursor_and_fresh_nodes_start_at_zero() {
    let (_p, mut conn) = open("cln_newness");
    assert_eq!(cln_payments_seen(&conn, NODE).unwrap(), 0);
    let t = 1_700_000_000;
    // A group at index 5 first (a gap): head created and cursor 5.
    let first = vec![cln_part(
        5,
        PaymentStatus::Succeeded,
        7,
        1,
        100,
        1,
        t,
        Some(t + 1),
        None,
    )];
    assert_eq!(
        cln_progress(&mut conn, &first, Mark::Newer, 100, false).seen,
        5
    );
    // Index 3 (below the cursor) for a different hash with no head is ignored, even above? no:
    let stale = vec![
        cln_part(
            3,
            PaymentStatus::Succeeded,
            8,
            1,
            100,
            1,
            t,
            Some(t + 1),
            None,
        ),
        cln_part(
            6,
            PaymentStatus::Succeeded,
            9,
            1,
            200,
            2,
            t + 1,
            Some(t + 2),
            None,
        ),
    ];
    let progress = cln_progress(&mut conn, &stale, Mark::Reread, 100, true);
    assert_eq!(progress.seen, 6);
    let hashes: Vec<String> = conn
        .prepare("SELECT payment_hash FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(hashes, [hash(7), hash(9)], "index 3 was below the cursor");
}

/// A group wider than CLN_PARTS_PER_GROUP becomes one `not_stored` tombstone head with no
/// parts, is filtered out of every list, count and summary, its later parts are ignored even
/// above the cursor, and the cursor keeps moving forwards.
#[test]
fn cln_group_over_the_part_limit_is_a_tombstone_not_shown() {
    let (_p, mut conn) = open("cln_parts_cap");
    let t = 1_700_000_000;
    let total = CLN_PARTS_PER_GROUP + 1;
    let rows: Vec<Payment> = (1..=total)
        .map(|i| {
            cln_part(
                i,
                PaymentStatus::InFlight,
                5,
                0,
                1_000,
                0,
                t + i as i64,
                None,
                None,
            )
        })
        .collect();
    let outcome = cln_progress(&mut conn, &rows, Mark::Newer, 100_000, false);
    assert_eq!((outcome.count, outcome.seen), (0, total));
    let (status, compacted): (String, i64) = conn
        .query_row(
            "SELECT status, compacted FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((status.as_str(), compacted), ("not_stored", 1));
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(progress(&conn, NODE, Kind::Payments).unwrap().count, 0);
    assert_eq!(summary(&conn, NODE).unwrap().payments, 0);
    assert!(
        summary(&conn, NODE).unwrap().capped,
        "the part cap shows capped"
    );
    assert!(
        list(&conn, NODE, &query(Filter::All, None, 50, true))
            .unwrap()
            .rows
            .is_empty(),
        "a tombstone is filtered out of every list and count"
    );
    assert_eq!(next_unfinished_cln_payments(&conn, NODE, 0).unwrap(), None);

    // A later part above the cursor is ignored: no parts, still a tombstone, cursor advances.
    let later = vec![cln_part(
        total + 1,
        PaymentStatus::Succeeded,
        5,
        0,
        1_000,
        1,
        t + total as i64 + 1,
        Some(t + total as i64 + 2),
        None,
    )];
    let progress = cln_progress(&mut conn, &later, Mark::Newer, 100_000, true);
    assert_eq!(progress.seen, total + 1);
    assert_eq!((progress.count, count(&conn, "ln_payment_parts")), (0, 0));
    let status: String = conn
        .query_row("SELECT status FROM ln_payments WHERE idx = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "not_stored");
}

/// At CLN_MAX_PART_ROWS the oldest open group is tombstoned and its parts deleted; the newer
/// group's parts fit, the tombstone is not shown, and the cursor still moves forwards.
#[test]
fn cln_part_row_cap_tombstones_the_oldest_open_group() {
    let (_p, mut conn) = open("cln_part_rows_cap");
    let t = 1_700_000_000;
    let old_a = vec![
        cln_part(1, PaymentStatus::InFlight, 1, 0, 1_000, 0, t, None, None),
        cln_part(
            2,
            PaymentStatus::InFlight,
            1,
            0,
            1_000,
            0,
            t + 1,
            None,
            None,
        ),
    ];
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &old_a,
        old_a.len() as u32,
        None,
        Mark::Newer,
        100,
        false,
        10,
        3,
    )
    .unwrap();
    let newer_b = vec![
        cln_part(
            3,
            PaymentStatus::InFlight,
            2,
            0,
            2_000,
            0,
            t + 2,
            None,
            None,
        ),
        cln_part(
            4,
            PaymentStatus::InFlight,
            2,
            0,
            2_000,
            0,
            t + 3,
            None,
            None,
        ),
    ];
    let progress = store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &newer_b,
        newer_b.len() as u32,
        None,
        Mark::Newer,
        100,
        false,
        10,
        3,
    )
    .unwrap();
    assert_eq!((progress.count, progress.seen), (1, 4));
    let a: (String, i64) = conn
        .query_row(
            "SELECT status, compacted FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(a, ("not_stored".into(), 1));
    let b: (String, i64) = conn
        .query_row(
            "SELECT status, compacted FROM ln_payments WHERE idx = 3",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(b, ("in_flight".into(), 0));
    let b_parts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_payment_parts WHERE payment_hash = ?1",
            [hash(2)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(b_parts, 2);
    assert_eq!(count(&conn, "ln_payment_parts"), 2);
    let listed = list(&conn, NODE, &query(Filter::All, None, 50, true)).unwrap();
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(listed.rows[0].cursor, format!("{}:p:3", t + 2));
    assert_eq!(summary(&conn, NODE).unwrap().payments, 1);
    assert!(summary(&conn, NODE).unwrap().capped);
}

/// At the head cap the oldest head with no pending part is evicted whole, whatever its
/// provisional status; while no head can be evicted (only heads with a pending part or
/// tombstoned heads) a new group is not stored and the history reports capped. The evicted
/// group's old indexes are ignored on a later page.
#[test]
fn cln_head_cap_evicts_the_oldest_terminal_head_and_reports_full_when_none_can_be() {
    let (_p, mut conn) = open("cln_head_cap");
    let t = 1_700_000_000;
    let dest = format!("02{}", "cc".repeat(32));
    let first = vec![
        cln_part(
            1,
            PaymentStatus::Succeeded,
            1,
            0,
            1_000,
            10,
            t,
            Some(t + 1),
            Some(dest.as_str()),
        ),
        cln_part(
            2,
            PaymentStatus::InFlight,
            2,
            1,
            1_000,
            0,
            t + 1,
            None,
            None,
        ),
    ];
    cln_progress(&mut conn, &first, Mark::Newer, 2, true);
    assert_eq!(count(&conn, "ln_payments"), 2);
    let third = vec![cln_part(
        3,
        PaymentStatus::Succeeded,
        3,
        0,
        2_000,
        20,
        t + 2,
        Some(t + 3),
        Some(dest.as_str()),
    )];
    cln_progress(&mut conn, &third, Mark::Newer, 2, true);
    let ids: Vec<u64> = conn
        .prepare("SELECT idx FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, [2, 3], "oldest terminal head 1 was evicted whole");
    // The evicted head's old index 1 at or below the cursor is ignored on a reread page.
    let stale = vec![
        cln_part(
            1,
            PaymentStatus::Succeeded,
            1,
            0,
            1_000,
            10,
            t,
            Some(t + 1),
            Some(dest.as_str()),
        ),
        cln_part(
            2,
            PaymentStatus::InFlight,
            2,
            1,
            1_000,
            0,
            t + 1,
            None,
            None,
        ),
    ];
    assert_eq!(
        cln_progress(&mut conn, &stale, Mark::Reread, 2, true).count,
        2
    );
    let ids: Vec<u64> = conn
        .prepare("SELECT idx FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, [2, 3], "the evicted head did not come back");

    // A fresh DB with only an open head: the cap cannot evict it, so the new open group is
    // not stored and the history is marked capped.
    let (_p2, mut conn) = open("cln_head_cap_full");
    let open_a = vec![cln_part(
        1,
        PaymentStatus::InFlight,
        11,
        0,
        1_000,
        0,
        t,
        None,
        None,
    )];
    cln_progress(&mut conn, &open_a, Mark::Newer, 1, false);
    let open_b = vec![cln_part(
        2,
        PaymentStatus::InFlight,
        12,
        0,
        2_000,
        0,
        t + 1,
        None,
        None,
    )];
    let progress = cln_progress(&mut conn, &open_b, Mark::Newer, 1, false);
    assert_eq!((progress.count, progress.seen), (1, 2));
    let ids: Vec<u64> = conn
        .prepare("SELECT idx FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, [1], "the new group was not stored");
    assert!(summary(&conn, NODE).unwrap().capped);
    assert_eq!(
        next_unfinished_cln_payments(&conn, NODE, 0).unwrap(),
        Some(1)
    );
}

/// At the head cap exactly the newest groups are kept whatever their result: failed and
/// succeeded groups interleaved in several orders keep the newest `max_rows` ones, and the
/// evicted groups' parts are gone with them.
#[test]
fn cln_head_cap_keeps_the_newest_groups_whatever_their_result() {
    let patterns = [
        "FFFFFFFFSSS".to_string(),
        "FFFS".repeat(6),
        "SFFF".repeat(6),
        "SSSF".repeat(6),
        "S".repeat(12),
    ];
    for kinds in patterns {
        let (_p, mut conn) = open("cln_newest");
        cln_catch_up(&mut conn, &kinds, 4, 6);
        let n = kinds.len() as u64;
        let expected: Vec<(u64, String)> = kinds
            .chars()
            .enumerate()
            .filter(|(i, _)| (i + 1) as u64 > n - 6)
            .map(|(i, k)| {
                let status = if k == 'S' { "succeeded" } else { "failed" };
                (i as u64 + 1, status.to_string())
            })
            .collect();
        assert_eq!(cln_heads(&conn), expected, "orders: {kinds}");
        assert_eq!(
            count(&conn, "ln_payment_parts"),
            0,
            "no part of a kept or evicted group is left behind: {kinds}"
        );
    }
}

/// A group with a pending part is never evicted, even the oldest at the cap: the oldest
/// pending groups stay and the newest groups without one fill the rest; a pending part on a
/// head that already says succeeded keeps that group too.
#[test]
fn cln_head_cap_never_evicts_a_group_with_a_pending_part() {
    let (_p, mut conn) = open("cln_pending_oldest");
    cln_catch_up(&mut conn, "PPFFFFFFFFFFSSSS", 4, 6);
    assert_eq!(
        cln_heads(&conn),
        vec![
            (1, "in_flight".to_string()),
            (2, "in_flight".to_string()),
            (13, "succeeded".to_string()),
            (14, "succeeded".to_string()),
            (15, "succeeded".to_string()),
            (16, "succeeded".to_string()),
        ],
        "the oldest pending groups stay and the newest fill the rest"
    );
    let pending: u64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_payment_parts WHERE status = 'in_flight'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 2, "the pending parts of groups 1 and 2 stay");

    let (_p2, mut conn) = open("cln_pending_succeeded");
    let t = 1_700_000_000;
    let mixed = [
        cln_part(
            1,
            PaymentStatus::Succeeded,
            7,
            1,
            100,
            1,
            t,
            Some(t + 1),
            None,
        ),
        cln_part(2, PaymentStatus::InFlight, 7, 1, 100, 0, t + 1, None, None),
    ];
    cln_progress(&mut conn, &mixed, Mark::Newer, 2, false);
    let next = [cln_part(
        3,
        PaymentStatus::Succeeded,
        8,
        1,
        200,
        2,
        t + 2,
        Some(t + 3),
        None,
    )];
    cln_progress(&mut conn, &next, Mark::Newer, 2, true);
    let newest = [cln_part(
        4,
        PaymentStatus::Succeeded,
        9,
        1,
        300,
        3,
        t + 4,
        Some(t + 5),
        None,
    )];
    cln_progress(&mut conn, &newest, Mark::Newer, 2, true);
    assert_eq!(
        cln_heads(&conn),
        vec![(1, "succeeded".to_string()), (4, "succeeded".to_string())],
        "the oldest group with a pending part stayed; group 2 was evicted"
    );
    let parts: Vec<u64> = conn
        .prepare("SELECT idx FROM ln_payment_parts ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        parts,
        [1, 2],
        "the completed and the pending part of group 1 stay"
    );
}

/// Evicted groups never come back when the whole list is read again, and a later retry of an
/// evicted failed group above the cursor opens one new head with the right amount and fee.
#[test]
fn cln_evicted_groups_stay_evicted_on_a_reread_and_a_retry_opens_one_head() {
    let (_p, mut conn) = open("cln_reread_retry");
    let kinds = "FFFS".repeat(6);
    cln_catch_up(&mut conn, &kinds, 4, 6);
    let before = cln_heads(&conn);
    assert_eq!(before.len(), 6, "the cap kept six heads");
    assert_eq!(before.first().unwrap().0, 19, "the newest six");
    assert_eq!(cln_payments_seen(&conn, NODE).unwrap(), 24);

    // A second full read: every original entry is at or below the cursor, nothing returns.
    let all = cln_groups(&kinds);
    let progress = cln_progress(&mut conn, &all, Mark::Reread, 6, true);
    assert_eq!(progress.seen, 24);
    assert_eq!(
        cln_heads(&conn),
        before,
        "no evicted payment came back on a full reread"
    );

    // A late retry of an evicted failed group (group 2, hash tag 2) above the cursor.
    let retry = cln_part(
        25,
        PaymentStatus::Succeeded,
        2,
        0,
        9_000,
        2,
        1_300,
        Some(1_301),
        None,
    );
    let progress = cln_progress(&mut conn, &[retry], Mark::Newer, 6, true);
    assert_eq!(progress.seen, 25);
    let (heads, idx, amount, fee, status): (u64, u64, u64, u64, String) = conn
        .query_row(
            "SELECT COUNT(*), MAX(idx), SUM(amount_msat), SUM(fee_msat), MAX(status) \
             FROM ln_payments WHERE payment_hash = ?1 AND groupid = '0'",
            [hash(2)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (heads, idx, amount, fee, status.as_str()),
        (1, 25, 9_000, 2, "succeeded"),
        "the retry opens one new head with the right sum"
    );
}

/// A tombstone is not evicted at the head cap: it keeps ignoring its group's later parts, which
/// would otherwise open a head with partial totals.
#[test]
fn cln_head_cap_keeps_a_tombstone_so_later_parts_stay_ignored() {
    let (_p, mut conn) = open("cln_head_cap_tombstone");
    let part = |idx: u64, tag: u64| {
        let t = 1_000 + idx as i64;
        cln_part(
            idx,
            PaymentStatus::Succeeded,
            tag,
            0,
            1_000,
            1,
            t,
            Some(t + 20),
            None,
        )
    };
    // Group 1 has three parts with room for two; groups 2 and 3 then exceed a head cap of 2;
    // index 6 is one more part of group 1.
    for row in [
        part(1, 1),
        part(2, 1),
        part(3, 1),
        part(4, 2),
        part(5, 3),
        part(6, 1),
    ] {
        store_cln_payments_with_limits(
            &mut conn,
            NODE,
            &[row],
            1,
            None,
            Mark::Newer,
            2,
            false,
            2,
            100,
        )
        .unwrap();
    }
    assert_eq!(
        cln_heads(&conn),
        [(1, "not_stored".to_string()), (5, "succeeded".to_string())]
    );
}

/// A Core Lightning open invoice a checked reread proves absent is stored `deleted_unknown`
/// (never `canceled`), leaves `waiting` and `next_unfinished` at once, and shows in the history
/// as a neutral deleted invoice at its creation time.
/// Findings 1: a stored in-flight part that later turns failed must not stay pending when the
/// group already keeps another failed part, and one failing while another succeeds must let
/// the head compact.
#[test]
fn two_in_flight_parts_that_both_fail_or_one_succeeds_leave_no_pending_part() {
    let (_p, mut conn) = open("both_fail");
    let t = 1_700_000_000;
    let a = cln_part(1, PaymentStatus::InFlight, 7, 1, 50, 0, t, None, None);
    let b = cln_part(2, PaymentStatus::InFlight, 7, 1, 50, 0, t, None, None);
    cln_progress(&mut conn, &[a.clone(), b.clone()], Mark::Newer, 1000, true);
    let (mut fa, mut fb) = (a.clone(), b.clone());
    fa.status = PaymentStatus::Failed;
    fb.status = PaymentStatus::Failed;
    cln_progress(&mut conn, &[fa, fb], Mark::Reread, 1000, true);
    seal_cln_payments(&mut conn, NODE).unwrap();
    let head: (String, i64) = conn
        .query_row("SELECT status, compacted FROM ln_payments", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(head, ("failed".to_string(), 1));
    assert_eq!(next_unfinished_cln_payments(&conn, NODE, 0).unwrap(), None);

    let (_p2, mut conn) = open("one_fails");
    cln_progress(&mut conn, &[a.clone(), b], Mark::Newer, 1000, true);
    let (mut fa, mut sb) = (
        a,
        cln_part(
            2,
            PaymentStatus::Succeeded,
            7,
            1,
            50,
            1,
            t,
            Some(t + 9),
            None,
        ),
    );
    fa.status = PaymentStatus::Failed;
    sb.status = PaymentStatus::Succeeded;
    cln_progress(&mut conn, &[fa, sb], Mark::Reread, 1000, true);
    seal_cln_payments(&mut conn, NODE).unwrap();
    let head: (String, i64, i64, i64) = conn
        .query_row(
            "SELECT status, amount_msat, fee_msat, compacted FROM ln_payments",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(head, ("succeeded".into(), 50, 1, 1));
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(next_unfinished_cln_payments(&conn, NODE, 0).unwrap(), None);
}

/// Finding 2 (D62's 2026-12-22 amendment): during catch-up a succeeded group compacts once a
/// later page holds an entry created strictly after its earliest completion, so the part cap
/// never hides honest succeeded payments on a long first catch-up; when the cap does tombstone
/// a group the history is marked capped.
#[test]
fn catch_up_part_cap_does_not_hide_succeeded_payments() {
    let (_p, mut conn) = open("catch_up");
    let t = 1_700_000_000;
    let mut idx = 0;
    for g in 0..6u64 {
        idx += 1;
        let f = cln_part(
            idx,
            PaymentStatus::Failed,
            100 + g,
            1,
            10,
            0,
            t + idx as i64,
            None,
            None,
        );
        idx += 1;
        let s = cln_part(
            idx,
            PaymentStatus::Succeeded,
            100 + g,
            1,
            10,
            1,
            t + idx as i64,
            Some(t + idx as i64),
            None,
        );
        store_cln_payments_with_limits(
            &mut conn,
            NODE,
            &[f, s],
            2,
            None,
            Mark::Newer,
            1000,
            false,
            4096,
            6,
        )
        .unwrap();
    }
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &[],
        0,
        None,
        Mark::Newer,
        1000,
        true,
        4096,
        6,
    )
    .unwrap();
    seal_cln_payments(&mut conn, NODE).unwrap();
    let hidden: u64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_payments WHERE status = 'not_stored'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hidden, 0);
    assert!(!summary(&conn, NODE).unwrap().capped);
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(progress(&conn, NODE, Kind::Payments).unwrap().count, 6);

    // A group over the per-group cap still tombstones and marks the history capped.
    let (_p2, mut conn) = open("part_cap_capped");
    let rows: Vec<Payment> = (1..=4)
        .map(|i| {
            cln_part(
                i,
                PaymentStatus::InFlight,
                100,
                0,
                10,
                0,
                t + i as i64,
                None,
                None,
            )
        })
        .collect();
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &rows[..2],
        2,
        None,
        Mark::Newer,
        1000,
        false,
        2,
        100,
    )
    .unwrap();
    assert!(!summary(&conn, NODE).unwrap().capped);
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &rows[2..],
        2,
        None,
        Mark::Newer,
        1000,
        false,
        2,
        100,
    )
    .unwrap();
    assert!(
        summary(&conn, NODE).unwrap().capped,
        "the part cap shows capped"
    );
}

/// At the part-row cap the oldest all-failed group is deleted whole (head and parts), not
/// tombstoned; tombstones would fill the head slots instead. A really pending group older
/// than every failed group is never deleted: the oldest all-failed group above it goes.
#[test]
fn cln_part_row_cap_deletes_the_oldest_all_failed_group_whole() {
    let (_p, mut conn) = open("cln_part_cap_failed");
    let t = 1_700_000_000;
    for g in 1..=15u64 {
        let rows = [cln_part(
            g,
            PaymentStatus::Failed,
            g,
            0,
            1_000,
            0,
            t + g as i64,
            None,
            None,
        )];
        store_cln_payments_with_limits(
            &mut conn,
            NODE,
            &rows,
            1,
            None,
            Mark::Newer,
            100,
            false,
            4_096,
            10,
        )
        .unwrap();
    }
    assert_eq!(
        cln_heads(&conn),
        (6..=15)
            .map(|i| (i, "in_flight".to_string()))
            .collect::<Vec<_>>(),
        "the oldest five all-failed groups were deleted whole, leaving no tombstone"
    );
    assert_eq!(count(&conn, "ln_payments"), 10);
    assert_eq!(count(&conn, "ln_payment_parts"), 10);
    assert!(summary(&conn, NODE).unwrap().capped);

    let (_p2, mut conn) = open("cln_part_cap_pending");
    let pending = [cln_part(
        1,
        PaymentStatus::InFlight,
        1,
        0,
        500,
        0,
        t,
        None,
        None,
    )];
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &pending,
        1,
        None,
        Mark::Newer,
        100,
        false,
        4_096,
        10,
    )
    .unwrap();
    for g in 2..=13u64 {
        let rows = [cln_part(
            g,
            PaymentStatus::Failed,
            g,
            0,
            1_000,
            0,
            t + g as i64,
            None,
            None,
        )];
        store_cln_payments_with_limits(
            &mut conn,
            NODE,
            &rows,
            1,
            None,
            Mark::Newer,
            100,
            false,
            4_096,
            10,
        )
        .unwrap();
    }
    let expected: Vec<(u64, String)> = std::iter::once((1, "in_flight".to_string()))
        .chain((5..=13).map(|i| (i, "in_flight".to_string())))
        .collect();
    assert_eq!(
        cln_heads(&conn),
        expected,
        "the pending group stays and the oldest failed groups went whole"
    );
    assert_eq!(count(&conn, "ln_payments"), 10);
    assert_eq!(count(&conn, "ln_payment_parts"), 10);
    let pending_left: u64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_payment_parts WHERE payment_hash = ?1",
            [hash(1)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending_left, 1, "the pending part is still stored");
}

/// At the part-row cap the group receiving the part is never the one deleted, even when it is
/// the only all-failed group: its new part always has a head.
#[test]
fn cln_part_row_cap_never_deletes_the_group_being_stored() {
    let (_p, mut conn) = open("cln_part_cap_current");
    let mut rows = cln_groups("PFP");
    // A successful retry of group 2, the only all-failed group, arrives at the cap.
    rows.push(cln_part(
        4,
        PaymentStatus::Succeeded,
        2,
        0,
        9_000,
        2,
        1_040,
        Some(1_041),
        None,
    ));
    for row in rows {
        store_cln_payments_with_limits(
            &mut conn,
            NODE,
            &[row],
            1,
            None,
            Mark::Newer,
            100,
            false,
            4_096,
            3,
        )
        .unwrap();
    }
    let orphans: u64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_payment_parts x WHERE NOT EXISTS (SELECT 1 FROM ln_payments p \
               WHERE p.payment_hash = x.payment_hash AND p.groupid = x.groupid)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0, "every stored part has its head");
    assert!(
        cln_heads(&conn).contains(&(2, "succeeded".to_string())),
        "the retried group is stored: {:?}",
        cln_heads(&conn)
    );
}

/// The node purge (`bind_node` for another node, `forget` for removal or rescan) deletes
/// `ln_payment_parts` and `ln_cln_payments_seen` with the other `ln_` rows (D62).
#[test]
fn cln_parts_and_cursor_are_purged_with_the_node() {
    let (_p, mut conn) = open("cln_purge");
    let t = 1_700_000_000;
    let part = cln_part(1, PaymentStatus::InFlight, 3, 7, 1_000, 0, t, None, None);
    cln_progress(&mut conn, &[part], Mark::Newer, 100, false);
    assert_eq!(count(&conn, "ln_payment_parts"), 1);
    assert!(cln_payments_seen(&conn, NODE).unwrap() > 0);
    let other = format!("03{}", "d".repeat(64));
    assert_eq!(bind_node(&mut conn, &other).unwrap(), 2, "head and part");
    assert_eq!(count(&conn, "ln_payments"), 0);
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(cln_payments_seen(&conn, &other).unwrap(), 0);
    let ln_meta: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = 'ln_cln_payments_seen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ln_meta, 0);
    // forget does the same.
    let part = cln_part(1, PaymentStatus::InFlight, 3, 7, 1_000, 0, t, None, None);
    cln_progress(&mut conn, &[part], Mark::Newer, 100, false);
    assert_eq!(forget(&mut conn).unwrap(), 2);
    assert_eq!(count(&conn, "ln_payment_parts"), 0);
    assert_eq!(cln_payments_seen(&conn, &other).unwrap(), 0);
}

/// A skipped raw entry (raw page count above the kept rows) writes the `ln_` note key in the
/// page's transaction; the summary reports it, and `bind_node` / `forget` delete it with the
/// other `ln_` metadata.
#[test]
fn cln_skipped_page_sets_the_inexact_summary_and_purges_clear_it() {
    let (_p, mut conn) = open("cln_inexact");
    let t = 1_700_000_000;
    let rows = [cln_part(
        1,
        PaymentStatus::Succeeded,
        1,
        0,
        1_000,
        10,
        t,
        Some(t + 1),
        None,
    )];
    assert!(!summary(&conn, NODE).unwrap().payments_inexact);
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &rows,
        rows.len() as u32,
        None,
        Mark::Newer,
        100,
        true,
        4_096,
        100,
    )
    .unwrap();
    assert!(
        !summary(&conn, NODE).unwrap().payments_inexact,
        "no skip, no note"
    );

    // The page's raw count is 2 with one kept row: an entry without an exact amount was skipped.
    store_cln_payments_with_limits(
        &mut conn,
        NODE,
        &rows,
        2,
        None,
        Mark::Newer,
        100,
        true,
        4_096,
        100,
    )
    .unwrap();
    assert!(summary(&conn, NODE).unwrap().payments_inexact);
    let stored: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [CLN_PAYMENTS_INEXACT_KEY],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, "1");

    let other = format!("03{}", "e".repeat(64));
    bind_node(&mut conn, &other).unwrap();
    assert!(!summary(&conn, &other).unwrap().payments_inexact);
    let keys: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = ?1",
            [CLN_PAYMENTS_INEXACT_KEY],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(keys, 0, "node change removes the note");

    store_cln_payments_with_limits(
        &mut conn,
        &other,
        &rows,
        2,
        None,
        Mark::Newer,
        100,
        true,
        4_096,
        100,
    )
    .unwrap();
    assert!(summary(&conn, &other).unwrap().payments_inexact);
    forget(&mut conn).unwrap();
    assert!(!summary(&conn, &other).unwrap().payments_inexact);
    let keys: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = ?1",
            [CLN_PAYMENTS_INEXACT_KEY],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(keys, 0, "forget removes the note");
}

#[test]
fn a_deleted_unknown_invoice_is_listed_as_deleted_unknown_and_never_as_canceled() {
    let (_p, mut conn) = open("deleted_unknown");
    let t = 1_700_000_000;
    put(
        &mut conn,
        Batch::Invoices(vec![invoice(1, t, InvoiceStatus::Open, 7)]),
    );
    assert_eq!(
        deleted_absent(&conn, NODE, 1, None, &[]).unwrap(),
        1,
        "a checked reread proving the open row absent marks it deleted"
    );
    let status: String = conn
        .query_row("SELECT status FROM ln_invoices WHERE idx = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "deleted_unknown", "never canceled");
    assert!(
        waiting(&conn, NODE, t + 1).unwrap().is_empty(),
        "Pending excludes it at once, even before expiry"
    );
    assert_eq!(
        next_unfinished(&conn, NODE, Kind::Invoices, 0).unwrap(),
        None,
        "the reread stops visiting it"
    );
    let all = list(&conn, NODE, &query(Filter::All, None, 50, true)).unwrap();
    assert_eq!(all.rows.len(), 1);
    let row = &all.rows[0];
    assert_eq!(
        (row.kind, row.status, row.amount_msat, row.time),
        ("invoice", "deleted_unknown", Some(2_000), t - 10),
        "the Lightning history shows it at its creation time, neutral"
    );
    assert_eq!(row.memo.as_deref(), Some("invoice 1"));
    assert_eq!(row.fee_msat, None);
    let received = list(&conn, NODE, &query(Filter::Received, None, 50, true)).unwrap();
    assert!(
        received.rows.is_empty(),
        "Received does not claim it was paid"
    );
}

// The re-read of an unfinished entry takes its final figures too: a payment's fee is only known
// once it succeeded, an invoice's amount is what was paid.
#[test]
fn a_reread_takes_the_final_fee_and_amounts() {
    let (_p, mut conn) = open("final_figures");
    let t = 1_700_000_000;
    let mut p = payment(1, t, PaymentStatus::InFlight, 1);
    p.fee_msat = 0;
    let mut i = invoice(1, t, InvoiceStatus::Open, 2);
    put(&mut conn, Batch::Payments(vec![p.clone()]));
    put(&mut conn, Batch::Invoices(vec![i.clone()]));
    (p.status, p.settled) = (PaymentStatus::Succeeded, Some(t + 1));
    (p.fee_msat, p.amount_msat) = (42, 999);
    (i.status, i.settled) = (InvoiceStatus::Settled, Some(t + 2));
    i.amount_msat = 2_500;
    for batch in [Batch::Payments(vec![p]), Batch::Invoices(vec![i])] {
        store(&mut conn, NODE, &batch, Mark::Reread, CAP).unwrap();
    }
    let rows = list(&conn, NODE, &query(Filter::All, None, 50, false))
        .unwrap()
        .rows;
    let got: Vec<_> = rows.iter().map(|r| (r.amount_msat, r.fee_msat)).collect();
    assert_eq!(got, [(Some(2_500), None), (Some(999), Some(42))]);
}

// A failed attempt to pay one's own invoice does not hide the money someone else then paid.
#[test]
fn a_failed_self_payment_keeps_the_received_invoice() {
    let (_p, mut conn) = open("failed_self");
    let t = 1_700_000_000;
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, t, PaymentStatus::Failed, 500)]),
    );
    put(
        &mut conn,
        Batch::Invoices(vec![invoice(1, t + 9, InvoiceStatus::Settled, 500)]),
    );
    let rows = kinds(&list(&conn, NODE, &query(Filter::Received, None, 50, false)).unwrap());
    assert_eq!(rows, ["r1"]);
}
