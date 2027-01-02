//! Your Lightning node's payments and invoices in `history.db` (schema v10, D46; the memo index v11, D47; its channel txs v12, D48, `crate::lightning::channels`; Core Lightning's grouped
//! payment heads and parts v16, D62): what the sync writes ([`store`], [`store_cln_payments`],
//! [`seal_cln_payments`], [`cancel_absent`], [`deleted_absent`], [`fail_retried`], [`bind_node`],
//! [`forget`]) and what the Activity feed reads ([`list`],
//! [`waiting`]; D58) and the live view ([`latest`]). [`same_numbering`] and
//! [`same_cln_payments`] hold the proof that a node renumbered or rebuilt its lists, so the
//! sync stops writing before it would miss new entries or cancel/delete stored open invoices;
//! a proof changes nothing in the database and only a rescan from scratch purges it.
//!
//! **Core Lightning's payment model (D62 choice 5).** `Cln` lists one entry per route attempt or
//! MPP part. [`store_cln_payments`] groups the parts by `(node_pubkey, payment_hash, groupid)`
//! into one `ln_payments` head per payment and keeps the live parts in `ln_payment_parts` while
//! the group is open. The internal `not_stored` status marks a tombstone head (a group wider than
//! [`CLN_PARTS_PER_GROUP`] or an open group tombstoned at [`CLN_MAX_PART_ROWS`]): it is filtered
//! out of every list, count and summary, ignores later parts, and a part-cap deletion or tombstone
//! marks the history capped. At the part cap the oldest all-failed group other than the one being
//! stored is deleted whole instead of tombstoned, so tombstones do not fill the head cap; above
//! `MAX_ROWS` the oldest head with no pending part, whatever its provisional status, is evicted
//! whole, so the newest groups are kept whatever their result. [`CLN_PAYMENTS_SEEN_KEY`] is the
//! persisted high-water cursor; entries at or below it with no stored head are never resurrected,
//! and a skipped unamountable entry still advances it
//! through the node's raw page index. The skipped-amount note is stored in the same page's
//! transaction under [`CLN_PAYMENTS_INEXACT_KEY`] and removed by the `ln_` purge, so the summary
//! keeps reporting it after a restart. A stored in-flight part that turns failed while another
//! failed part is kept is deleted (failed parts add nothing, so it cannot stay pending). During
//! catch-up a succeeded group compacts once a fetched page holds an entry created strictly after
//! its earliest completion (D62's 2026-12-22 amendment); otherwise compaction waits for the end
//! of the node's list. Grouping and compaction recompute only touched heads; LND rows keep
//! `groupid` NULL and never use parts. A head's amount is the checked sum of the complete parts
//! once any part succeeded; while none has, it is the checked sum of the pending parts (retried
//! failures add nothing). A group with no pending part (all failed, waiting for its seal or
//! sealed failed) has no known amount: the list sends `amount_msat: null`, never 0, while a
//! pending part of 0 msat remains a known zero.
//!
//! **One node at a time.** Rows are keyed `(node_pubkey, index)` and the `meta` key
//! [`NODE_KEY`] names the node they belong to — the pubkey the sync last saw. A sync
//! for a different pubkey first deletes every row ([`bind_node`]); removing the node in
//! Settings ([`forget`], after the vault write and a `pending_forget` mark naming `lightning`,
//! D44's order) or finding no node configured at unlock ([`reconcile`], only when that mark
//! names `lightning`; an unmarked history is refused by `storage::access::check_listed`)
//! deletes them all. `secure_delete` (on for every connection, see `store::open`) overwrites
//! what is deleted.
//!
//! **What a row means** is decided here, in SQL, at read time:
//! - *sent* — a payment (failed ones only when asked: `failed`);
//! - *received* — a settled invoice, unless one of your own payments paid it;
//! - *to yourself* — a payment whose hash is one of your invoices' or whose destination is your
//!   own node: one row, your invoice's memo when there is one, and the invoice is not listed
//!   again.
//!
//! **Paging** is newest first by `(time, kind, index)` — a payment's time is when it was made,
//! a received invoice's when it was settled; at the same second a payment sorts before an
//! invoice. Each table is read along its own `(node_pubkey, time, idx)` index up to the page
//! size, and the two are merged here: a page costs O(page). The cursor is `time:kind:index`
//! of the last row (`kind` = `p` or `i`), parsed strictly ([`LnCursor::parse`]); the Activity
//! feed carries it as its Lightning part (`crate::wallet::feed`, D58).

use crate::lightning::history::{
    Batch, HistorySummary, InvoiceStatus, Kind, MAX_INDEX, MAX_MSAT, MAX_ROWS, Payment,
    PaymentStatus,
};
use crate::wallet::transactions::BadRequest;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;

/// The `meta` key naming the node whose rows are stored.
pub const NODE_KEY: &str = "ln_node";

/// The `meta` key holding the highest Core Lightning created index ever processed (D62
/// choice 5), stored or not; absent = 0. It is the newer pass's position because compaction
/// deletes part indexes, and it is purged with the node's other `ln_` keys.
pub const CLN_PAYMENTS_SEEN_KEY: &str = "ln_cln_payments_seen";

/// The `meta` key saying a Core Lightning payment page skipped an entry without an exact amount
/// or fee (D62 choice 4), so the stored history is missing it; absent = false. Written in the
/// page's transaction when the raw count exceeds the kept rows, reported by [`HistorySummary`]
/// and deleted with the other `ln_` keys on rescan, node change or removal.
pub const CLN_PAYMENTS_INEXACT_KEY: &str = "ln_cln_payments_inexact";

/// Most open Core Lightning payment parts kept for one group (D62 choice 5): pending and
/// complete parts together; failed parts are capped at one separately. xpay sets six parts
/// only for a destination missing from the gossip map, and leaves an announced destination to
/// askrene, whose `getroutes` default is 100 routes per call; CLN's HTLC ceiling is 483 per
/// channel (30 by default). 4,096 is more than eight full channels at that protocol maximum
/// and more than forty askrene calls, so an honest large MPP on a personal node fits. A wider
/// group becomes a `not_stored` tombstone head (`compacted = 1`, no parts), never partial
/// totals. Cost: at most 4,096 part rows (~413 bytes each with the primary key ≈ 1.7 MB) for
/// one group; [`CLN_MAX_PART_ROWS`] bounds all groups together.
pub const CLN_PARTS_PER_GROUP: u64 = 4_096;

/// Hard cap on `ln_payment_parts` rows across all open Core Lightning payment groups (D62
/// choice 5). At rest it is zero: every succeeded or failed-sealed group has deleted its
/// parts. At the cap the oldest all-failed group other than the one being stored is deleted
/// whole (head and parts) so a tombstone does not occupy a `MAX_ROWS` place; when there is none,
/// the oldest open group is tombstoned and its parts deleted, so no group is ever shown with
/// partial totals. Cost: 100,000 rows × ~413 bytes with the primary key ≈ 41.3 MB, measured in
/// plain SQLite (SQLCipher a little more); with `ln_payments`' 100,000 rows (≈ 690 bytes each
/// with its three indexes ≈ 69.3 MB) the two caps allow at most about 111 MB, while the ordinary
/// resting history of 100,000 payments is about 69 MB.
pub const CLN_MAX_PART_ROWS: u64 = 100_000;

/// Most open invoices listed as "waiting to be paid".
pub const MAX_WAITING: u32 = 50;

/// The `meta` key that records how far the older entries of `kind` were fetched: absent =
/// still fetching, `done` = from the beginning, `capped` = stopped at the row cap.
fn older_key(kind: Kind) -> String {
    format!("ln_older_{}", kind.name())
}

fn table(kind: Kind) -> &'static str {
    match kind {
        Kind::Payments => "ln_payments",
        Kind::Invoices => "ln_invoices",
    }
}

// ---------- the sync's side ----------

/// What is stored of one kind.
#[derive(Debug, Default, PartialEq)]
pub struct Progress {
    pub count: u64,
    /// The highest index stored (0 = none).
    pub max_index: u64,
    /// The lowest index stored (0 = none).
    pub min_index: u64,
    /// The older entries were all fetched (or the cap reached).
    pub backfilled: bool,
}

/// How far `kind`'s copy is.
pub fn progress(conn: &Connection, pubkey: &str, kind: Kind) -> Result<Progress, Box<dyn Error>> {
    let (count, max_index, min_index): (u64, u64, u64) = conn.query_row(
        &format!(
            "SELECT COUNT(*), COALESCE(MAX(idx), 0), COALESCE(MIN(idx), 0) FROM {} \
             WHERE node_pubkey = ?1 AND status != 'not_stored'",
            table(kind)
        ),
        [pubkey],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let backfilled = meta(conn, &older_key(kind))?.is_some();
    Ok(Progress {
        count,
        max_index,
        min_index,
        backfilled,
    })
}

/// The status of the highest stored row of `kind` (`None` when there is none).
fn top_status(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
) -> Result<Option<String>, Box<dyn Error>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT status FROM {} WHERE node_pubkey = ?1 ORDER BY idx DESC LIMIT 1",
                table(kind)
            ),
            [pubkey],
            |row| row.get(0),
        )
        .optional()?)
}

/// Is the highest stored invoice canceled? Native SQLite can reuse its index after a backend
/// that deletes canceled invoices drops one (LND), so this is the one stored position that can
/// hide a distinct newer invoice.
pub fn top_invoice_canceled(conn: &Connection, pubkey: &str) -> Result<bool, Box<dyn Error>> {
    Ok(top_status(conn, pubkey, Kind::Invoices)?.as_deref() == Some("canceled"))
}

