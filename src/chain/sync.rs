//! The store side of syncing (D16, D18, D27): turning address histories from the node into
//! stored, complete transactions — and keeping the store a mirror of the chain.
//!
//! The live engine (`crate::chain::live`) decides *which* addresses changed (their Electrum status) and
//! fetches their histories; [`apply_histories`] then applies the **correction rules**
//! ([`plan`]) per address: a confirmed tx not stored is fetched, verified and stored complete;
//! a stored tx now at another height is moved; a stored tx no longer confirmed is deleted — all
//! of it, with each address's new status, in ONE SQL transaction ([`store::apply_changes`]).
//! The round's verified histories, new transactions, missing parents and block times share one
//! [`ReplyBudget`]; raw transaction hex is dropped chunk by chunk. Blocking — talks to the node
//! over Tor; runs on the engine's own thread.

use crate::chain::provider::{AddrHistory, BATCH_CHUNK, ElectrumClient, ReplyBudget};
use crate::privacy::{ScriptType, fingerprint};
use crate::storage::store;
use crate::util::locked;
use crate::wallet::config::Config;
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

/// The engine's write gate: called under the DB lock right before every write, it errors once
/// the engine was told to stop — so an engine left running past a Lock can never write again.
pub type WriteGate<'a> = &'a dyn Fn() -> Result<(), Box<dyn std::error::Error>>;

/// Called by [`apply_histories`] right after its SQL transaction committed, **still under the DB
/// lock**, with every txid this round saw confirmed and whether the stored txs changed. The
/// live engine drops those txids from its pending set there (D31): a reader that also holds the
/// DB lock can never see a tx both stored and pending, nor in neither place.
pub type Committed<'a> = &'a dyn Fn(&HashSet<&str>, bool);

const BLOCK_TIME_RETRIES: u32 = 3;

/// Most new transactions one round of [`apply_histories`] will take on. Far above any personal wallet's history, yet it
/// stops a hostile server from making us fetch and hold an unbounded set.
const MAX_NEW_TXS: usize = 100_000;

/// Fetch block timestamps for a whole set of heights, retrying the ENTIRE batch a few times
/// (decision A(i): one `block_times` call is one round-trip, so we retry at that granularity, not
/// per height). If every attempt fails, the node link is persistently broken (D18) → return the
/// error so `sync` aborts, keeping what's already stored.
fn block_times_retrying(
    client: &mut ElectrumClient,
    heights: &[u32],
    budget: &mut ReplyBudget,
) -> Result<Vec<u32>, Box<dyn std::error::Error>> {
    let mut last_err: Option<Box<dyn std::error::Error>> = None;
    for attempt in 1..=BLOCK_TIME_RETRIES {
        match client.block_times(heights, budget) {
            Ok(times) => return Ok(times), /* (1) success → hand the whole batch back */
            // A stopped engine (D44): no retry — the caller is going away.
            Err(e) if e.is::<crate::chain::provider::Stopped>() => return Err(e),
            Err(e) => {
                eprintln!(
                    "sync: block_times({} heights) attempt {attempt}/{BLOCK_TIME_RETRIES} failed: {e}",
                    heights.len()
                );
                last_err = Some(e); /* (2) log the failed attempt, and remember `e` for later */
            }
        }
    }
    Err(last_err.expect("loop runs at least once"))
}

/// Outpoint identity (prev_txid, prev_vout) — the key under which we resolve a spent output's
/// (value, address). A `String` key keeps lookups against Electrum txids (hex) trivial.
pub type Outpoint = (String, i64);

/// An address derived from a `script_pubkey`, or `None` when the script isn't a standard
/// payable address (OP_RETURN, bare scripts, …). Same rule the outputs use, factored out so
/// inputs and outputs can't derive addresses differently.
pub fn script_address(script: &bitcoin::Script) -> Option<String> {
    bitcoin::Address::from_script(script, bitcoin::Network::Bitcoin)
        .ok()
        .map(|a| a.to_string())
}

/// Parse one raw tx from the node and check it IS the tx we asked for. The node is untrusted
/// input: without this, a hostile server could answer txid A with transaction B and plant
/// fabricated outputs/values in the history DB under A's id.
fn parse_verified_tx(
    txid: &str,
    hex: &str,
) -> Result<bitcoin::Transaction, Box<dyn std::error::Error>> {
    let tx: bitcoin::Transaction = bitcoin::consensus::encode::deserialize_hex(hex)?;
    if tx.compute_txid().to_string() != txid {
        return Err(format!("node returned a different transaction for txid {txid}").into());
    }
    Ok(tx)
}

