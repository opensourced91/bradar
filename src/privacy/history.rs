//! What the privacy module reads from the store — the only part of it that does: the
//! [`HistoryIndex`] for one transaction ([`load_index`], [`index_from`]), and the whole history for the per-coin
//! notes ([`load`], [`views`], [`coins_index`], D40).
//!
//! **Bounded.** For one tx: one indexed count (`idx_outputs_address`) per **distinct owned
//! address** of the tx, plus a pass over the pending transactions the engine already holds in
//! memory (at most `MAX_PENDING_TXS`), plus — for your wallets' change habits (D43) — the
//! whole history once, as below. The one-transaction index carries the same direct sources and
//! deposit label sources as the whole-history index for the detail's inputs (D67 §2). For the
//! coins: **three queries**, each one pass over a
//! table in primary-key order — every txid, every input (with the coin it spends and that
//! coin's owner), every output (with its owner) — and the counts, origins and each input's
//! `from_your_spend` (does the tx that made its coin spend yours?) are then computed in memory
//! from those rows; the ids are joined with a sorted merge, not a copied lookup map. The store
//! only holds transactions that touch your addresses (D21's purge invariant), so "every row" is
//! your history. O(inputs + outputs) rows read; no network request.

use super::fingerprint::{self, TxMeta};
use super::next_spend::{self, NextSpends};
use super::sources::{KnownSource, Knows};
use super::{
    HistoryIndex, HistoryTx, TxView, WalletDefault, WalletScript, is_deposit, wallet_script,
};
use crate::labels::{
    LabelIndex, Origin, OriginFrom, OriginTags, origin_tag, origin_tags, outpoint_ref,
};
use crate::wallet::config::Config;
use crate::wallet::pending_tx::PendingTx;
use crate::wallet::transactions::{InputView, OutputView};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::error::Error;

/// How many stored outputs pay an address (the `idx_outputs_address` index).
const RECEIVES_SQL: &str = "SELECT COUNT(*) FROM outputs WHERE address = ?1";

/// The DB part of the one-transaction index: everything it reads from the store. Gathered
/// under the caller's DB lock, so the pure [`index_from`] can run after the lock is released.
pub struct IndexRows {
    receives: HashMap<String, u32>,
    stored: Vec<StoredRows>,
    checked: NextSpends,
}

/// Read [`IndexRows`] for `tx` under the caller's DB lock: how many coins each of its owned
/// addresses received (one indexed count per distinct address, plus the pending outputs), the
/// whole history ([`load`]: three one-pass queries) and the stored next-spend answers (D53).
pub fn load_index(
    conn: &Connection,
    tx: &TxView<'_>,
    pending: &[PendingTx],
) -> Result<IndexRows, Box<dyn Error>> {
    let mut receives: HashMap<String, u32> = HashMap::new();
    let owned = tx
        .inputs
        .iter()
        .chain(&tx.outputs)
        .filter(|c| c.owned.is_some())
        .filter_map(|c| c.address);
    let mut count = conn.prepare_cached(RECEIVES_SQL)?;
    for address in owned {
        if receives.contains_key(address) {
            continue;
        }
        let stored: i64 = count.query_row([address], |r| r.get(0))?;
        let in_mempool = pending
            .iter()
            .flat_map(|p| &p.outputs)
            .filter(|o| o.address.as_deref() == Some(address))
            .count();
        let total = u32::try_from(stored)?.saturating_add(u32::try_from(in_mempool)?);
        receives.insert(address.to_string(), total);
    }
    Ok(IndexRows {
        receives,
        stored: load(conn)?,
        checked: next_spend::load(conn)?,
    })
}

/// The txids of your node's channel funding transactions, as [`super::is_deposit`] takes them:
/// [`crate::lightning::channels::ChannelIndex::fundings`] as data.
pub fn fundings(channels: &crate::lightning::channels::ChannelIndex) -> HashSet<String> {
    channels
        .fundings()
        .map(|(txid, _)| txid.to_string())
        .collect()
}

/// A coin's origin tags from its labels, with D67 §2's narrowed inheritance: a deposit with
/// three or more outputs doesn't pass its transaction tag on to its owned coins (`narrowed`
/// holds those txids; a coin's own label or its address's still decides).
fn tagged_origin_tags(
    labels: &LabelIndex,
    narrowed: &HashSet<&str>,
    txid: &str,
    vout: u32,
    address: Option<&str>,
) -> Option<(OriginTags, OriginFrom)> {
    let (tags, from) = labels.tagged_origin_tags_from(txid, vout, address)?;
    if from == OriginFrom::Transaction && narrowed.contains(txid) {
        return None;
    }
    Some((tags, from))
}

