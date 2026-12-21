//! Privacy notes per unspent coin (D40) — pure: from [`HistoryTx`]s, the [`HistoryIndex`] and
//! the [`Settings`], no SQL, no I/O.
//!
//! For each **unspent coin** of yours — stored, or created by a pending tx — [`analyze_with`] gives:
//!
//! - the findings of the tx that created it **that point at its output**: address reuse, dust,
//!   exchange-type payout (D52), change identifiable, toxic change, coinjoin mixed;
//! - [`FindingKind::PeelChain`] (**Caution**) when an observer can follow at least
//!   [`PEEL_CHAIN_MIN`] of your payments in a row up to it ([`Graph::peel_chain`]), saying when
//!   every one of them paid a whole-number fee rate;
//! - [`FindingKind::KycLink`] when its group ([`Graph::group`]) holds a coin known to a KYC
//!   source (spent or not — a KYC coin or one spent in a deposit, D67 §2): **Exposed** if the
//!   coin itself is of non-KYC origin, **Caution** if its origin is unknown, nothing if it is
//!   KYC itself — the origin from a label tag, else its wallet's default
//!   ([`HistoryIndex::coin_origin`]);
//! - its **level** (the most serious note; `None` without notes), the other unspent coins of
//!   its group (`linked`), its effective origin, whether its group holds a coin known to a KYC
//!   source (a KYC coin or one spent in a deposit, D67 §2), and the indexes in the report's
//!   source list of the sources linked to it (D67 §3);
//! - whether its **public key is visible on the blockchain** (D66) — a separate fact, not a
//!   privacy note and never part of its level: a Taproot output key is always in the output; a
//!   hashed address (`P2pkh`, `P2wpkh`, `P2sh`, `P2wsh`) shows its key or script if a spend from
//!   it is in your history (stored or pending), or will show it on the next spend when two or
//!   more of your unspent coins sit at that never-spent address.

use super::graph::Graph;
use super::sources::SourceTable;
use super::{Coin, FindingKind, HistoryIndex, HistoryTx, Level, ScriptType, Settings};
use crate::labels::{Origin, OriginFrom, outpoint_ref};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// The shortest peel chain worth a note: three payments in a row. One is already the change
/// note of its tx; two in a row happen in any ordinary use of a wallet.
pub const PEEL_CHAIN_MIN: u32 = 3;

/// One note on a coin: a [`FindingKind`] with its data, and its level — the same JSON as a
/// transaction's finding, without the inputs/outputs it points at (it points at this coin).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoinNote {
    /// What was found, with its data.
    #[serde(flatten)]
    pub kind: FindingKind,
    /// How much it tells an observer.
    pub level: Level,
}

/// Whether a coin's public key is visible on the blockchain, and why (D66). A fact about the
/// coin, separate from its privacy notes and `level`; serialized as one of the reasons
/// `"taproot"`, `"spent_from"` or `"revealed_by_next_spend"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyVisible {
    /// The output key is in the Taproot output itself.
    Taproot,
    /// A spend from its address is in your history (stored or pending): the spend shows the key
    /// or script.
    SpentFrom,
    /// Two or more unspent coins sit at a never-spent address: the first spend from it shows the
    /// key or script for the coins left there, unless they are spent together.
    RevealedByNextSpend,
}

/// The privacy of one unspent coin. Serialized e.g. `{"txid": "…", "vout": 1, "level":
/// "caution", "notes": [{"kind": "peel_chain", "length": 3, "level": "caution"}], "linked":
/// ["…:0"], "origin": "unknown", "origin_default": false, "kyc_linked": false,
/// "sources": [0], "key_visible": "taproot"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoinPrivacy {
    /// The tx that created the coin.
    pub txid: String,
    /// Its output index there.
    pub vout: u32,
    /// The most serious of its notes; `None` when it has none.
    pub level: Option<Level>,
    /// Its notes, most serious first.
    pub notes: Vec<CoinNote>,
    /// The other unspent coins of its group (`txid:vout`), in the order of [`analyze_with`]'s list.
    pub linked: Vec<String>,
    /// Its effective origin: from your label tags, else its wallet's default.
    pub origin: Origin,
    /// The origin is its wallet's default (Settings → Wallets): no label tag decided it.
    pub origin_default: bool,
    /// Whose label's tag decided the origin (`"coin"`, `"address"`, `"transaction"`); absent
    /// when no tag did (D44: the label editor says where the effective origin comes from).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_from: Option<OriginFrom>,
    /// Its group holds a coin known to a KYC source (spent or not — this coin included).
    pub kyc_linked: bool,
    /// The KYC sources linked to it (D67 §3), as indexes into the report's `sources` list.
    pub sources: Vec<usize>,
    /// Whether its public key is visible on the blockchain, and why (D66); `None` when only its
    /// hash is on the chain, or its address type is unknown. A fact apart from `level`.
    pub key_visible: Option<KeyVisible>,
}

