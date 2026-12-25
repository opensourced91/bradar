//! The transaction-history view (D25): `GET /api/transactions` (a page of your transactions) and
//! `GET /api/transactions/{txid}` (one transaction in detail).
//!
//! **SQL only fetches.** A page is chosen by one query over the `txs(height, txid)` index (schema
//! v5): newest first, only txs touching the selected wallet(s), at most `limit + 1` rows. Then
//! each batch's txs have their inputs and outputs read in bulk — three statements for the batch,
//! not three per tx ([`load_txs`]) — tagged with their owner by joining `addresses` (D21), and
//! handed to the pure [`crate::wallet::classify::classify`], which decides what the tx means for
//! you. So a page costs O(page size), whatever the length of the history.
//!
//! **Pagination** is by cursor, not offset: `next_cursor` = `height:txid` of the last item, and
//! the next page is every tx strictly *after* it in the order (height DESC, txid DESC). The live
//! engine storing txs between two page loads can't shift a page into duplicates or gaps.
//!
//! **Filters.** `type=received|sent|internal` (D32) is applied while paging: candidates are read
//! in batches from the cursor and kept only if they match, so a page still holds `limit` matches
//! and the cursor stays exact. A label search `q` (D34) starts from the txids its labels matched
//! (one stored-id intersection, [`crate::storage::store::stored_heights`]) and applies the cursor, wallet and
//! type rules to those candidates only ([`matched_page`]) — never a scan of the whole history.
//!
//! Input from the browser — wallet id, type, cursor, limit, txid — is checked here
//! ([`parse_list_query`], [`util::is_txid`]); a bad one is a [`BadRequest`] (HTTP 400).

use crate::labels::{self, LabelIndex, RowLabel};
use crate::lightning::channels::{self, ChannelTag, Role};
use crate::storage::store::with_spends_yours;
use crate::util;
use crate::wallet::classify::{self, Classification, Owner, TxType};
use rusqlite::{Connection, params};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;

/// Page size when the request names none.
pub const DEFAULT_LIMIT: u32 = 50;
/// Largest page a request may ask for.
pub const MAX_LIMIT: u32 = 200;

/// A page of (txid, height), newest first: every stored tx before the cursor `(?1, ?2)` that touches an
/// owned address — of wallet `?3`, or of any configured wallet when `?3` is NULL — through an
/// output, an input's stored address, or the stored output an input spends. The same three
/// paths as `store`'s definition of "touches". `?4` = how many rows.
const PAGE_SQL: &str = "
    SELECT t.txid, t.height FROM txs t
     WHERE (t.height, t.txid) < (?1, ?2)
       AND (EXISTS (SELECT 1 FROM outputs o JOIN addresses a ON a.address = o.address
                     WHERE o.txid = t.txid AND (?3 IS NULL OR a.wallet_id = ?3))
         OR EXISTS (SELECT 1 FROM inputs i JOIN addresses a ON a.address = i.address
                     WHERE i.txid = t.txid AND (?3 IS NULL OR a.wallet_id = ?3))
         OR EXISTS (SELECT 1 FROM inputs i
                      JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
                      JOIN addresses a ON a.address = p.address
                     WHERE i.txid = t.txid AND (?3 IS NULL OR a.wallet_id = ?3)))
     ORDER BY t.height DESC, t.txid DESC
     LIMIT ?4";

/// The input rows of every tx among `placeholders` (`?`s): each with what it spends and whose
/// coin that was. Value and address come from the input row or, where it lacks them, from the
/// stored output it spends; still NULL = a coinbase, or a coin whose amount isn't stored.
fn inputs_sql(placeholders: &str) -> String {
    format!(
        "SELECT i.txid, i.vin, i.prev_txid, i.prev_vout,
                COALESCE(i.value, p.value), COALESCE(i.address, p.address), a.wallet_id, a.chain,
                a.addr_index, i.sequence, i.low_r, {}
           FROM inputs i
           LEFT JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
           LEFT JOIN addresses a ON a.address = COALESCE(i.address, p.address)
          WHERE i.txid IN ({placeholders})
          ORDER BY i.txid, i.vin",
        with_spends_yours!("", "i.prev_txid", "")
    )
}

/// The output rows of every tx among `placeholders` (`?`s), each with its owner (NULL = external).
fn outputs_sql(placeholders: &str) -> String {
    format!(
        "SELECT o.txid, o.vout, o.value, o.address, a.wallet_id, a.chain, a.addr_index
           FROM outputs o
           LEFT JOIN addresses a ON a.address = o.address
          WHERE o.txid IN ({placeholders})
          ORDER BY o.txid, o.vout"
    )
}