/// Is the highest stored payment a failed one? LND's native SQLite store deletes a failed
/// payment before a retry and can give the retry the same index, so only then can the stored
/// top hide a newer try.
pub fn top_payment_failed(conn: &Connection, pubkey: &str) -> Result<bool, Box<dyn Error>> {
    Ok(top_status(conn, pubkey, Kind::Payments)?.as_deref() == Some("failed"))
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>, Box<dyn Error>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// How far Core Lightning's payment history was paged: the highest created index ever
/// processed (D62 choice 5), whether or not it was stored. A fresh node starts at 0.
pub fn cln_payments_seen(_conn: &Connection, _pubkey: &str) -> Result<u64, Box<dyn Error>> {
    match meta(_conn, CLN_PAYMENTS_SEEN_KEY)? {
        None => Ok(0),
        Some(text) => text.parse::<u64>().map_err(|_| {
            "the stored Core Lightning payment position isn't a number, so the history isn't readable"
                .into()
        }),
    }
}

fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

/// Which page a [`store`] call writes — what it tells about the older entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Entries after the highest stored: the oldest are dropped beyond the row cap.
    Newer,
    /// A full page of older entries: more may come.
    Older,
    /// The last (short) page of older entries: the beginning is reached.
    Beginning,
    /// Entries read again to catch changes: unfinished entries, or the top invoice range while
    /// its highest stored row is canceled. Fresh indexes are stored while there is room; at the
    /// cap they are ignored and logged as `history full`.
    Reread,
}

/// Which of this page's indexes are already stored, in one query. `indexes` is a checked page,
/// so the parameter list is bounded by the Lightning page-size limit.
fn stored_indexes(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
    indexes: &[u64],
) -> Result<HashSet<u64>, Box<dyn Error>> {
    if indexes.is_empty() {
        return Ok(HashSet::new());
    }
    let mut sql = format!(
        "SELECT idx FROM {} WHERE node_pubkey = ? AND idx IN (",
        table(kind)
    );
    sql.push_str(&vec!["?"; indexes.len()].join(","));
    sql.push(')');
    let mut values: Vec<&dyn rusqlite::ToSql> = vec![&pubkey];
    values.extend(indexes.iter().map(|index| index as &dyn rusqlite::ToSql));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values), |r| r.get(0))?;
    Ok(rows.collect::<Result<HashSet<_>, _>>()?)
}

/// Store a page (insert, or update what changed — a status, a settle time), in one SQL
/// transaction. At most `max_rows` rows of the kind stay: beyond it the lowest indexes go and
/// the older entries are marked as capped (no more are fetched). A reread also accepts fresh
/// indexes while there is room. At the cap it still updates known rows, but logs `history full`
/// and ignores fresh ones rather than dropping a stored row to make room. Returns the progress.
pub fn store(
    conn: &mut Connection,
    pubkey: &str,
    batch: &Batch,
    mark: Mark,
    max_rows: u64,
) -> Result<Progress, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let allow_insert = mark != Mark::Reread;
    let kind = match batch {
        Batch::Payments(_) => Kind::Payments,
        Batch::Invoices(_) => Kind::Invoices,
    };
    let (known, mut count) = if allow_insert {
        (HashSet::new(), 0)
    } else {
        (
            stored_indexes(&sql, pubkey, kind, &batch.indexes())?,
            progress(&sql, pubkey, kind)?.count,
        )
    };
    let mut reread_full = false;
    match batch {
        Batch::Payments(rows) => {
            let mut put = sql.prepare_cached(
                "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
                   status, created, settled, destination) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 \
                 WHERE ?10 OR EXISTS (SELECT 1 FROM ln_payments \
                                      WHERE node_pubkey = ?1 AND idx = ?2) \
                 ON CONFLICT (node_pubkey, idx) DO UPDATE SET \
                   payment_hash = excluded.payment_hash, amount_msat = excluded.amount_msat, \
                   fee_msat = excluded.fee_msat, status = excluded.status, \
                   created = excluded.created, settled = excluded.settled, \
                   destination = excluded.destination",
            )?;
            for p in rows {
                let is_known = known.contains(&p.index);
                let allow_row = allow_insert || is_known || count < max_rows;
                let written = put.execute(params![
                    pubkey,
                    p.index,
                    p.hash,
                    p.amount_msat,
                    p.fee_msat,
                    p.status.as_str(),
                    p.created,
                    p.settled,
                    p.destination,
                    allow_row
                ])?;
                if !allow_insert && written == 0 {
                    reread_full = true;
                    eprintln!(
                        "history: history full; ignored fresh payment index {} on a reread",
                        p.index
                    );
                } else if !allow_insert && !is_known {
                    count += 1;
                }
            }
        }
        Batch::Invoices(rows) => {
            let mut put = sql.prepare_cached(
                "INSERT INTO ln_invoices (node_pubkey, idx, payment_hash, amount_msat, status, \
                   created, settled, expires, memo, keysend, route_hints) \
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11 \
                 WHERE ?12 OR EXISTS (SELECT 1 FROM ln_invoices \
                                      WHERE node_pubkey = ?1 AND idx = ?2) \
                 ON CONFLICT (node_pubkey, idx) DO UPDATE SET \
                   payment_hash = excluded.payment_hash, amount_msat = excluded.amount_msat, \
                   status = excluded.status, created = excluded.created, \
                   settled = excluded.settled, expires = excluded.expires, \
                   memo = excluded.memo, keysend = excluded.keysend, \
                   route_hints = excluded.route_hints",
            )?;
            for i in rows {
                let is_known = known.contains(&i.index);
                let allow_row = allow_insert || is_known || count < max_rows;
                let written = put.execute(params![
                    pubkey,
                    i.index,
                    i.hash,
                    i.amount_msat,
                    i.status.as_str(),
                    i.created,
                    i.settled,
                    i.expires,
                    i.memo,
                    i.keysend,
                    i.route_hints,
                    allow_row
                ])?;
                if !allow_insert && written == 0 {
                    reread_full = true;
                    eprintln!(
                        "history: history full; ignored fresh invoice index {} on a reread",
                        i.index
                    );
                } else if !allow_insert && !is_known {
                    count += 1;
                }
            }
        }
    };
    if reread_full {
        set_meta(&sql, &older_key(kind), "capped")?;
    }
    if mark == Mark::Beginning {
        set_meta(&sql, &older_key(kind), "done")?;
    }
    let mut now = progress(&sql, pubkey, kind)?;
    if now.count > max_rows {
        let excess = now.count - max_rows;
        sql.execute(
            &format!(
                "DELETE FROM {t} WHERE node_pubkey = ?1 AND idx IN \
                 (SELECT idx FROM {t} WHERE node_pubkey = ?1 ORDER BY idx LIMIT ?2)",
                t = table(kind)
            ),
            params![pubkey, excess],
        )?;
        set_meta(&sql, &older_key(kind), "capped")?;
        now = progress(&sql, pubkey, kind)?;
    }
    sql.commit()?;
    Ok(now)
}

/// Mark `kind`'s older entries as all fetched (`capped` = stopped at the row cap).
pub fn mark_backfilled(conn: &Connection, kind: Kind, capped: bool) -> Result<(), Box<dyn Error>> {
    set_meta(
        conn,
        &older_key(kind),
        if capped { "capped" } else { "done" },
    )
}

// ---------- Core Lightning: payment heads and parts (D62 choice 5) ----------

/// What a Core Lightning payment page left stored.
#[derive(Debug, Default, PartialEq)]
pub struct ClnProgress {
    /// Stored heads shown in the history (an internal `not_stored` tombstone excluded).
    pub count: u64,
    /// `ln_cln_payments_seen` after this page: the highest created index ever processed.
    pub seen: u64,
}

/// One Core Lightning payment head row.
struct Head {
    idx: u64,
    status: String,
    compacted: bool,
    sealed_upto: Option<u64>,
    created: i64,
}

/// The Core Lightning head lookup by `(node_pubkey, payment_hash, groupid)`. The unary `+` on
/// `ORDER BY +idx` keeps SQLite from preferring the primary key's `(node_pubkey, idx)` order,
/// so it searches `idx_ln_payments_hash` rather than walking every payment of the node.
const CLN_HEAD_SQL: &str = "SELECT idx, status, compacted, sealed_upto, created FROM ln_payments \
     WHERE node_pubkey = ?1 AND payment_hash = ?2 AND groupid = ?3 \
     ORDER BY +idx LIMIT 1";

fn cln_head(
    conn: &Connection,
    pubkey: &str,
    hash: &str,
    groupid: &str,
) -> Result<Option<Head>, Box<dyn Error>> {
    Ok(conn
        .query_row(CLN_HEAD_SQL, params![pubkey, hash, groupid], |r| {
            let compacted: i64 = r.get(2)?;
            let sealed: Option<i64> = r.get(3)?;
            Ok(Head {
                idx: r.get(0)?,
                status: r.get(1)?,
                compacted: compacted != 0,
                sealed_upto: sealed.and_then(|v| u64::try_from(v).ok()),
                created: r.get(4)?,
            })
        })
        .optional()?)
}

fn upsert_part(
    conn: &Connection,
    pubkey: &str,
    hash: &str,
    groupid: &str,
    p: &Payment,
) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "INSERT INTO ln_payment_parts (node_pubkey, payment_hash, groupid, idx, amount_msat, \
           fee_msat, status, created, settled, destination) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
         ON CONFLICT (node_pubkey, payment_hash, groupid, idx) DO UPDATE SET \
           amount_msat = excluded.amount_msat, fee_msat = excluded.fee_msat, \
           status = excluded.status, created = excluded.created, settled = excluded.settled, \
           destination = excluded.destination",
        params![
            pubkey,
            hash,
            groupid,
            p.index,
            p.amount_msat,
            p.fee_msat,
            p.status.as_str(),
            p.created,
            p.settled,
            p.destination
        ],
    )?;
    Ok(())
}

