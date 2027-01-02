//! Your node's payments and invoices (D46; Core Lightning's grouping and deleted invoices,
//! D62): what they are to this app, the rules every value from the node must pass, and the sync
//! that copies them into `history.db` page by page.
//!
//! ```text
//!   poll task, each round (after the channel reads):
//!     bind the node (info's pubkey): another node's rows → purged
//!     for payments, then invoices — if the credential allows the call:
//!       ⓪ numbering: when rows are stored, at the task's first round, after an outage and
//!          once an hour (NUMBERING_ROUNDS): on LND one newest entry at or below the highest
//!          settled invoice or succeeded payment (preferring one with a non-empty hash, or the
//!          stored top when none), offset anchor + 1 reversed; on a forward-only backend the
//!          oldest, offset 0; or up to PAGE_MIN when that doesn't settle it, compared with the
//!          stored numbering → proof stops this list, says why and deletes nothing (nothing
//!          later in the list runs); an empty invoice list or an unplaced list is held and
//!          checked again each round while finished rows are stored (step ① waits too for an
//!          anchored LND invoice list); an empty payment list is not held and is checked again
//!          next round
//!       ① newer:   offset = highest stored index, forwards      ─┐ ≤ CATCH_UP_PAGES
//!       ② older:   offset = lowest stored index, backwards      ─┘   pages a round
//!                  (only if the backend's HistoryMode reads backwards; until a short page =
//!                  the beginning, or MAX_ROWS)
//!       ③ reused top (invoices): while the highest stored row is canceled, one backwards page
//!                  of ≤ CANCELED_TOP_PAGE entries ending there, when the backend's history
//!                  treats absence as cancellation
//!       ④ unfinished (in flight / open, any expiry): re-read from the lowest, ≤ REREAD_PAGES
//!                    pages a round, each asking only through the last unfinished index within
//!                    one page plus one entry; a checked page proves an open invoice absent →
//!                    canceled (LND) or deleted_unknown (Core Lightning, never canceled)
//!     summary + the latest movements → the view
//! ```
//!
//! **Renumbered or rebuilt nodes.** A node can number its list differently while keeping its
//! key: LND's native-SQL migration renumbers payments from 1 (and invoices when canceled ones
//! were deleted or not migrated), and a node rebuilt from its seed starts from 1 under the same
//! public key. Every step reads by index, so it would miss new entries, store some twice and
//! cancel or delete open invoices; and on a rebuilt node the stored rows may be the only copy.
//! `store::same_numbering` / `store::same_cln_payments` hold the proof: a finished stored
//! entry's hash under another index, or nothing listed where it was stored and something
//! contradicting a finished stored row. On LND the check anchors at the highest settled invoice
//! or succeeded payment, preferring one with a non-empty hash (`store::highest_done`): a
//! non-empty invoice page that doesn't list that settled invoice, any invoice above an absent
//! settled one, or a different hash at or below the anchor proves the change (LND deletes only
//! canceled invoices). On proof the list stops (nothing is deleted or fetched again by itself)
//! and the reason says so, including what a rescan from scratch deletes; the user chooses a
//! rescan. An empty list, deleted old entries, gaps and reused top indexes prove nothing;
//! while an empty invoice list or an unplaced list is seen and finished rows are stored, steps
//! ②–④ are held for that list (and step ① also waits for an LND invoice list anchored at a
//! settled row), so open invoices stay open. A new entry or matching page normally lets the
//! check decide; an empty payment list is never held (absence cancels nothing, and the check
//! runs again next round, comparing an entry at or below the anchor while step ① stores one
//! above the stored top). Rare states go unnoted without proof. Two stay held without a
//! message: an LND payment list whose stored copy is incomplete (beyond the row cap, or an
//! interrupted first copy) when the node was rebuilt or renumbered and its newest 25 entries
//! are all new at numbers below the stored ones; and an LND invoice list where the anchor's
//! number holds an entry without a hash and no other listed entry decides (LND 0.22 also
//! returns an empty hash for an old hold invoice whose stored request it can't decode, so it
//! isn't proof). Two more go unnoticed: an LND payment list whose rebuilt entries all sit
//! between the anchor and the stored top (the page at or below the anchor is empty, step ①
//! starts above them, and failed rows between are not reread); and an LND invoice list whose
//! only settled rows are receipts without a hash where a different receipt without a hash at
//! the anchor matches, so a stored open invoice at a reused number can be replaced.
//!
//! **Retried LND payments.** While the highest stored payment is failed, step ① starts one
//! index earlier so a retry that reused that index is read and replaces the row. In step ④, an
//! in-flight payment a checked reread proves gone turns failed only when the same hash is stored
//! under a higher index (LND removes a failed payment's old index when it retries it); without a
//! newer try of the same hash nothing is inferred. Core Lightning's grouped payments are
//! unchanged.
//!
//! **Paging contract.** `PageRequest.offset` is *exclusive*; a forward page lists the entries
//! after it in ascending index order, a reversed page the entries before it (offset 0 = from
//! the newest). A page shorter than asked means there is nothing further that way. A backend that
//! supports older pages backwards says so in its [`LightningNode::history_mode`]; a forward-only
//! backend starts at offset 0 and never receives a reversed request. The sync checks every page
//! against this — indexes unique, all past the offset in the asked direction, no more than asked
//! — and refuses one that isn't ([`check_page`]): a node that pages otherwise can't be paged
//! safely, so nothing of that page is stored.
//!
//! **Core Lightning's contract (D62).** A CLN payment is several `listsendpays` attempts / MPP
//! parts grouped by `(payment_hash, groupid)` into one head row; its open parts live in
//! `ln_payment_parts` (see `crate::lightning::store::store_cln_payments`). Pages are forward
//! only from the persisted `ln_cln_payments_seen` cursor; a page's raw count and highest index
//! (`PaymentPage`) still count and advance even when a backend skips an unamountable entry, and
//! that skip is saved with the page as the summary's `payments_inexact`. A
//! succeeded group compacts during catch-up once a newer page holds an entry created strictly
//! after its earliest completion (D62's 2026-12-22 amendment), otherwise only once the newer
//! pass reached a short page: a succeeded group sets `compacted = 1` and drops its parts, an
//! all-failed group becomes `failed` with `sealed_upto` and ignores entries at or below it (a
//! retry part above the watermark reopens it). While the newer pass still has pages to fetch,
//! the Core Lightning payments reread is skipped until a short newer page reaches the end. A
//! reread page compacts only when that page is itself short. An entry at or below the cursor
//! whose group has no stored head is ignored, so a reread never resurrects an evicted payment.
//! Invoices are read with `listinvoices` and each
//! entry is decoded in memory for its creation time and route hints only when its index is not
//! already remembered from `history.db` or a prior decode (seeded by `seed_invoice_metadata`);
//! `cancel_absent` is never run for CLN — a checked reread proving an open invoice absent
//! stores `deleted_unknown` (D62 choice 6), never `canceled`. LND's steps ② and ③ and
//! cancellation stay exactly as they were.
//!
//! **Rereads can meet fresh entries.** An entry can be created between the newer and reread
//! passes; a backend can also reuse its highest deleted index (LND's native-SQL invoice backend
//! can). Fresh entries are stored while room remains. At [`MAX_ROWS`], known rows still update,
//! but a fresh entry is ignored and logged as `history full` rather than replacing a stored row.
//! For CLN, a new group beyond `MAX_ROWS` evicts the oldest head with no pending part (whatever
//! its provisional status) and forward catch-up ends with the newest groups; at
//! `CLN_MAX_PART_ROWS` the oldest all-failed group other than the one being stored is deleted
//! whole before an open group is tombstoned.
//!
//! **Bounded.** ≤ [`PAGE_MAX`] entries a page (halved, down to [`PAGE_MIN`], while an answer is
//! larger than the 2 MiB cap; a reread request already capped below the page size halves only
//! itself, down to one entry; Core Lightning's invoice pages start at
//! [`CLN_INVOICE_PAGE_MAX`] because it decodes each new invoice one request at a time),
//! ≤ [`MAX_ROWS`] stored per kind (older ones are then not fetched
//! and the oldest are dropped as new ones come), one canceled-top invoice page of at most
//! [`CANCELED_TOP_PAGE`] entries a round, and a memo ≤ [`MAX_MEMO_BYTES`]. Core Lightning adds
//! `store::CLN_PARTS_PER_GROUP` live parts per open group and `store::CLN_MAX_PART_ROWS` part
//! rows in all; an invoice string sent to `decode` is ≤ `cln::MAX_INVOICE_TEXT_BYTES`.
//!
//! **Written only by the current task.** Every DB step runs through [`HistoryDb`], which checks
//! the hub's generation *under the DB lock*: a task that a config save, a rescan or Lock
//! replaced can't write a row after the purge that replaced it.

