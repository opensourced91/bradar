//! The `labels` table (schema v8, D34): reading, writing, importing, exporting and forgetting
//! labels — the SQL side of [`crate::labels`].
//!
//! **Only what is yours.** A label is kept only for something provably tied to a configured
//! wallet ([`Ownership::tie`]): a transaction the store holds (or the node reports pending), a
//! coin or input of one of your addresses, one of your addresses — used, or within the gap
//! window the app watches — or one of your wallets' extended keys. Everything else in an import
//! is ignored and counted; the page can't label anything else. An import is checked twice: at
//! its preview, and again inside the transaction that writes it ([`import`]).
//!
//! **Every write is one SQL transaction** ([`save`], [`import`]), so a failure leaves the labels
//! as they were. Forgetting a wallet removes its labels in the same transaction as its history
//! ([`LabelPurge`], called from `store::forget_wallets`).
//!
//! **Labels never leave the device except in an export you ask for.** Nothing here talks to the
//! network; the live engine never reads this table.

use crate::labels::bip329::{self, ExportRecord, Record};
use crate::labels::{LabelIndex, LabelType};
use crate::storage::store;
use crate::wallet::config::Config;
use crate::wallet::derivation::descriptor_address;
use crate::wallet::pending_tx::PendingTx;
use crate::wallet::receive;
use crate::wallet::transactions;
use bitcoin::secp256k1::Secp256k1;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use zeroize::Zeroizing;

/// One row of `labels`.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredLabel {
    /// The type.
    pub kind: LabelType,
    /// The canonical reference.
    pub reference: String,
    /// The label; `None` for a record that only carries `spendable`.
    pub label: Option<String>,
    /// BIP329 `origin`, as imported.
    pub origin: Option<String>,
    /// Outputs: `spendable`, as imported.
    pub spendable: Option<bool>,
    /// `addr`: the owning wallet, when known.
    pub wallet_id: Option<String>,
}

/// A stored `type` back to its [`LabelType`]; anything else is a corrupt row.
fn kind_of(text: &str) -> rusqlite::Result<LabelType> {
    LabelType::parse(text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("unknown label type {text:?}").into(),
        )
    })
}

/// Read one `labels` row (columns in [`LABEL_COLUMNS`] order).
fn row(r: &rusqlite::Row) -> rusqlite::Result<StoredLabel> {
    Ok(StoredLabel {
        kind: kind_of(&r.get::<_, String>(0)?)?,
        reference: r.get(1)?,
        label: r.get(2)?,
        origin: r.get(3)?,
        spendable: r.get(4)?,
        wallet_id: r.get(5)?,
    })
}

const LABEL_COLUMNS: &str = "type, ref, label, origin, spendable, wallet_id";

/// The label stored for (`kind`, `reference`), if any.
pub fn get(
    conn: &Connection,
    kind: LabelType,
    reference: &str,
) -> Result<Option<StoredLabel>, Box<dyn Error>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {LABEL_COLUMNS} FROM labels WHERE type = ?1 AND ref = ?2"
        ))?
        .query_row(params![kind.as_str(), reference], row)
        .optional()?)
}

/// Every stored row, by type then reference (the export's order).
pub fn all(conn: &Connection) -> Result<Vec<StoredLabel>, Box<dyn Error>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {LABEL_COLUMNS} FROM labels ORDER BY type, ref"
    ))?;
    let rows = stmt.query_map([], row)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The shown labels (`tx`, `addr`, `output` with a label) — what inheritance and search read.
pub fn index(conn: &Connection) -> Result<LabelIndex, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(
        "SELECT type, ref, label FROM labels
          WHERE label IS NOT NULL AND type IN ('tx', 'addr', 'output')",
    )?;
    let mut ix = LabelIndex::default();
    let rows = stmt.query_map([], |r| {
        Ok((kind_of(&r.get::<_, String>(0)?)?, r.get(1)?, r.get(2)?))
    })?;
    for item in rows {
        let (kind, reference, label) = item?;
        ix.insert(kind, reference, label);
    }
    Ok(ix)
}