/// A request the browser got wrong (HTTP 400); the message says what.
#[derive(Debug, PartialEq)]
pub struct BadRequest(pub String);

/// Where a page starts: strictly after the tx at (`height`, `txid`) in the list's order.
/// Text form `height:txid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Block height of the last tx already shown.
    pub height: u32,
    /// Its txid (64 lowercase hex).
    pub txid: String,
}

impl Cursor {
    /// Parse `height:txid` strictly: the height all ASCII digits fitting a `u32` (no sign, no
    /// spaces), the txid 64 lowercase hex.
    pub fn parse(text: &str) -> Result<Self, BadRequest> {
        let bad = || BadRequest("malformed cursor (expected height:txid)".into());
        let (height, txid) = text.split_once(':').ok_or_else(bad)?;
        if height.is_empty() || !height.bytes().all(|b| b.is_ascii_digit()) || !util::is_txid(txid)
        {
            return Err(bad());
        }
        Ok(Cursor {
            height: height.parse().map_err(|_| bad())?,
            txid: txid.to_string(),
        })
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.height, self.txid)
    }
}

/// The Activity view's type filter (`type=` of `GET /api/transactions`, D32): which kinds of
/// transaction to list. **Internal** groups the two kinds where every output stays yours —
/// *to yourself* and *between wallets*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeFilter {
    /// Only [`TxType::Received`].
    Received,
    /// Only [`TxType::Sent`].
    Sent,
    /// [`TxType::ToYourself`] and [`TxType::BetweenWallets`].
    Internal,
}

impl TypeFilter {
    /// Parse the query value strictly: exactly `received`, `sent` or `internal`.
    pub fn parse(text: &str) -> Result<Self, BadRequest> {
        match text {
            "received" => Ok(TypeFilter::Received),
            "sent" => Ok(TypeFilter::Sent),
            "internal" => Ok(TypeFilter::Internal),
            _ => Err(BadRequest("type must be received, sent or internal".into())),
        }
    }

    /// Does a tx of type `t`, perhaps a channel tx (`channel`, D48), pass this filter? The
    /// three words stay: a channel open counts as sent, a close or a sweep as received.
    pub fn matches_tagged(self, t: TxType, channel: Option<&ChannelTag>) -> bool {
        match channel.map(|c| c.role) {
            Some(Role::Open) => self == TypeFilter::Sent,
            Some(Role::Close | Role::Sweep) => self == TypeFilter::Received,
            None => self.matches(t),
        }
    }

    /// Does a tx of type `t` pass this filter?
    pub fn matches(self, t: TxType) -> bool {
        match self {
            TypeFilter::Received => t == TxType::Received,
            TypeFilter::Sent => t == TxType::Sent,
            TypeFilter::Internal => matches!(t, TxType::ToYourself | TxType::BetweenWallets),
        }
    }
}

/// A validated `GET /api/transactions` request: its on-chain part (the feed, D58, adds the
/// sources and its own cursor: `crate::wallet::feed`).
#[derive(Clone, Debug, PartialEq)]
pub struct ListQuery {
    /// Only txs touching this wallet id (`None` = all wallets).
    pub wallet: Option<String>,
    /// Only txs of these types (`None` = every type).
    pub tx_type: Option<TypeFilter>,
    /// Start after this tx (`None` = from the newest).
    pub before: Option<Cursor>,
    /// Page size, `1..=MAX_LIMIT`.
    pub limit: u32,
}

/// Check the raw query parameters. `known` = the current config's wallet ids: a wallet filter
/// must be one of them; a type filter must be one of [`TypeFilter`]'s three words. Every
/// failure is a [`BadRequest`]; nothing is silently clamped.
pub fn parse_list_query(
    wallet: Option<&str>,
    tx_type: Option<&str>,
    before: Option<&str>,
    limit: Option<&str>,
    known: &[String],
) -> Result<ListQuery, BadRequest> {
    if let Some(id) = wallet
        && !known.iter().any(|k| k == id)
    {
        return Err(BadRequest("unknown wallet".into()));
    }
    let tx_type = tx_type.map(TypeFilter::parse).transpose()?;
    let limit = match limit {
        None => DEFAULT_LIMIT,
        Some(text) => text
            .parse::<u32>()
            .ok()
            .filter(|n| text.bytes().all(|b| b.is_ascii_digit()) && (1..=MAX_LIMIT).contains(n))
            .ok_or_else(|| BadRequest(format!("limit must be a number from 1 to {MAX_LIMIT}")))?,
    };
    Ok(ListQuery {
        wallet: wallet.map(str::to_string),
        tx_type,
        before: before.map(Cursor::parse).transpose()?,
        limit,
    })
}