use super::{Allowed, Call, Hub, LightningNode, NodeError, Unavailable};
use crate::lightning::store::{self, Movement};
use crate::util::locked;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashSet;
use std::error::Error;
use std::sync::{Arc, Mutex};

/// Most entries asked for in one page (a chosen cap; LND accepts more).
pub const PAGE_MAX: u32 = 500;
/// Most invoices asked for in one page on Core Lightning: it decodes each new invoice with
/// its own request, so smaller pages bound what a Lock loses to the current page (≤ 50
/// decodes instead of ≤ 500) while [`CATCH_UP_PAGES`] pages a round still cover 250 new
/// invoices. LND's invoice pages and all payment pages keep [`PAGE_MAX`].
pub const CLN_INVOICE_PAGE_MAX: u32 = 50;
/// Smallest page the kind's page size shrinks to when answers are too large; a request already
/// capped below it (a small reread) halves only itself, down to one entry.
pub const PAGE_MIN: u32 = 25;
/// Invoices read by the canceled-top reconciliation in one round. Deleted indexes do not occupy
/// the page, so a deleted canceled run of any length still leaves the remaining and reused top
/// here. The 25 entries (the ordinary [`PAGE_MIN`]) cover up to 25 replacements between rounds;
/// a larger burst can leave older reused indexes undiscovered. The small fixed page bounds the
/// repeated Tor download and upserts when an expired unpaid invoice leaves a canceled top.
pub const CANCELED_TOP_PAGE: u32 = PAGE_MIN;
/// Most rows stored per kind (payments, invoices).
pub const MAX_ROWS: u64 = 100_000;
/// Longest memo kept, in bytes (cut on a character boundary).
pub const MAX_MEMO_BYTES: usize = 1_024;
/// Pages of new or older entries fetched per kind and round (more come in the next round,
/// a few seconds later).
pub const CATCH_UP_PAGES: usize = 5;
/// Pages of unfinished entries re-read per kind and round.
pub const REREAD_PAGES: usize = 5;
/// Rounds between two comparisons of the node's numbering with the stored one: 60 rounds at
/// the ordinary minute refresh, an hour. The node can only renumber while it is stopped or
/// rebuilt; a task's first round and the first round after an outage compare at once.
pub const NUMBERING_ROUNDS: u32 = 60;
/// 21 million BTC in millisatoshis: no amount can be larger.
pub const MAX_MSAT: u64 = 21_000_000 * 100_000_000 * 1_000;
/// The largest index or time accepted (2^53: exact as a JSON number in the page, and far
/// beyond any real node).
pub const MAX_INDEX: u64 = 1 << 53;
/// No Lightning payment predates Bitcoin: 2009-01-03.
pub const MIN_TIME: i64 = 1_230_940_800;
/// A node's clock may run ahead a little; a day more is not a clock any more.
pub const CLOCK_SLACK: i64 = 86_400;
/// An invoice's expiry is cut to ten years (only the "waiting to be paid" list reads it).
pub const MAX_EXPIRY: i64 = 10 * 365 * 86_400;

// ---------- what the app keeps of a payment and an invoice ----------

/// The two lists the node keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The payments you sent.
    Payments,
    /// The invoices you made.
    Invoices,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Payments, Kind::Invoices];

    /// The app call that reads it.
    pub fn call(self) -> Call {
        match self {
            Kind::Payments => Call::Payments,
            Kind::Invoices => Call::Invoices,
        }
    }

    /// Its name, as the view's `unavailable` features and the store's keys say it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Payments => "payments",
            Kind::Invoices => "invoices",
        }
    }

    fn slot(self) -> usize {
        match self {
            Kind::Payments => 0,
            Kind::Invoices => 1,
        }
    }
}

/// One page to ask the node for: the entries after `offset` (or before it, `reversed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    pub offset: u64,
    pub max: u32,
    pub reversed: bool,
}

/// One page of payments as the node answered it: the checked rows the app keeps, the raw page
/// size (including entries a backend skipped because it had no exact amount, D62 choice 4) and
/// the highest raw index on the page (0 for an empty page). `raw_count` is how the sync knows
/// a page was short even when an entry in it was skipped.
#[derive(Clone, Debug, PartialEq)]
pub struct PaymentPage {
    pub rows: Vec<Payment>,
    pub raw_count: u32,
    pub seen: u64,
}