/// A coin's origin from its labels, with D67 §2's narrowed inheritance (see
/// [`tagged_origin_tags`]).
fn tagged_origin(
    labels: &LabelIndex,
    narrowed: &HashSet<&str>,
    txid: &str,
    vout: u32,
    address: Option<&str>,
) -> Option<(Origin, OriginFrom)> {
    let (origin, from) = labels.tagged_origin_from(txid, vout, address)?;
    if from == OriginFrom::Transaction && narrowed.contains(txid) {
        return None;
    }
    Some((origin, from))
}

/// The deposit facts of one tx (D67 §2), or `None` when it isn't a deposit: the outpoints of your
/// coins it spends, whether its transaction tag no longer passes to its owned outputs (a
/// deposit with three or more outputs; with two, the change still inherits it), and the valid
/// source names on its transaction label (or one unnamed source when the tag names none). The
/// one place the rule is applied for the three loading paths ([`deposits`],
/// [`coins_index_with_sides`], [`lightning_facts`]).
struct DepositFacts {
    spent: Vec<String>,
    narrows: bool,
    sources: Vec<Option<String>>,
}

fn deposit_facts(
    txid: &str,
    view: &TxView<'_>,
    labels: &LabelIndex,
    fundings: &HashSet<String>,
) -> Option<DepositFacts> {
    let label = labels.tx.get(txid)?;
    if !is_deposit(txid, view, origin_tag(label), fundings) {
        return None;
    }
    let tags = origin_tags(label);
    let spent = view
        .owned_inputs()
        .filter_map(|(coin, _)| {
            let (prev_txid, prev_vout) = coin.spends?;
            Some(outpoint_ref(prev_txid, prev_vout))
        })
        .collect();
    Some(DepositFacts {
        spent,
        narrows: view.outputs.len() >= 3,
        sources: label_sources(&tags),
    })
}

/// The sources a KYC-tagged label names: its valid names, or one unnamed source when it has
/// none (plain `#kyc` or an invalid name, D67 §1).
fn label_sources(tags: &OriginTags) -> Vec<Option<String>> {
    if tags.sources.is_empty() {
        vec![None]
    } else {
        tags.sources.iter().cloned().map(Some).collect()
    }
}

/// Add one label's or deposit's sources for `outpoint` to the direct-source map, without
/// repeating the same source and reason.
fn push_direct(
    direct: &mut HashMap<String, Vec<KnownSource>>,
    outpoint: &str,
    sources: &[Option<String>],
    how: Knows,
) {
    let list = direct.entry(outpoint.to_string()).or_default();
    for source in sources {
        let known = KnownSource {
            source: source.clone(),
            how,
        };
        if !list.contains(&known) {
            list.push(known);
        }
    }
}

/// The deposit facts of `txs` in one pass (D67 §2): the outpoints of your coins spent in a
/// deposit, the txids whose transaction tag no longer passes to their owned outputs (a deposit
/// with three or more outputs), each deposit's transaction label sources by txid, and those
/// sources by the spent outpoint (for the detail's direct sources).
struct Deposits<'a> {
    inputs: HashSet<String>,
    narrowed: HashSet<&'a str>,
    by_tx: HashMap<String, Vec<Option<String>>>,
    by_input: HashMap<String, Vec<Option<String>>>,
}

fn deposits<'a>(
    txs: &[HistoryTx<'a>],
    labels: &LabelIndex,
    fundings: &HashSet<String>,
) -> Deposits<'a> {
    let mut deposits = Deposits {
        inputs: HashSet::new(),
        narrowed: HashSet::new(),
        by_tx: HashMap::new(),
        by_input: HashMap::new(),
    };
    for tx in txs {
        let Some(DepositFacts {
            spent,
            narrows,
            sources,
        }) = deposit_facts(tx.txid, &tx.view, labels, fundings)
        else {
            continue;
        };
        for outpoint in spent {
            deposits.inputs.insert(outpoint.clone());
            deposits.by_input.insert(outpoint, sources.clone());
        }
        if narrows {
            deposits.narrowed.insert(tx.txid);
        }
        deposits.by_tx.insert(tx.txid.to_string(), sources);
    }
    deposits
}