/// Check a txid from the URL (64 lowercase hex).
pub fn parse_txid(text: &str) -> Result<&str, BadRequest> {
    if util::is_txid(text) {
        Ok(text)
    } else {
        Err(BadRequest(
            "malformed txid (expected 64 lowercase hex)".into(),
        ))
    }
}

/// `GET /api/transactions` body.
#[derive(Serialize, Debug)]
pub struct Page {
    /// Newest first.
    pub items: Vec<TxSummary>,
    /// Pass as `before` to get the next page; `None` = this was the last one.
    pub next_cursor: Option<String>,
    /// The page's candidates, loaded once, so a label search's count
    /// ([`count_matching`]) does not read and parse them again. At most [`LOAD_TXS_MAX`] txs:
    /// the count loads the rest in chunks of that size.
    #[serde(skip)]
    pub(crate) candidates: HashMap<String, StoredTx>,
}

/// One row of the list.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TxSummary {
    /// Transaction id.
    pub txid: String,
    /// Confirmation height.
    pub height: u32,
    /// Block time, unix seconds.
    pub time: Option<i64>,
    /// What the whole tx is for you — never depends on the wallet filter.
    #[serde(rename = "type")]
    pub tx_type: TxType,
    /// The filtered wallet's net, or the all-wallets net without a filter.
    pub net: i64,
    /// Fee in sats, only when an input is yours (`None` also for an unknown fee).
    pub fee: Option<i64>,
    /// Someone else's inputs paid part of that fee.
    pub fee_shared: bool,
    /// Virtual size in vB (D26); `None` if it isn't stored. The browser shows the fee rate
    /// `fee / vsize` next to the fee.
    pub vsize: Option<i64>,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
    /// The row's title (D34): the tx's label, or the labels of your receiving addresses in it
    /// (inherited); `None` = no label, the row shows its type.
    pub label: Option<RowLabel>,
    /// It opened, closed or swept a channel of your Lightning node (D48); absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelTag>,
}

/// The channel tag of a stored tx (D48): its own row, else a sweep of a close's output that
/// isn't yours — an output of a close that is yours is an ordinary coin, so spending it is a
/// payment, not a sweep.
pub fn channel_of(
    conn: &Connection,
    txid: &str,
    inputs: &[InputView],
) -> Result<Option<ChannelTag>, Box<dyn Error>> {
    channels::tag_of(
        conn,
        txid,
        inputs
            .iter()
            .filter(|i| i.owner.is_none())
            .map(|i| (i.prev_txid.as_str(), i.prev_vout)),
    )
}

/// `GET /api/transactions/{txid}` body.
#[derive(Serialize, Debug)]
pub struct TxDetail {
    /// Transaction id.
    pub txid: String,
    /// Confirmation height.
    pub height: u32,
    /// Block time, unix seconds.
    pub time: Option<i64>,
    /// What the whole tx is for you.
    #[serde(rename = "type")]
    pub tx_type: TxType,
    /// All-wallets net.
    pub net: i64,
    /// Net per involved wallet, in config order.
    pub nets: Vec<WalletNet>,
    /// Fee, only when an input is yours (the list's rule, for the row this detail can render).
    pub fee: Option<i64>,
    /// Someone else's inputs paid part of that fee.
    pub fee_shared: bool,
    /// The tx's fee whoever paid it — also on a received tx, where it shows the sender's choice
    /// (D26). `None` for a coinbase, or when an input's value isn't stored.
    pub tx_fee: Option<i64>,
    /// Virtual size in vB (D26); `None` if it isn't stored.
    pub vsize: Option<i64>,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
    /// Its `nVersion`; `None` = not stored (before schema v9). For the wallet fingerprint
    /// (D43), not sent.
    #[serde(skip)]
    pub version: Option<i32>,
    /// Its `nLockTime`; `None` = not stored. For the wallet fingerprint (D43), not sent.
    #[serde(skip)]
    pub locktime: Option<u32>,
    /// Every input, in order.
    pub inputs: Vec<InputView>,
    /// Every output, in order.
    pub outputs: Vec<OutputView>,
}

/// One wallet's net in a tx.
#[derive(Serialize, Debug, PartialEq)]
pub struct WalletNet {
    /// The wallet's id.
    pub wallet: String,
    /// Its net in sats.
    pub net: i64,
}