/// How a node backend's history lists page and treat an invoice missing from a reread (D62).
/// One node kind is configured at a time; each backend reports these behaviours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryMode {
    /// Older entries can be asked for backwards (`PageRequest::reversed`). When false the sync
    /// only moves forwards from offset 0.
    pub backwards: bool,
    /// A checked reread page proving an open invoice absent marks it canceled (and a deleted
    /// canceled top's index may be reused). False: absence is never treated as cancellation.
    pub absence_is_canceled: bool,
    /// A checked reread page proving an open invoice absent stores `deleted_unknown` (D62
    /// choice 6): CLN's `delinvoice` can delete a paid, unpaid or expired invoice, so absence
    /// never proves cancellation. False for LND.
    pub absence_marks_deleted: bool,
    /// Payments arrive as parts grouped by `(payment_hash, groupid)` into one head per payment,
    /// with a persisted `ln_cln_payments_seen` cursor (D62 choice 5). LND's one-row-per-payment
    /// path is unchanged when false.
    pub grouped_payments: bool,
    /// Largest invoice page the sync starts with (before it is halved for an oversized answer):
    /// [`PAGE_MAX`] for LND, [`CLN_INVOICE_PAGE_MAX`] for Core Lightning, which decodes every
    /// new invoice one request at a time.
    pub invoice_page_max: u32,
}

/// Where a payment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentStatus {
    /// Still trying, or waiting for the last hop (also LND's `INITIATED` and anything this app
    /// doesn't know yet: re-read until it is final).
    InFlight,
    Succeeded,
    Failed,
}

impl PaymentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PaymentStatus::InFlight => "in_flight",
            PaymentStatus::Succeeded => "succeeded",
            PaymentStatus::Failed => "failed",
        }
    }
}

/// Where an invoice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvoiceStatus {
    /// Waiting to be paid (also a hold invoice whose payment is held: `ACCEPTED`).
    Open,
    Settled,
    Canceled,
    /// A stored Core Lightning invoice whose open row a checked reread proved absent from the
    /// node (D62 choice 6): it was deleted on the node, and whether it was paid is unknown.
    /// Never returned by a node; never treated as canceled.
    DeletedUnknown,
}

impl InvoiceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            InvoiceStatus::Open => "open",
            InvoiceStatus::Settled => "settled",
            InvoiceStatus::Canceled => "canceled",
            InvoiceStatus::DeletedUnknown => "deleted_unknown",
        }
    }
}

/// A payment you sent, as stored. Never its preimage, its payment request or its route — only
/// the destination of the attempt that succeeded. For Core Lightning, one entry is a sendpay
/// attempt / MPP part (D62 §3): `groupid` names the group it belongs to (`None` for LND).
#[derive(Clone, Debug, PartialEq)]
pub struct Payment {
    /// The node's list index (1, 2, …).
    pub index: u64,
    /// 64 lowercase hex.
    pub hash: String,
    /// What the payee got, fees excluded.
    pub amount_msat: u64,
    pub fee_msat: u64,
    pub status: PaymentStatus,
    /// Unix seconds.
    pub created: i64,
    /// When it succeeded (unix seconds), if it did and the node says.
    pub settled: Option<i64>,
    /// The last hop of the succeeded attempt's route (66 hex); `None` otherwise.
    pub destination: Option<String>,
    /// Core Lightning: the `groupid` this sendpay entry belongs to (`(payment_hash, groupid)`
    /// names the payment); `None` for LND's one-row-per-payment entries.
    pub groupid: Option<u64>,
}

/// An invoice you made, as stored. Never its preimage or its payment request.
#[derive(Clone, Debug, PartialEq)]
pub struct Invoice {
    /// The node's list index (1, 2, …).
    pub index: u64,
    /// 64 lowercase hex, or empty when the node knows no hash (LND's spontaneous AMP receipt, or
    /// a stored request it can no longer decode); an empty hash never matches a payment's.
    pub hash: String,
    /// Settled: what was paid. Otherwise what it asks (0 = any amount).
    pub amount_msat: u64,
    pub status: InvoiceStatus,
    pub created: i64,
    pub settled: Option<i64>,
    /// `created` + its expiry (cut to [`MAX_EXPIRY`]).
    pub expires: i64,
    /// The invoice's text, cleaned ([`clean_memo`]); `None` when there is none. LND keysend /
    /// AMP receipts have none; a Core Lightning keysend receipt's is the sender's text.
    pub memo: Option<String>,
    /// A keysend or AMP receipt: no invoice was shown to anyone. Core Lightning's `keysend`
    /// plugin records an invoice on the node for a receipt, whose `memo` may hold the sender's
    /// text.
    pub keysend: bool,
    /// How many route hints it carried (D50): each names a private channel of yours to whoever
    /// is shown the invoice. 0 = none.
    pub route_hints: u32,
}

/// One page of either list.
#[derive(Clone, Debug, PartialEq)]
pub enum Batch {
    Payments(Vec<Payment>),
    Invoices(Vec<Invoice>),
}

impl Batch {
    /// The page's indexes, in its order.
    pub fn indexes(&self) -> Vec<u64> {
        match self {
            Batch::Payments(p) => p.iter().map(|p| p.index).collect(),
            Batch::Invoices(i) => i.iter().map(|i| i.index).collect(),
        }
    }
}

// ---------- the rules every value from the node passes ----------

/// An entry's index: 1 ..= [`MAX_INDEX`].
pub fn check_index(n: u64) -> Result<u64, String> {
    if (1..=MAX_INDEX).contains(&n) {
        Ok(n)
    } else {
        Err(format!("an index out of range ({n})"))
    }
}

/// A payment hash: exactly 64 hex characters (lowercased here).
pub fn check_hash(text: &str) -> Result<String, String> {
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(text.to_ascii_lowercase())
    } else {
        Err("a payment hash that isn't 64 hex characters".into())
    }
}

/// A node's public key: 66 hex characters, starting 02 or 03 (lowercased here).
pub fn check_pubkey(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    if lower.len() == 66
        && (lower.starts_with("02") || lower.starts_with("03"))
        && lower.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Ok(lower)
    } else {
        Err("a node key that isn't 66 hex characters".into())
    }
}

/// An amount: at most 21 million BTC, in msat. (Negative numbers never get here: the JSON
/// reader takes only unsigned ones.)
pub fn check_msat(n: u64) -> Result<u64, String> {
    if n <= MAX_MSAT {
        Ok(n)
    } else {
        Err("an amount larger than 21 million BTC".into())
    }
}

/// A time (unix seconds): after Bitcoin began, and not more than a day ahead of `now`.
pub fn check_time(t: u64, now: i64) -> Result<i64, String> {
    match i64::try_from(t) {
        Ok(t) if (MIN_TIME..=now + CLOCK_SLACK).contains(&t) => Ok(t),
        _ => Err(format!("a time out of range ({t})")),
    }
}