/// Turn one group into an internal `not_stored` tombstone: its parts are deleted and its head
/// is kept with `status = 'not_stored'` and `compacted = 1`, never partial totals (D62).
fn tombstone_group(
    conn: &Connection,
    pubkey: &str,
    idx: u64,
    hash: &str,
    groupid: &str,
) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "DELETE FROM ln_payment_parts WHERE node_pubkey = ?1 AND payment_hash = ?2 AND groupid = ?3",
        params![pubkey, hash, groupid],
    )?;
    conn.execute(
        "UPDATE ln_payments SET status = 'not_stored', amount_msat = 0, fee_msat = 0, \
           settled = NULL, destination = NULL, compacted = 1, sealed_upto = NULL \
         WHERE node_pubkey = ?1 AND idx = ?2",
        params![pubkey, idx],
    )?;
    Ok(())
}

/// Delete a stored group whole: its parts and its head (an eviction, never a tombstone).
fn delete_group(
    conn: &Connection,
    pubkey: &str,
    idx: u64,
    hash: &str,
    groupid: &str,
) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "DELETE FROM ln_payment_parts WHERE node_pubkey = ?1 AND payment_hash = ?2 AND groupid = ?3",
        params![pubkey, hash, groupid],
    )?;
    conn.execute(
        "DELETE FROM ln_payments WHERE node_pubkey = ?1 AND idx = ?2",
        params![pubkey, idx],
    )?;
    Ok(())
}

fn push_unique(list: &mut Vec<(String, String)>, pair: (String, String)) {
    if !list.contains(&pair) {
        list.push(pair);
    }
}

fn remove_pair(list: &mut Vec<(String, String)>, pair: &(String, String)) {
    list.retain(|x| x != pair);
}

fn tombstone_pair(
    conn: &Connection,
    pubkey: &str,
    pair: &(String, String),
    touched: &mut Vec<(String, String)>,
    tombstoned: &mut Vec<(String, String)>,
) -> Result<(), Box<dyn Error>> {
    if let Some(head) = cln_head(conn, pubkey, &pair.0, &pair.1)? {
        tombstone_group(conn, pubkey, head.idx, &pair.0, &pair.1)?;
    }
    remove_pair(touched, pair);
    push_unique(tombstoned, pair.clone());
    Ok(())
}

struct PartRow {
    idx: u64,
    amount_msat: u64,
    fee_msat: u64,
    status: String,
    created: i64,
    settled: Option<i64>,
    destination: Option<String>,
}

fn add_msat(sum: &mut u64, value: u64) -> Result<(), Box<dyn Error>> {
    *sum = sum
        .checked_add(value)
        .filter(|v| *v <= MAX_MSAT)
        .ok_or("a Core Lightning payment's amount or fee sum is out of range")?;
    Ok(())
}

fn has_pending_part(
    conn: &Connection,
    pubkey: &str,
    hash: &str,
    groupid: &str,
) -> Result<bool, Box<dyn Error>> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM ln_payment_parts WHERE node_pubkey = ?1 \
           AND payment_hash = ?2 AND groupid = ?3 AND status = 'in_flight')",
        params![pubkey, hash, groupid],
        |r| r.get(0),
    )?)
}