/// One input in the detail view.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct InputView {
    /// Input index.
    pub vin: u32,
    /// Txid of the coin it spends (all zeros for a coinbase).
    pub prev_txid: String,
    /// Output index of that coin.
    pub prev_vout: u32,
    /// Value of the spent coin; `None` = a coinbase, or an amount that isn't stored.
    pub value: Option<i64>,
    /// Address of the spent coin; `None` = a coinbase, unknown (`value` is `None` too), or a
    /// non-standard script (`value` known).
    pub address: Option<String>,
    /// Owning wallet id; `None` = someone else's coin.
    pub owner: Option<String>,
    /// It spends one of your change coins.
    pub change: bool,
    /// Derivation path of the owned coin's address, `[chain, index]` (D32: "yours (Wallet,
    /// 0/3)"); `None` for someone else's coin.
    pub path: Option<(u32, u32)>,
    /// Chain of the owned coin (classification only).
    #[serde(skip)]
    pub(crate) chain: u32,
    /// The tx that created the spent coin spends coins of yours too (classification only:
    /// with `chain`, the change rule, `classify::is_change`).
    #[serde(skip)]
    pub(crate) from_your_spend: bool,
    /// Its `nSequence`; `None` = not stored (a row from before schema v9). For the wallet
    /// fingerprint only (D43), not sent.
    #[serde(skip)]
    pub sequence: Option<u32>,
    /// Its ECDSA signatures are all low-R; `None` = unknown, not ECDSA, or not stored (D43).
    #[serde(skip)]
    pub low_r: Option<bool>,
}

/// One output in the detail view.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct OutputView {
    /// Output index.
    pub vout: u32,
    /// Value in sats.
    pub value: i64,
    /// Address, if the script has a standard one.
    pub address: Option<String>,
    /// Owning wallet id; `None` = external.
    pub owner: Option<String>,
    /// Change: paid to your change chain by a tx that spends your coins.
    pub change: bool,
    /// Derivation path of the owned output's address, `[chain, index]`; `None` = external.
    pub path: Option<(u32, u32)>,
    /// Chain of the owned output (classification only).
    #[serde(skip)]
    pub(crate) chain: u32,
}

/// A stored tx with all its rows, as read from the DB.
#[derive(Debug)]
pub(crate) struct StoredTx {
    txid: String,
    height: u32,
    time: Option<i64>,
    fee: Option<i64>,
    vsize: Option<i64>,
    version: Option<i32>,
    locktime: Option<u32>,
    inputs: Vec<InputView>,
    outputs: Vec<OutputView>,
}

impl StoredTx {
    /// Run the classifier over this tx. The result borrows the owner ids from `self`.
    fn classify(&self) -> Result<Classification<'_>, Box<dyn Error>> {
        classify_rows(&self.inputs, &self.outputs, self.fee)
    }
}

/// Run the classifier over a tx's tagged rows — a stored tx's or a pending one's (D31). `fee` is
/// the tx's fee whoever paid it. The result borrows the owner ids from the rows.
pub fn classify_rows<'a>(
    inputs: &'a [InputView],
    outputs: &'a [OutputView],
    fee: Option<i64>,
) -> Result<Classification<'a>, Box<dyn Error>> {
    // A nested `fn`, not a closure: lifetime elision ties the returned `Owner<'_>` to the
    // borrowed `id`. A closure gets no such rule and fails to compile ("lifetime may not
    // live long enough").
    fn owner(id: &Option<String>, chain: u32) -> Option<Owner<'_>> {
        id.as_deref().map(|wallet_id| Owner { wallet_id, chain })
    }
    let inputs: Vec<classify::Input> = inputs
        .iter()
        .map(|i| classify::Input {
            value: i.value,
            owner: owner(&i.owner, i.chain),
            from_your_spend: i.from_your_spend,
        })
        .collect();
    let outputs: Vec<classify::Output> = outputs
        .iter()
        .map(|o| classify::Output {
            value: o.value,
            owner: owner(&o.owner, o.chain),
        })
        .collect();
    classify::classify(&inputs, &outputs, fee)
}

/// What a detail needs from a classification, copied out (owned) so the rows it borrowed from
/// can be updated afterwards.
pub struct Parts {
    /// The type of the whole tx.
    pub tx_type: TxType,
    /// All-wallets net.
    pub net: i64,
    /// Net per involved wallet, in config order.
    pub nets: Vec<WalletNet>,
    /// The fee under the row rule (only with an input of yours).
    pub fee: Option<i64>,
    /// Someone else's inputs paid part of that fee.
    pub fee_shared: bool,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
}