/// A memo as the app keeps it: control characters (line breaks, NUL, direction overrides…)
/// turned into spaces, the ends trimmed, cut to [`MAX_MEMO_BYTES`] on a character boundary.
/// The page escapes it again: this is not what makes it safe to show, only tidy and bounded.
pub fn clean_memo(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() || is_bidi(c) { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    let mut end = trimmed.len().min(MAX_MEMO_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1; // back to the start of the character the cut fell in
    }
    trimmed[..end].trim_end().to_string()
}

/// Unicode's directional formatting characters (they could reorder the page's text).
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// Does `indexes` follow the paging contract (see the module notes) for `request`? Unique, at
/// most `request.max`, and all after the offset (forwards) or before it (reversed, offset > 0).
fn check_indexes(request: PageRequest, indexes: &[u64], what: &str) -> Result<(), String> {
    let unique: HashSet<u64> = indexes.iter().copied().collect();
    let beyond = |i: &u64| {
        if request.reversed {
            request.offset == 0 || *i < request.offset
        } else {
            *i > request.offset
        }
    };
    if indexes.len() > request.max as usize
        || unique.len() != indexes.len()
        || !indexes.iter().all(beyond)
    {
        return Err(format!(
            "your node's {what} list doesn't page the way this app reads it, so it isn't shown"
        ));
    }
    Ok(())
}

/// Does `page` follow the paging contract (see the module notes) for `request`? Indexes
/// unique, at most `request.max`, and all after the offset (forwards) or before it (reversed,
/// offset > 0).
pub fn check_page(request: PageRequest, page: &Batch) -> Result<(), String> {
    let indexes = page.indexes();
    let what = match page {
        Batch::Payments(_) => "payment",
        Batch::Invoices(_) => "invoice",
    };
    check_indexes(request, &indexes, what)
}

/// Check a payment page with its raw count and highest index: the kept rows follow the paging
/// contract, the raw page holds no more than asked, `seen` is a valid index no lower than any
/// kept row and `raw_count` is at least the kept rows' count.
fn check_payment_page(request: PageRequest, page: &PaymentPage) -> Result<(), String> {
    let indexes: Vec<u64> = page.rows.iter().map(|p| p.index).collect();
    check_indexes(request, &indexes, "payment")?;
    if (page.raw_count as usize) > request.max as usize
        || (page.raw_count as usize) < indexes.len()
        || page.seen > MAX_INDEX
        || (page.raw_count > 0 && page.seen <= request.offset)
        || page.rows.iter().any(|p| p.index > page.seen)
    {
        return Err(
            "your node's payment list doesn't page the way this app reads it, so it isn't shown"
                .into(),
        );
    }
    Ok(())
}

// ---------- the DB, written only by the current task ----------

/// `history.db` as the poll task uses it: every step on the blocking pool, under the DB lock,
/// and only while the task's generation is still the hub's current one.
#[derive(Clone)]
pub struct HistoryDb {
    db: Arc<Mutex<Connection>>,
    hub: Arc<Hub>,
    generation: u64,
}

/// A step that didn't run: the task is stale (replaced), or the DB failed.
#[derive(Debug, PartialEq)]
pub enum DbStop {
    /// A newer task (config save, rescan, Lock) replaced this one: stop quietly.
    Stale,
    /// The DB said no (the text says why).
    Failed(String),
}

impl HistoryDb {
    pub fn new(db: Arc<Mutex<Connection>>, hub: Arc<Hub>, generation: u64) -> Self {
        HistoryDb {
            db,
            hub,
            generation,
        }
    }

    /// Run `step` on the DB — if this task is still current. The generation is checked while
    /// the DB lock is held, so a queued step of a replaced task never starts. A step that already
    /// passed the check may finish after teardown; a purge of the same session takes this same DB
    /// lock, so it is ordered after that running commit, never before it.
    ///
    /// Ownership: `step` is moved into the blocking task (`'static`), and so are clones of the
    /// two `Arc`s — the closure owns what it uses, the caller keeps its own handles.
    pub async fn run<T: Send + 'static>(
        &self,
        step: impl FnOnce(&mut Connection) -> Result<T, Box<dyn Error>> + Send + 'static,
    ) -> Result<T, DbStop> {
        let (db, hub, generation) = (Arc::clone(&self.db), Arc::clone(&self.hub), self.generation);
        tokio::task::spawn_blocking(move || {
            let mut conn = locked(&db);
            if !hub.is_current(generation) {
                return Err(DbStop::Stale);
            }
            step(&mut conn).map_err(|e| DbStop::Failed(e.to_string()))
        })
        .await
        .unwrap_or_else(|e| Err(DbStop::Failed(e.to_string())))
    }
}

// ---------- the sync ----------

/// How far the copy in `history.db` is, for the page ("N payments loaded…").
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct HistorySummary {
    /// Payments stored.
    pub payments: u64,
    /// Invoices stored.
    pub invoices: u64,
    /// Older entries are still being fetched (the first sync takes several rounds).
    pub loading: bool,
    /// [`MAX_ROWS`] reached for a kind: older entries aren't fetched.
    pub capped: bool,
    /// Some payments were skipped because the node gave no exact amount or fee (D62 choice 4):
    /// the page says so; stored with the history (`meta.ln_cln_payments_inexact`) and cleared
    /// with it on rescan, node change or removal.
    pub payments_inexact: bool,
}

/// The task's memory between rounds (lost with the task: it only tunes the next requests).
#[derive(Debug)]
pub struct SyncState {
    /// Page size per kind, halved while answers are too large.
    page_size: [u32; 2],
    /// Where the next re-read of unfinished entries starts, per kind (after this index).
    reread_after: [u64; 2],
    /// Rows kept per kind: [`MAX_ROWS`] (tests use fewer).
    max_rows: u64,
    /// The backend was given the stored invoice metadata for this task (D62; a new node's
    /// purge or a task restart seeds it again).
    invoice_metadata_seeded: bool,
    /// Rounds until the numbering is compared again, per kind (0 = now: a task's first round,
    /// or the first after an outage).
    numbering_in: [u32; 2],
    /// The numbering proof stopped this kind's list; kept until an outage or a fresh task (a
    /// rescan, a Lock) clears it, so a stopped list makes no further check requests.
    numbering_stopped: [bool; 2],
    /// The last check found an empty invoice list or an unplaced list (payments or invoices)
    /// while finished rows are stored: hold steps ②–④ for the round (step ① also waits for an
    /// LND invoice list anchored at a settled row) and check again next round. An empty
    /// payment list is never held.
    numbering_hold: [bool; 2],
}

impl Default for SyncState {
    fn default() -> Self {
        SyncState {
            page_size: [PAGE_MAX; 2],
            reread_after: [0; 2],
            max_rows: MAX_ROWS,
            invoice_metadata_seeded: false,
            numbering_in: [0; 2],
            numbering_stopped: [false; 2],
            numbering_hold: [false; 2],
        }
    }
}

impl SyncState {
    /// The node was unreachable: it may have been restarted, moved or rebuilt meanwhile, so
    /// compare the numbering again at the next round, even if a list was stopped.
    pub fn node_was_away(&mut self) {
        self.numbering_in = [0; 2];
        self.numbering_stopped = [false; 2];
        self.numbering_hold = [false; 2];
    }