/// Recompute one touched head from all its stored parts: earliest `created`, succeeded if any
/// part is complete (else provisional in flight, including an all-failed group until sealed),
/// checked amount and fee sums over complete parts, or the checked pending-part amount while no
/// part is complete (retried failures add nothing), earliest complete settle time and the
/// destination of the earliest complete part that names one (D62 choice 5).
fn recompute_head(
    conn: &Connection,
    pubkey: &str,
    hash: &str,
    groupid: &str,
    head: &Head,
) -> Result<(), Box<dyn Error>> {
    let parts: Vec<PartRow> = {
        let mut stmt = conn.prepare(
            "SELECT idx, amount_msat, fee_msat, status, created, settled, destination \
             FROM ln_payment_parts WHERE node_pubkey = ?1 AND payment_hash = ?2 \
               AND groupid = ?3 ORDER BY idx",
        )?;
        stmt.query_map(params![pubkey, hash, groupid], |r| {
            Ok(PartRow {
                idx: r.get(0)?,
                amount_msat: r.get(1)?,
                fee_msat: r.get(2)?,
                status: r.get(3)?,
                created: r.get(4)?,
                settled: r.get(5)?,
                destination: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    let mut complete = false;
    let (mut amount, mut fee, mut pending) = (0u64, 0u64, 0u64);
    let mut created = head.created;
    let mut settled: Option<i64> = None;
    let mut best_dest: Option<(i64, u64, String)> = None;
    for p in &parts {
        created = created.min(p.created);
        if p.status == "in_flight" {
            add_msat(&mut pending, p.amount_msat)?;
        }
        if p.status != "succeeded" {
            continue;
        }
        complete = true;
        add_msat(&mut amount, p.amount_msat)?;
        add_msat(&mut fee, p.fee_msat)?;
        if let Some(t) = p.settled {
            settled = Some(settled.map_or(t, |s| s.min(t)));
        }
        if let Some(dest) = &p.destination {
            let key = (p.settled.unwrap_or(i64::MAX), p.idx);
            if best_dest.as_ref().is_none_or(|(t, i, _)| key < (*t, *i)) {
                best_dest = Some((key.0, key.1, dest.clone()));
            }
        }
    }
    let status = if complete { "succeeded" } else { "in_flight" };
    if !complete {
        amount = pending; // what is locked now; the fee is only known at the end
    }
    let destination = best_dest.map(|(_, _, d)| d);
    conn.execute(
        "UPDATE ln_payments SET status = ?3, amount_msat = ?4, fee_msat = ?5, created = ?6, \
           settled = ?7, destination = ?8 \
         WHERE node_pubkey = ?1 AND idx = ?2",
        params![
            pubkey,
            head.idx,
            status,
            amount,
            fee,
            created,
            settled,
            destination
        ],
    )?;
    Ok(())
}

/// Compact a head that is final and has no pending part left, when the newer pass proved the
/// node's list reached its end (D62): a succeeded group keeps its head and deletes its parts
/// (`compacted = 1`); an all-failed group becomes `failed`, records `sealed_upto = seen`, and
/// deletes its parts. Nothing happens while a pending part remains or the head is already
/// compacted.
fn compact_group_if_final(
    conn: &Connection,
    pubkey: &str,
    hash: &str,
    groupid: &str,
    seen: u64,
) -> Result<(), Box<dyn Error>> {
    let Some(head) = cln_head(conn, pubkey, hash, groupid)? else {
        return Ok(());
    };
    if head.compacted || has_pending_part(conn, pubkey, hash, groupid)? {
        return Ok(());
    }
    if head.status == "succeeded" {
        conn.execute(
            "UPDATE ln_payments SET compacted = 1, sealed_upto = NULL \
             WHERE node_pubkey = ?1 AND idx = ?2",
            params![pubkey, head.idx],
        )?;
    } else {
        let has_complete: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM ln_payment_parts WHERE node_pubkey = ?1 \
               AND payment_hash = ?2 AND groupid = ?3 AND status = 'succeeded')",
            params![pubkey, hash, groupid],
            |r| r.get(0),
        )?;
        if has_complete {
            conn.execute(
                "UPDATE ln_payments SET status = 'succeeded', compacted = 1, sealed_upto = NULL \
                 WHERE node_pubkey = ?1 AND idx = ?2",
                params![pubkey, head.idx],
            )?;
        } else {
            conn.execute(
                "UPDATE ln_payments SET status = 'failed', sealed_upto = ?3, compacted = 1 \
                 WHERE node_pubkey = ?1 AND idx = ?2",
                params![pubkey, head.idx, i64::try_from(seen)?],
            )?;
        }
    }
    conn.execute(
        "DELETE FROM ln_payment_parts WHERE node_pubkey = ?1 AND payment_hash = ?2 AND groupid = ?3",
        params![pubkey, hash, groupid],
    )?;
    Ok(())
}

/// Store one page of Core Lightning payment parts (D62 choice 5, with the 2026-12-22
/// amendment): group by `(payment_hash, groupid)` into one head per payment, cap live parts
/// and failed parts, compact succeeded groups during catch-up when a newer page holds an entry
/// created after their earliest completion, compact final groups when `end_reached` proves the
/// newer pass reached the end of the node's list, delete the oldest all-failed group whole at
/// the part cap before tombstoning the oldest open group, evict the oldest head with no pending
/// part at the head cap (whatever its provisional status), and advance `ln_cln_payments_seen`
/// to the higher of the page's kept rows and the node's raw highest page index `seen` (covering
/// entries a backend skipped) in the same transaction. When the raw page count `raw_count` is
/// above the kept rows, the page skipped an entry without an exact amount:
/// [`CLN_PAYMENTS_INEXACT_KEY`] is set in that same transaction. An entry at or below the cursor
/// whose group has no head is ignored; a compacted head ignores later entries except a retry
/// above a failed seal's watermark. A stored in-flight part that turns failed while another
/// failed part is kept is deleted; a part-cap deletion or tombstone marks the history capped.
#[allow(clippy::too_many_arguments)]
pub fn store_cln_payments(
    conn: &mut Connection,
    pubkey: &str,
    rows: &[Payment],
    raw_count: u32,
    seen: u64,
    mark: Mark,
    max_rows: u64,
    end_reached: bool,
) -> Result<ClnProgress, Box<dyn Error>> {
    store_cln_payments_with_limits(
        conn,
        pubkey,
        rows,
        raw_count,
        Some(seen),
        mark,
        max_rows,
        end_reached,
        CLN_PARTS_PER_GROUP,
        CLN_MAX_PART_ROWS,
    )
}

/// [`store_cln_payments`] with shrunken caps for tests (`raw_count`: the node's raw page size;
/// `page_seen`: the node's raw highest page index including skipped entries, `None` uses the
/// rows' highest index).
#[allow(clippy::too_many_arguments)]
fn store_cln_payments_with_limits(
    conn: &mut Connection,
    pubkey: &str,
    rows: &[Payment],
    raw_count: u32,
    page_seen: Option<u64>,
    mark: Mark,
    max_rows: u64,
    end_reached: bool,
    parts_per_group: u64,
    max_part_rows: u64,
) -> Result<ClnProgress, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let seen_before = cln_payments_seen(&sql, pubkey)?;
    if raw_count as usize > rows.len() {
        set_meta(&sql, CLN_PAYMENTS_INEXACT_KEY, "1")?;
    }
    let page_max = page_seen
        .unwrap_or(0)
        .max(rows.iter().map(|p| p.index).max().unwrap_or(0));
    let new_seen = seen_before.max(page_max);
    let mut touched: Vec<(String, String)> = Vec::new();
    let mut tombstoned: Vec<(String, String)> = Vec::new();
    let mut created_heads: Vec<u64> = Vec::new();
    let mut rejected: Option<u64> = None;
    let mut part_cap_dropped = false;

    for p in rows {
        let Some(groupid) = p.groupid else {
            continue;
        };
        let g = groupid.to_string();
        let pair = (p.hash.clone(), g.clone());
        if tombstoned.contains(&pair) {
            continue;
        }
        let mut head = match cln_head(&sql, pubkey, &p.hash, &g)? {
            Some(head) => head,
            None => {
                if p.index <= seen_before {
                    continue; // at or below the cursor with no stored head: never resurrected
                }
                sql.execute(
                    "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, groupid, \
                       amount_msat, fee_msat, status, created, settled, destination, \
                       compacted, sealed_upto) \
                     VALUES (?1, ?2, ?3, ?4, 0, 0, 'in_flight', ?5, NULL, NULL, 0, NULL)",
                    params![pubkey, p.index, p.hash, g, p.created],
                )?;
                created_heads.push(p.index);
                Head {
                    idx: p.index,
                    status: "in_flight".into(),
                    compacted: false,
                    sealed_upto: None,
                    created: p.created,
                }
            }
        };
        if head.compacted {
            let retry =
                head.status == "failed" && head.sealed_upto.is_some_and(|upto| p.index > upto);
            if !retry {
                continue; // compacted succeeded group, tombstone, or entry at/below the seal
            }
            sql.execute(
                "UPDATE ln_payments SET compacted = 0 WHERE node_pubkey = ?1 AND idx = ?2",
                params![pubkey, head.idx],
            )?;
            head.compacted = false;
        }
        // An unsealed failed group keeps its old watermark until the next seal: folded indexes
        // at or below it stay ignored.
        if head.sealed_upto.is_some_and(|upto| p.index <= upto) {
            continue;
        }
        if p.status == PaymentStatus::Failed {
            let failed: Option<u64> = sql
                .query_row(
                    "SELECT idx FROM ln_payment_parts WHERE node_pubkey = ?1 \
                       AND payment_hash = ?2 AND groupid = ?3 AND status = 'failed' LIMIT 1",
                    params![pubkey, &p.hash, &g],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(other) = failed
                && other != p.index
            {
                // A stored in-flight part can turn failed while another failed part is kept:
                // failed parts add no amount or fee, so delete its row (never leave it pending)
                // and recompute the touched group. A fresh later failed attempt is just ignored.
                let stored: Option<String> = sql
                    .query_row(
                        "SELECT status FROM ln_payment_parts WHERE node_pubkey = ?1 \
                           AND payment_hash = ?2 AND groupid = ?3 AND idx = ?4",
                        params![pubkey, &p.hash, &g, p.index],
                        |r| r.get(0),
                    )
                    .optional()?;
                if stored.as_deref() == Some("in_flight") {
                    sql.execute(
                        "DELETE FROM ln_payment_parts WHERE node_pubkey = ?1 \
                           AND payment_hash = ?2 AND groupid = ?3 AND idx = ?4",
                        params![pubkey, &p.hash, &g, p.index],
                    )?;
                    push_unique(&mut touched, pair.clone());
                }
                continue;
            }
        }
        let exists: bool = sql.query_row(
            "SELECT EXISTS(SELECT 1 FROM ln_payment_parts WHERE node_pubkey = ?1 \
               AND payment_hash = ?2 AND groupid = ?3 AND idx = ?4)",
            params![pubkey, &p.hash, &g, p.index],
            |r| r.get(0),
        )?;
        if !exists {
            if p.status != PaymentStatus::Failed {
                let live_parts: u64 = sql.query_row(
                    "SELECT COUNT(*) FROM ln_payment_parts WHERE node_pubkey = ?1 \
                       AND payment_hash = ?2 AND groupid = ?3 AND status != 'failed'",
                    params![pubkey, &p.hash, &g],
                    |r| r.get(0),
                )?;
                if live_parts >= parts_per_group {
                    tombstone_pair(&sql, pubkey, &pair, &mut touched, &mut tombstoned)?;
                    part_cap_dropped = true;
                    continue;
                }
            }
            let mut current_tombstoned = false;
            loop {
                let total: u64 =
                    sql.query_row("SELECT COUNT(*) FROM ln_payment_parts", [], |r| r.get(0))?;
                if total < max_part_rows {
                    break;
                }
                // First delete the oldest all-failed group whole, like an eviction at the head
                // cap: a tombstone head would keep occupying a head slot and fill the cap.
                let failed: Option<(u64, String, String)> = sql
                    .query_row(
                        "SELECT idx, payment_hash, groupid FROM ln_payments p \
                         WHERE p.node_pubkey = ?1 AND p.compacted = 0 AND p.groupid IS NOT NULL \
                           AND NOT (p.payment_hash = ?2 AND p.groupid = ?3) \
                           AND NOT EXISTS (SELECT 1 FROM ln_payment_parts x \
                             WHERE x.node_pubkey = p.node_pubkey \
                               AND x.payment_hash = p.payment_hash \
                               AND x.groupid = p.groupid AND x.status != 'failed') \
                         ORDER BY p.created ASC, p.idx ASC LIMIT 1",
                        params![pubkey, pair.0, pair.1],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((idx, hash, g)) = failed {
                    delete_group(&sql, pubkey, idx, &hash, &g)?;
                    created_heads.retain(|i| *i != idx);
                    remove_pair(&mut touched, &(hash, g));
                    part_cap_dropped = true;
                    continue;
                }
                let oldest: Option<(String, String)> = sql
                    .query_row(
                        "SELECT payment_hash, groupid FROM ln_payments \
                         WHERE node_pubkey = ?1 AND compacted = 0 AND groupid IS NOT NULL \
                         ORDER BY created ASC, idx ASC LIMIT 1",
                        [pubkey],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some(oldest) = oldest else { break };
                tombstone_pair(&sql, pubkey, &oldest, &mut touched, &mut tombstoned)?;
                part_cap_dropped = true;
                if oldest == pair {
                    current_tombstoned = true;
                    break;
                }
            }
            if current_tombstoned {
                continue;
            }
            let total: u64 =
                sql.query_row("SELECT COUNT(*) FROM ln_payment_parts", [], |r| r.get(0))?;
            if total >= max_part_rows {
                if created_heads.contains(&head.idx) {
                    sql.execute(
                        "DELETE FROM ln_payments WHERE node_pubkey = ?1 AND idx = ?2",
                        params![pubkey, head.idx],
                    )?;
                    created_heads.retain(|i| *i != head.idx);
                } else {
                    tombstone_pair(&sql, pubkey, &pair, &mut touched, &mut tombstoned)?;
                }
                part_cap_dropped = true;
                rejected.get_or_insert(p.index);
                continue;
            }
        }
        upsert_part(&sql, pubkey, &p.hash, &g, p)?;
        push_unique(&mut touched, pair);
    }

    for pair in &touched {
        if let Some(head) = cln_head(&sql, pubkey, &pair.0, &pair.1)?
            && !head.compacted
        {
            recompute_head(&sql, pubkey, &pair.0, &pair.1, &head)?;
        }
    }
    // During catch-up a newer page holding an entry created strictly after a succeeded group's
    // earliest completion proves all its parts were read: xpay creates every part before one
    // completes and releases the preimage only when every part arrived (D62's 2026-12-22
    // amendment). Compact those groups now so a long first catch-up does not fill the part cap.
    if mark == Mark::Newer
        && let Some(max_created) = rows.iter().map(|p| p.created).max()
    {
        let heads: Vec<(String, String)> = {
            let mut stmt = sql.prepare(
                "SELECT p.payment_hash, p.groupid FROM ln_payments p \
                 WHERE p.node_pubkey = ?1 AND p.groupid IS NOT NULL \
                   AND p.status = 'succeeded' AND p.compacted = 0 \
                   AND p.settled IS NOT NULL AND p.settled < ?2 \
                   AND NOT EXISTS (SELECT 1 FROM ln_payment_parts x \
                     WHERE x.node_pubkey = p.node_pubkey AND x.payment_hash = p.payment_hash \
                       AND x.groupid = p.groupid AND x.status = 'in_flight')",
            )?;
            stmt.query_map(params![pubkey, max_created], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (hash, groupid) in heads {
            compact_group_if_final(&sql, pubkey, &hash, &groupid, new_seen)?;
        }
    }
    if end_reached {
        for pair in &touched {
            compact_group_if_final(&sql, pubkey, &pair.0, &pair.1, new_seen)?;
        }
    }
    if new_seen != seen_before {
        set_meta(&sql, CLN_PAYMENTS_SEEN_KEY, &new_seen.to_string())?;
    }

    // The head cap (MAX_ROWS): evict the oldest head with no pending part, whatever its
    // provisional status, whole; when no head can be evicted, a fresh group is not stored and
    // the round reports history full.
    let mut capped = false;
    loop {
        let total: u64 = sql.query_row(
            "SELECT COUNT(*) FROM ln_payments WHERE node_pubkey = ?1",
            [pubkey],
            |r| r.get(0),
        )?;
        if total <= max_rows {
            break;
        }
        let evict: Option<(u64, String, String)> = sql
            .query_row(
                "SELECT idx, payment_hash, groupid FROM ln_payments p \
                 WHERE p.node_pubkey = ?1 AND p.groupid IS NOT NULL \
                   AND p.status != 'not_stored' \
                   AND NOT EXISTS (SELECT 1 FROM ln_payment_parts x \
                     WHERE x.node_pubkey = p.node_pubkey \
                       AND x.payment_hash = p.payment_hash \
                       AND x.groupid = p.groupid AND x.status = 'in_flight') \
                 ORDER BY p.created ASC, p.idx ASC LIMIT 1",
                [pubkey],
                |r| {
                    let groupid: Option<String> = r.get(2)?;
                    Ok((r.get(0)?, r.get(1)?, groupid.unwrap_or_default()))
                },
            )
            .optional()?;
        if let Some((idx, hash, g)) = evict {
            delete_group(&sql, pubkey, idx, &hash, &g)?;
            created_heads.retain(|i| *i != idx);
            capped = true;
            continue;
        }
        let Some(new_idx) = created_heads.iter().copied().min() else {
            break;
        };
        created_heads.retain(|i| *i != new_idx);
        let head: Option<(String, Option<String>)> = sql
            .query_row(
                "SELECT payment_hash, groupid FROM ln_payments WHERE node_pubkey = ?1 AND idx = ?2",
                params![pubkey, new_idx],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((hash, Some(g))) = head else {
            continue;
        };
        delete_group(&sql, pubkey, new_idx, &hash, &g)?;
        capped = true;
        rejected.get_or_insert(new_idx);
    }
    if let Some(index) = rejected {
        eprintln!(
            "history: history full; ignored fresh payment group {} on {}",
            index,
            if mark == Mark::Reread {
                "a reread"
            } else {
                "a newer page"
            }
        );
    }
    if capped || rejected.is_some() || part_cap_dropped {
        set_meta(&sql, &older_key(Kind::Payments), "capped")?;
    }
    let count: u64 = sql.query_row(
        "SELECT COUNT(*) FROM ln_payments WHERE node_pubkey = ?1 AND status != 'not_stored'",
        [pubkey],
        |r| r.get(0),
    )?;
    sql.commit()?;
    Ok(ClnProgress {
        count,
        seen: new_seen,
    })
}

/// Seal every Core Lightning payment group that is final and has no pending part left, after
/// the newer pass reached a forward page shorter than asked (D62). The head cap is not
/// changed here: sealing only deletes parts and sets `compacted = 1` (or `failed` with
/// `sealed_upto`).
pub fn seal_cln_payments(conn: &mut Connection, pubkey: &str) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?;
    let seen = cln_payments_seen(&sql, pubkey)?;
    let heads: Vec<(String, String)> = {
        let mut stmt = sql.prepare(
            "SELECT payment_hash, groupid FROM ln_payments p \
             WHERE p.node_pubkey = ?1 AND p.compacted = 0 AND p.groupid IS NOT NULL \
               AND p.status IN ('succeeded', 'in_flight') \
               AND NOT EXISTS (SELECT 1 FROM ln_payment_parts x \
                 WHERE x.node_pubkey = p.node_pubkey AND x.payment_hash = p.payment_hash \
                   AND x.groupid = p.groupid AND x.status = 'in_flight')",
        )?;
        stmt.query_map([pubkey], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    for (hash, groupid) in heads {
        compact_group_if_final(&sql, pubkey, &hash, &groupid, seen)?;
    }
    sql.commit()?;
    Ok(())
}

/// The lowest index after `after` of a Core Lightning payment that may still change (D62):
/// an open group's head or pending part index — the parts of an open group can sit above its
/// head index on later pages, so both are selected. A compacted tombstone, succeeded group or
/// failed-sealed group is never selected.
pub fn next_unfinished_cln_payments(
    conn: &Connection,
    pubkey: &str,
    after: u64,
) -> Result<Option<u64>, Box<dyn Error>> {
    Ok(conn.query_row(
        "SELECT MIN(pos) FROM ( \
           SELECT p.idx AS pos FROM ln_payments p \
            WHERE p.node_pubkey = ?1 AND p.compacted = 0 AND p.groupid IS NOT NULL \
              AND p.status IN ('in_flight', 'succeeded') \
           UNION ALL \
           SELECT x.idx AS pos FROM ln_payment_parts x \
            WHERE x.node_pubkey = ?1 AND x.status = 'in_flight' \
         ) WHERE pos > ?2",
        params![pubkey, after],
        |r| r.get(0),
    )?)
}

/// The highest index in `next .. next + size` of a Core Lightning payment that may still
/// change (the same rows [`next_unfinished_cln_payments`] selects), or `next` when none lies
/// there: how far a reread page from `next` has to reach.
pub fn last_unfinished_cln_payments(
    conn: &Connection,
    pubkey: &str,
    next: u64,
    size: u32,
) -> Result<u64, Box<dyn Error>> {
    let last: Option<u64> = conn.query_row(
        "SELECT MAX(pos) FROM ( \
           SELECT p.idx AS pos FROM ln_payments p \
            WHERE p.node_pubkey = ?1 AND p.compacted = 0 AND p.groupid IS NOT NULL \
              AND p.status IN ('in_flight', 'succeeded') \
           UNION ALL \
           SELECT x.idx AS pos FROM ln_payment_parts x \
            WHERE x.node_pubkey = ?1 AND x.status = 'in_flight' \
         ) WHERE pos >= ?2 AND pos < ?3",
        params![pubkey, next, next.saturating_add(u64::from(size))],
        |r| r.get(0),
    )?;
    Ok(last.unwrap_or(next))
}

/// The lowest index after `after` of an entry that may still change: an in-flight payment or
/// an open invoice, whatever its expiry. An accepted hold invoice can settle or cancel after
/// expiry. A checked reread page also finishes an open invoice it proves absent as canceled.
pub fn next_unfinished(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
    after: u64,
) -> Result<Option<u64>, Box<dyn Error>> {
    let next: Option<u64> = match kind {
        Kind::Payments => conn.query_row(
            "SELECT MIN(idx) FROM ln_payments \
             WHERE node_pubkey = ?1 AND status = 'in_flight' AND idx > ?2",
            params![pubkey, after],
            |r| r.get(0),
        )?,
        Kind::Invoices => conn.query_row(
            "SELECT MIN(idx) FROM ln_invoices \
             WHERE node_pubkey = ?1 AND status = 'open' AND idx > ?2",
            params![pubkey, after],
            |r| r.get(0),
        )?,
    };
    Ok(next)
}

/// The highest index in `next .. next + size` of an entry that may still change (the same rows
/// [`next_unfinished`] selects), or `next` when none lies there: how far a reread page from
/// `next` has to reach.
pub fn last_unfinished(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
    next: u64,
    size: u32,
) -> Result<u64, Box<dyn Error>> {
    let status = match kind {
        Kind::Payments => "in_flight",
        Kind::Invoices => "open",
    };
    let last: Option<u64> = conn.query_row(
        &format!(
            "SELECT MAX(idx) FROM {} WHERE node_pubkey = ?1 AND status = ?2 \
               AND idx >= ?3 AND idx < ?4",
            table(kind)
        ),
        params![pubkey, status, next, next.saturating_add(u64::from(size))],
        |r| r.get(0),
    )?;
    Ok(last.unwrap_or(next))
}

/// Mark open invoices a successful, checked reread page proves absent as `to` (`canceled` for
/// LND, `deleted_unknown` for Core Lightning). `first` is the reread's first unfinished index.
/// `last` is the last returned index for a full page; it is `None` for a short page (including
/// an empty one), which proves absence through the end of the node's list. `present` is that
/// page's indexes, bounded by the checked page-size limit. Payments are never inferred absent.
fn mark_absent(
    conn: &Connection,
    pubkey: &str,
    first: u64,
    last: Option<u64>,
    present: &[u64],
    to: &str,
) -> Result<usize, Box<dyn Error>> {
    let mut sql = String::from(
        "UPDATE ln_invoices SET status = ? \
         WHERE node_pubkey = ? AND status = 'open' AND idx >= ?",
    );
    if last.is_some() {
        sql.push_str(" AND idx <= ?");
    }
    if !present.is_empty() {
        sql.push_str(" AND idx NOT IN (");
        sql.push_str(&vec!["?"; present.len()].join(","));
        sql.push(')');
    }
    let mut values: Vec<&dyn rusqlite::ToSql> = vec![&to, &pubkey, &first];
    if let Some(last) = &last {
        values.push(last);
    }
    values.extend(present.iter().map(|index| index as &dyn rusqlite::ToSql));
    Ok(conn.execute(&sql, rusqlite::params_from_iter(values))?)
}

/// An in-flight payment a checked reread proves gone, while the same hash is stored under a
/// higher index, was retried: LND removes a failed payment's old index when it retries it, so
/// that is a fact, not a guess. `first`, `last` and `present` are as in [`mark_absent`]; without
/// the newer try nothing is inferred.
pub fn fail_retried(
    conn: &Connection,
    pubkey: &str,
    first: u64,
    last: Option<u64>,
    present: &[u64],
) -> Result<usize, Box<dyn Error>> {
    let gone: Vec<u64> = {
        let mut stmt = conn.prepare(
            "SELECT p.idx FROM ln_payments p WHERE p.node_pubkey = ?1 AND p.status = 'in_flight' \
               AND p.idx >= ?2 AND p.idx <= ?3 AND EXISTS (SELECT 1 FROM ln_payments n \
                 WHERE n.node_pubkey = p.node_pubkey AND n.payment_hash = p.payment_hash \
                   AND n.idx > p.idx)",
        )?;
        stmt.query_map(params![pubkey, first, last.unwrap_or(MAX_INDEX)], |r| {
            r.get(0)
        })?
        .collect::<Result<_, _>>()?
    };
    let mut changed = 0;
    for idx in gone.iter().filter(|i| !present.contains(i)) {
        changed += conn.execute(
            "UPDATE ln_payments SET status = 'failed' WHERE node_pubkey = ?1 AND idx = ?2",
            params![pubkey, idx],
        )?;
    }
    Ok(changed)
}

/// What one checked page of a node's list says about its numbering against the stored rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbering {
    /// The page matches where stored (a non-empty hash at the same index), or nothing is
    /// listed at or below the highest stored index; unchanged.
    Same,
    /// The page proves the numbering changed: a finished stored entry's hash is under another
    /// index, or no listed entry is where it was stored and something contradicts a finished
    /// stored row.
    Changed,
    /// The page neither matches nor contradicts, places a listed entry where no stored row
    /// matches, and a finished stored row exists: hold this list for the round and check
    /// again next round.
    Unplaced,
    /// The page neither matches nor contradicts, and nothing is out of place (for example
    /// stored empty hashes match, or forward-only evicted indexes); unchanged.
    Unclear,
}

/// The highest stored index of a finished row: `succeeded` for payments, `settled` for
/// invoices, preferring a row with a non-empty hash. LND never deletes a settled invoice, so
/// that row is the anchor the numbering check starts from; when no finished row has a hash (a
/// node whose only settled invoices are spontaneous AMP receipts), the highest finished row
/// without one is the anchor, and an empty hash stored there matches an empty hash listed at
/// its index. `None` when no finished row is stored.
pub fn highest_done(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
) -> Result<Option<u64>, Box<dyn Error>> {
    let done = match kind {
        Kind::Payments => "succeeded",
        Kind::Invoices => "settled",
    };
    Ok(conn.query_row(
        &format!(
            "SELECT COALESCE(MAX(CASE WHEN payment_hash != '' THEN idx END), MAX(idx)) \
               FROM {} WHERE node_pubkey = ?1 AND status = ?2",
            table(kind)
        ),
        params![pubkey, done],
        |r| r.get(0),
    )?)
}

/// Does the node still number `kind` as it did when the rows were stored? `listed` are entries
/// `(index, hash)` it lists now. `backwards` says whether old entries can be read backwards
/// (an LND backend: every entry up to the highest stored index was read; a forward-only Core
/// Lightning backend starts at the beginning until the row cap). Returns:
///
/// - [`Numbering::Changed`] on proof: a listed index at or below the highest stored one holds
///   a hash that is stored, finished (`succeeded` for payments, `settled` for invoices), under
///   another index; or no listed entry is where it was stored, and at least one contradicts a
///   finished stored row (on a backwards backend: another hash at the highest finished row, or
///   another non-empty hash below it; or an index missing from a fully backfilled list);
/// - [`Numbering::Same`] when a non-empty entry matches where it was stored, or nothing is
///   listed at or below the highest stored index;
/// - [`Numbering::Unplaced`] when the page neither matches nor contradicts, a listed entry is
///   not where it was stored (or, on a backwards backend, is missing there), and a
///   `succeeded` / `settled` row is stored;
/// - [`Numbering::Unclear`] otherwise (the page neither matches nor contradicts, but nothing
///   is out of place).
///
/// Entries above the highest stored index are new, an empty list proves nothing, an empty
/// invoice hash is listed but never a match (LND writes none for a spontaneous AMP receipt)
/// except that an empty hash where an empty hash is stored at the finished anchor is a match;
/// elsewhere a stored empty hash matches only itself and neither stops nor holds the list.
/// Reused top indexes beside matching entries (LND's SQLite index reuse after deletion) are
/// accepted.
pub fn same_numbering(
    conn: &Connection,
    pubkey: &str,
    kind: Kind,
    listed: &[(u64, String)],
    backwards: bool,
) -> Result<Numbering, Box<dyn Error>> {
    let t = table(kind);
    let done = match kind {
        Kind::Payments => "succeeded",
        Kind::Invoices => "settled",
    };
    let top = progress(conn, pubkey, kind)?.max_index;
    let highest = highest_done(conn, pubkey, kind)?;
    // Every entry up to `top` was read, so one that isn't stored contradicts it.
    let older = meta(conn, &older_key(kind))?;
    let whole = if backwards {
        older.as_deref() == Some("done")
    } else {
        older.is_none() // a forward-only backend starts at the beginning, until the row cap
    };
    let (mut matching, mut contradicting, mut unplaced, mut considered) =
        (false, false, false, false);
    for (idx, hash) in listed.iter().filter(|(i, _)| *i <= top) {
        considered = true;
        let here: Option<(String, String)> = conn
            .query_row(
                &format!(
                    "SELECT payment_hash, status FROM {t} WHERE node_pubkey = ?1 AND idx = ?2"
                ),
                params![pubkey, idx],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if here.as_ref().is_some_and(|(h, _)| h == hash) {
            // An empty hash where an empty hash is stored is a match only at the finished
            // anchor; elsewhere empty hashes are listed but never a match.
            matching |= !hash.is_empty() || highest == Some(*idx);
            continue;
        }
        // Forward only: the row cap evicts the oldest, so a missing index means nothing.
        unplaced |= backwards || here.is_some();
        if hash.is_empty() {
            continue;
        }
        let elsewhere: bool = conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {t} WHERE node_pubkey = ?1 AND payment_hash = ?2 \
                   AND idx != ?3 AND status = ?4)"
            ),
            params![pubkey, hash, idx, done],
            |r| r.get(0),
        )?;
        if elsewhere {
            return Ok(Numbering::Changed);
        }
        // A different non-empty hash below the highest finished row contradicts the stored
        // numbering, whatever that row's status; LND can delete a failed payment or an unpaid
        // invoice and give its index to a new one, so only the finished anchor itself and
        // rows below it count. Core Lightning (forward only) never reuses an index.
        contradicting |= match &here {
            Some((stored, _)) => {
                !backwards
                    || highest == Some(*idx)
                    || (highest.is_some_and(|h| *idx < h) && !stored.is_empty())
            }
            None => whole,
        };
    }
    if matching || !considered {
        return Ok(Numbering::Same);
    }
    if contradicting {
        return Ok(Numbering::Changed);
    }
    let finished: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {t} WHERE node_pubkey = ?1 AND status = ?2)"),
        params![pubkey, done],
        |r| r.get(0),
    )?;
    Ok(if unplaced && finished {
        Numbering::Unplaced
    } else {
        Numbering::Unclear
    })
}

/// [`same_numbering`] for Core Lightning's grouped payments, whose stored heads don't keep
/// every part's index: an entry the cursor has passed belongs to a stored payment, unless the
/// row cap evicted it (`older` set) or its amount was unknown (`ln_cln_payments_inexact`).
/// A listed entry at or below the cursor whose hash is stored nowhere, when no listed entry is
/// stored and a finished stored payment remains, proves the node renumbered or rebuilt its
/// payment database; otherwise a non-matching entry without a finished row is unclear.
pub fn same_cln_payments(
    conn: &Connection,
    pubkey: &str,
    listed: &[(u64, String)],
) -> Result<Numbering, Box<dyn Error>> {
    if meta(conn, &older_key(Kind::Payments))?.is_some()
        || meta(conn, CLN_PAYMENTS_INEXACT_KEY)?.is_some()
    {
        return Ok(Numbering::Same);
    }
    let seen = cln_payments_seen(conn, pubkey)?;
    let (mut known, mut unknown) = (false, false);
    for (_, hash) in listed.iter().filter(|(i, h)| *i <= seen && !h.is_empty()) {
        let stored: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM ln_payments WHERE node_pubkey = ?1 AND payment_hash = ?2)",
            params![pubkey, hash],
            |r| r.get(0),
        )?;
        if stored {
            known = true;
        } else {
            unknown = true;
        }
    }
    if known || !unknown {
        return Ok(Numbering::Same);
    }
    let finished: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM ln_payments WHERE node_pubkey = ?1 \
           AND status IN ('succeeded', 'failed'))",
        [pubkey],
        |r| r.get(0),
    )?;
    Ok(if finished {
        Numbering::Changed
    } else {
        Numbering::Unclear
    })
}

