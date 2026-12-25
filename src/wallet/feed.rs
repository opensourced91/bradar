//! The Activity feed (D58): your on-chain transactions and your Lightning payments in one list,
//! `GET /api/transactions?source=all|onchain|lightning`.
//!
//! **Two lists, one page.** Each source keeps its own order and its own exact cursor — on-chain
//! `(height, txid)` ([`transactions::list`], D25), Lightning `(time, kind, index)`
//! ([`ln::list`], D46). A page of the feed reads up to `limit` items from each source after its
//! own position, merges them newest first by time ([`merge`]), and keeps `limit`. What it took
//! from each source is a prefix of that source's page, so each source's next position is simply
//! its last item taken — and the page cursor carries both ([`FeedCursor`]). A page costs
//! O(page): two bounded reads and a merge of at most `2 × limit` items.
//!
//! **No duplicates, no gaps** whatever the live engine stores between two loads: a source never
//! re-reads before its own cursor, and something stored meanwhile is newer than either cursor
//! (it shows on a reload, not on *Load older activity*). A source that gave nothing to a page
//! yet (all its items older) moves its position to just above the newest item it read — so a
//! later page doesn't slip in something stored meanwhile either. One honest limit: on-chain
//! items keep their source's order, by **height** — two blocks whose times are out of order
//! (consensus allows it, rarely) can put a Lightning item slightly out of time between them.
//! Never lost, never twice.

use crate::labels::LabelIndex;
use crate::lightning::history::MAX_INDEX;
use crate::lightning::store::{self as ln, LnCursor, Movement};
use crate::wallet::transactions::{self, BadRequest, Cursor, ListQuery, TxSummary, TypeFilter};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::iter::Peekable;

/// Which items the feed lists (`source=` of `GET /api/transactions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// On-chain and Lightning, merged by time (the default).
    All,
    /// On-chain transactions only.
    Onchain,
    /// Lightning payments only.
    Lightning,
}

impl Source {
    /// Parse strictly: exactly `all`, `onchain` or `lightning`; absent = [`Source::All`].
    pub fn parse(text: Option<&str>) -> Result<Self, BadRequest> {
        match text {
            None | Some("all") => Ok(Source::All),
            Some("onchain") => Ok(Source::Onchain),
            Some("lightning") => Ok(Source::Lightning),
            Some(_) => Err(BadRequest(
                "source must be all, onchain or lightning".into(),
            )),
        }
    }
    /// Does it list on-chain transactions?
    pub fn onchain(self) -> bool {
        self != Source::Lightning
    }
    /// Does it list Lightning payments?
    pub fn lightning(self) -> bool {
        self != Source::Onchain
    }
}

/// Where one source stands in the feed: from its newest item, or strictly after one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Position<C> {
    /// Not started: from the newest.
    Start,
    /// Strictly after this item.
    After(C),
}

impl<C> Position<C> {
    /// The cursor to read after, `None` = from the newest. Borrowed: the position keeps it.
    pub fn after(&self) -> Option<&C> {
        match self {
            Position::Start => None,
            Position::After(c) => Some(c),
        }
    }
}

/// The feed's cursor: one position per source, `None` = that source is finished (or not
/// listed). Text form `o:<height:txid>|l:<time:kind:index>` — a part is left out when its
/// source is finished, and empty (`o:`) when it has not started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedCursor {
    pub onchain: Option<Position<Cursor>>,
    pub lightning: Option<Position<LnCursor>>,
}

/// Longest cursor text accepted: both parts at their longest are well under it.
pub const MAX_CURSOR_LEN: usize = 160;

impl FeedCursor {
    /// The first page's cursor: every listed source from its newest.
    pub fn start(source: Source) -> Self {
        FeedCursor {
            onchain: source.onchain().then_some(Position::Start),
            lightning: source.lightning().then_some(Position::Start),
        }
    }