/// How many labels this device holds — Settings → Data's labels line.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct Counts {
    /// Every row with a label.
    pub total: usize,
    /// `tx` labels.
    pub transactions: usize,
    /// `output` labels (coins).
    pub coins: usize,
    /// `addr` labels.
    pub addresses: usize,
}

/// Count the stored labels (rows with a label) per shown type.
pub fn counts(conn: &Connection) -> Result<Counts, Box<dyn Error>> {
    let mut stmt =
        conn.prepare("SELECT type, COUNT(*) FROM labels WHERE label IS NOT NULL GROUP BY type")?;
    let mut c = Counts::default();
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    for item in rows {
        let (kind, n) = item?;
        let n = usize::try_from(n)?;
        c.total += n;
        match kind.as_str() {
            "tx" => c.transactions = n,
            "output" => c.coins = n,
            "addr" => c.addresses = n,
            _ => {}
        }
    }
    Ok(c)
}

/// Set (or, with an empty `label`, remove) the label of (`kind`, `reference`) — a save from the
/// page, in one SQL transaction. `label` must already be [`crate::labels::sanitize`]d. A row that
/// is left with neither a label nor `spendable` is deleted (an `origin` alone means nothing).
/// `wallet_id` is recorded for an `addr` label (the owning wallet), never cleared.
pub fn save(
    conn: &mut Connection,
    kind: LabelType,
    reference: &str,
    label: &str,
    wallet_id: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?;
    if label.is_empty() {
        sql.execute(
            "UPDATE labels SET label = NULL WHERE type = ?1 AND ref = ?2",
            params![kind.as_str(), reference],
        )?;
        sql.execute(
            "DELETE FROM labels WHERE type = ?1 AND ref = ?2 \
             AND label IS NULL AND spendable IS NULL",
            params![kind.as_str(), reference],
        )?;
    } else {
        upsert(&sql, kind, reference, Some(label), None, None, wallet_id)?;
    }
    sql.commit()?;
    Ok(())
}

/// Insert or update one row: each given field replaces the stored one; a `None` keeps it.
fn upsert(
    sql: &Connection,
    kind: LabelType,
    reference: &str,
    label: Option<&str>,
    origin: Option<&str>,
    spendable: Option<bool>,
    wallet_id: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    sql.prepare_cached(
        "INSERT INTO labels (type, ref, label, origin, spendable, wallet_id)
              VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (type, ref) DO UPDATE SET
              label     = COALESCE(excluded.label, labels.label),
              origin    = COALESCE(excluded.origin, labels.origin),
              spendable = COALESCE(excluded.spendable, labels.spendable),
              wallet_id = COALESCE(excluded.wallet_id, labels.wallet_id)",
    )?
    .execute(params![
        kind.as_str(),
        reference,
        label,
        origin,
        spendable,
        wallet_id
    ])?;
    Ok(())
}

/// What a confirmed import came to: the records written, and those dropped because they were
/// no longer tied to a configured wallet when the import was confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ImportOutcome {
    /// Records written.
    pub imported: usize,
    /// Records the preview accepted that are no longer yours (a wallet was removed meanwhile,
    /// a pending tx left the mempool…): skipped, never written.
    pub dropped: usize,
}

/// Write a confirmed import — every record still yours, or none (one SQL transaction). A record
/// without a label leaves an existing label as it is (BIP329); its `spendable`/`origin` still
/// apply to an item with a stored row. An origin-only record for an item with no stored row is
/// skipped: an `origin` alone never creates a row.
///
/// **Ownership is checked again here**, against the DB and `config` as they are now and inside
/// the same transaction as the writes ([`Ownership::tie`]): the preview's check is minutes old,
/// and a wallet removed in between must not get its labels back (they would never be purged —
/// the purge ran already). An `addr` record is written with the owning wallet found now.
pub fn import(
    conn: &mut Connection,
    config: &Config,
    pending: &[PendingTx],
    records: &[Record],
) -> Result<ImportOutcome, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let derive = records.iter().any(|r| r.kind == LabelType::Addr);
    // Built on the transaction (a `&Transaction` derefs to `&Connection`): it sees exactly
    // what the writes below will be checked against.
    let owned = Ownership::new(&sql, config, pending, derive)?;
    let mut outcome = ImportOutcome {
        imported: 0,
        dropped: 0,
    };
    for r in records {
        let Some(wallet_id) = owned.tie(&sql, r.kind, &r.reference)? else {
            outcome.dropped += 1;
            continue;
        };
        if r.label.is_none() && r.spendable.is_none() && get(&sql, r.kind, &r.reference)?.is_none()
        {
            continue; // origin alone: nothing stored to update
        }
        upsert(
            &sql,
            r.kind,
            &r.reference,
            r.label.as_deref(),
            r.origin.as_deref(),
            r.spendable,
            wallet_id.as_deref(),
        )?;
        outcome.imported += 1;
    }
    sql.commit()?;
    Ok(outcome)
}