/// Are any finished invoices stored? `settled`, `canceled` or `deleted_unknown`. While they
/// are, an empty invoice list is not proof that an open invoice was deleted or canceled.
pub fn has_finished(conn: &Connection, pubkey: &str) -> Result<bool, Box<dyn Error>> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM ln_invoices WHERE node_pubkey = ?1 \
           AND status IN ('settled', 'canceled', 'deleted_unknown'))",
        [pubkey],
        |r| r.get(0),
    )?)
}

/// Mark open invoices a successful, checked reread page proves absent as canceled. `first` is
/// the reread's first unfinished index, `last` as in [`mark_absent`], `present` that page's
/// indexes. Only called for a backend whose [`super::history::HistoryMode::absence_is_canceled`]
/// is set (LND removes canceled invoices from its list).
pub fn cancel_absent(
    conn: &Connection,
    pubkey: &str,
    first: u64,
    last: Option<u64>,
    present: &[u64],
) -> Result<usize, Box<dyn Error>> {
    mark_absent(conn, pubkey, first, last, present, "canceled")
}

/// Mark open invoices a successful, checked reread page proves absent as `deleted_unknown`
/// (D62 choice 6): a Core Lightning node's `delinvoice` can delete a paid, unpaid or expired
/// invoice, so absence proves only that the row is gone, never that it was canceled. Never
/// writes `canceled`; `first`, `last` and `present` are as in [`mark_absent`].
pub fn deleted_absent(
    conn: &Connection,
    pubkey: &str,
    first: u64,
    last: Option<u64>,
    present: &[u64],
) -> Result<usize, Box<dyn Error>> {
    mark_absent(
        conn,
        pubkey,
        first,
        last,
        present,
        InvoiceStatus::DeletedUnknown.as_str(),
    )
}

