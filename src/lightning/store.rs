//! Your Lightning node's payments and invoices in `history.db` (schema v10, D46; the memo index v11, D47; its channel txs v12, D48, `crate::lightning::channels`): what the sync
//! writes ([`store`], [`cancel_absent`], [`bind_node`], [`forget`]) and what the Activity feed reads ([`list`],
//! [`waiting`]; D58) and the live view ([`latest`]).
//!
//! **One node at a time.** Rows are keyed `(node_pubkey, index)` and the `meta` key
//! [`NODE_KEY`] names the node they belong to — the pubkey the sync last saw. A sync
//! for a different pubkey first deletes every row ([`bind_node`]); removing the node in
//! Settings ([`forget`], after the vault write, D44's order) or finding no node configured at
//! unlock ([`reconcile`]) deletes them all. `secure_delete` (on for every connection, see
//! `store::open`) overwrites what is deleted.
//!
//! **What a row means** is decided here, in SQL, at read time:
//! - *sent* — a payment (failed ones only when asked: `failed`);
//! - *received* — a settled invoice, unless one of your own payments paid it;
//! - *to yourself* — a payment whose hash is one of your invoices': one row, the invoice is not
//!   listed again; its memo is your own invoice's.
//!
//! **Paging** is newest first by `(time, kind, index)` — a payment's time is when it was made,
//! a received invoice's when it was settled; at the same second a payment sorts before an
//! invoice. Each table is read along its own `(node_pubkey, time, idx)` index up to the page
//! size, and the two are merged here: a page costs O(page). The cursor is `time:kind:index`
//! of the last row (`kind` = `p` or `i`), parsed strictly ([`LnCursor::parse`]); the Activity
//! feed carries it as its Lightning part (`crate::wallet::feed`, D58).

use crate::lightning::history::{Batch, HistorySummary, Kind, MAX_INDEX};
use crate::wallet::transactions::BadRequest;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;

/// The `meta` key naming the node whose rows are stored.
pub const NODE_KEY: &str = "ln_node";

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
             WHERE node_pubkey = ?1",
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

/// Is the highest stored invoice canceled? Native SQLite can reuse its index after a backend
/// that deletes canceled invoices drops one (LND), so this is the one stored position that can
/// hide a distinct newer invoice.
pub fn top_invoice_canceled(conn: &Connection, pubkey: &str) -> Result<bool, Box<dyn Error>> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM ln_invoices WHERE node_pubkey = ?1 ORDER BY idx DESC LIMIT 1",
            [pubkey],
            |row| row.get(0),
        )
        .optional()?;
    Ok(status.as_deref() == Some("canceled"))
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>, Box<dyn Error>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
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

/// Mark open invoices a successful, checked reread page proves absent as canceled. `first` is
/// the reread's first unfinished index. `last` is the last returned index for a full page; it is
/// `None` for a short page (including an empty one), which proves absence through the end of the
/// node's list. `present` is that page's indexes, bounded by the checked page-size limit.
///
/// Only called for a backend whose [`super::history::HistoryMode::absence_is_canceled`] is set
/// (LND removes canceled invoices from its list); payments are never inferred absent.
pub fn cancel_absent(
    conn: &Connection,
    pubkey: &str,
    first: u64,
    last: Option<u64>,
    present: &[u64],
) -> Result<usize, Box<dyn Error>> {
    let mut sql = String::from(
        "UPDATE ln_invoices SET status = 'canceled' \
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
    let mut values: Vec<&dyn rusqlite::ToSql> = vec![&pubkey, &first];
    if let Some(last) = &last {
        values.push(last);
    }
    values.extend(present.iter().map(|index| index as &dyn rusqlite::ToSql));
    Ok(conn.execute(&sql, rusqlite::params_from_iter(values))?)
}

/// Delete every Lightning row and mark (inside the caller's transaction); how many rows went.
fn delete_all(sql: &Connection) -> Result<usize, Box<dyn Error>> {
    let mut deleted = sql.execute("DELETE FROM ln_payments", [])?;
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

/// At unlock (with `ownership::reconcile`): no node configured → no Lightning rows. This
/// finishes a removal whose purge failed after the vault was written (D44's order).
pub fn reconcile(conn: &mut Connection, node_configured: bool) -> Result<(), Box<dyn Error>> {
    if !node_configured {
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
    /// Invoices you issued that carried at least one route hint (keysend / AMP left out: no
    /// invoice was shown).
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
    Ok(HistorySummary {
        payments,
        invoices,
        loading: false,
        capped,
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
    /// `sent`, `received` or `self` (to yourself).
    pub kind: &'static str,
    /// `succeeded`, `in_flight` or `failed` (payments); `settled` (received).
    pub status: &'static str,
    /// What the payee got (sent, to yourself) or what came in (received), in msat.
    pub amount_msat: u64,
    /// Sent and to yourself: the routing fee paid, in msat.
    pub fee_msat: Option<u64>,
    /// When it was made (payments) or settled (received), unix seconds.
    pub time: i64,
    /// Received: the invoice's text; to yourself: your own invoice's. Untrusted text: the page
    /// escapes it.
    pub memo: Option<String>,
    /// Received through keysend / AMP (no invoice, no memo).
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

/// "Is payment `p` to yourself?" — one of your invoices has its hash.
const IS_SELF: &str = "EXISTS (SELECT 1 FROM ln_invoices s \
     WHERE s.node_pubkey = p.node_pubkey AND s.payment_hash = p.payment_hash)";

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
                    AND s.payment_hash = p.payment_hash ORDER BY s.idx LIMIT 1)
           FROM ln_payments p
          WHERE p.node_pubkey = ?1 AND (p.created, p.idx) < (?2, ?3)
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
        Ok(Candidate {
            key: (time, true, index),
            row: Movement {
                kind: if is_self { "self" } else { "sent" },
                status: status_str(&status),
                amount_msat: r.get(1)?,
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
/// your own payments (that one is listed as "to yourself").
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
    let mut stmt = conn.prepare_cached(
        "SELECT i.idx, i.amount_msat, i.settled, i.memo, i.keysend FROM ln_invoices i
          WHERE i.node_pubkey = ?1 AND i.status = 'settled' AND (i.settled, i.idx) < (?2, ?3)
            AND NOT EXISTS (SELECT 1 FROM ln_payments p WHERE p.node_pubkey = i.node_pubkey
                              AND p.payment_hash = i.payment_hash AND p.status != 'failed')
          ORDER BY i.settled DESC, i.idx DESC LIMIT ?4",
    )?;
    let rows = stmt.query_map(params![pubkey, bound.0, bound.1, n], |r| {
        let index: u64 = r.get(0)?;
        let time: i64 = r.get(2)?;
        Ok(Candidate {
            key: (time, false, index),
            row: Movement {
                kind: "received",
                status: "settled",
                amount_msat: r.get(1)?,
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
/// keysend / AMP ones are not invoices anyone was shown. Expiry filters this presentation only:
/// synchronization keeps rereading expired open invoices until they reach a terminal status.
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