/// Classify `inputs`/`outputs`, set their change flags, and return the rest — the detail's
/// assembly, shared by stored and pending txs.
pub fn classify_detail(
    inputs: &mut [InputView],
    outputs: &mut [OutputView],
    fee: Option<i64>,
    order: &[String],
) -> Result<Parts, Box<dyn Error>> {
    // Everything needed from the classification is copied out in this block, so its borrow of
    // the rows ends here — and the rows can be updated below.
    let (parts, input_change, output_change) = {
        let c = classify_rows(inputs, outputs, fee)?;
        let wallets = involved(&c, order);
        let nets = wallets
            .iter()
            .map(|id| WalletNet {
                wallet: id.clone(),
                net: c.net_for(Some(id)),
            })
            .collect();
        let parts = Parts {
            tx_type: c.tx_type,
            net: c.net,
            nets,
            fee: c.fee,
            fee_shared: c.fee_shared,
            wallets,
        };
        (parts, c.input_change, c.output_change)
    };
    for (input, change) in inputs.iter_mut().zip(input_change) {
        input.change = change;
    }
    for (output, change) in outputs.iter_mut().zip(output_change) {
        output.change = change;
    }
    Ok(parts)
}

/// Ids among `order` (the config's wallet ids, in config order) that `classified` involves.
pub fn involved(classified: &Classification, order: &[String]) -> Vec<String> {
    order
        .iter()
        .filter(|id| classified.nets.contains_key(id.as_str()))
        .cloned()
        .collect()
}

/// `[chain, index]` of an owned row (both columns come from the `addresses` JOIN).
fn path(chain: Option<u32>, index: Option<u32>) -> Option<(u32, u32)> {
    chain.zip(index)
}

/// How many txids one [`load_txs`] query accepts: 500 placeholders stay well below SQLite's
/// limit; a page loads at most `MAX_LIMIT + 1` = 201 anyway, so one chunk covers it. Unit tests
/// use 8 so a 40-tx fixture spans several chunks (the same code path, a smaller bound).
#[cfg(not(test))]
const LOAD_TXS_MAX: usize = 500;
#[cfg(test)]
const LOAD_TXS_MAX: usize = 8;

/// Read every stored tx among `txids` with its inputs and outputs: three queries per chunk of
/// at most [`LOAD_TXS_MAX`] — not three per transaction. A txid that isn't stored is absent.
fn load_txs(
    conn: &Connection,
    txids: &[String],
) -> Result<std::collections::HashMap<String, StoredTx>, Box<dyn Error>> {
    use std::collections::HashMap;
    let mut found: HashMap<String, StoredTx> = HashMap::new();
    for chunk in txids.chunks(LOAD_TXS_MAX) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT txid, height, block_time, fee, vsize, version, locktime FROM txs
              WHERE txid IN ({placeholders})"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk), |r| {
            Ok(StoredTx {
                txid: r.get(0)?,
                height: r.get::<_, u32>(1)?,
                time: r.get(2)?,
                fee: r.get(3)?,
                vsize: r.get(4)?,
                // NULL (a row from before v9) reads as `None`: unknown.
                version: r.get::<_, Option<i32>>(5)?,
                locktime: r.get::<_, Option<u32>>(6)?,
                inputs: Vec::new(),
                outputs: Vec::new(),
            })
        })?;
        for row in rows {
            let tx = row?;
            found.insert(tx.txid.clone(), tx);
        }
        let mut stmt = conn.prepare_cached(&inputs_sql(&placeholders))?;
        let mut rows = stmt.query(rusqlite::params_from_iter(chunk))?;
        while let Some(r) = rows.next()? {
            let Some(tx) = found.get_mut(&r.get::<_, String>(0)?) else {
                continue;
            };
            tx.inputs.push(InputView {
                vin: r.get(1)?,
                prev_txid: r.get(2)?,
                prev_vout: r.get(3)?,
                value: r.get(4)?,
                address: r.get(5)?,
                owner: r.get(6)?,
                change: false, // set from the classification
                chain: r.get::<_, Option<u32>>(7)?.unwrap_or(0),
                path: path(r.get(7)?, r.get(8)?),
                sequence: r.get(9)?,
                low_r: r.get(10)?,
                from_your_spend: r.get(11)?,
            });
        }
        let mut stmt = conn.prepare_cached(&outputs_sql(&placeholders))?;
        let mut rows = stmt.query(rusqlite::params_from_iter(chunk))?;
        while let Some(r) = rows.next()? {
            let Some(tx) = found.get_mut(&r.get::<_, String>(0)?) else {
                continue;
            };
            tx.outputs.push(OutputView {
                vout: r.get(1)?,
                value: r.get(2)?,
                address: r.get(3)?,
                owner: r.get(4)?,
                change: false,
                chain: r.get::<_, Option<u32>>(5)?.unwrap_or(0),
                path: path(r.get(5)?, r.get(6)?),
            });
        }
    }
    Ok(found)
}