/// Delete every Lightning row and mark (inside the caller's transaction); how many rows went.
fn delete_all(sql: &Connection) -> Result<usize, Box<dyn Error>> {
    let mut deleted = sql.execute("DELETE FROM ln_payment_parts", [])?;
    deleted += sql.execute("DELETE FROM ln_payments", [])?;
    deleted += sql.execute("DELETE FROM ln_invoices", [])?;
    deleted += sql.execute("DELETE FROM ln_channel_txs", [])?; // D48: the channel txs too
    sql.execute("DELETE FROM meta WHERE key LIKE 'ln\\_%' ESCAPE '\\'", [])?;
    Ok(deleted)
}

/// The rows are for `pubkey` from now on: if another node's are stored (or none is named),
/// delete them first — in one transaction with naming `pubkey`. Returns how many rows went;
/// then the file is compacted (best effort).
pub fn bind_node(conn: &mut Connection, pubkey: &str) -> Result<usize, Box<dyn Error>> {
    if meta(conn, NODE_KEY)?.as_deref() == Some(pubkey) {
        return Ok(0);
    }
    let sql = conn.transaction()?;
    let deleted = delete_all(&sql)?;
    set_meta(&sql, NODE_KEY, pubkey)?;
    sql.commit()?;
    if deleted > 0 {
        compact(conn, "a different node's payments were deleted");
    }
    Ok(deleted)
}