    /// Tests: smaller pages and a smaller row cap, to reach the edges with few entries.
    #[cfg(test)]
    pub fn small(page: u32, max_rows: u64) -> Self {
        SyncState {
            page_size: [page; 2],
            reread_after: [0; 2],
            max_rows,
            invoice_metadata_seeded: false,
            numbering_in: [0; 2],
            numbering_stopped: [false; 2],
            numbering_hold: [false; 2],
        }
    }
}

/// One round's outcome.
#[derive(Debug, PartialEq)]
pub struct Synced {
    /// `None` when neither list may be read (the credential allows neither call).
    pub summary: Option<HistorySummary>,
    /// The newest movements (the Overview card's).
    pub latest: Vec<Movement>,
    /// A list that couldn't be read or stored, and why.
    pub unavailable: Vec<Unavailable>,
    /// More to fetch: the next round should come soon.
    pub more: bool,
}

/// What a missing call means for the payments (listed in the Activity feed, D58).
fn not_allowed(allowed: Allowed, kind: Kind) -> String {
    let call = kind.call();
    format!(
        "Your {} doesn't allow {}, so your {} aren't shown.",
        allowed.credential_noun(),
        allowed.call_label(call),
        kind.name()
    )
}

/// Ask for one payment page with the backend's raw-page metadata, at most `most` entries and
/// never more than the kind's current size, halved while the answer is too large, and check it
/// against the paging contract (including the raw count and highest index a backend reports
/// after skipping an unamountable entry).
async fn fetch_payment_page<N: LightningNode>(
    node: &N,
    offset: u64,
    most: u32,
    size: &mut u32,
) -> Result<(PageRequest, PaymentPage), NodeError> {
    let mut max = most.min(*size);
    loop {
        let request = PageRequest {
            offset,
            max,
            reversed: false,
        };
        match node.payments_page(request).await {
            Err(NodeError::TooLarge(_)) if *size > PAGE_MIN && max == *size => {
                *size = (*size / 2).max(PAGE_MIN);
                max = *size;
            }
            // A request capped below the kind's page size (a small reread) halves only
            // itself, down to one entry, without changing the next page's size.
            Err(NodeError::TooLarge(_)) if max > 1 && max < *size => max = (max / 2).max(1),
            Err(e) => return Err(e),
            Ok(page) => {
                check_payment_page(request, &page).map_err(NodeError::Invalid)?;
                return Ok((request, page));
            }
        }
    }
}

/// Ask for one page — at most `most` entries and never more than the kind's current size,
/// halved while the node's answer is too large — and check that it pages as documented.
async fn fetch_page<N: LightningNode>(
    node: &N,
    kind: Kind,
    offset: u64,
    reversed: bool,
    most: u32,
    size: &mut u32,
) -> Result<(PageRequest, Batch), NodeError> {
    let mut max = most.min(*size);
    loop {
        let request = PageRequest {
            offset,
            max,
            reversed,
        };
        let page = match kind {
            Kind::Payments => node.payments(request).await.map(Batch::Payments),
            Kind::Invoices => node.invoices(request).await.map(Batch::Invoices),
        };
        match page {
            Err(NodeError::TooLarge(_)) if *size > PAGE_MIN && max == *size => {
                *size = (*size / 2).max(PAGE_MIN);
                max = *size;
            }
            // A request capped below the kind's page size (a small reread) halves only
            // itself, down to one entry, without changing the next page's size.
            Err(NodeError::TooLarge(_)) if max > 1 && max < *size => max = (max / 2).max(1),
            Err(e) => return Err(e),
            Ok(batch) => {
                check_page(request, &batch).map_err(NodeError::Invalid)?;
                return Ok((request, batch));
            }
        }
    }
}

/// How many entries a reread from `next` asks for: enough to reach `last`, the highest
/// unfinished index within one page of `next`, plus one more entry. Indexes are unique, so that
/// many entries always cover `next ..= last`; the extra entry leaves the page short when `last`
/// is the node's last entry, which lets a Core Lightning group compact at once.
fn reread_size(next: u64, last: u64) -> u32 {
    u32::try_from(last.saturating_sub(next).saturating_add(2)).unwrap_or(PAGE_MAX)
}

/// Why a kind's sync stopped early.
enum Stop {
    /// The node: unreachable or refused ends the round; denied/unreadable marks the kind.
    Node(NodeError),
    Db(DbStop),
}

impl From<NodeError> for Stop {
    fn from(e: NodeError) -> Self {
        Stop::Node(e)
    }
}

impl From<DbStop> for Stop {
    fn from(e: DbStop) -> Self {
        Stop::Db(e)
    }
}

/// The reason a list stopped because its node numbers it differently than the stored copy.
fn numbering_changed(kind: Kind) -> Stop {
    let k = kind.name();
    Stop::Node(NodeError::Invalid(format!(
        "Your node numbers its {k} differently than before: its database was moved or rebuilt. \
         New {k} aren't added here, and nothing stored is deleted. Settings \u{2192} Data \
         \u{2192} Rescan from scratch deletes the stored Lightning history (payments, invoices \
         and channel transactions) and copies your node's lists again; {k} your node no longer \
         has would then be gone."
    )))
}

/// One numbering-check page of `kind`: up to `max` entries `(index, hash)` the node lists,
/// and whether it returned nothing for that direction and offset.
async fn numbering_page<N: LightningNode>(
    node: &N,
    kind: Kind,
    offset: u64,
    mode: HistoryMode,
    grouped: bool,
    max: u32,
    size: &mut u32,
) -> Result<(Vec<(u64, String)>, bool), Stop> {
    if grouped {
        let page = fetch_payment_page(node, 0, max, size).await?.1;
        let empty = page.raw_count == 0;
        Ok((
            page.rows.into_iter().map(|p| (p.index, p.hash)).collect(),
            empty,
        ))
    } else {
        let page = fetch_page(node, kind, offset, mode.backwards, max, size)
            .await?
            .1;
        let empty = page.indexes().is_empty();
        let listed = match page {
            Batch::Payments(p) => p.into_iter().map(|p| (p.index, p.hash)).collect(),
            Batch::Invoices(i) => i.into_iter().map(|i| (i.index, i.hash)).collect(),
        };
        Ok((listed, empty))
    }
}

/// On a backwards backend (LND), a settled invoice stored at `highest` must still be listed at
/// its index: LND never deletes a settled invoice, so a non-empty page without it proves the
/// numbering changed. An empty page proves nothing (the caller holds an anchored invoice list).
fn settled_invoice_missing(
    kind: Kind,
    backwards: bool,
    highest: Option<u64>,
    listed: &[(u64, String)],
    empty: bool,
) -> bool {
    !empty
        && backwards
        && kind == Kind::Invoices
        && highest.is_some_and(|h| !listed.iter().any(|(idx, _)| *idx == h))
}

