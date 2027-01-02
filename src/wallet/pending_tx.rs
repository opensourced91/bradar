//! Pending (mempool) transactions for the history view (D31) — pure: no SQL, no network.
//!
//! The live engine (`crate::chain::live`) finds the mempool txs touching your addresses, fetches them
//! (each verified against its txid) and resolves the coins they spend with the store pipeline's
//! resolver. This module turns one such tx into a [`PendingTx`] ([`assemble`]), says how deep
//! each one sits in a chain of unconfirmed txs ([`depths`]), and builds the API's rows from it
//! ([`summaries`], [`detail`]) with the same classifier as stored txs (D25).
//!
//! Pending txs live in memory only — never in the store (D18/D27). An input whose spent coin
//! could not be resolved has an unknown value **and no owner**: it may be someone else's coin or
//! one of yours past the resolver's depth limit in an unconfirmed chain (or a parent the node
//! did not serve). The classifier treats an unknown input as not yours and never errors on it.

use crate::chain::sync::{self, Outpoint};
use crate::labels::{self, LabelIndex, RowLabel};
use crate::lightning::channels::ChannelTag;
use crate::privacy::{ScriptType, fingerprint};
use crate::storage::store::SpentOutput;
use crate::wallet::classify::TxType;
use crate::wallet::transactions::{self, InputView, OutputView, TypeFilter, WalletNet};
use bitcoin::Transaction;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;

/// Bitcoin Core's default cluster limit (since Core 31): a mempool tx has at most 64
/// unconfirmed txs in its chain, itself included. Up to this depth a pending tx's spent coins
/// are resolved (store, tracked pending txs, then fetched parents). Deeper, a coin whose parent
/// is already one of the tracked pending txs still resolves, without a request; any other spent
/// coin stays unresolved (value, fee and owner unknown).
pub const MAX_UNCONFIRMED_DEPTH: usize = 64;

/// Who owns an address: (wallet id, chain, index).
pub type OwnerTag = (String, u32, u32);

/// One pending transaction as the engine holds it: the tx's rows, each tagged with its owner.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingTx {
    /// Transaction id.
    pub txid: String,
    /// The node's mempool height: `0` = every parent confirmed, `-1` = spends an unconfirmed tx.
    pub height: i64,
    /// Unix time the engine first saw it.
    pub first_seen: u64,
    /// It signals replace-by-fee (BIP125: an input's sequence below `0xfffffffe`).
    pub replaceable: bool,
    /// Virtual size in vB.
    pub vsize: i64,
    /// The tx's fee whoever paid it; `None` when an input's value is unknown.
    pub fee: Option<i64>,
    /// Every input, in order (`value`/`address`/`owner` `None` = unresolved).
    pub inputs: Vec<InputView>,
    /// Every output, in order.
    pub outputs: Vec<OutputView>,
    /// Its `nVersion` (D43).
    pub version: i32,
    /// Its `nLockTime` (D43).
    pub locktime: u32,
    /// The chain tip when it was assembled: a pending tx's locktime is compared to it (D43).
    pub tip: u32,
}