/// Forget the Lightning history (the node was removed, or a rescan from scratch): every row
/// and mark, in one transaction; then compact the file (best effort). Returns how many rows
/// went.
pub fn forget(conn: &mut Connection) -> Result<usize, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let deleted = delete_all(&sql)?;
    sql.commit()?;
    if deleted > 0 {
        compact(conn, "the Lightning history was deleted");
    }
    Ok(deleted)
}

/// `VACUUM`, best effort (D44): the delete is committed and `secure_delete` already overwrote
/// the rows; this only gives the freed pages back.
fn compact(conn: &Connection, what: &str) {
    if let Err(e) = crate::storage::store::vacuum(conn) {
        eprintln!("history: {what}, but the file could not be compacted: {e}");
    }
}

/// Is any Lightning history stored (payments, invoices, channel transactions or open payment
/// parts)? Tables later schemas add are looked up first, so a schema-8 to schema-15 file reads
/// too; the four names live here alone, shared by the unlock check and the save's removal mark.
pub fn has_rows(conn: &Connection) -> Result<bool, Box<dyn Error>> {
    for table in [
        "ln_payments",
        "ln_invoices",
        "ln_channel_txs",
        "ln_payment_parts",
    ] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?;
        if exists
            && conn.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table})"), [], |r| {
                r.get::<_, bool>(0)
            })?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// At unlock (with `ownership::reconcile`): no node configured → forget the Lightning history
/// only when a pending-removal mark names it ([`crate::storage::store::pending_forget`]); an
/// unmarked history is refused earlier by [`crate::storage::access::check_listed`]. This
/// finishes a removal whose purge failed after the vault was written (D44's order).
pub fn reconcile(conn: &mut Connection, node_configured: bool) -> Result<(), Box<dyn Error>> {
    if !node_configured
        && crate::storage::store::pending_forget(conn)?
            .contains(crate::storage::store::FORGET_LIGHTNING)
    {
        let deleted = forget(conn)?;
        if deleted > 0 {
            eprintln!("history: deleted the payments of a Lightning node no longer configured");
        }
    }
    Ok(())
}

/// The node the stored rows belong to, if any.
pub fn node(conn: &Connection) -> Result<Option<String>, Box<dyn Error>> {
    meta(conn, NODE_KEY)
}

/// What your stored invoices tell about route hints (D50).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InvoiceHints {
    /// Invoices you issued that carried at least one route hint (keysend / AMP receipts left
    /// out: not an invoice you issued).
    pub with_hints: u32,
    /// When the newest of them was made (unix seconds).
    pub latest: Option<i64>,
    /// Invoices stored before the hints were recorded (schema v13): not known until a rescan.
    pub unchecked: u32,
}

/// The [`InvoiceHints`] of node `pubkey`'s stored invoices: one pass over them.
pub fn invoice_hints(conn: &Connection, pubkey: &str) -> Result<InvoiceHints, Box<dyn Error>> {
    let (with_hints, latest, unchecked): (u32, Option<i64>, u32) = conn.query_row(
        "SELECT COALESCE(SUM(route_hints > 0), 0), MAX(CASE WHEN route_hints > 0 THEN created END), \
                COALESCE(SUM(route_hints IS NULL), 0) \
           FROM ln_invoices WHERE node_pubkey = ?1 AND keysend = 0",
        [pubkey],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    Ok(InvoiceHints {
        with_hints,
        latest,
        unchecked,
    })
}

/// One stored invoice's remembered metadata: `(index, created, route_hints)`.
type InvoiceMeta = (u64, i64, u32);

/// The stored invoice metadata a Core Lightning client may remember so it decodes only new or
/// changed invoices (D62): `(index, created, route_hints)` for node `pubkey`, at most
/// [`MAX_ROWS`] rows. An invoice stored before route hints existed (NULL) is left out.
pub fn invoice_metadata(
    conn: &Connection,
    pubkey: &str,
) -> Result<Vec<InvoiceMeta>, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(
        "SELECT idx, created, route_hints FROM ln_invoices \
         WHERE node_pubkey = ?1 AND route_hints IS NOT NULL ORDER BY idx LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![pubkey, MAX_ROWS], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// How many rows are stored, and whether a kind stopped at the cap (`loading` is the sync's
/// to say).
pub fn summary(conn: &Connection, pubkey: &str) -> Result<HistorySummary, Box<dyn Error>> {
    let payments = progress(conn, pubkey, Kind::Payments)?.count;
    let invoices = progress(conn, pubkey, Kind::Invoices)?.count;
    let capped = Kind::ALL
        .iter()
        .map(|k| meta(conn, &older_key(*k)))
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|v| v.as_deref() == Some("capped"));
    let payments_inexact = meta(conn, CLN_PAYMENTS_INEXACT_KEY)?.is_some_and(|v| v == "1");
    Ok(HistorySummary {
        payments,
        invoices,
        loading: false,
        capped,
        payments_inexact,
    })
}

// ---------- the Payments list's side ----------

/// Which movements a page lists — the Activity feed's type filter (D58,
/// `crate::wallet::feed::ln_filter`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Sent,
    Received,
    ToYourself,
}

impl Filter {
    fn payments(self) -> bool {
        self != Filter::Received
    }
    fn invoices(self) -> bool {
        matches!(self, Filter::All | Filter::Received)
    }
    /// SQL condition on a payment `p` whose "is it to yourself" is `self_sql`.
    fn payment_condition(self, self_sql: &str) -> String {
        match self {
            Filter::Sent => format!("NOT {self_sql}"),
            Filter::ToYourself => self_sql.to_string(),
            Filter::All | Filter::Received => "1 = 1".into(),
        }
    }
}

/// Where a page starts: strictly after the row at `(time, kind, index)` in the list's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LnCursor {
    pub time: i64,
    /// `true` = a payment (`p`), `false` = an invoice (`i`).
    pub payment: bool,
    pub index: u64,
}

impl LnCursor {
    /// Parse `time:kind:index` strictly: digits only (no sign, no spaces), each at most 2^53,
    /// the kind exactly `p` or `i`, the index at least 1.
    pub fn parse(text: &str) -> Result<Self, BadRequest> {
        let bad = || BadRequest("malformed cursor (expected time:p|i:index)".into());
        let number = |s: &str| -> Result<u64, BadRequest> {
            if s.is_empty() || s.len() > 16 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            s.parse::<u64>()
                .ok()
                .filter(|n| *n <= MAX_INDEX)
                .ok_or_else(bad)
        };
        let mut parts = text.split(':');
        let (Some(time), Some(kind), Some(index), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad());
        };
        let payment = match kind {
            "p" => true,
            "i" => false,
            _ => return Err(bad()),
        };
        let index = number(index)?;
        if index == 0 {
            return Err(bad());
        }
        Ok(LnCursor {
            time: i64::try_from(number(time)?).map_err(|_| bad())?,
            payment,
            index,
        })
    }
}

impl fmt::Display for LnCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.payment { "p" } else { "i" };
        write!(f, "{}:{kind}:{}", self.time, self.index)
    }
}

/// A page request (the Activity feed's Lightning part, D58).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListQuery {
    pub filter: Filter,
    pub cursor: Option<LnCursor>,
    pub limit: u32,
    /// Include failed payments.
    pub failed: bool,
}

/// One Lightning row of the Activity feed (D58; and the view's latest movements, which tell the
/// page the history changed).
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Movement {
    /// `sent`, `received`, `self` (to yourself), or `invoice` (a Core Lightning invoice the node
    /// deleted while it was open: its final state is unknown, D62 choice 6).
    pub kind: &'static str,
    /// `succeeded`, `in_flight` or `failed` (payments); `settled` (received); `deleted_unknown`
    /// (a deleted invoice).
    pub status: &'static str,
    /// What the payee got (sent, to yourself) or what came in (received), in msat; `None` when
    /// the node gives no amount: a Core Lightning failed group, or an all-failed group waiting
    /// for its seal with no pending part. A known zero is `Some(0)`.
    pub amount_msat: Option<u64>,
    /// Sent and to yourself: the routing fee paid, in msat.
    pub fee_msat: Option<u64>,
    /// When it was made (payments) or settled (received), unix seconds.
    pub time: i64,
    /// Received: the invoice's text (a Core Lightning keysend receipt's sender text); to
    /// yourself: your own invoice's, when there is one. Untrusted text: the page escapes it.
    pub memo: Option<String>,
    /// Received through keysend / AMP (no invoice was shown to anyone).
    pub keysend: bool,
    /// Sent: the node it went to (the succeeded attempt's last hop), when known.
    pub destination: Option<String>,
    /// This row's position, for `cursor=`.
    pub cursor: String,
}

/// An open invoice, waiting to be paid.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Waiting {
    /// What it asks, in msat (0 = any amount).
    pub amount_msat: u64,
    pub memo: Option<String>,
    pub created: i64,
    pub expires: i64,
}

/// One page of the list.
#[derive(Serialize, Debug, PartialEq)]
pub struct Page {
    pub rows: Vec<Movement>,
    /// The cursor of the page after this one, if there is one.
    pub next_cursor: Option<String>,
    /// How many failed payments the filter has (shown on request).
    pub failed_count: u64,
}