/// Refuse to go on when the node numbers its list differently from what is stored (a database
/// moved to native SQL, or a node rebuilt from its seed): every later step reads by index, so
/// it would miss new entries, store others twice and cancel or delete open invoices. Nothing
/// is deleted or fetched again: a rebuilt node no longer has the old entries, and this copy
/// may be the only one.
///
/// The comparison runs at the task's first round for the kind, once every [`NUMBERING_ROUNDS`]
/// rounds, and again after an outage ([`SyncState::node_was_away`]). On a backend that pages
/// backwards it asks for the newest entry at or below the highest stored settled/succeeded row,
/// preferring one with a non-empty hash ([`store::highest_done`]), offset anchor + 1 reversed
/// (or the stored top when there is none: LND accepts a reversed offset past its last index);
/// on a forward-only backend it asks for the oldest at offset 0. An LND invoice page that lists
/// entries without the settled anchor at the highest index proves the change
/// (`settled_invoice_missing`). When that page is empty while anchored, one entry forwards
/// from the anchor is asked for: anything listed above it proves the change too (LND never
/// deletes a settled invoice), and nothing listed above it holds the invoice list, with step ①
/// waiting too. An empty payment list is never held: absence cancels nothing, steps ②–④ run,
/// and the check runs again next round so an entry at or below the anchor is compared (one
/// above the stored top is stored by step ①). That one entry settles the check only on
/// [`store::Numbering::Same`] (a non-empty match, or an empty hash at the anchor matching an
/// empty hash stored there, or nothing listed at or below the stored top); otherwise it asks
/// for up to [`PAGE_MIN`] entries and that larger page decides:
/// [`store::Numbering::Changed`] stops the list, [`store::Numbering::Unplaced`] holds it for
/// the round and checks again next round (steps ②–④ wait; step ① runs for payments and
/// unanchored invoices, but waits too for an LND invoice list anchored at a settled row), and
/// `Same` or `Unclear` accepts it. An empty invoice list is never proof of a change: while
/// finished rows are stored, it is held the same way and checked again next round. Once proof
/// stops the list, it stays stopped without further requests until an outage or a fresh task
/// (a rescan, a Lock) resets the state.
async fn check_numbering<N: LightningNode>(
    node: &N,
    kind: Kind,
    db: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) -> Result<(), Stop> {
    let slot = kind.slot();
    if state.numbering_stopped[slot] {
        return Err(numbering_changed(kind));
    }
    if state.numbering_in[slot] > 0 {
        state.numbering_in[slot] -= 1;
        return Ok(());
    }
    let mode = node.history_mode();
    let grouped = kind == Kind::Payments && mode.grouped_payments;
    let highest = if mode.backwards {
        let key = pubkey.to_string();
        db.run(move |c| store::highest_done(c, &key, kind)).await?
    } else {
        None
    };
    let offset = if mode.backwards {
        match highest {
            Some(h) => h.saturating_add(1),
            None => {
                let key = pubkey.to_string();
                db.run(move |c| store::progress(c, &key, kind).map(|p| p.max_index))
                    .await?
                    .saturating_add(1)
            }
        }
    } else {
        0
    };
    let mut size = state.page_size[slot];
    let (listed, empty) = numbering_page(node, kind, offset, mode, grouped, 1, &mut size).await?;
    if empty {
        if kind == Kind::Payments {
            // Absence never cancels a payment, so do not hold ②–④; check again next round so
            // an entry at or below the anchor is compared (one above the stored top is stored
            // by step ①).
            state.numbering_hold[slot] = false;
            state.numbering_in[slot] = 0;
            return Ok(());
        }
        if mode.backwards
            && let Some(anchor) = highest
        {
            // A settled LND invoice is never deleted: any entry above a missing anchor proves
            // the change; a wholly empty list keeps the hold for the next round.
            let forward = HistoryMode {
                backwards: false,
                ..mode
            };
            let (above, _) =
                numbering_page(node, kind, anchor, forward, grouped, 1, &mut size).await?;
            state.numbering_hold[slot] = true;
            state.numbering_in[slot] = 0;
            if !above.is_empty() {
                state.numbering_hold[slot] = false;
                state.numbering_stopped[slot] = true;
                return Err(numbering_changed(kind));
            }
            return Ok(());
        }
        let key = pubkey.to_string();
        let finished = db.run(move |c| store::has_finished(c, &key)).await?;
        state.numbering_hold[slot] = finished;
        state.numbering_in[slot] = if finished {
            0
        } else {
            NUMBERING_ROUNDS.saturating_sub(1)
        };
        return Ok(());
    }
    if settled_invoice_missing(kind, mode.backwards, highest, &listed, empty) {
        state.numbering_stopped[slot] = true;
        return Err(numbering_changed(kind));
    }
    state.numbering_hold[slot] = false;
    let result = {
        let key = pubkey.to_string();
        db.run(move |c| {
            if grouped {
                store::same_cln_payments(c, &key, &listed)
            } else {
                store::same_numbering(c, &key, kind, &listed, mode.backwards)
            }
        })
        .await?
    };
    if result == store::Numbering::Same {
        state.numbering_in[slot] = NUMBERING_ROUNDS.saturating_sub(1);
        return Ok(());
    }
    let (listed, empty) =
        numbering_page(node, kind, offset, mode, grouped, PAGE_MIN, &mut size).await?;
    if empty && mode.backwards && kind == Kind::Invoices && highest.is_some() {
        state.numbering_hold[slot] = true;
        state.numbering_in[slot] = 0;
        return Ok(());
    }
    if settled_invoice_missing(kind, mode.backwards, highest, &listed, empty) {
        state.numbering_stopped[slot] = true;
        return Err(numbering_changed(kind));
    }
    let result = {
        let key = pubkey.to_string();
        db.run(move |c| {
            if grouped {
                store::same_cln_payments(c, &key, &listed)
            } else {
                store::same_numbering(c, &key, kind, &listed, mode.backwards)
            }
        })
        .await?
    };
    match result {
        store::Numbering::Changed => {
            state.numbering_stopped[slot] = true;
            Err(numbering_changed(kind))
        }
        store::Numbering::Unplaced => {
            state.numbering_hold[slot] = true;
            state.numbering_in[slot] = 0;
            Ok(())
        }
        store::Numbering::Same | store::Numbering::Unclear => {
            state.numbering_in[slot] = NUMBERING_ROUNDS.saturating_sub(1);
            Ok(())
        }
    }
}

