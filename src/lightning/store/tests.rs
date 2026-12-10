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
    // reconcile: nothing to do with a node configured; everything goes without one.
    put(
        &mut conn,
        Batch::Payments(vec![payment(1, 1_700_000_000, PaymentStatus::Succeeded, 1)]),
    );
    reconcile(&mut conn, true).unwrap();
    assert_eq!(count(&conn, "ln_payments"), 1);
    reconcile(&mut conn, false).unwrap();
    assert_eq!(count(&conn, "ln_payments"), 0);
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