/// Fetch, parse and verify many txs (pipelined) → map txid → parsed tx. The map lets later phases
/// resolve a parent that's in the same batch without any extra round-trip. Each chunk's raw hex is
/// dropped before the next arrives, and `budget` accumulates every chunk in the caller's operation.
pub fn fetch_txs(
    client: &mut ElectrumClient,
    txids: &[String],
    budget: &mut ReplyBudget,
) -> Result<HashMap<String, bitcoin::Transaction>, Box<dyn std::error::Error>> {
    let mut map = HashMap::with_capacity(txids.len());
    for chunk in txids.chunks(BATCH_CHUNK) {
        let hexes = client.transactions_hex(chunk, budget)?;
        // zip pairs each requested txid with its reply (call_batch keeps request order);
        // `parse_verified_tx` then proves the pairing by re-hashing.
        for (txid, hex) in chunk.iter().zip(hexes) {
            map.insert(txid.clone(), parse_verified_tx(txid, &hex)?);
        }
    }
    Ok(map)
}

/// The `(value, address)` of output `vout` of `parent`, or `None` if the index is out of range.
/// Also used by the live engine to resolve a coin spent by a deep pending tx from a parent it
/// already tracks (no request).
pub(crate) fn output_of(
    parent: &bitcoin::Transaction,
    vout: u32,
) -> Result<Option<store::SpentOutput>, Box<dyn std::error::Error>> {
    match parent.output.get(vout as usize) {
        Some(out) => Ok(Some((
            i64::try_from(out.value.to_sat())?,
            script_address(&out.script_pubkey),
        ))),
        None => Ok(None),
    }
}

/// The outpoint key an input spends.
pub fn outpoint_key(prev: &bitcoin::OutPoint) -> Outpoint {
    (prev.txid.to_string(), i64::from(prev.vout))
}

/// Resolve the (value, address) of every output spent by every todo tx — the fetch that both the
/// fee and the privacy-ready input rows need, done once. Cheapest source first:
/// (1) our store, (2) a parent already in `txs` (same batch), (3) a parent fetched here in one
/// batch. Coinbase inputs have no parent and are simply skipped (resolved to `None` at store time).
/// The live engine reuses it for pending txs (D31), with its in-memory pending txs as `txs`.
/// Fetched parents charge the caller's `budget`, alongside the transactions already fetched for
/// the same catch-up round or pending refresh.
///
/// The store lookup is **batched**: the round's distinct outpoints (at most
/// [`store::SPENT_OUTPUTS_MAX`] per query) are read one lock and one statement at a time, and a
/// parent already in this batch fills what the store didn't have — so 10,000 inputs cost a few
/// dozen queries, not 10,000. The store still wins when both know an outpoint: it was verified
/// when it was stored, exactly as before.
pub fn resolve_spent_outputs(
    client: &mut ElectrumClient,
    db: &Mutex<Connection>,
    todo_txs: &[&bitcoin::Transaction],
    txs: &HashMap<String, bitcoin::Transaction>,
    budget: &mut ReplyBudget,
) -> Result<HashMap<Outpoint, store::SpentOutput>, Box<dyn std::error::Error>> {
    // The distinct outpoints in first-seen order (stable errors and output), plus the ones a
    // same-batch parent can answer without the store.
    let mut keys: Vec<Outpoint> = Vec::new();
    let mut seen: HashSet<Outpoint> = HashSet::new();
    let mut batch: HashMap<Outpoint, store::SpentOutput> = HashMap::new();
    for tx in todo_txs {
        for inp in &tx.input {
            let prev = inp.previous_output;
            if prev.is_null() {
                continue; // coinbase: no parent output to value
            }
            let key = outpoint_key(&prev);
            if !seen.insert(key.clone()) {
                continue; // another input spends the same outpoint
            }
            if let Some(parent) = txs.get(&key.0)
                && let Some(v) = output_of(parent, prev.vout)?
            {
                batch.insert(key.clone(), v);
            }
            keys.push(key);
        }
    }
    // (1) the store, one lock and one statement per chunk; a stored output wins over the batch.
    let mut resolved: HashMap<Outpoint, store::SpentOutput> = HashMap::new();
    for chunk in keys.chunks(store::SPENT_OUTPUTS_MAX) {
        let stored = {
            let conn = locked(db);
            store::spent_outputs(&conn, chunk)?
        };
        resolved.extend(stored);
    }
    // (2) a parent sitting in this same batch, where the store has nothing.
    for (key, found) in batch {
        resolved.entry(key).or_insert(found);
    }
    // (3) neither → remember the parent txid; fetched once below (HashSet dedups it).
    let mut misses: HashSet<String> = HashSet::new();
    for key in &keys {
        if !resolved.contains_key(key) {
            misses.insert(key.0.clone());
        }
    }

    if !misses.is_empty() {
        let miss_ids: Vec<String> = misses.into_iter().collect();
        let parents = fetch_txs(client, &miss_ids, budget)?;
        // Second pass over the same inputs: everything still unresolved is now a fetched parent.
        for tx in todo_txs {
            for inp in &tx.input {
                let prev = inp.previous_output;
                if prev.is_null() {
                    continue;
                }
                let key = outpoint_key(&prev);
                if resolved.contains_key(&key) {
                    continue;
                }
                let parent = parents
                    .get(&key.0)
                    .ok_or("resolve: parent tx not returned")?;
                let v = output_of(parent, prev.vout)?
                    .ok_or("resolve: prev output vout out of range")?;
                resolved.insert(key, v);
            }
        }
    }
    Ok(resolved)
}