/// One kind's round for Core Lightning payments (D62 choice 5): the forward newer pass from
/// the persisted `ln_cln_payments_seen` cursor (a fresh node starts at 0), then the unfinished
/// reread over open groups and their pending parts. A succeeded group is also compacted during
/// catch-up once a page holds an entry created strictly after its earliest completion (D62's
/// 2026-12-22 amendment); otherwise compaction and sealing happen only after the newer pass
/// reached a forward page shorter than asked. A reread page compacts only when it is itself
/// short, so it cannot compact a fresh MPP group on part of its parts. The cursor never moves
/// backwards, advancing over skipped entries' raw highest index too, and the pages are
/// inclusive on CLN's side (`offset + 1`), never reversed.
async fn sync_grouped_payments<N: LightningNode>(
    node: &N,
    db: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) -> Result<bool, Stop> {
    let slot = Kind::Payments.slot();
    let key = pubkey.to_string();
    let mut cursor = {
        let key = key.clone();
        db.run(move |c| store::cln_payments_seen(c, &key)).await?
    };
    if cursor > 0 {
        check_numbering(node, Kind::Payments, db, pubkey, state).await?;
    } else {
        state.numbering_stopped[slot] = false;
        state.numbering_in[slot] = 0;
        state.numbering_hold[slot] = false;
    }
    let cap = state.max_rows;
    let mut budget = CATCH_UP_PAGES;
    let mut more = false;
    let mut at_end = false;
    while budget > 0 {
        budget -= 1;
        let (request, page) =
            fetch_payment_page(node, cursor, PAGE_MAX, &mut state.page_size[slot]).await?;
        let full = page.raw_count as usize == request.max as usize;
        let raw_count = page.raw_count;
        let parts = page.rows;
        let seen = page.seen;
        let key = key.clone();
        let end = !full;
        let stored = db
            .run(move |c| {
                store::store_cln_payments(
                    c,
                    &key,
                    &parts,
                    raw_count,
                    seen,
                    store::Mark::Newer,
                    cap,
                    end,
                )
            })
            .await?;
        cursor = stored.seen;
        if !full {
            at_end = true;
            break;
        }
        more = budget == 0;
    }
    if at_end {
        let key = key.clone();
        db.run(move |c| store::seal_cln_payments(c, &key)).await?;
    }
    // While the newer pass is still catching up, the reread is skipped: it would fetch the
    // pages just read again. Those pages keep the groups first read during this catch-up fresh
    // (pages are listed by created index), while an older open group waits until a short newer
    // page reaches the end. Once the end was reached, each reread page asks only through the
    // last unfinished index within one page plus one entry.
    let rereads = if at_end { REREAD_PAGES } else { 0 };
    for _ in 0..rereads {
        let after = state.reread_after[slot];
        let size = state.page_size[slot];
        let next = {
            let key = key.clone();
            db.run(move |c| {
                let next = store::next_unfinished_cln_payments(c, &key, after)?;
                next.map(|n| Ok((n, store::last_unfinished_cln_payments(c, &key, n, size)?)))
                    .transpose()
            })
            .await?
        };
        let Some((next, last_open)) = next else {
            state.reread_after[slot] = 0;
            break;
        };
        let most = reread_size(next, last_open);
        let (request, page) =
            fetch_payment_page(node, next - 1, most, &mut state.page_size[slot]).await?;
        let full = page.raw_count as usize == request.max as usize;
        let raw_count = page.raw_count;
        let parts = page.rows;
        let last = parts
            .iter()
            .map(|p| p.index)
            .max()
            .unwrap_or(next)
            .max(page.seen)
            .max(next);
        let seen = page.seen;
        let key = key.clone();
        let end = at_end && !full;
        db.run(move |c| {
            store::store_cln_payments(
                c,
                &key,
                &parts,
                raw_count,
                seen,
                store::Mark::Reread,
                cap,
                end,
            )
            .map(|_| ())
        })
        .await?;
        state.reread_after[slot] = last;
    }
    Ok(more)
}

/// One kind's round: newer entries, older ones, a canceled invoice top, then the unfinished.
/// Returns whether more is left to fetch.
async fn sync_kind<N: LightningNode>(
    node: &N,
    kind: Kind,
    db: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) -> Result<bool, Stop> {
    let mode = node.history_mode();
    if kind == Kind::Payments && mode.grouped_payments {
        return sync_grouped_payments(node, db, pubkey, state).await;
    }
    let slot = kind.slot();
    if kind == Kind::Invoices {
        state.page_size[slot] = state.page_size[slot].min(mode.invoice_page_max.max(PAGE_MIN));
    }
    let key = pubkey.to_string();
    let progress = {
        let key = key.clone();
        db.run(move |c| store::progress(c, &key, kind)).await?
    };
    let mut budget = CATCH_UP_PAGES;
    let (mut max, mut min) = (progress.max_index, progress.min_index);
    let mut backfilled = progress.backfilled || !mode.backwards;
    let mut count = progress.count;
    let mut more = false;
    let cap = state.max_rows;
    if count > 0 {
        check_numbering(node, kind, db, pubkey, state).await?;
    } else {
        state.numbering_stopped[slot] = false;
        state.numbering_in[slot] = 0;
        state.numbering_hold[slot] = false;
    }
    // A failed top payment can be replaced under its own index by its retry: read it again too.
    if kind == Kind::Payments && max > 0 {
        let key = key.clone();
        if db.run(move |c| store::top_payment_failed(c, &key)).await? {
            max -= 1;
        }
    }

    // An anchored LND invoice list waits too: a new entry read while held must not become
    // the top the next check matches on. Other held lists let step ① run so an honest node
    // whose finished rows are gone can get out of the hold.
    if state.numbering_hold[slot] && mode.backwards && kind == Kind::Invoices {
        let key = key.clone();
        if db
            .run(move |c| store::highest_done(c, &key, kind).map(|h| h.is_some()))
            .await?
        {
            return Ok(more);
        }
    }

    // ① Newer entries: from the highest index stored, until a short page. An empty store
    // starts with ② instead, from the newest (so a capped history keeps the newest); a
    // forward-only backend starts here from offset 0.
    while budget > 0 && (count > 0 || backfilled) {
        budget -= 1;
        let (request, batch) =
            fetch_page(node, kind, max, false, PAGE_MAX, &mut state.page_size[slot]).await?;
        let full = batch.indexes().len() == request.max as usize;
        let key = key.clone();
        let stored = db
            .run(move |c| store::store(c, &key, &batch, store::Mark::Newer, cap))
            .await?;
        (max, count) = (stored.max_index, stored.count);
        if !full {
            break;
        }
        more = budget == 0;
    }
    if state.numbering_hold[slot] {
        return Ok(more);
    }

    // ② Older entries (a backend that pages backwards): before the lowest index stored
    // (offset 0 = the newest), backwards, until a short page (the beginning) or MAX_ROWS.
    while budget > 0 && !backfilled {
        budget -= 1;
        if count >= cap {
            db.run(move |c| store::mark_backfilled(c, kind, true))
                .await?;
            break;
        }
        let offset = if count == 0 { 0 } else { min };
        let (request, batch) = fetch_page(
            node,
            kind,
            offset,
            true,
            PAGE_MAX,
            &mut state.page_size[slot],
        )
        .await?;
        let full = batch.indexes().len() == request.max as usize;
        let mark = if full {
            store::Mark::Older
        } else {
            store::Mark::Beginning
        };
        let key = key.clone();
        let stored = db
            .run(move |c| store::store(c, &key, &batch, mark, cap))
            .await?;
        (min, count) = (stored.min_index, stored.count);
        backfilled = !full || stored.backfilled; // the beginning, or the row cap
    }
    more |= !backfilled;

    // ③ Native SQLite can reuse the highest invoice index after a backend that deletes
    // canceled rows drops one (LND). Only a canceled stored top can hide that replacement, and
    // a backend whose absence doesn't mean cancellation keeps its own deletion handling.
    // The exclusive backwards offset includes the top itself. `store`'s upsert replaces the
    // whole row when the reused index has a different payment hash; the ordinary row cap still
    // applies.
    if kind == Kind::Invoices && max > 0 && mode.backwards && mode.absence_is_canceled {
        let top_key = key.clone();
        let canceled_top = db
            .run(move |c| store::top_invoice_canceled(c, &top_key))
            .await?;
        if canceled_top {
            let mut page_size = CANCELED_TOP_PAGE;
            let (_, batch) =
                fetch_page(node, kind, max + 1, true, PAGE_MAX, &mut page_size).await?;
            let key = key.clone();
            db.run(move |c| store::store(c, &key, &batch, store::Mark::Reread, cap))
                .await?;
        }
    }

    // ④ The unfinished: in-flight payments, open invoices (any expiry) — re-read from the
    // lowest one, jumping over finished stretches; where the last re-read stopped is kept, so
    // more than a round's pages of them are all reached in turn. A checked invoice page also
    // proves that open rows missing from its covered range were canceled, when the backend's
    // HistoryMode says absence cancels. (A held list returned after step ① above.)
    for _ in 0..REREAD_PAGES {
        let after = state.reread_after[slot];
        let size = state.page_size[slot];
        let next = {
            let key = key.clone();
            db.run(move |c| {
                let next = store::next_unfinished(c, &key, kind, after)?;
                next.map(|n| Ok((n, store::last_unfinished(c, &key, kind, n, size)?)))
                    .transpose()
            })
            .await?
        };
        let Some((next, last_open)) = next else {
            state.reread_after[slot] = 0; // all reached: start from the lowest next round
            break;
        };
        let most = reread_size(next, last_open);
        let (request, batch) = fetch_page(
            node,
            kind,
            next - 1,
            false,
            most,
            &mut state.page_size[slot],
        )
        .await?;
        let indexes = batch.indexes();
        let full = indexes.len() == request.max as usize;
        let last = indexes.iter().copied().max().unwrap_or(next);
        let upper = full.then_some(last);
        let key = key.clone();
        let absent_cancels = mode.absence_is_canceled;
        let absent_deletes = mode.absence_marks_deleted;
        db.run(move |c| {
            let stored = store::store(c, &key, &batch, store::Mark::Reread, cap)?;
            if kind == Kind::Invoices {
                if absent_cancels {
                    store::cancel_absent(c, &key, next, upper, &indexes)?;
                } else if absent_deletes {
                    store::deleted_absent(c, &key, next, upper, &indexes)?;
                }
            } else {
                store::fail_retried(c, &key, next, upper, &indexes)?;
            }
            Ok(stored)
        })
        .await?;
        state.reread_after[slot] = last;
    }
    Ok(more)
}