/// The one-transaction [`HistoryIndex`] from [`load_index`]'s rows: pure, so the caller can
/// release the DB lock before the whole-history views, fingerprinting and next-spend assessment.
pub fn index_from(
    rows: IndexRows,
    tx: &TxView<'_>,
    pending: &[PendingTx],
    config: &Config,
    labels: &LabelIndex,
    fundings: &HashSet<String>,
) -> HistoryIndex {
    let txs = views(&rows.stored, pending);
    let deposits = deposits(&txs, labels, fundings);
    let defaults = wallet_origins(config);
    let origins = tx
        .inputs
        .iter()
        .filter(|c| c.owned.is_some())
        .filter_map(|c| {
            let (txid, vout) = c.spends?;
            let tagged = tagged_origin(labels, &deposits.narrowed, txid, vout, c.address)?;
            Some((outpoint_ref(txid, vout), tagged))
        })
        .collect();
    // The detail's own deposit facts (D67 §2), for the non-KYC deposit finding.
    let own_deposit = tx
        .txid
        .and_then(|txid| deposit_facts(txid, tx, labels, fundings));
    // Direct sources of the detail's inputs: each coin's labels or wallet default, and any
    // deposit that spent it — the facts the whole-history index carries (D67 §2).
    let mut direct_sources: HashMap<String, Vec<KnownSource>> = HashMap::new();
    for (coin, owned) in tx.inputs.iter().filter_map(|c| Some((c, c.owned?))) {
        let Some((txid, vout)) = coin.spends else {
            continue;
        };
        let key = outpoint_ref(txid, vout);
        match tagged_origin_tags(labels, &deposits.narrowed, txid, vout, coin.address) {
            Some((tags, from)) => {
                if tags.origin == Some(Origin::Kyc) {
                    let how =
                        if from == OriginFrom::Transaction && deposits.by_tx.contains_key(txid) {
                            Knows::DepositChange
                        } else {
                            Knows::PaidYou
                        };
                    push_direct(&mut direct_sources, &key, &label_sources(&tags), how);
                }
            }
            None => {
                if let Some(default) = defaults.get(owned.wallet)
                    && default.origin == Origin::Kyc
                {
                    push_direct(
                        &mut direct_sources,
                        &key,
                        std::slice::from_ref(&default.source),
                        Knows::WalletDefault,
                    );
                }
            }
        }
        let deposit_sources = deposits
            .by_input
            .get(&key)
            .or(own_deposit.as_ref().map(|facts| &facts.sources));
        if let Some(sources) = deposit_sources {
            push_direct(&mut direct_sources, &key, sources, Knows::Deposit);
        }
    }
    let deposit_label_sources: HashMap<String, Vec<Option<String>>> = own_deposit
        .and_then(|facts| Some((tx.txid?.to_string(), facts.sources)))
        .into_iter()
        .collect();
    let index = HistoryIndex::new(rows.receives, wallet_scripts(config))
        .with_origins(origins)
        .with_deposit_inputs(deposits.inputs)
        .with_deposit_label_sources(deposit_label_sources)
        .with_direct_sources(direct_sources)
        .with_wallet_origins(defaults)
        .with_change_sides(fingerprint::change_sides(&txs));
    // D53: the next-spend picks need the whole history and the stored answers too.
    let next = next_spend::index(&txs, &index, &rows.checked, config.check_next_spends);
    index.with_next_spends(next)
}

/// The one-transaction index from the DB rows and the engine's `pending` snapshot (tests):
/// [`load_index`] then [`index_from`] in one call. The detail route keeps them apart so the DB
/// lock is released before the pure part.
#[cfg(test)]
pub fn index(
    conn: &Connection,
    tx: &TxView<'_>,
    pending: &[PendingTx],
    config: &Config,
    labels: &LabelIndex,
    fundings: &HashSet<String>,
) -> Result<HistoryIndex, Box<dyn Error>> {
    Ok(index_from(
        load_index(conn, tx, pending)?,
        tx,
        pending,
        config,
        labels,
        fundings,
    ))
}

/// Each of `config`'s wallets that has a default origin (Settings → Wallets), by id: its
/// origin and, with a KYC origin, its valid source name (D67 §1, §6) — the data the index
/// hands the heuristics, so none of them reads the config. A bad stored name reads as *Source
/// not named* ([`crate::wallet::config::Wallet::origin_source_name`]).
fn wallet_origins(config: &Config) -> HashMap<String, WalletDefault> {
    config
        .wallets
        .iter()
        .filter_map(|w| {
            Some((
                w.id().ok()?,
                WalletDefault {
                    origin: w.origin?,
                    source: w.origin_source_name(),
                },
            ))
        })
        .collect()
}

/// The same map, for the module's tests (D67 §1, §6: the wallet's source name is carried).
#[cfg(test)]
pub(super) fn wallet_origins_for_tests(config: &Config) -> HashMap<String, WalletDefault> {
    wallet_origins(config)
}