/// Build the full row set for one tx — fee, outputs, inputs (with the spent value/address) —
/// without touching the DB. Ownership isn't part of the record: it follows from `addresses`. Pure, so it's unit-tested. Every input of a
/// non-coinbase tx must be in `resolved`; a missing one is an error, never a panic. All sums are
/// checked: the values come from the network. A non-coinbase transaction whose outputs exceed its
/// inputs is refused before the record is built; a coinbase remains exempt.
fn build_record(
    txid: &str,
    height: i64,
    block_time: u32,
    tx: &bitcoin::Transaction,
    resolved: &HashMap<Outpoint, store::SpentOutput>,
) -> Result<store::TxRecord, Box<dyn std::error::Error>> {
    const OVERFLOW: &str = "store: value sum overflow";

    let mut outputs = Vec::with_capacity(tx.output.len());
    let mut out_total = 0i64;
    for (vout, out) in tx.output.iter().enumerate() {
        let value = i64::try_from(out.value.to_sat())?;
        out_total = out_total.checked_add(value).ok_or(OVERFLOW)?;
        outputs.push(store::OutputRow {
            vout: i64::try_from(vout)?,
            value,
            address: script_address(&out.script_pubkey),
        });
    }

    let mut inputs = Vec::with_capacity(tx.input.len());
    let mut in_total = 0i64;
    for (vin, inp) in tx.input.iter().enumerate() {
        let prev = inp.previous_output;
        // coinbase → no spent output; a real spend → the resolved (value, address).
        let spent = if prev.is_null() {
            None
        } else {
            let found = resolved
                .get(&outpoint_key(&prev))
                .ok_or("store: an input's spent output was not resolved")?;
            in_total = in_total.checked_add(found.0).ok_or(OVERFLOW)?;
            Some(found.clone())
        };
        // Low-R is read from the signatures, by the type of the coin spent (D43).
        let low_r = spent
            .as_ref()
            .and_then(|(_, address)| fingerprint::low_r(inp, ScriptType::of(address.as_deref())));
        inputs.push(store::InputRow {
            vin: i64::try_from(vin)?,
            prev_txid: prev.txid.to_string(),
            prev_vout: i64::from(prev.vout),
            spent,
            sequence: inp.sequence.to_consensus_u32(),
            low_r,
        });
    }

    // fee = Σ(input values) − Σ(output values); coinbase has no fee. Outputs above inputs are
    // invalid, not a negative fee to store (D59: a cheap sanity check, not an SPV check).
    let fee = if tx.is_coinbase() {
        None
    } else {
        if out_total > in_total {
            return Err("store: transaction pays out more than it spends".into());
        }
        Some(in_total.checked_sub(out_total).ok_or(OVERFLOW)?)
    };
    Ok(store::TxRecord {
        txid: txid.to_string(),
        height,
        block_time,
        fee,
        vsize: vsize_of(tx)?,
        version: tx.version.0,
        locktime: tx.lock_time.to_consensus_u32(),
        outputs,
        inputs,
    })
}