    /// Parse strictly: at most [`MAX_CURSOR_LEN`] bytes; an `o:` part, an `l:` part or both, in
    /// that order, joined by `|`; each empty or a cursor its own parser accepts. Nothing else.
    pub fn parse(text: &str) -> Result<Self, BadRequest> {
        let bad =
            || BadRequest("malformed cursor (expected o:height:txid|l:time:p|i:index)".into());
        if text.len() > MAX_CURSOR_LEN {
            return Err(bad());
        }
        let mut parts = text.split('|');
        let (first, second) = (parts.next(), parts.next());
        if parts.next().is_some() {
            return Err(bad());
        }
        let mut cursor = FeedCursor {
            onchain: None,
            lightning: None,
        };
        let (o, l) = match (first, second) {
            (Some(a), None) if a.starts_with("o:") => (Some(a), None),
            (Some(a), None) if a.starts_with("l:") => (None, Some(a)),
            (Some(a), Some(b)) if a.starts_with("o:") && b.starts_with("l:") => (Some(a), Some(b)),
            _ => return Err(bad()),
        };
        if let Some(o) = o {
            cursor.onchain = Some(match &o[2..] {
                "" => Position::Start,
                c => Position::After(Cursor::parse(c).map_err(|_| bad())?),
            });
        }
        if let Some(l) = l {
            cursor.lightning = Some(match &l[2..] {
                "" => Position::Start,
                c => Position::After(LnCursor::parse(c).map_err(|_| bad())?),
            });
        }
        Ok(cursor)
    }

    /// Is every source finished? Then there is no next page.
    fn finished(&self) -> bool {
        self.onchain.is_none() && self.lightning.is_none()
    }
}

impl fmt::Display for FeedCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sep = "";
        if let Some(p) = &self.onchain {
            write!(f, "o:")?;
            if let Some(c) = p.after() {
                write!(f, "{c}")?;
            }
            sep = "|";
        }
        if let Some(p) = &self.lightning {
            write!(f, "{sep}l:")?;
            if let Some(c) = p.after() {
                write!(f, "{c}")?;
            }
        }
        Ok(())
    }
}

/// One row of the feed: `"source": "onchain"` with a transaction's fields, or
/// `"source": "lightning"` with a payment's.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum FeedItem {
    Onchain(TxSummary),
    Lightning(Movement),
}

/// A page of the feed, newest first.
#[derive(Serialize, Debug)]
pub struct Page {
    pub items: Vec<FeedItem>,
    /// Pass as `before` to get the next page; `None` = this was the last one.
    pub next_cursor: Option<String>,
    /// How many failed Lightning payments the type filter has (shown on request); absent when
    /// Lightning isn't listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_count: Option<u64>,
    /// This page's on-chain candidates, already read, for the label search's count
    /// ([`transactions::count_matching`]); never serialized.
    #[serde(skip)]
    pub(crate) candidates: std::collections::HashMap<String, transactions::StoredTx>,
}

/// The Lightning list's filter for the feed's type filter: received / sent / *internal* =
/// to yourself.
pub fn ln_filter(t: Option<TypeFilter>) -> ln::Filter {
    match t {
        None => ln::Filter::All,
        Some(TypeFilter::Received) => ln::Filter::Received,
        Some(TypeFilter::Sent) => ln::Filter::Sent,
        Some(TypeFilter::Internal) => ln::Filter::ToYourself,
    }
}

/// Merge two newest-first lists into one, newest first by time, keeping at most `limit`
/// (pure). On-chain items without a block time keep their place in their own list: one is
/// taken as soon as it is the on-chain head. At the same second, on-chain first. Returns the
/// merged items and how many came from each list — always a prefix of each.
///
/// Both lists are **moved in** and their items moved out into the result: nothing is copied.
pub fn merge(
    onchain: Vec<TxSummary>,
    lightning: Vec<Movement>,
    limit: usize,
) -> (Vec<FeedItem>, usize, usize) {
    // `peekable` lets the loop look at each list's next item without taking it.
    let mut o: Peekable<_> = onchain.into_iter().peekable();
    let mut l: Peekable<_> = lightning.into_iter().peekable();
    let (mut from_o, mut from_l) = (0, 0);
    let mut out = Vec::with_capacity(limit.min(o.len() + l.len()));
    while out.len() < limit {
        // Borrow the two heads only to compare them; the borrow ends before `next()` moves one out.
        let take_onchain = match (o.peek(), l.peek()) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(t), Some(m)) => t.time.is_none_or(|time| time >= m.time),
        };
        if take_onchain {
            out.extend(o.next().map(FeedItem::Onchain));
            from_o += 1;
        } else {
            out.extend(l.next().map(FeedItem::Lightning));
            from_l += 1;
        }
    }
    (out, from_o, from_l)
}