/// "Is payment `p` to yourself?" — one of your invoices has its hash, or the payment's
/// destination is your own node (a circular rebalance paid without an invoice). `IS`, not `=`:
/// a missing destination is unknown, and with `=` the `OR` would be NULL and drop the row from
/// both Sent and To yourself.
const IS_SELF: &str = "(p.destination IS p.node_pubkey OR EXISTS (SELECT 1 FROM ln_invoices s \
     WHERE s.node_pubkey = p.node_pubkey AND s.payment_hash = p.payment_hash))";

/// Whether payment `p`'s stored `amount_msat` is a real amount rather than the placeholder
/// zero: LND always gives one; Core Lightning's head sums complete parts when succeeded, or
/// pending parts while one is in flight, and has no amount when no pending part exists (an
/// all-failed group waiting for its seal or a failed head).
const AMOUNT_KNOWN: &str = "(p.groupid IS NULL OR p.status = 'succeeded' OR EXISTS (\
     SELECT 1 FROM ln_payment_parts x WHERE x.node_pubkey = p.node_pubkey \
       AND x.payment_hash = p.payment_hash AND x.groupid = p.groupid \
       AND x.status = 'in_flight'))";

/// A candidate row with its sort key.
struct Candidate {
    key: (i64, bool, u64),
    row: Movement,
}

fn status_str(text: &str) -> &'static str {
    match text {
        "succeeded" => "succeeded",
        "failed" => "failed",
        "settled" => "settled",
        _ => "in_flight",
    }
}

/// The payments query for `filter`: ?1 node, ?2/?3 the (time, index) bound, ?4 include failed,
/// ?5 how many. Its memo column — the first invoice with the payment's hash, for a payment to
/// yourself — is one `idx_ln_invoices_hash_idx` lookup per row (v11, D47).
fn payments_sql(filter: Filter) -> String {
    format!(
        "SELECT p.idx, p.amount_msat, p.fee_msat, p.status, p.created, p.destination, {IS_SELF},
                (SELECT s.memo FROM ln_invoices s WHERE s.node_pubkey = p.node_pubkey
                    AND s.payment_hash = p.payment_hash ORDER BY s.idx LIMIT 1), {AMOUNT_KNOWN}
           FROM ln_payments p
          WHERE p.node_pubkey = ?1 AND p.status != 'not_stored' AND (p.created, p.idx) < (?2, ?3)
            AND (?4 OR p.status != 'failed') AND {}
          ORDER BY p.created DESC, p.idx DESC LIMIT ?5",
        filter.payment_condition(IS_SELF)
    )
}

/// Up to `n` payments before `cursor` that pass `query`, newest first.
fn payment_candidates(
    conn: &Connection,
    pubkey: &str,
    query: &ListQuery,
    n: u32,
) -> Result<Vec<Candidate>, Box<dyn Error>> {
    // (time, idx) < bound: after a payment row (time, p, I) that is (time, I); after an
    // invoice row (time, i, I) every payment of that second came first, so (time, 0).
    let bound = match query.cursor {
        None => (i64::MAX, i64::MAX),
        Some(c) if c.payment => (c.time, i64::try_from(c.index)?),
        Some(c) => (c.time, 0),
    };
    let mut stmt = conn.prepare_cached(&payments_sql(query.filter))?;
    let rows = stmt.query_map(params![pubkey, bound.0, bound.1, query.failed, n], |r| {
        let index: u64 = r.get(0)?;
        let time: i64 = r.get(4)?;
        let is_self: bool = r.get(6)?;
        let status: String = r.get(3)?;
        let known: bool = r.get(8)?;
        let amount: u64 = r.get(1)?;
        Ok(Candidate {
            key: (time, true, index),
            row: Movement {
                kind: if is_self { "self" } else { "sent" },
                status: status_str(&status),
                amount_msat: known.then_some(amount),
                fee_msat: Some(r.get(2)?),
                time,
                memo: if is_self { r.get(7)? } else { None },
                keysend: false,
                destination: r.get(5)?,
                cursor: LnCursor {
                    time,
                    payment: true,
                    index,
                }
                .to_string(),
            },
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Up to `n` received invoices before `cursor`, newest first: settled, and not paid by one of
/// your own payments (that one is listed as "to yourself"). With the `All` filter a Core
/// Lightning invoice whose open row a checked reread proved absent (D62 choice 6) is listed too,
/// as `kind = "invoice"`, `status = "deleted_unknown"`, at its creation time — never as canceled.
fn invoice_candidates(
    conn: &Connection,
    pubkey: &str,
    query: &ListQuery,
    n: u32,
) -> Result<Vec<Candidate>, Box<dyn Error>> {
    // After an invoice row: (time, I). After a payment row of second `time`, every invoice of
    // that second is still to come: (time, +∞).
    let bound = match query.cursor {
        None => (i64::MAX, i64::MAX),
        Some(c) if c.payment => (c.time, i64::MAX),
        Some(c) => (c.time, i64::try_from(c.index)?),
    };
    let show_deleted = query.filter == Filter::All;
    let mut stmt = conn.prepare_cached(
        "SELECT i.idx, i.amount_msat, \
                CASE WHEN i.status = 'deleted_unknown' THEN i.created ELSE i.settled END AS t, \
                i.memo, i.keysend, \
                CASE WHEN i.status = 'deleted_unknown' THEN 'deleted_unknown' ELSE 'settled' END \
           FROM ln_invoices i \
          WHERE i.node_pubkey = ?1 \
            AND (i.status = 'settled' OR (i.status = 'deleted_unknown' AND ?5)) \
            AND (CASE WHEN i.status = 'deleted_unknown' THEN i.created ELSE i.settled END, i.idx) \
                < (?2, ?3) \
            AND NOT EXISTS (SELECT 1 FROM ln_payments p WHERE p.node_pubkey = i.node_pubkey \
                              AND p.payment_hash = i.payment_hash \
                              AND p.status NOT IN ('failed', 'not_stored')) \
          ORDER BY t DESC, i.idx DESC LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![pubkey, bound.0, bound.1, n, show_deleted], |r| {
        let index: u64 = r.get(0)?;
        let time: i64 = r.get(2)?;
        let status: String = r.get(5)?;
        let row_status = if status == "deleted_unknown" {
            "deleted_unknown"
        } else {
            "settled"
        };
        Ok(Candidate {
            key: (time, false, index),
            row: Movement {
                kind: if row_status == "deleted_unknown" {
                    "invoice"
                } else {
                    "received"
                },
                status: row_status,
                amount_msat: Some(r.get(1)?),
                fee_msat: None,
                time,
                memo: r.get(3)?,
                keysend: r.get(4)?,
                destination: None,
                cursor: LnCursor {
                    time,
                    payment: false,
                    index,
                }
                .to_string(),
            },
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// How many failed payments pass `filter` (?1 the node).
fn failed_count_sql(filter: Filter) -> String {
    format!(
        "SELECT COUNT(*) FROM ln_payments p WHERE p.node_pubkey = ?1 \
         AND p.status = 'failed' AND {}",
        filter.payment_condition(IS_SELF)
    )
}

/// One page of the list for `pubkey`'s node: newest first, at most `query.limit` rows; a page
/// also counts the failed payments the filter has.
pub fn list(conn: &Connection, pubkey: &str, query: &ListQuery) -> Result<Page, Box<dyn Error>> {
    page(conn, pubkey, query, true)
}

/// [`list`] with the failed-payment count optional: the Overview card's latest rows never show
/// it, and counting every failed payment each sync round only to discard the number was pure
/// cost (D59). The rows are identical either way.
fn page(
    conn: &Connection,
    pubkey: &str,
    query: &ListQuery,
    include_failed_count: bool,
) -> Result<Page, Box<dyn Error>> {
    let n = query.limit + 1; // one more than shown: tells whether a next page exists
    let mut all = Vec::new();
    if query.filter.payments() {
        all.extend(payment_candidates(conn, pubkey, query, n)?);
    }
    if query.filter.invoices() {
        all.extend(invoice_candidates(conn, pubkey, query, n)?);
    }
    // Newest first: (time, payment-before-invoice, index), all descending.
    all.sort_by_key(|c| std::cmp::Reverse(c.key));
    let more = all.len() > query.limit as usize;
    all.truncate(query.limit as usize);
    let rows: Vec<Movement> = all.into_iter().map(|c| c.row).collect();
    let next_cursor = if more {
        rows.last().map(|r| r.cursor.clone())
    } else {
        None
    };
    let failed_count = if include_failed_count && query.filter.payments() {
        conn.query_row(&failed_count_sql(query.filter), [pubkey], |r| r.get(0))?
    } else {
        0
    };
    Ok(Page {
        rows,
        next_cursor,
        failed_count,
    })
}

/// The `n` newest movements (failed payments left out) — the Overview card's.
pub fn latest(conn: &Connection, pubkey: &str, n: u32) -> Result<Vec<Movement>, Box<dyn Error>> {
    let query = ListQuery {
        filter: Filter::All,
        cursor: None,
        limit: n,
        failed: false,
    };
    Ok(page(conn, pubkey, &query, false)?.rows)
}

/// Your open invoices that haven't expired at `now`, newest first (at most [`MAX_WAITING`]);
/// keysend / AMP receipts are left out: they are not invoices you asked someone to pay. Expiry
/// filters this presentation only: synchronization keeps rereading expired open invoices until
/// they reach a terminal status.
pub fn waiting(conn: &Connection, pubkey: &str, now: i64) -> Result<Vec<Waiting>, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(
        "SELECT amount_msat, memo, created, expires FROM ln_invoices
          WHERE node_pubkey = ?1 AND status = 'open' AND keysend = 0 AND expires > ?2
          ORDER BY created DESC, idx DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![pubkey, now, MAX_WAITING], |r| {
        Ok(Waiting {
            amount_msat: r.get(0)?,
            memo: r.get(1)?,
            created: r.get(2)?,
            expires: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests;