/// A tx's virtual size in vB — weight / 4, rounded up (BIP141) — as the store's integer type.
fn vsize_of(tx: &bitcoin::Transaction) -> Result<i64, Box<dyn std::error::Error>> {
    Ok(i64::try_from(tx.vsize())?)
}

/// One address whose history the engine fetched and verified against its status.
pub struct AddressHistory {
    /// The address (standard string form, as in `addresses`).
    pub address: String,
    /// Its full history, in the node's order.
    pub history: AddrHistory,
    /// The status that history hashes to (`None` = empty history).
    pub status: Option<String>,
}

/// What the store must do for one address — the correction rules (D27), decided purely.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Confirmed in the history, not stored: fetch and store (txid, height).
    pub inserts: Vec<(String, i64)>,
    /// Stored, but now confirmed at another height (a reorg): (txid, new height).
    pub moves: Vec<(String, i64)>,
    /// Stored and touching the address, but no longer confirmed in its history (reorged out,
    /// or back in the mempool): delete.
    pub deletes: Vec<String>,
    /// The history has mempool entries (height ≤ 0) — they feed the pending overlay, never the
    /// store.
    pub pending: bool,
}

/// The correction rules for one address, given its `history` from the node, the stored height
/// of each of the history's txids that is stored (`stored`), and every stored tx touching the
/// address (`touching`, by the store's one definition of "touches"). Pure, so it's unit-tested.
pub fn plan(
    history: &[(String, i64)],
    stored: &HashMap<String, i64>,
    touching: &HashMap<String, i64>,
) -> Plan {
    let mut out = Plan::default();
    let mut confirmed: HashSet<&str> = HashSet::new();
    for (txid, height) in history {
        if *height <= 0 {
            out.pending = true; // mempool: overlay only
            continue;
        }
        confirmed.insert(txid);
        match stored.get(txid) {
            None => out.inserts.push((txid.clone(), *height)),
            Some(was) if was != height => out.moves.push((txid.clone(), *height)),
            Some(_) => {}
        }
    }
    out.deletes = touching
        .keys()
        .filter(|txid| !confirmed.contains(txid.as_str()))
        .cloned()
        .collect();
    out.deletes.sort();
    out
}