/// One source's page as read: its items, and whether more follow them.
pub struct SourcePage<T> {
    pub items: Vec<T>,
    pub more: bool,
}

impl<T> SourcePage<T> {
    /// A source not read: nothing, nothing more.
    fn none() -> Self {
        SourcePage {
            items: Vec::new(),
            more: false,
        }
    }
}

/// Where a source stands after a page: finished when every item it read was taken and none
/// follow; else after `last` (its last item taken). When it took none, it stays where it was —
/// except a source not started yet: it moves to `ceiling`, just above the newest item it read,
/// so that something stored before the next page can't slip into the middle of the list.
fn next_position<C>(
    was: Option<Position<C>>,
    finished: bool,
    last: Option<C>,
    ceiling: Option<C>,
) -> Option<Position<C>> {
    if finished {
        return None;
    }
    match (last, was) {
        (Some(c), _) => Some(Position::After(c)),
        (None, Some(Position::Start)) => Some(ceiling.map_or(Position::Start, Position::After)),
        (None, was) => was,
    }
}

/// An on-chain cursor whose next page starts at height `height` (every tx at or below it):
/// "strictly after `(height + 1, 000…0)`" in the order (height DESC, txid DESC).
fn onchain_ceiling(height: u32) -> Option<Cursor> {
    Some(Cursor {
        height: height.checked_add(1)?,
        txid: "0".repeat(64),
    })
}

/// A Lightning cursor whose next page starts at the row `c` itself: after a payment
/// `(t, p, i + 1)` for a payment, after `(t, p, 1)` for an invoice (payments of that second come
/// first, invoices after them). `None` past the index range.
fn ln_ceiling(c: LnCursor) -> Option<LnCursor> {
    let index = if c.payment {
        c.index.checked_add(1)?
    } else {
        1
    };
    (index <= MAX_INDEX).then_some(LnCursor {
        time: c.time,
        payment: true,
        index,
    })
}

/// Assemble a feed page from what each source read after `cursor` (pure): merge, keep
/// `limit`, and work out the next cursor (`None` = the last page). A source not read is passed
/// as `None`.
///
/// `cursor` is taken by value: its positions move into the next cursor when a source took
/// nothing on this page.
pub fn assemble(
    cursor: FeedCursor,
    onchain: Option<SourcePage<TxSummary>>,
    lightning: Option<SourcePage<Movement>>,
    limit: usize,
) -> (Vec<FeedItem>, Option<String>) {
    let o = onchain.unwrap_or_else(SourcePage::none);
    let l = lightning.unwrap_or_else(SourcePage::none);
    // Copied out before the merge moves the two vectors away.
    let (o_read, o_more, l_read, l_more) = (o.items.len(), o.more, l.items.len(), l.more);
    let o_ceiling = o.items.first().and_then(|t| onchain_ceiling(t.height));
    let l_ceiling = l
        .items
        .first()
        .and_then(|m| LnCursor::parse(&m.cursor).ok())
        .and_then(ln_ceiling);
    let (items, from_o, from_l) = merge(o.items, l.items, limit);
    // The last item each source gave is the last of its kind in the merged page — read through
    // a borrow of `items`, and only its small cursor copied out.
    let last_o = items.iter().rev().find_map(|i| match i {
        FeedItem::Onchain(t) => Some(Cursor {
            height: t.height,
            txid: t.txid.clone(),
        }),
        FeedItem::Lightning(_) => None,
    });
    let last_l = items.iter().rev().find_map(|i| match i {
        FeedItem::Lightning(m) => LnCursor::parse(&m.cursor).ok(),
        FeedItem::Onchain(_) => None,
    });
    let next = FeedCursor {
        onchain: next_position(
            cursor.onchain,
            from_o == o_read && !o_more,
            last_o,
            o_ceiling,
        ),
        lightning: next_position(
            cursor.lightning,
            from_l == l_read && !l_more,
            last_l,
            l_ceiling,
        ),
    };
    let next_cursor = (!next.finished()).then(|| next.to_string());
    (items, next_cursor)
}