/// Each of `config`'s wallets whose script kind stands out ([`wallet_script`]), by id.
fn wallet_scripts(config: &Config) -> HashMap<String, WalletScript> {
    config
        .wallets
        .iter()
        .filter_map(|w| Some((w.id().ok()?, wallet_script(&w.parsed().ok()?)?)))
        .collect()
}

// ---------- the whole history, for the per-coin notes (D40) ----------

/// Every stored tx id with its block height, block time, fee, virtual size, version and
/// locktime, in primary-key order.
const TXS_SQL: &str =
    "SELECT txid, height, block_time, fee, vsize, version, locktime FROM txs ORDER BY txid";

/// Every stored input, in primary-key order, with the value and address of the coin it spends
/// (from the input row or, where it lacks them, from the stored output) and that coin's owner —
/// the detail's input query (`crate::wallet::transactions`) for all txs at once. `from_your_spend`
/// is not asked per row here: [`load`] derives it from the same rows' owner tags.
const ALL_INPUTS_SQL: &str = "
    SELECT i.txid, i.vin, i.prev_txid, i.prev_vout,
           COALESCE(i.value, p.value), COALESCE(i.address, p.address), a.wallet_id, a.chain,
           a.addr_index, i.sequence, i.low_r
      FROM inputs i
      LEFT JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
      LEFT JOIN addresses a ON a.address = COALESCE(i.address, p.address)
     ORDER BY i.txid, i.vin";

/// Every stored output, in primary-key order, with its owner (NULL = external).
const ALL_OUTPUTS_SQL: &str = "
    SELECT o.txid, o.vout, o.value, o.address, a.wallet_id, a.chain, a.addr_index
      FROM outputs o
      LEFT JOIN addresses a ON a.address = o.address
     ORDER BY o.txid, o.vout";

/// One stored transaction's rows, owner-tagged like a detail's.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRows {
    /// The transaction id.
    pub txid: String,
    /// The height of its block; `None` when not stored as confirmed (NULL or 0).
    pub height: Option<u32>,
    /// Its block's time (unix seconds); `None` when not stored.
    pub time: Option<u64>,
    /// Its fee in sats; `None` when not derivable (an input value unknown).
    pub fee: Option<u64>,
    /// Its virtual size in vB; `None` when not filled in.
    pub vsize: Option<u64>,
    /// Its `nVersion`; `None` = stored before schema v9 (D43).
    pub version: Option<i32>,
    /// Its `nLockTime`; `None` = stored before schema v9 (D43).
    pub locktime: Option<u32>,
    /// Every input, in order.
    pub inputs: Vec<InputView>,
    /// Every output, in order.
    pub outputs: Vec<OutputView>,
}