/// The stored txids a label search `folded` ([`crate::labels::fold`]) matches: those whose own
/// label matches, those that created a coin whose label matches, and those paying an address
/// whose label matches — the candidates [`LabelIndex::tx_matches`] would accept, found from the
/// labels (at most one lookup per matching label) instead of by reading every transaction.
pub fn matching_txids(
    conn: &Connection,
    ix: &LabelIndex,
    folded: &str,
) -> Result<HashSet<String>, Box<dyn Error>> {
    use crate::labels::matches;
    let mut found: HashSet<String> = ix
        .tx
        .iter()
        .filter(|(_, l)| matches(l, folded))
        .map(|(txid, _)| txid.clone())
        .collect();
    for (outpoint, _) in ix.output.iter().filter(|(_, l)| matches(l, folded)) {
        if let Some((txid, _)) = outpoint.split_once(':') {
            found.insert(txid.to_string());
        }
    }
    let mut paying = conn.prepare_cached("SELECT DISTINCT txid FROM outputs WHERE address = ?1")?;
    for (address, _) in ix.addr.iter().filter(|(_, l)| matches(l, folded)) {
        for txid in paying.query_map([address], |r| r.get::<_, String>(0))? {
            found.insert(txid?);
        }
    }
    Ok(found)
}

// ---------- forgetting a wallet ----------

/// The label side of forgetting wallets (`store::forget_wallets`), in two steps around the
/// deletion of the history, inside the same SQL transaction:
/// 1. [`LabelPurge::before_addresses_go`] (per wallet, while its `addresses` rows still say what
///    was its): delete the labels of its coins, of the inputs spending them and of its
///    addresses; remember every stored tx it touched;
/// 2. [`LabelPurge::after_txs_go`] (after the txs no remaining wallet touches are deleted):
///    delete the labels of those of the remembered txs that are gone, with any coin/input label
///    of them, and every `xpub` label for a key no remaining wallet has.
///
/// A tx shared with a remaining wallet keeps its label. A label of a pending tx the store
/// doesn't hold yet is not touched (no wallet removal can prove it isn't yours).
#[derive(Default)]
pub struct LabelPurge {
    touched: HashSet<String>,
    deleted: usize,
}

/// SQL condition matching one stored transaction's own label (`ref` = its txid) and its
/// coin and input labels (`ref` = `txid:vout`). The byte range from `txid:` (included) to
/// `txid;` (excluded) is exactly that prefix (the byte after `:`), so SQLite searches the
/// `(type, ref)` primary key instead of reading every label of both types per removed tx.
const TX_AND_OUTPOINT_LABELS: &str = "(type = 'tx' AND ref = ?1) \
    OR (type IN ('output', 'input') AND ref >= ?1 || ':' AND ref < ?1 || ';')";