/// Read one stored tx with its inputs and outputs; `None` if it isn't stored.
fn load_tx(conn: &Connection, txid: &str) -> Result<Option<StoredTx>, Box<dyn Error>> {
    Ok(load_txs(conn, std::slice::from_ref(&txid.to_string()))?.remove(txid))
}

/// How many candidate rows a **type-filtered** page reads per query (at least): the type is
/// decided by the classifier, not SQL, so a filtered page reads on until it has enough matches.
const FILTER_BATCH: u32 = 100;

/// One page of the list. `order` = the config's wallet ids in config order (for the `wallets`
/// tags); `query` was checked by [`parse_list_query`].
///
/// Without a type filter this reads `limit + 1` rows (one past the page says whether another
/// exists). With one ([`TypeFilter`]), the type comes from the classifier, so the page reads the
/// candidates in batches, newest first, keeping the matches until it holds `limit + 1` of them or
/// the history ends — the cost grows with how far back the matches are, never past the history
/// itself. The cursor is still the page's last **listed** tx: every candidate between it and the
/// next match failed the filter, so the next page loses nothing.
///
/// **Labels (D34).** Each row gets its title from `labels` ([`LabelIndex::row`]). With `only`
/// (a label search: the txids whose labels match), the page lists only those — read in batches
/// like a type filter, skipping a candidate before loading it. A search that matched nothing
/// (`only` empty) is an empty page at once — no candidate could pass, so none is read (D47).
pub fn list(
    conn: &Connection,
    order: &[String],
    query: &ListQuery,
    labels: &LabelIndex,
    only: Option<&HashSet<String>>,
) -> Result<Page, Box<dyn Error>> {
    if only.is_some_and(HashSet::is_empty) {
        return Ok(Page {
            items: Vec::new(),
            next_cursor: None,
            candidates: HashMap::new(),
        });
    }
    if let Some(set) = only {
        return matched_page(conn, order, query, labels, set);
    }
    // No cursor = start above every real (height, txid): any height < i64::MAX qualifies.
    let (mut height, mut after) = match &query.before {
        Some(c) => (i64::from(c.height), c.txid.clone()),
        None => (i64::MAX, String::new()),
    };
    let limit = usize::try_from(query.limit)?;
    // A type filter decides in the classifier, so read at least a filter batch at a time.
    let batch = match query.tx_type {
        None => query.limit + 1,
        Some(_) => (query.limit + 1).max(FILTER_BATCH),
    };
    let mut items = Vec::with_capacity(limit);
    let mut more = false;
    'scan: loop {
        let rows = conn
            .prepare_cached(PAGE_SQL)?
            .query_map(
                params![height, after, query.wallet, i64::from(batch)],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let exhausted = rows.len() < usize::try_from(batch)?;
        // Every candidate the page may list is read in three queries, not three per tx; a
        // label search skips a non-matching candidate before reading it at all.
        let wanted: Vec<String> = rows
            .iter()
            .filter(|(txid, _)| only.is_none_or(|set| set.contains(txid)))
            .map(|(txid, _)| txid.clone())
            .collect();
        let loaded = load_txs(conn, &wanted)?;
        for (txid, _) in &rows {
            if only.is_some_and(|set| !set.contains(txid)) {
                continue;
            }
            let tx = loaded
                .get(txid)
                .ok_or("transactions: a listed tx is not stored")?;
            let classified = tx.classify()?;
            let channel = channel_of(conn, &tx.txid, &tx.inputs)?;
            if !query
                .tx_type
                .is_none_or(|f| f.matches_tagged(classified.tx_type, channel.as_ref()))
            {
                continue;
            }
            // One match past the page says whether another page exists.
            if items.len() == limit {
                more = true;
                break 'scan;
            }
            let label = labels.row(
                &tx.txid,
                labels::receiving(&tx.outputs, &classified.output_change),
            );
            items.push(TxSummary {
                label,
                net: classified.net_for(query.wallet.as_deref()),
                fee: classified.fee,
                fee_shared: classified.fee_shared,
                vsize: tx.vsize,
                tx_type: classified.tx_type,
                wallets: involved(&classified, order),
                txid: tx.txid.clone(),
                height: tx.height,
                time: tx.time,
                channel,
            });
        }
        if exhausted {
            break;
        }
        // Continue the scan after the last candidate read (matching or not).
        if let Some((txid, row_height)) = rows.last() {
            (height, after) = (*row_height, txid.clone());
        }
    }
    let next_cursor = match items.last() {
        Some(last) if more => Some(
            Cursor {
                height: last.height,
                txid: last.txid.clone(),
            }
            .to_string(),
        ),
        _ => None,
    };
    Ok(Page {
        items,
        next_cursor,
        candidates: HashMap::new(),
    })
}