/// Read every stored transaction's rows: three queries, one pass each (see the module docs).
/// A row whose tx isn't stored (impossible: they are deleted together) is skipped.
pub fn load(conn: &Connection) -> Result<Vec<StoredRows>, Box<dyn Error>> {
    let mut txs: Vec<StoredRows> = conn
        .prepare(TXS_SQL)?
        .query_map([], |r| {
            let height: Option<i64> = r.get(1)?;
            // A negative number (never stored for a real tx) reads as unknown.
            let positive = |n: Option<i64>| n.and_then(|n| u64::try_from(n).ok());
            Ok(StoredRows {
                txid: r.get(0)?,
                height: height
                    .filter(|&h| h > 0)
                    .and_then(|h| u32::try_from(h).ok()),
                time: positive(r.get(2)?),
                fee: positive(r.get(3)?),
                vsize: positive(r.get(4)?),
                // `Option<T>` from a column: NULL reads as `None`, anything else must fit `T`.
                version: r.get::<_, Option<i32>>(5)?,
                locktime: r.get::<_, Option<u32>>(6)?,
                inputs: Vec::new(),
                outputs: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;
    // The input and output queries are ordered by txid, as `txs` is: walk both with one cursor
    // instead of building a map of every txid (a copy of each id, on a 95,000-tx history).
    let path = |chain: Option<u32>, index: Option<u32>| chain.zip(index);
    let mut spends_yours: HashSet<String> = HashSet::new();
    let mut at = 0usize;
    let mut stmt = conn.prepare(ALL_INPUTS_SQL)?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let txid: String = r.get(0)?;
        while at < txs.len() && txs[at].txid.as_str() < txid.as_str() {
            at += 1;
        }
        if at == txs.len() || txs[at].txid != txid {
            continue;
        }
        let owner: Option<String> = r.get(6)?;
        if owner.is_some() {
            // This tx spends at least one coin of yours.
            spends_yours.insert(txid.clone());
        }
        txs[at].inputs.push(InputView {
            vin: r.get(1)?,
            prev_txid: r.get(2)?,
            prev_vout: r.get(3)?,
            value: r.get(4)?,
            address: r.get(5)?,
            owner,
            change: false,
            chain: r.get::<_, Option<u32>>(7)?.unwrap_or(0),
            path: path(r.get(7)?, r.get(8)?),
            sequence: r.get(9)?,
            low_r: r.get(10)?,
            from_your_spend: false,
        });
    }
    // The whole history is loaded, so "the tx that made this coin spends coins of yours" is
    // decided from those tags — no correlated EXISTS per input.
    for tx in &mut txs {
        for input in &mut tx.inputs {
            input.from_your_spend = spends_yours.contains(&input.prev_txid);
        }
    }
    let mut at = 0usize;
    let mut stmt = conn.prepare(ALL_OUTPUTS_SQL)?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let txid: String = r.get(0)?;
        while at < txs.len() && txs[at].txid.as_str() < txid.as_str() {
            at += 1;
        }
        if at == txs.len() || txs[at].txid != txid {
            continue;
        }
        txs[at].outputs.push(OutputView {
            vout: r.get(1)?,
            value: r.get(2)?,
            address: r.get(3)?,
            owner: r.get(4)?,
            change: false,
            chain: r.get::<_, Option<u32>>(5)?.unwrap_or(0),
            path: path(r.get(5)?, r.get(6)?),
        });
    }
    Ok(txs)
}

/// The history as [`HistoryTx`]s, **borrowing** both owners of the rows: the `stored` rows
/// ([`load`]) and the engine's `pending` snapshot. `'a` is the shorter of the two borrows — the
/// views can't outlive either. A pending tx already stored (it confirmed between the two
/// reads) is taken once, as stored.
pub fn views<'a>(stored: &'a [StoredRows], pending: &'a [PendingTx]) -> Vec<HistoryTx<'a>> {
    let known: HashSet<&str> = stored.iter().map(|t| t.txid.as_str()).collect();
    let stored_txs = stored.iter().map(|t| HistoryTx {
        txid: &t.txid,
        pending: false,
        height: t.height,
        time: t.time,
        fee: t.fee,
        vsize: t.vsize,
        view: TxView::new(&t.inputs, &t.outputs)
            .with_meta(TxMeta {
                version: t.version,
                locktime: t.locktime,
                height: t.height,
                fee: t.fee,
                vsize: t.vsize,
            })
            .with_txid(&t.txid),
    });
    let pending_txs = pending
        .iter()
        .filter(|p| !known.contains(p.txid.as_str()))
        .map(|p| {
            let fee = p.fee.and_then(|f| u64::try_from(f).ok());
            let vsize = u64::try_from(p.vsize).ok().filter(|&v| v > 0);
            HistoryTx {
                txid: &p.txid,
                pending: true,
                height: None,
                time: None,
                fee,
                vsize,
                // A pending tx's locktime is compared to the tip it was seen at.
                view: TxView::new(&p.inputs, &p.outputs)
                    .with_meta(TxMeta {
                        version: Some(p.version),
                        locktime: Some(p.locktime),
                        height: Some(p.tip),
                        fee,
                        vsize,
                    })
                    .with_txid(&p.txid),
            }
        });
    stored_txs.chain(pending_txs).collect()
}

/// [`coins_index`] with the next-spend rule's picks (D53) from the stored answers `checked`:
/// what the server's whole-history routes use.
pub fn full_index(
    txs: &[HistoryTx<'_>],
    labels: &LabelIndex,
    config: &Config,
    checked: &NextSpends,
    fundings: &HashSet<String>,
) -> HistoryIndex {
    let index = coins_index(txs, labels, config, fundings);
    let next = next_spend::index(txs, &index, checked, config.check_next_spends);
    index.with_next_spends(next)
}

/// [`full_index`] with the wallets' change habits already known: a full report computes
/// [`fingerprint::profiles`] once and takes them from [`fingerprint::change_sides_of`].
pub fn full_index_with_sides(
    txs: &[HistoryTx<'_>],
    labels: &LabelIndex,
    config: &Config,
    checked: &NextSpends,
    sides: HashMap<String, fingerprint::ChangeSide>,
    fundings: &HashSet<String>,
) -> HistoryIndex {
    let index = coins_index_with_sides(txs, labels, config, sides, fundings);
    let next = next_spend::index(txs, &index, checked, config.check_next_spends);
    index.with_next_spends(next)
}

/// The [`HistoryIndex`] of the whole history: how many coins each of your addresses received
/// (stored and pending outputs paying it — counted from `txs`, no query), the wallets' script
/// kinds, the origin your label tags give every coin of yours (`labels`, with D67 §2's narrowed
/// deposit inheritance), the coins known to a KYC source through a deposit, the wallets' default
/// origins and their named KYC sources (D67 §1, §6), and their change habits (D43,
/// [`fingerprint::change_sides`]). `fundings` = your
/// node's channel funding txids ([`fundings`]).
pub fn coins_index(
    txs: &[HistoryTx<'_>],
    labels: &LabelIndex,
    config: &Config,
    fundings: &HashSet<String>,
) -> HistoryIndex {
    coins_index_with_sides(
        txs,
        labels,
        config,
        fingerprint::change_sides(txs),
        fundings,
    )
}

/// [`coins_index`] with the wallets' change habits already known (see [`full_index_with_sides`]).
pub fn coins_index_with_sides(
    txs: &[HistoryTx<'_>],
    labels: &LabelIndex,
    config: &Config,
    sides: HashMap<String, fingerprint::ChangeSide>,
    fundings: &HashSet<String>,
) -> HistoryIndex {
    let mut receives: HashMap<String, u32> = HashMap::new();
    let mut origins: HashMap<String, (Origin, OriginFrom)> = HashMap::new();
    let mut deposit_inputs: HashSet<String> = HashSet::new();
    let mut deposit_label_sources: HashMap<String, Vec<Option<String>>> = HashMap::new();
    let mut deposit_entries: Vec<(String, Vec<Option<String>>)> = Vec::new();
    let mut direct_sources: HashMap<String, Vec<KnownSource>> = HashMap::new();
    let mut narrowed: HashSet<&str> = HashSet::new();
    let defaults = wallet_origins(config);
    for tx in txs {
        let deposit = deposit_facts(tx.txid, &tx.view, labels, fundings);
        if let Some(facts) = &deposit {
            deposit_label_sources.insert(tx.txid.to_string(), facts.sources.clone());
            for spent in &facts.spent {
                deposit_inputs.insert(spent.clone());
                deposit_entries.push((spent.clone(), facts.sources.clone()));
            }
            if facts.narrows {
                narrowed.insert(tx.txid);
            }
        }
        for out in tx.view.outputs.iter().filter(|o| o.owned.is_some()) {
            let key = outpoint_ref(tx.txid, out.n);
            if let Some(address) = out.address {
                let n = receives.entry(address.to_string()).or_insert(0);
                *n = n.saturating_add(1);
            }
            match tagged_origin_tags(labels, &narrowed, tx.txid, out.n, out.address) {
                Some((tags, from)) => {
                    if let Some(origin) = tags.origin {
                        origins.insert(key.clone(), (origin, from));
                    }
                    if tags.origin == Some(Origin::Kyc) {
                        let how = if from == OriginFrom::Transaction && deposit.is_some() {
                            Knows::DepositChange
                        } else {
                            Knows::PaidYou
                        };
                        push_direct(&mut direct_sources, &key, &label_sources(&tags), how);
                    }
                }
                None => {
                    let wallet = out.owned.map(|o| o.wallet);
                    if let Some(default) = wallet.and_then(|w| defaults.get(w))
                        && default.origin == Origin::Kyc
                    {
                        push_direct(
                            &mut direct_sources,
                            &key,
                            std::slice::from_ref(&default.source),
                            Knows::WalletDefault,
                        );
                    }
                }
            }
        }
    }
    for (outpoint, sources) in deposit_entries {
        push_direct(&mut direct_sources, &outpoint, &sources, Knows::Deposit);
    }
    HistoryIndex::new(receives, wallet_scripts(config))
        .with_origins(origins)
        .with_deposit_inputs(deposit_inputs)
        .with_deposit_label_sources(deposit_label_sources)
        .with_direct_sources(direct_sources)
        .with_wallet_origins(defaults)
        .with_change_sides(sides)
}

// ---------- your Lightning node (D50) ----------

/// The inputs of one stored tx that spend a coin of yours: the coin, its address and its
/// wallet (the detail's input join, for one txid — `idx` on `inputs`' primary key).
const OWNED_INPUTS_SQL: &str = "
    SELECT i.prev_txid, i.prev_vout, COALESCE(i.address, p.address), a.wallet_id
      FROM inputs i
      LEFT JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
      LEFT JOIN addresses a ON a.address = COALESCE(i.address, p.address)
     WHERE i.txid = ?1 AND a.wallet_id IS NOT NULL
     ORDER BY i.vin";

/// One row of [`OWNED_INPUTS_SQL`]: the coin spent (`txid`, `vout`), its address, its wallet.
type OwnedInput = (String, u32, Option<String>, String);

/// One stored tx's inputs, owner-tagged like [`ALL_INPUTS_SQL`], restricted to `?1` (the
/// primary key): what checking a coin's creating tx for [`is_deposit`] needs.
const ONE_INPUTS_SQL: &str = "
    SELECT i.vin, i.prev_txid, i.prev_vout,
           COALESCE(i.value, p.value), COALESCE(i.address, p.address), a.wallet_id, a.chain,
           a.addr_index, i.sequence, i.low_r
      FROM inputs i
      LEFT JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
      LEFT JOIN addresses a ON a.address = COALESCE(i.address, p.address)
     WHERE i.txid = ?1
     ORDER BY i.vin";

/// One stored tx's outputs, owner-tagged like [`ALL_OUTPUTS_SQL`], restricted to `?1`.
const ONE_OUTPUTS_SQL: &str = "
    SELECT o.vout, o.value, o.address, a.wallet_id, a.chain, a.addr_index
      FROM outputs o
      LEFT JOIN addresses a ON a.address = o.address
     WHERE o.txid = ?1
     ORDER BY o.vout";

/// One stored tx's rows as [`stored_tx_view`] returns them: its inputs and outputs,
/// owner-tagged like [`load`].
type StoredViews = (Vec<InputView>, Vec<OutputView>);

/// One stored tx's rows, owner-tagged like [`load`], from three indexed lookups: the deposit
/// check of a coin's creating transaction in [`lightning_facts`]. `None` when it isn't stored.
fn stored_tx_view(conn: &Connection, txid: &str) -> Result<Option<StoredViews>, Box<dyn Error>> {
    let exists: bool = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM txs WHERE txid = ?1)")?
        .query_row([txid], |r| r.get(0))?;
    if !exists {
        return Ok(None);
    }
    let path = |chain: Option<u32>, index: Option<u32>| chain.zip(index);
    let inputs = conn
        .prepare_cached(ONE_INPUTS_SQL)?
        .query_map([txid], |r| {
            Ok(InputView {
                vin: r.get(0)?,
                prev_txid: r.get(1)?,
                prev_vout: r.get(2)?,
                value: r.get(3)?,
                address: r.get(4)?,
                owner: r.get(5)?,
                change: false,
                chain: r.get::<_, Option<u32>>(6)?.unwrap_or(0),
                path: path(r.get(6)?, r.get(7)?),
                sequence: r.get(8)?,
                low_r: r.get(9)?,
                from_your_spend: false,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let outputs = conn
        .prepare_cached(ONE_OUTPUTS_SQL)?
        .query_map([txid], |r| {
            Ok(OutputView {
                vout: r.get(0)?,
                value: r.get(1)?,
                address: r.get(2)?,
                owner: r.get(3)?,
                change: false,
                chain: r.get::<_, Option<u32>>(4)?.unwrap_or(0),
                path: path(r.get(4)?, r.get(5)?),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some((inputs, outputs)))
}

/// What the Lightning findings read ([`super::lightning::NodeFacts`]): the node's announced
/// addresses and open channels from `view` (the poll task's snapshot, in memory), the stored
/// invoices' route hints, and each channel your node funded with the origins of your coins its
/// funding tx spent — the same origin rule as everywhere (a label tag, else the wallet's
/// default: [`HistoryIndex::coin_origin`]). Bounded: one pass over the node's invoices, one
/// indexed query per funding tx (its owned inputs), and three indexed lookups (existence, inputs,
/// outputs) per distinct creating tx of a funding input (a few per channel).
///
/// Borrowing: everything comes in as `&` — the facts are new owned values, so the caller can
/// release the DB lock and the session's view as soon as this returns.
pub fn lightning_facts(
    conn: &Connection,
    view: &crate::lightning::LightningView,
    config: &Config,
    labels: &LabelIndex,
    channels: &crate::lightning::channels::ChannelIndex,
) -> Result<super::lightning::NodeFacts, Box<dyn Error>> {
    use super::lightning::{Funding, NodeFacts, OpenChannel, UnavailableFinding};
    let mut unavailable = Vec::new();
    let reason = |features: &[&str]| {
        features.iter().find_map(|feature| {
            view.unavailable
                .iter()
                .find(|u| u.feature == *feature)
                .map(|u| u.reason.clone())
        })
    };
    // D50: both node kinds take the invoice route-hint count from the stored invoices
    // (`ln_invoices.route_hints`); a missing live invoice read leaves the finding unavailable
    // only when the stored facts don't produce it (filtered below).
    let invoices = match crate::lightning::store::node(conn)? {
        Some(pubkey) => crate::lightning::store::invoice_hints(conn, &pubkey)?,
        None => crate::lightning::store::InvoiceHints::default(),
    };
    if config.lightning.is_some() {
        let not_answered = || "Your Lightning node hasn't answered yet.".to_string();
        if view.node.is_none() {
            let why = not_answered();
            for kind in ["ln_clearnet_address", "ln_hybrid"] {
                unavailable.push(UnavailableFinding {
                    kind,
                    reason: why.clone(),
                });
            }
        }
        if view.channels.is_none() {
            let why = reason(&["channels"]).unwrap_or_else(|| {
                if view.node.is_none() {
                    not_answered()
                } else {
                    "Your node's channel list isn't available.".to_string()
                }
            });
            unavailable.push(UnavailableFinding {
                kind: "ln_leaf_node",
                reason: why,
            });
        }
        if let Some(why) = reason(&["invoices"]) {
            unavailable.push(UnavailableFinding {
                kind: "ln_invoice_hints",
                reason: why,
            });
        }
        if view.node.is_none()
            || view.channels.is_none()
            || view.pending.is_none()
            || view.closed.is_none()
        {
            let why = reason(&["channels", "pending", "closed"]).unwrap_or_else(|| {
                if view.node.is_none() {
                    not_answered()
                } else {
                    "Your node's channel lists aren't available.".to_string()
                }
            });
            unavailable.push(UnavailableFinding {
                kind: "ln_kyc_link",
                reason: why,
            });
        }
    }
    // Each funding tx's owned inputs, once per tx (a batch open funds several channels).
    let mut stmt = conn.prepare_cached(OWNED_INPUTS_SQL)?;
    let mut inputs: HashMap<String, Vec<OwnedInput>> = HashMap::new();
    for (txid, _) in channels.fundings() {
        if inputs.contains_key(txid) {
            continue;
        }
        let rows = stmt
            .query_map([txid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        inputs.insert(txid.to_string(), rows);
    }
    let fundings = fundings(channels);
    // A coin's origin from its own label or address is unaffected; one from its creating tx's
    // label loses it when that tx is a deposit with three or more outputs (D67 §2).
    let mut narrowed: HashSet<&str> = HashSet::new();
    let mut checked: HashSet<&str> = HashSet::new();
    for (prev_txid, _, _, _) in inputs.values().flatten() {
        if !checked.insert(prev_txid.as_str()) {
            continue;
        }
        let Some((ins, outs)) = stored_tx_view(conn, prev_txid)? else {
            continue;
        };
        let view = TxView::new(&ins, &outs);
        if deposit_facts(prev_txid, &view, labels, &fundings).is_some_and(|facts| facts.narrows) {
            narrowed.insert(prev_txid.as_str());
        }
    }
    let tagged = inputs
        .values()
        .flatten()
        .filter_map(|(txid, vout, address, _)| {
            let tagged = tagged_origin(labels, &narrowed, txid, *vout, address.as_deref())?;
            Some((outpoint_ref(txid, *vout), tagged))
        })
        .collect();
    let index = HistoryIndex::default()
        .with_origins(tagged)
        .with_wallet_origins(wallet_origins(config));
    let fundings = channels
        .fundings()
        .map(|(txid, point)| Funding {
            txid: txid.to_string(),
            channel_point: point.to_string(),
            public: channels.public(point),
            yours: inputs
                .get(txid)
                .into_iter()
                .flatten()
                .map(|(prev, vout, _, wallet)| index.origin(prev, *vout, Some(wallet)))
                .collect(),
        })
        .collect();
    let mut facts = NodeFacts {
        announced: view.node.as_ref().map(|n| n.announced),
        channels: view.channels.as_ref().map(|cs| {
            cs.iter()
                .map(|c| OpenChannel {
                    private: c.private,
                    taproot: c.taproot,
                })
                .collect()
        }),
        invoices,
        fundings,
        unavailable: Vec::new(),
    };
    // A finding sourced from stored data (invoice hints, KYC link) can still be emitted before
    // the node answers or while a live list is missing: never show it and "Not checked" too.
    let emitted: HashSet<&'static str> = super::lightning::node_findings(&facts)
        .iter()
        .map(|f| f.kind.tag())
        .collect();
    facts.unavailable = unavailable
        .into_iter()
        .filter(|u| !emitted.contains(u.kind))
        .collect();
    Ok(facts)
}