/// Build the [`PendingTx`] of `tx` (already verified against its txid). `resolved` = the spent
/// coins known so far (a missing one stays unknown); `owner_of` tags an address with its owner
/// (the engine's full watched set); `tip` = the chain tip now. All sums are checked: the values
/// come from the network.
pub fn assemble(
    tx: &Transaction,
    height: i64,
    first_seen: u64,
    tip: u32,
    resolved: &HashMap<Outpoint, SpentOutput>,
    owner_of: &dyn Fn(&str) -> Option<OwnerTag>,
) -> Result<PendingTx, Box<dyn Error>> {
    const OVERFLOW: &str = "pending: value sum overflow";
    let tag = |address: &Option<String>| address.as_deref().and_then(owner_of);

    let mut outputs = Vec::with_capacity(tx.output.len());
    let mut out_total = 0i64;
    for (vout, out) in tx.output.iter().enumerate() {
        let value = i64::try_from(out.value.to_sat())?;
        out_total = out_total.checked_add(value).ok_or(OVERFLOW)?;
        let address = sync::script_address(&out.script_pubkey);
        let owner = tag(&address);
        outputs.push(OutputView {
            vout: u32::try_from(vout)?,
            value,
            chain: owner.as_ref().map_or(0, |o| o.1),
            path: owner.as_ref().map(|o| (o.1, o.2)),
            owner: owner.map(|o| o.0),
            address,
            change: false,
        });
    }

    let mut inputs = Vec::with_capacity(tx.input.len());
    let mut in_total = Some(0i64);
    for (vin, input) in tx.input.iter().enumerate() {
        let prev = input.previous_output;
        let spent = resolved.get(&sync::outpoint_key(&prev));
        in_total = match (in_total, spent) {
            (Some(sum), Some((value, _))) => Some(sum.checked_add(*value).ok_or(OVERFLOW)?),
            _ => None, // one unknown value: the fee is unknown
        };
        let address = spent.and_then(|(_, a)| a.clone());
        let owner = tag(&address);
        // Read the signatures only when the spent coin's type is known (D43).
        let low_r =
            spent.and_then(|_| fingerprint::low_r(input, ScriptType::of(address.as_deref())));
        inputs.push(InputView {
            sequence: Some(input.sequence.to_consensus_u32()),
            low_r,
            vin: u32::try_from(vin)?,
            prev_txid: prev.txid.to_string(),
            prev_vout: prev.vout,
            value: spent.map(|(v, _)| *v),
            chain: owner.as_ref().map_or(0, |o| o.1),
            path: owner.as_ref().map(|o| (o.1, o.2)),
            owner: owner.map(|o| o.0),
            address,
            change: false,
            from_your_spend: false, // set for the whole pending set ([`mark_coin_parents`])
        });
    }

    // A mempool tx is never a coinbase; a fee below zero is an invalid tx → unknown.
    let fee = match in_total {
        Some(total) if !tx.is_coinbase() => {
            Some(total.checked_sub(out_total).ok_or(OVERFLOW)?).filter(|f| *f >= 0)
        }
        _ => None,
    };
    Ok(PendingTx {
        txid: tx.compute_txid().to_string(),
        height,
        first_seen,
        replaceable: tx.is_explicitly_rbf(),
        vsize: i64::try_from(tx.vsize())?,
        fee,
        inputs,
        outputs,
        version: tx.version.0,
        locktime: tx.lock_time.to_consensus_u32(),
        tip,
    })
}