/// A label search's page: start from the txids the search matched ([`crate::storage::store::stored_heights`],
/// one chunked query) instead of scanning the whole history for them. The cursor, wallet and
/// type rules are applied to those candidates in the list's own order (height DESC, txid DESC);
/// the page loads each batch of them once and keeps at most [`LOAD_TXS_MAX`] of them for
/// [`count_matching`], which loads whatever is missing in chunks of the same size.
fn matched_page(
    conn: &Connection,
    order: &[String],
    query: &ListQuery,
    labels: &LabelIndex,
    only: &HashSet<String>,
) -> Result<Page, Box<dyn Error>> {
    let limit = usize::try_from(query.limit)?;
    let ids: Vec<String> = only.iter().cloned().collect();
    let heights = crate::storage::store::stored_heights(conn, &ids)?;
    let mut rows: Vec<(String, u32)> = heights
        .into_iter()
        .filter_map(|(txid, height)| Some((txid, u32::try_from(height).ok()?)))
        .filter(|(txid, height)| match &query.before {
            None => true,
            Some(c) => (*height, txid.as_str()) < (c.height, c.txid.as_str()),
        })
        .collect();
    // The list's order: height DESC, txid DESC.
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let mut items = Vec::with_capacity(limit);
    let mut more = false;
    let mut candidates: HashMap<String, StoredTx> = HashMap::new();
    // One row past the page is all this chunk needs: the count's fast path takes the rest from
    // the stored-id intersection, and a chunk this size never reads more than the page shows.
    for chunk in rows.chunks(limit.saturating_add(1)) {
        let txids: Vec<String> = chunk.iter().map(|(txid, _)| txid.clone()).collect();
        let loaded = load_txs(conn, &txids)?;
        for (txid, _) in chunk {
            let tx = loaded
                .get(txid)
                .ok_or("transactions: a matched tx is not stored")?;
            let classified = tx.classify()?;
            let channel = channel_of(conn, &tx.txid, &tx.inputs)?;
            let wallet_ok = query
                .wallet
                .as_deref()
                .is_none_or(|w| classified.nets.contains_key(w));
            if !wallet_ok
                || !query
                    .tx_type
                    .is_none_or(|f| f.matches_tagged(classified.tx_type, channel.as_ref()))
            {
                continue;
            }
            if items.len() == limit {
                more = true;
                break;
            }
            let label = labels.row(
                &tx.txid,
                labels::receiving(&tx.outputs, &classified.output_change),
            );
            items.push(TxSummary {
                label,
                net: classified.net_for(query.wallet.as_deref()),
                fee: classified.fee,
                fee_shared: classified.fee_shared,
                vsize: tx.vsize,
                tx_type: classified.tx_type,
                wallets: involved(&classified, order),
                txid: tx.txid.clone(),
                height: tx.height,
                time: tx.time,
                channel,
            });
        }
        // Bound the cache: a filtered page may scan many chunks before it fills, and holding
        // them all would be O(matches). The count loads whatever is missing, in chunks.
        if candidates.len() < LOAD_TXS_MAX {
            let room = LOAD_TXS_MAX - candidates.len();
            candidates.extend(loaded.into_iter().take(room));
        }
        if more {
            break;
        }
    }
    let next_cursor = match items.last() {
        Some(last) if more => Some(
            Cursor {
                height: last.height,
                txid: last.txid.clone(),
            }
            .to_string(),
        ),
        _ => None,
    };
    Ok(Page {
        items,
        next_cursor,
        candidates,
    })
}