impl LabelPurge {
    /// Step 1 for `wallet_id`.
    pub fn before_addresses_go(
        &mut self,
        sql: &Connection,
        wallet_id: &str,
    ) -> Result<(), Box<dyn Error>> {
        self.deleted += sql.execute(
            "DELETE FROM labels WHERE type = 'output' AND ref IN (
                SELECT o.txid || ':' || o.vout FROM outputs o
                  JOIN addresses a ON a.address = o.address WHERE a.wallet_id = ?1)",
            [wallet_id],
        )?;
        self.deleted += sql.execute(
            "DELETE FROM labels WHERE type = 'input' AND ref IN (
                SELECT i.txid || ':' || i.vin FROM inputs i
                  LEFT JOIN outputs p ON p.txid = i.prev_txid AND p.vout = i.prev_vout
                  JOIN addresses a ON a.address = COALESCE(i.address, p.address)
                 WHERE a.wallet_id = ?1)",
            [wallet_id],
        )?;
        self.deleted += sql.execute(
            "DELETE FROM labels WHERE type = 'addr' AND (wallet_id = ?1 OR ref IN (
                SELECT address FROM addresses WHERE wallet_id = ?1))",
            [wallet_id],
        )?;
        let mut stmt = sql.prepare(&store::touched_txids("a.wallet_id = ?1"))?;
        for txid in stmt.query_map([wallet_id], |r| r.get::<_, String>(0))? {
            self.touched.insert(txid?);
        }
        Ok(())
    }

    /// Step 2; returns how many labels the whole purge deleted.
    pub fn after_txs_go(
        self,
        sql: &Connection,
        keep_xpubs: &HashSet<String>,
    ) -> Result<usize, Box<dyn Error>> {
        let mut deleted = self.deleted;
        let mut stored = sql.prepare_cached("SELECT 1 FROM txs WHERE txid = ?1")?;
        let delete = format!("DELETE FROM labels WHERE {TX_AND_OUTPOINT_LABELS}");
        let mut delete_labels = sql.prepare_cached(&delete)?;
        for txid in &self.touched {
            if stored.exists([txid])? {
                continue;
            }
            deleted += delete_labels.execute([txid])?;
        }
        let xpub_refs: Vec<String> = sql
            .prepare("SELECT ref FROM labels WHERE type = 'xpub'")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for xpub in xpub_refs.iter().filter(|x| !keep_xpubs.contains(*x)) {
            deleted += sql.execute(
                "DELETE FROM labels WHERE type = 'xpub' AND ref = ?1",
                [xpub],
            )?;
        }
        Ok(deleted)
    }
}

/// The extended keys of every wallet in `config` — what a forget keeps `xpub` labels for.
pub fn config_xpubs(config: &Config) -> HashSet<String> {
    config
        .wallets
        .iter()
        .filter_map(|w| w.parsed().ok())
        .flat_map(|d| bip329::xpubs(&d))
        .collect()
}

// ---------- what is yours ----------

/// Where one of your addresses sits: (wallet id, chain, index).
type Slot = (String, u32, u32);

/// Everything a label may be tied to, for one request: your addresses — recorded as used, plus
/// (optionally) every address derived up to the gap window the app watches, so an address shown
/// on Receive but not used yet counts — your wallets' extended keys, and what the node reports
/// pending.
pub struct Ownership {
    addresses: HashMap<String, Slot>,
    xpubs: HashMap<String, String>,
    pending_txids: HashSet<String>,
    pending_outputs: HashSet<String>,
}