/// A checked feed request: the on-chain list's filters and page size (its `before` unused —
/// the feed's cursor says where each source starts), the sources, failed payments or not, and
/// where this page starts.
#[derive(Debug)]
pub struct FeedQuery {
    pub list: ListQuery,
    pub source: Source,
    /// Include failed Lightning payments (`failed=1`).
    pub failed: bool,
    pub cursor: FeedCursor,
}

/// Check `source=`, `failed=` and the cursor `before=` (strict: every failure a
/// [`BadRequest`]); `list` = the on-chain filters, already checked by
/// [`transactions::parse_list_query`] (without a cursor).
pub fn parse_query(
    list: ListQuery,
    source: Option<&str>,
    failed: Option<&str>,
    before: Option<&str>,
) -> Result<FeedQuery, BadRequest> {
    let source = Source::parse(source)?;
    let failed = match failed {
        None | Some("0") => false,
        Some("1") => true,
        Some(_) => return Err(BadRequest("failed must be 0 or 1".into())),
    };
    let cursor = match before {
        None => FeedCursor::start(source),
        Some(text) => FeedCursor::parse(text)?,
    };
    Ok(FeedQuery {
        list,
        source,
        failed,
        cursor,
    })
}

impl FeedQuery {
    /// Is this the first page?
    pub fn first(&self) -> bool {
        self.cursor == FeedCursor::start(self.source)
    }

    /// Are Lightning payments listed, given the node whose rows are stored (`node`) and
    /// whether a label search is on? Not under a wallet filter (Lightning is the node's, not a
    /// wallet's), not while searching labels (D58: a search lists on-chain only).
    pub fn lightning_listed(&self, node: Option<&str>, searching: bool) -> bool {
        self.source.lightning() && node.is_some() && self.list.wallet.is_none() && !searching
    }
}

/// One page of the feed. `node` = the Lightning node whose rows are stored (`None`: no node
/// configured); `labels` and `only` as for [`transactions::list`] (`only` = a label search's
/// txids). Each source is read after its own position, at most `limit` items (plus one to know
/// whether more follow) — O(page).
pub fn list(
    conn: &Connection,
    order: &[String],
    query: &FeedQuery,
    labels: &LabelIndex,
    only: Option<&HashSet<String>>,
    node: Option<&str>,
) -> Result<Page, Box<dyn Error>> {
    let limit = usize::try_from(query.list.limit)?;
    let mut cursor = query.cursor.clone();
    if !query.source.onchain() {
        cursor.onchain = None;
    }
    if !query.lightning_listed(node, only.is_some()) {
        cursor.lightning = None;
    }
    let mut candidates = std::collections::HashMap::new();
    let onchain = match &cursor.onchain {
        Some(position) => {
            // A copy of the filters with this source's own cursor (a small struct, cloned once).
            let q = ListQuery {
                before: position.after().cloned(),
                ..query.list.clone()
            };
            let p = transactions::list(conn, order, &q, labels, only)?;
            candidates = p.candidates;
            Some(SourcePage {
                more: p.next_cursor.is_some(),
                items: p.items,
            })
        }
        None => None,
    };
    let (lightning, failed_count) = match (&cursor.lightning, node) {
        (Some(position), Some(node)) => {
            let q = ln::ListQuery {
                filter: ln_filter(query.list.tx_type),
                cursor: position.after().copied(),
                limit: query.list.limit,
                failed: query.failed,
            };
            let p = ln::list(conn, node, &q)?;
            let page = SourcePage {
                more: p.next_cursor.is_some(),
                items: p.rows,
            };
            (Some(page), Some(p.failed_count))
        }
        _ => (None, None),
    };
    let (items, next_cursor) = assemble(cursor, onchain, lightning, limit);
    Ok(Page {
        items,
        next_cursor,
        failed_count,
        candidates,
    })
}

#[cfg(test)]
mod tests;