/// How many of `only` (the txids a label search matched) are stored and pass the query's
/// wallet and type filters — the "N transactions match" count. `loaded` = the page's candidates
/// ([`Page::candidates`]), so a tx the page already read is not loaded again; the rest of `only`
/// is loaded, classified and counted one [`LOAD_TXS_MAX`] chunk at a time, so memory stays
/// O(chunk), not O(matches).
pub fn count_matching(
    conn: &Connection,
    query: &ListQuery,
    only: &HashSet<String>,
    loaded: &HashMap<String, StoredTx>,
) -> Result<usize, Box<dyn Error>> {
    let unfiltered = query.wallet.is_none() && query.tx_type.is_none();
    let mut n = 0;
    for (txid, tx) in loaded {
        if !only.contains(txid) {
            continue;
        }
        // The unfiltered count needs no classifier: a stored match is a match.
        if unfiltered || matches_filters(conn, query, txid, tx)? {
            n += 1;
        }
    }
    // Stream the matches the page did not load: build one bounded chunk, count it, drop it.
    let mut chunk: Vec<String> = Vec::with_capacity(LOAD_TXS_MAX);
    for txid in only {
        if loaded.contains_key(txid) {
            continue;
        }
        chunk.push(txid.clone());
        if chunk.len() == LOAD_TXS_MAX {
            n += count_chunk(conn, query, &chunk, unfiltered)?;
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        n += count_chunk(conn, query, &chunk, unfiltered)?;
    }
    Ok(n)
}

/// One [`count_matching`] chunk (at most [`LOAD_TXS_MAX`] ids): the stored ones, counted;
/// its loaded rows are dropped before the caller builds the next chunk.
fn count_chunk(
    conn: &Connection,
    query: &ListQuery,
    ids: &[String],
    unfiltered: bool,
) -> Result<usize, Box<dyn Error>> {
    if unfiltered {
        return Ok(crate::storage::store::stored_heights(conn, ids)?.len());
    }
    let loaded = load_txs(conn, ids)?;
    let mut n = 0;
    for (txid, tx) in &loaded {
        if matches_filters(conn, query, txid, tx)? {
            n += 1;
        }
    }
    Ok(n)
}

/// Does stored tx `txid` pass the query's wallet and type filters?
fn matches_filters(
    conn: &Connection,
    query: &ListQuery,
    txid: &str,
    tx: &StoredTx,
) -> Result<bool, Box<dyn Error>> {
    let c = tx.classify()?;
    let wallet_ok = query
        .wallet
        .as_deref()
        .is_none_or(|w| c.nets.contains_key(w));
    let channel = channel_of(conn, txid, &tx.inputs)?;
    Ok(wallet_ok
        && query
            .tx_type
            .is_none_or(|f| f.matches_tagged(c.tx_type, channel.as_ref())))
}

/// What a BIP329 `tx` record carries (D34): height, block time, fee (whoever paid it), the
/// all-wallets net, and the wallets involved (config order).
#[derive(Debug, PartialEq)]
pub struct TxFacts {
    /// Confirmation height.
    pub height: u32,
    /// Block time, unix seconds.
    pub time: Option<i64>,
    /// The tx's fee; `None` for a coinbase or an unknown input value.
    pub fee: Option<i64>,
    /// All-wallets net in sats.
    pub net: i64,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
}

/// The [`TxFacts`] of a stored tx; `None` if it isn't stored.
pub fn facts(
    conn: &Connection,
    order: &[String],
    txid: &str,
) -> Result<Option<TxFacts>, Box<dyn Error>> {
    let Some(tx) = load_tx(conn, txid)? else {
        return Ok(None);
    };
    let c = tx.classify()?;
    Ok(Some(TxFacts {
        height: tx.height,
        time: tx.time,
        fee: tx.fee,
        net: c.net,
        wallets: involved(&c, order),
    }))
}

/// The detail of one stored tx (`txid` already checked by [`parse_txid`]); `None` if it isn't
/// stored. `order` as for [`list`].
pub fn detail(
    conn: &Connection,
    order: &[String],
    txid: &str,
) -> Result<Option<TxDetail>, Box<dyn Error>> {
    let Some(mut tx) = load_tx(conn, txid)? else {
        return Ok(None);
    };
    let parts = classify_detail(&mut tx.inputs, &mut tx.outputs, tx.fee, order)?;
    Ok(Some(TxDetail {
        txid: tx.txid,
        height: tx.height,
        time: tx.time,
        tx_type: parts.tx_type,
        net: parts.net,
        nets: parts.nets,
        fee: parts.fee,
        fee_shared: parts.fee_shared,
        tx_fee: tx.fee,
        vsize: tx.vsize,
        wallets: parts.wallets,
        version: tx.version,
        locktime: tx.locktime,
        inputs: tx.inputs,
        outputs: tx.outputs,
    }))
}

#[cfg(test)]
mod tests;