impl Ownership {
    /// Build it from the store, `config` and the pending txs (`pending`, empty when not Live).
    /// `derive` = also count every address up to the gap window (needed for `addr` records). The
    /// used ones are read from `addresses`; only the others are derived (D47) — the unused
    /// indexes below the last used one (Receive may hand one out) and the gap window after it —
    /// about `gap_limit` derivations per chain, not one per address ever used. Skipped when only
    /// other types are checked.
    pub fn new(
        conn: &Connection,
        config: &Config,
        pending: &[PendingTx],
        derive: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let mut addresses: HashMap<String, Slot> = HashMap::new();
        let mut stmt =
            conn.prepare("SELECT address, wallet_id, chain, addr_index FROM addresses")?;
        for item in stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))? {
            let (address, slot) = item?;
            addresses.insert(address, slot);
        }
        let mut xpubs = HashMap::new();
        let secp = Secp256k1::new();
        for wallet in &config.wallets {
            let (Ok(id), Ok(parsed)) = (wallet.id(), wallet.parsed()) else {
                continue;
            };
            for x in bip329::xpubs(&parsed) {
                xpubs.entry(x).or_insert_with(|| id.clone());
            }
            if !derive {
                continue;
            }
            for (chain, single) in &wallet.chains()? {
                let chain = *chain;
                let used = store::used_indices(conn, &id, chain)?; // ascending
                let max = receive::max_index(used.last().copied(), config.gap_limit);
                // A used index's address is in `addresses` already (read above).
                for index in (0..=max).filter(|i| used.binary_search(i).is_err()) {
                    let address = descriptor_address(single, &secp, index)?.to_string();
                    addresses
                        .entry(address)
                        .or_insert_with(|| (id.clone(), chain, index));
                }
            }
        }
        let mut pending_txids = HashSet::new();
        let mut pending_outputs = HashSet::new();
        for p in pending {
            pending_txids.insert(p.txid.clone());
            for o in p.outputs.iter().filter(|o| o.owner.is_some()) {
                pending_outputs.insert(crate::labels::outpoint_ref(&p.txid, o.vout));
            }
        }
        Ok(Ownership {
            addresses,
            xpubs,
            pending_txids,
            pending_outputs,
        })
    }

    /// The slot of one of your addresses, if it is one.
    pub fn address(&self, address: &str) -> Option<&Slot> {
        self.addresses.get(address)
    }

    /// Is (`kind`, `reference`) — canonical — yours? `Ok(None)` = not provably yours (or a type
    /// that can't be checked: `pubkey`, `spscan`). `Ok(Some(wallet))` = yours; `wallet` is the
    /// owning wallet for an `addr` (recorded with the label), else `None`.
    pub fn tie(
        &self,
        conn: &Connection,
        kind: LabelType,
        reference: &str,
    ) -> Result<Option<Option<String>>, Box<dyn Error>> {
        Ok(match kind {
            LabelType::Tx => {
                let stored = conn
                    .prepare_cached("SELECT 1 FROM txs WHERE txid = ?1")?
                    .exists([reference])?;
                (stored || self.pending_txids.contains(reference)).then_some(None)
            }
            LabelType::Output => {
                let (txid, vout) = split_outpoint(reference)?;
                let owned = conn
                    .prepare_cached(
                        "SELECT 1 FROM outputs o JOIN addresses a ON a.address = o.address
                          WHERE o.txid = ?1 AND o.vout = ?2",
                    )?
                    .exists(params![txid, vout])?;
                (owned || self.pending_outputs.contains(reference)).then_some(None)
            }
            LabelType::Input => {
                let (txid, vin) = split_outpoint(reference)?;
                conn.prepare_cached(
                    "SELECT 1 FROM inputs i
                       LEFT JOIN outputs p ON p.txid = i.prev_txid AND p.vout = i.prev_vout
                       JOIN addresses a ON a.address = COALESCE(i.address, p.address)
                      WHERE i.txid = ?1 AND i.vin = ?2",
                )?
                .exists(params![txid, vin])?
                .then_some(None)
            }
            LabelType::Addr => self
                .addresses
                .get(reference)
                .map(|(wallet, _, _)| Some(wallet.clone())),
            LabelType::Xpub => self.xpubs.contains_key(reference).then_some(None),
            LabelType::Pubkey | LabelType::Spscan => None,
        })
    }
}

/// `txid:index` (canonical) → its parts.
fn split_outpoint(reference: &str) -> Result<(&str, u32), Box<dyn Error>> {
    let (txid, index) = reference
        .split_once(':')
        .ok_or("label: malformed outpoint reference")?;
    Ok((txid, index.parse()?))
}

// ---------- export ----------

/// A tx's or an address activity's height for BIP329: only once it has at least 6
/// confirmations, which needs the tip (known only while the app is live).
fn settled_height(height: u32, tip: Option<u32>) -> Option<u32> {
    tip.filter(|&t| height > 0 && t >= height.saturating_add(5))
        .map(|_| height)
}