/// One round of the sync for the node `pubkey` (from this round's `info`). An unreachable
/// node or a refused credential ends it with that error (the round failed: the loop shows it);
/// a list the node denies, or answers unreadably, is marked unavailable and the other goes on.
/// A stale task stops quietly (`Ok` with nothing new).
pub async fn sync<N: LightningNode>(
    node: &N,
    allowed: Allowed,
    db: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) -> Result<Synced, NodeError> {
    let mut synced = Synced {
        summary: None,
        latest: Vec::new(),
        unavailable: Vec::new(),
        more: false,
    };
    let kinds: Vec<Kind> = Kind::ALL
        .into_iter()
        .filter(|k| {
            let ok = allowed.grants(k.call());
            if !ok {
                synced.unavailable.push(Unavailable {
                    feature: k.name(),
                    reason: not_allowed(allowed, *k),
                });
            }
            ok
        })
        .collect();
    if kinds.is_empty() {
        return Ok(synced);
    }
    // A shared failure (binding the node, seeding metadata, reading the summary) is filed under
    // payments; a failure inside the per-list loop is filed under and names that list.
    let failed = |kind: Kind, e: String| Unavailable {
        feature: kind.name(),
        reason: format!("Your {} couldn't be stored ({e}).", kind.name()),
    };
    // Rows of another node (a different pubkey behind the configured address) go first.
    let key = pubkey.to_string();
    let rows_purged = match db.run(move |c| store::bind_node(c, &key)).await {
        Ok(deleted) => deleted > 0,
        Err(DbStop::Stale) => return Ok(synced),
        Err(DbStop::Failed(e)) => {
            synced.unavailable.push(failed(Kind::Payments, e));
            return Ok(synced);
        }
    };
    // A backend may remember stored invoice metadata (creation time and route hints) so it
    // does not decode those invoices again. Seed it once for this task (and again after a
    // purge of another node's rows); the read is bounded by MAX_ROWS. LND needs none.
    if node.caches_invoice_metadata() && (!state.invoice_metadata_seeded || rows_purged) {
        let key = pubkey.to_string();
        match db.run(move |c| store::invoice_metadata(c, &key)).await {
            Ok(rows) => {
                node.seed_invoice_metadata(&rows);
                state.invoice_metadata_seeded = true;
            }
            Err(DbStop::Stale) => return Ok(synced),
            Err(DbStop::Failed(e)) => {
                synced.unavailable.push(failed(Kind::Payments, e));
                return Ok(synced);
            }
        }
    }
    for kind in kinds {
        match sync_kind(node, kind, db, pubkey, state).await {
            Ok(more) => synced.more |= more,
            Err(Stop::Node(e @ (NodeError::Unreachable(_) | NodeError::Refused(_)))) => {
                return Err(e);
            }
            Err(Stop::Node(e)) => synced.unavailable.push(Unavailable {
                feature: kind.name(),
                reason: e.to_string(),
            }),
            Err(Stop::Db(DbStop::Stale)) => return Ok(synced),
            Err(Stop::Db(DbStop::Failed(e))) => synced.unavailable.push(failed(kind, e)),
        }
    }
    let key = pubkey.to_string();
    let read = db
        .run(move |c| {
            let summary = store::summary(c, &key)?;
            let latest = store::latest(c, &key, 3)?;
            Ok((summary, latest))
        })
        .await;
    match read {
        Ok((mut summary, latest)) => {
            summary.loading |= synced.more;
            synced.summary = Some(summary);
            synced.latest = latest;
        }
        Err(DbStop::Stale) => {}
        Err(DbStop::Failed(e)) => synced.unavailable.push(failed(Kind::Payments, e)),
    }
    Ok(synced)
}

#[cfg(test)]
mod tests;