/// How deep each of `txs` (txid → (tx, mempool height)) sits in a chain of unconfirmed txs:
/// `1` = every parent confirmed; a tx spending one of `txs` is one deeper than that parent; a tx
/// at height `-1` whose unconfirmed parent is not among `txs` is at least `2`. Saturates at
/// [`MAX_UNCONFIRMED_DEPTH`]` + 1`, so a chain past the limit costs at most that many passes.
/// Pure.
pub fn depths(txs: &BTreeMap<String, (&Transaction, i64)>) -> BTreeMap<String, usize> {
    let cap = MAX_UNCONFIRMED_DEPTH + 1;
    let mut depth: BTreeMap<String, usize> = txs
        .iter()
        .map(|(txid, (_, height))| (txid.clone(), if *height < 0 { 2 } else { 1 }))
        .collect();
    // Each pass carries the depth one level further down every chain.
    for _ in 0..cap {
        let mut changed = false;
        for (txid, (tx, _)) in txs {
            let deepest_parent = tx
                .input
                .iter()
                .filter_map(|i| depth.get(&i.previous_output.txid.to_string()))
                .max()
                .copied();
            if let Some(parent) = deepest_parent {
                let mine = (parent + 1).min(cap);
                if depth.get(txid).is_some_and(|d| mine > *d) {
                    depth.insert(txid.clone(), mine);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    depth
}

/// One pending row of `GET /api/transactions` (first page only).
#[derive(Serialize, Debug, PartialEq)]
pub struct PendingSummary {
    /// Transaction id.
    pub txid: String,
    /// What the whole tx is for you — never depends on the wallet filter.
    #[serde(rename = "type")]
    pub tx_type: TxType,
    /// Net per involved wallet, in config order.
    pub nets: Vec<WalletNet>,
    /// The filtered wallet's net, or the all-wallets net without a filter.
    pub net: i64,
    /// Fee in sats, only when an input is yours (`None` also when unknown).
    pub fee: Option<i64>,
    /// Someone else's inputs paid part of that fee.
    pub fee_shared: bool,
    /// Virtual size in vB (the page computes the rate).
    pub vsize: i64,
    /// Unix time the engine first saw it.
    pub first_seen: u64,
    /// `0` = every parent confirmed; `-1` = waiting on an unconfirmed parent.
    pub height: i64,
    /// It signals replace-by-fee.
    pub replaceable: bool,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
    /// The row's title (D34), as for a stored row; set by [`apply_labels`].
    pub label: Option<RowLabel>,
    /// It opens, closes or sweeps a channel of your node (D48); absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelTag>,
}

/// `GET /api/transactions/{txid}` for a pending tx.
#[derive(Serialize, Debug)]
pub struct PendingDetail {
    /// Transaction id.
    pub txid: String,
    /// Always `true`: not confirmed, as reported by your node.
    pub pending: bool,
    /// `0` / `-1`, as in [`PendingSummary::height`].
    pub height: i64,
    /// Unix time the engine first saw it.
    pub first_seen: u64,
    /// It signals replace-by-fee.
    pub replaceable: bool,
    /// What the whole tx is for you.
    #[serde(rename = "type")]
    pub tx_type: TxType,
    /// All-wallets net.
    pub net: i64,
    /// Net per involved wallet, in config order.
    pub nets: Vec<WalletNet>,
    /// Fee, only when an input is yours (the list's rule).
    pub fee: Option<i64>,
    /// Someone else's inputs paid part of that fee.
    pub fee_shared: bool,
    /// The tx's fee whoever paid it; `None` when an input's value is unknown.
    pub tx_fee: Option<i64>,
    /// Virtual size in vB.
    pub vsize: i64,
    /// Ids of the wallets involved, in config order.
    pub wallets: Vec<String>,
    /// Every input, in order (`value: null` = unknown).
    pub inputs: Vec<InputView>,
    /// Every output, in order.
    pub outputs: Vec<OutputView>,
    /// Its `nVersion` — for the wallet fingerprint (D43), not sent.
    #[serde(skip)]
    pub version: i32,
    /// Its `nLockTime` — for the wallet fingerprint (D43), not sent.
    #[serde(skip)]
    pub locktime: u32,
    /// The chain tip it was assembled at — for the wallet fingerprint (D43), not sent.
    #[serde(skip)]
    pub tip: u32,
}

/// Set each owned input's `from_your_spend` — does the tx that made the coin spend coins of
/// yours too? — the half of the change rule an input needs (D25, `classify::is_change`). The
/// parent is another pending tx (looked up here) or a stored one (`stored`).
pub fn mark_coin_parents(
    txs: &mut [PendingTx],
    stored: impl Fn(&str) -> Result<bool, Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    // Read everything needed from `txs` first, into owned keys: the loop below borrows `txs`
    // mutably, and a map of `&str` borrowed from it would keep a shared borrow alive meanwhile.
    let pending: HashMap<String, bool> = txs
        .iter()
        .map(|t| (t.txid.clone(), t.inputs.iter().any(|i| i.owner.is_some())))
        .collect();
    for tx in txs.iter_mut() {
        for input in tx.inputs.iter_mut().filter(|i| i.owner.is_some()) {
            input.from_your_spend = match pending.get(&input.prev_txid) {
                Some(&spends_yours) => spends_yours,
                None => stored(&input.prev_txid)?,
            };
        }
    }
    Ok(())
}

/// The pending rows for the list: newest first (by `first_seen`, then txid), only those
/// involving `wallet` when it is set and of a type `tx_type` lets through (D32) — the same
/// filters as the confirmed page — each with that wallet's net. `order` = the config's wallet
/// ids in config order; `channels` = the channel tag of each pending tx that has one (D48: a
/// channel open counts as sent, a close or sweep as received, as on the confirmed page).
pub fn summaries(
    pending: &[PendingTx],
    order: &[String],
    wallet: Option<&str>,
    tx_type: Option<TypeFilter>,
    channels: &HashMap<String, ChannelTag>,
) -> Result<Vec<PendingSummary>, Box<dyn Error>> {
    let mut rows = Vec::new();
    for p in pending {
        let c = transactions::classify_rows(&p.inputs, &p.outputs, p.fee)?;
        let channel = channels.get(&p.txid);
        if wallet.is_some_and(|id| !c.nets.contains_key(id))
            || tx_type.is_some_and(|f| !f.matches_tagged(c.tx_type, channel))
        {
            continue;
        }
        let wallets = transactions::involved(&c, order);
        rows.push(PendingSummary {
            nets: wallets
                .iter()
                .map(|id| WalletNet {
                    wallet: id.clone(),
                    net: c.net_for(Some(id)),
                })
                .collect(),
            net: c.net_for(wallet),
            fee: c.fee,
            fee_shared: c.fee_shared,
            tx_type: c.tx_type,
            wallets,
            txid: p.txid.clone(),
            vsize: p.vsize,
            first_seen: p.first_seen,
            height: p.height,
            replaceable: p.replaceable,
            label: None,
            channel: channel.cloned(),
        });
    }
    rows.sort_by(|a, b| (b.first_seen, &b.txid).cmp(&(a.first_seen, &a.txid)));
    Ok(rows)
}

/// Give the pending `rows` their titles from `labels` (D34) — the tx's label, else its
/// receiving addresses' — and, with a label search `folded` ([`labels::fold`]), keep only the
/// rows whose tx matches ([`LabelIndex::tx_matches`]). `pending` = the txs the rows came from.
pub fn apply_labels(
    rows: &mut Vec<PendingSummary>,
    pending: &[PendingTx],
    labels: &LabelIndex,
    folded: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let by_txid: HashMap<&str, &PendingTx> = pending.iter().map(|p| (p.txid.as_str(), p)).collect();
    let mut kept = Vec::with_capacity(rows.len());
    for mut row in rows.drain(..) {
        let Some(p) = by_txid.get(row.txid.as_str()) else {
            continue;
        };
        if folded.is_some_and(|q| !labels.tx_matches(&p.txid, &p.outputs, q)) {
            continue;
        }
        let c = transactions::classify_rows(&p.inputs, &p.outputs, p.fee)?;
        row.label = labels.row(&p.txid, labels::receiving(&p.outputs, &c.output_change));
        kept.push(row);
    }
    *rows = kept;
    Ok(())
}

/// The detail of one pending tx.
pub fn detail(p: &PendingTx, order: &[String]) -> Result<PendingDetail, Box<dyn Error>> {
    let (mut inputs, mut outputs) = (p.inputs.clone(), p.outputs.clone());
    let parts = transactions::classify_detail(&mut inputs, &mut outputs, p.fee, order)?;
    Ok(PendingDetail {
        txid: p.txid.clone(),
        pending: true,
        height: p.height,
        first_seen: p.first_seen,
        replaceable: p.replaceable,
        tx_type: parts.tx_type,
        net: parts.net,
        nets: parts.nets,
        fee: parts.fee,
        fee_shared: parts.fee_shared,
        tx_fee: p.fee,
        vsize: p.vsize,
        wallets: parts.wallets,
        inputs,
        outputs,
        version: p.version,
        locktime: p.locktime,
        tip: p.tip,
    })
}

#[cfg(test)]
mod tests;