/// Every stored label as BIP329 JSON Lines, with the optional fields this app knows (module
/// docs of [`crate::labels::bip329`]); `tip` = the chain tip when live (for `height` and an
/// address's `heights`). Built in a buffer scrubbed on drop: it is your whole labelled history.
pub fn export(
    conn: &Connection,
    config: &Config,
    tip: Option<u32>,
) -> Result<Zeroizing<Vec<u8>>, Box<dyn Error>> {
    let order = config.wallet_ids()?;
    let mut origins: HashMap<String, String> = HashMap::new();
    for wallet in &config.wallets {
        if let (Ok(id), Ok(parsed)) = (wallet.id(), wallet.parsed()) {
            origins.insert(id, bip329::abbreviated_origin(&parsed));
        }
    }
    let mut steps: HashMap<String, HashMap<u32, String>> = HashMap::new();
    for wallet in &config.wallets {
        let Ok(id) = wallet.id() else {
            continue;
        };
        for (chain, single) in wallet.chains()? {
            if let Some(path) = bip329::child_path(&single) {
                steps.entry(id.clone()).or_default().insert(chain, path);
            }
        }
    }
    let keypath = |wallet: &str, chain: u32, index: u32| {
        let step = steps.get(wallet)?.get(&chain)?;
        Some(format!("{step}/{index}"))
    };
    let rows = all(conn)?;
    let needs_derivation = rows.iter().any(|r| r.kind == LabelType::Addr);
    let owned = Ownership::new(conn, config, &[], needs_derivation)?;
    let origin_of = |wallet: &str| origins.get(wallet).map(String::as_str);
    let mut out = Zeroizing::new(Vec::new());
    for r in &rows {
        let mut rec = ExportRecord {
            kind: r.kind.as_str(),
            reference: &r.reference,
            label: r.label.as_deref(),
            origin: r.origin.as_deref(),
            spendable: r.spendable,
            ..Default::default()
        };
        let mut wallet: Option<String> = None;
        match r.kind {
            LabelType::Tx => {
                if let Some(f) = transactions::facts(conn, &order, &r.reference)? {
                    rec.height = settled_height(f.height, tip);
                    rec.time = f.time.map(bip329::iso_time);
                    rec.fee = f.fee;
                    rec.value = Some(f.net);
                    if let [only] = f.wallets.as_slice() {
                        wallet = Some(only.clone());
                    }
                }
            }
            LabelType::Addr => {
                if let Some((w, chain, index)) = owned.address(&r.reference) {
                    rec.keypath = keypath(w, *chain, *index);
                    wallet = Some(w.clone());
                }
                let mut stmt = conn.prepare_cached(&format!(
                    "SELECT DISTINCT height FROM txs WHERE height > 0 AND txid IN ({})
                      ORDER BY height",
                    store::touched_txids("a.address = ?1")
                ))?;
                let heights = stmt
                    .query_map([&r.reference], |row| row.get::<_, u32>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                rec.heights = tip.map(|_| {
                    heights
                        .into_iter()
                        .filter(|&h| settled_height(h, tip).is_some())
                        .collect()
                });
            }
            LabelType::Output | LabelType::Input => {
                let (txid, index) = split_outpoint(&r.reference)?;
                let sql = if r.kind == LabelType::Output {
                    "SELECT o.value, o.address, t.height, t.block_time FROM outputs o
                       JOIN txs t ON t.txid = o.txid WHERE o.txid = ?1 AND o.vout = ?2"
                } else {
                    "SELECT COALESCE(i.value, p.value), COALESCE(i.address, p.address),
                            t.height, t.block_time
                       FROM inputs i JOIN txs t ON t.txid = i.txid
                       LEFT JOIN outputs p ON p.txid = i.prev_txid AND p.vout = i.prev_vout
                      WHERE i.txid = ?1 AND i.vin = ?2"
                };
                let found = conn
                    .prepare_cached(sql)?
                    .query_row(params![txid, index], |row| {
                        Ok((
                            row.get::<_, Option<i64>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<i64>>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                        ))
                    })
                    .optional()?;
                if let Some((value, address, height, time)) = found {
                    rec.value = value;
                    let height = u32::try_from(height.unwrap_or(0)).unwrap_or(0);
                    rec.height = settled_height(height, tip);
                    rec.time = time.map(bip329::iso_time);
                    if let Some((w, chain, index)) =
                        address.as_deref().and_then(|a| owned.address(a))
                    {
                        rec.keypath = keypath(w, *chain, *index);
                        wallet = Some(w.clone());
                    }
                }
            }
            LabelType::Xpub => {
                wallet = owned.xpubs.get(&r.reference).cloned();
            }
            LabelType::Pubkey | LabelType::Spscan => {}
        }
        if rec.origin.is_none() {
            rec.origin = wallet.as_deref().and_then(origin_of);
        }
        out.extend_from_slice(bip329::to_line(&rec)?.as_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