/// The kinds of a creating tx's findings that a coin inherits when they point at its output.
fn about_the_coin(kind: &FindingKind) -> bool {
    matches!(
        kind,
        FindingKind::AddressReuse { .. }
            | FindingKind::Dust { .. }
            | FindingKind::ExchangePayout { .. }
            | FindingKind::ChangeIdentifiable { .. }
            | FindingKind::ToxicChange { .. }
            | FindingKind::CoinjoinMixed { .. }
    )
}

/// Your unspent coins in `txs`: (tx position, output position). A coin is spent when a stored
/// tx spends it; a coin created by a pending tx is also spent when another pending tx spends
/// it. A stored coin a pending tx spends stays (the Coins view shows it as *spending*) — the
/// same set as the portfolio's.
pub fn unspent(txs: &[HistoryTx<'_>]) -> Vec<(usize, usize)> {
    let mut by_stored: HashSet<(&str, u32)> = HashSet::new();
    let mut by_pending: HashSet<(&str, u32)> = HashSet::new();
    for tx in txs {
        let into = if tx.pending {
            &mut by_pending
        } else {
            &mut by_stored
        };
        into.extend(tx.view.inputs.iter().filter_map(|i| i.spends));
    }
    let mut coins = Vec::new();
    for (t, tx) in txs.iter().enumerate() {
        for (o, out) in tx.view.outputs.iter().enumerate() {
            let outpoint = (tx.txid, out.n);
            let spent =
                by_stored.contains(&outpoint) || (tx.pending && by_pending.contains(&outpoint));
            if out.owned.is_some() && !spent {
                coins.push((t, o));
            }
        }
    }
    coins
}

/// The privacy of every unspent coin of yours in `txs` (in history order, then by output).
/// `index` must cover the whole history ([`super::history::coins_index`]). The server calls
/// [`super::report_with`], which shares the graph with the groups; this is the coins alone, for tests.
#[cfg(test)]
pub fn analyze(
    txs: &[HistoryTx<'_>],
    index: &HistoryIndex,
    settings: &Settings,
) -> Vec<CoinPrivacy> {
    let graph = super::graph::build(txs, index, settings);
    analyze_with(txs, &graph, &unspent(txs), index, settings).0
}

/// The privacy of every unspent coin of yours in `txs` (in history order, then by output) and
/// the report's source names, with the graph and the unspent coins ([`unspent`]) already at
/// hand — so the Privacy tab's report ([`super::report_with`]) builds them once for the coins,
/// the groups and the advice. `graph` must be built from `txs`, `coins` must be `unspent(txs)`,
/// `index` must cover the whole history ([`super::history::coins_index`]).
pub fn analyze_with(
    txs: &[HistoryTx<'_>],
    graph: &Graph<'_>,
    coins: &[(usize, usize)],
    index: &HistoryIndex,
    settings: &Settings,
) -> (Vec<CoinPrivacy>, Vec<Option<String>>) {
    // Coins known to a KYC source per group, past or present (D67 §2), and each group's linked
    // sources (D67 §3): the union over all its coins, spent or not.
    let mut kyc_coins: HashMap<usize, u32> = HashMap::new();
    let mut group_sources: HashMap<usize, HashSet<Option<String>>> = HashMap::new();
    for tx in txs {
        for out in tx.view.outputs.iter().filter(|o| o.owned.is_some()) {
            let direct = index.coin_sources(tx.txid, out.n, out.owned.map(|o| o.wallet));
            if direct.is_empty() {
                continue;
            }
            if let Some(group) = out.address.and_then(|a| graph.group(a)) {
                *kyc_coins.entry(group).or_insert(0) += 1;
                let set = group_sources.entry(group).or_default();
                for known in direct {
                    set.insert(known.source);
                }
            }
        }
    }

    // Unspent coins per group, for `linked`.
    let group_of = |t: usize, o: usize| -> Option<usize> {
        txs[t].view.outputs[o].address.and_then(|a| graph.group(a))
    };
    let mut members: HashMap<usize, Vec<String>> = HashMap::new();
    for &(t, o) in coins {
        if let Some(group) = group_of(t, o) {
            let n = txs[t].view.outputs[o].n;
            members
                .entry(group)
                .or_default()
                .push(outpoint_ref(txs[t].txid, n));
        }
    }

    // D66: the addresses spent from in your history (one pass over the inputs, only yours) and
    // how many unspent coins sit at each address — the data for `key_visible`. Borrowed from
    // the history rows, no copy, one linear pass. `HistoryIndex::receives` counts every received
    // coin (spent or not), so the unspent count comes from `coins`, not from it.
    let mut spent_from: HashSet<&str> = HashSet::new();
    for tx in txs {
        for input in &tx.view.inputs {
            if input.owned.is_some()
                && let Some(address) = input.address
            {
                spent_from.insert(address);
            }
        }
    }
    let mut unspent_at: HashMap<&str, u32> = HashMap::new();
    for &(t, o) in coins {
        if let Some(address) = txs[t].view.outputs[o].address {
            let n = unspent_at.entry(address).or_default();
            *n = n.saturating_add(1);
        }
    }

    // Each unspent coin's linked sources, as a set of source names; a coin without an address
    // is alone in its set (D41), so only its own direct sources link to it.
    let mut coin_source_sets: Vec<HashSet<Option<String>>> = Vec::with_capacity(coins.len());
    for &(t, o) in coins {
        let tx = &txs[t];
        let out = &tx.view.outputs[o];
        let set: HashSet<Option<String>> = match group_of(t, o) {
            Some(group) => group_sources.get(&group).cloned().unwrap_or_default(),
            None => index
                .coin_sources(tx.txid, out.n, out.owned.map(|o| o.wallet))
                .into_iter()
                .map(|known| known.source)
                .collect(),
        };
        coin_source_sets.push(set);
    }
    let table = SourceTable::from_sources(
        coin_source_sets
            .iter()
            .flat_map(|set| set.iter().cloned())
            .collect::<Vec<_>>(),
    );
    let sources: Vec<Vec<usize>> = coin_source_sets
        .iter()
        .map(|set| {
            let mut indexes: Vec<usize> = set
                .iter()
                .filter_map(|source| table.index_of(source))
                .collect();
            indexes.sort_unstable();
            indexes
        })
        .collect();
    let source_names = table.into_names();

    // The creating txs' findings, once per tx.
    let mut findings: HashMap<usize, Vec<super::Finding>> = HashMap::new();
    let out = coins
        .iter()
        .enumerate()
        .map(|(ci, &(t, o))| {
            let tx = &txs[t];
            let out = &tx.view.outputs[o];
            let own = outpoint_ref(tx.txid, out.n);
            let group = group_of(t, o);
            let mut notes: Vec<CoinNote> = findings
                .entry(t)
                .or_insert_with(|| super::analyze(&tx.view, index, settings))
                .iter()
                .filter(|f| about_the_coin(&f.kind) && f.outputs.contains(&out.n))
                .map(|f| CoinNote {
                    kind: f.kind.clone(),
                    level: f.level,
                })
                .collect();
            notes.extend(peel_note(graph, tx.txid, out.n));
            let origin = index.coin_origin(tx.txid, out.n, out.owned.map(|o| o.wallet));
            let kyc = group.and_then(|g| kyc_coins.get(&g)).copied().unwrap_or(0);
            notes.extend(kyc_note(origin.origin, kyc));
            notes.sort_by_key(|n| Reverse(n.level));
            let linked = group
                .and_then(|g| members.get(&g))
                .map(|m| m.iter().filter(|c| **c != own).cloned().collect())
                .unwrap_or_default();
            let key_visible = key_visible(out, &spent_from, &unspent_at);
            CoinPrivacy {
                txid: tx.txid.to_string(),
                vout: out.n,
                level: notes.iter().map(|n| n.level).max(),
                notes,
                linked,
                origin: origin.origin,
                origin_default: origin.wallet_default,
                origin_from: origin.tag_from,
                kyc_linked: !sources[ci].is_empty(),
                sources: sources[ci].clone(),
                key_visible,
            }
        })
        .collect::<Vec<_>>();
    (out, source_names)
}

/// Whether an unspent coin's public key is visible on the blockchain, and why (D66): a Taproot
/// output key is in the output itself; a hashed address is visible when a spend from it is in
/// your history, or will be shown by the next spend when two or more unspent coins sit there.
fn key_visible(
    out: &Coin<'_>,
    spent_from: &HashSet<&str>,
    unspent_at: &HashMap<&str, u32>,
) -> Option<KeyVisible> {
    match out.script {
        ScriptType::P2tr => Some(KeyVisible::Taproot),
        ScriptType::P2pkh | ScriptType::P2wpkh | ScriptType::P2sh | ScriptType::P2wsh => {
            let address = out.address?;
            if spent_from.contains(address) {
                Some(KeyVisible::SpentFrom)
            } else if unspent_at.get(address).copied().unwrap_or(0) >= 2 {
                Some(KeyVisible::RevealedByNextSpend)
            } else {
                None
            }
        }
        ScriptType::Unknown => None,
    }
}

/// The peel-chain note of a coin, from [`PEEL_CHAIN_MIN`] payments in a row.
pub(super) fn peel_note(graph: &Graph<'_>, txid: &str, vout: u32) -> Option<CoinNote> {
    let length = graph.peel_chain(txid, vout);
    (length >= PEEL_CHAIN_MIN).then(|| CoinNote {
        kind: FindingKind::PeelChain {
            length,
            whole_fee_rates: graph.peel_fee_rates_whole(txid),
        },
        level: Level::Caution,
    })
}

/// The KYC-link note of a coin of `origin` whose group holds `kyc_coins` coins known to a KYC
/// source (D67 §2).
fn kyc_note(origin: Origin, kyc_coins: u32) -> Option<CoinNote> {
    let level = match origin {
        _ if kyc_coins == 0 => return None,
        Origin::NonKyc => Level::Exposed,
        Origin::Unknown => Level::Caution,
        Origin::Kyc => return None,
    };
    Some(CoinNote {
        kind: FindingKind::KycLink { kyc_coins },
        level,
    })
}