/// Apply the correction rules to many addresses at once: READ (what's stored) → [`plan`] per
/// address → FETCH (every new tx, verified against its txid; every needed block time; every
/// spent output, as Pass 2 always did — pipelined) → WRITE everything, with each address's new
/// status, in ONE SQL transaction through `gate`. A tx some address in this round still sees
/// confirmed is never deleted (a node answering two addresses at slightly different tips must
/// not make us drop a live tx). Returns (did the stored txs change?, the addresses with mempool
/// entries). On any error nothing of this round is written — statuses included — so the next
/// round redoes it (D18). After the commit, still under the DB lock, `committed` is told what
/// this round saw confirmed (D31). `budget` also covers the verified history fetch made by the
/// live engine, so transactions, parents, block times and histories share one round's limits.
///
/// **`refetch`** (a rescan from scratch, D43): every confirmed tx of these histories is planned
/// as new — fetched, verified and stored again, rewriting its stored rows — so the store holds
/// every fact this version reads from a raw tx, whenever the tx was first stored. Deletes are
/// planned as always.
pub fn apply_histories(
    client: &mut ElectrumClient,
    db: &Mutex<Connection>,
    items: &[AddressHistory],
    refetch: bool,
    budget: &mut ReplyBudget,
    gate: WriteGate,
    committed: Committed,
) -> Result<(bool, Vec<String>), Box<dyn std::error::Error>> {
    // ---- READ + PLAN ----
    let mut inserts: BTreeMap<String, i64> = BTreeMap::new();
    let mut moves: BTreeMap<String, i64> = BTreeMap::new();
    let mut deletes: BTreeSet<String> = BTreeSet::new();
    let mut pending = Vec::new();
    {
        let conn = locked(db);
        // One lookup for the round's distinct txids: a payout touching many addresses has the
        // same tx in each history, and asking per address repeated it (D59). A superset is
        // exact for `plan`, which only reads its own history's ids.
        let stored = if refetch {
            HashMap::new()
        } else {
            let all: BTreeSet<&str> = items
                .iter()
                .flat_map(|i| i.history.iter().map(|(txid, _)| txid.as_str()))
                .collect();
            let all: Vec<String> = all.into_iter().map(str::to_string).collect();
            store::stored_heights(&conn, &all)?
        };
        for item in items {
            let touching = store::txs_touching(&conn, &item.address)?;
            let p = plan(&item.history, &stored, &touching);
            inserts.extend(p.inserts);
            moves.extend(p.moves);
            deletes.extend(p.deletes);
            if p.pending {
                pending.push(item.address.clone());
            }
        }
    }
    let confirmed: HashSet<&str> = items
        .iter()
        .flat_map(|i| &i.history)
        .filter(|(_, h)| *h > 0)
        .map(|(t, _)| t.as_str())
        .collect();
    deletes.retain(|t| !confirmed.contains(t.as_str()));
    // Bound the work (and memory) a server can make one round do.
    if inserts.len() > MAX_NEW_TXS {
        return Err(format!(
            "the node reported {} new transactions; the limit per round is {MAX_NEW_TXS}",
            inserts.len()
        )
        .into());
    }

    // ---- FETCH (all pipelined, before any write) ----
    let todo_ids: Vec<String> = inserts.keys().cloned().collect();
    let txs = fetch_txs(client, &todo_ids, budget)?;
    let mut heights: Vec<u32> = inserts
        .values()
        .chain(moves.values())
        .map(|h| u32::try_from(*h))
        .collect::<Result<_, _>>()?;
    heights.sort_unstable();
    heights.dedup();
    let times = if heights.is_empty() {
        Vec::new()
    } else {
        block_times_retrying(client, &heights, budget)?
    };
    let height_time: HashMap<u32, u32> = heights.into_iter().zip(times).collect();
    let time_of = |height: i64| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(*height_time
            .get(&u32::try_from(height)?)
            .ok_or("store: no block time for height")?)
    };
    let todo_txs: Vec<&bitcoin::Transaction> = todo_ids
        .iter()
        .map(|t| txs.get(t).ok_or("fetch: tx missing from batch"))
        .collect::<Result<_, _>>()?;
    let resolved = resolve_spent_outputs(client, db, &todo_txs, &txs, budget)?;

    let mut changes = store::Changes::default();
    for (txid, height) in &inserts {
        let tx = txs.get(txid).ok_or("fetch: tx missing from batch")?;
        changes.inserts.push(build_record(
            txid,
            *height,
            time_of(*height)?,
            tx,
            &resolved,
        )?);
    }
    for (txid, height) in moves {
        changes.moves.push((txid, height, time_of(height)?));
    }
    changes.deletes = deletes.into_iter().collect();
    changes.statuses = items
        .iter()
        .map(|i| (i.address.clone(), i.status.clone()))
        .collect();

    // ---- WRITE: one SQL transaction, through the engine's gate ----
    let mut conn = locked(db);
    gate()?;
    store::apply_changes(&mut conn, &changes)?;
    committed(&confirmed, changes.touches_txs());
    drop(conn);
    Ok((changes.touches_txs(), pending))
}

/// Turn a [`store::AddressConflict`] (which knows only wallet ids) into a message naming the
/// wallets as the user called them. Any other error passes through unchanged.
pub fn name_conflict(
    err: Box<dyn std::error::Error>,
    config: &Config,
) -> Box<dyn std::error::Error> {
    let Some(conflict) = err.downcast_ref::<store::AddressConflict>() else {
        return err;
    };
    let name = |id: &str| {
        config
            .wallets
            .iter()
            .find(|w| w.id().is_ok_and(|wid| wid == id))
            .map_or_else(|| id.to_string(), |w| format!("'{}'", w.name))
    };
    format!(
        "wallets {} and {} share an address — each address must belong to exactly one \
         wallet; remove one of them in Settings → Wallets",
        name(&conflict.existing),
        name(&conflict.claimed)
    )
    .into()
}

#[cfg(test)]
mod tests;
