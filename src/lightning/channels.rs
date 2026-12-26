//! Your channels' on-chain transactions (D48): which of your transactions opened, closed or
//! swept a Lightning channel — kept in `history.db` (schema v12, `ln_channel_txs`) and read by
//! Activity and a coin's history.
//!
//! ```text
//!   poll task, each round:  ListChannels / PendingChannels / ClosedChannels (already fetched)
//!       └─ [`from_node`] ─► rows (txid, role, channel point, peer, capacity) ─► [`store`] (upsert)
//!   Activity:      [`tag_of`] — the tx's own row, else "it spends a close's output that isn't yours" = a sweep
//!   coin history:  [`index`] — the channel points, and the funding txs, by txid
//! ```
//!
//! **What is a channel tx.** *Open* — the funding tx, the txid of a channel point (open,
//! opening, closing or closed channels). *Close* — the tx that spent the channel point
//! (`closing_txid` of a closing channel, `closing_tx_hash` of a closed one). *Sweep* — a tx that
//! took a close's output that isn't yours back into your wallet: the node's closed-channel list
//! names some (`resolutions[].sweep_txid`), and any stored tx spending such an output is one too
//! (found at read time, [`tag_of`]). An output of a close that is already yours — a cooperative
//! close paying your wallet — is an ordinary coin, so spending it is a payment, not a sweep.
//!
//! **One node, purged with it.** Rows are keyed by the node's pubkey, like `ln_payments`;
//! `lightning::store`'s purge (another node, the node removed, a rescan from scratch,
//! reconcile at unlock) deletes them in the same transaction. Every value from the node is
//! checked before it is stored: a txid 64 hex, a channel point `txid:vout`, a peer 66 hex, a
//! capacity at most 21 M BTC — a value that isn't is simply not tagged.

use crate::lightning::history::check_pubkey;
use crate::lightning::{Channel, ClosedChannel, PendingChannels};
use crate::util;
use rusqlite::{Connection, params};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;

/// 21 million BTC in sats: no capacity can be larger.
const MAX_SATS: u64 = 21_000_000 * 100_000_000;

/// What a transaction did to a channel.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// It funded the channel.
    Open,
    /// It closed the channel (cooperatively or by force).
    Close,
    /// It took a close's output that isn't yours back into your wallet.
    Sweep,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Open => "open",
            Role::Close => "close",
            Role::Sweep => "sweep",
        }
    }

    fn parse(text: &str) -> Option<Role> {
        match text {
            "open" => Some(Role::Open),
            "close" => Some(Role::Close),
            "sweep" => Some(Role::Sweep),
            _ => None,
        }
    }
}

/// One row: `txid` did `role` to the channel at `channel_point`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChannelTx {
    pub txid: String,
    pub role: Role,
    /// The funding outpoint, `txid:vout`.
    pub channel_point: String,
    /// The peer's node key (66 hex).
    pub peer: String,
    /// Sats.
    pub capacity: u64,
    /// The channel is announced to the network (D50); `None` = not known: the node only says
    /// while the channel is open, so a channel closed before it was recorded may have been
    /// public — never read as private.
    pub public: Option<bool>,
    /// A Taproot channel (`true`) or a classic one (D50); `None` = not known.
    pub taproot: Option<bool>,
}

/// What the node says of a channel while it is open (D50): announced or not, Taproot or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Facts {
    public: Option<bool>,
    taproot: Option<bool>,
}

/// What Activity and a coin's history show of a channel tx: the role, the channel, its peer
/// (the page shows the alias when it knows one) and its capacity.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ChannelTag {
    pub role: Role,
    pub channel_point: String,
    pub peer: String,
    pub capacity: u64,
}

impl From<&ChannelTx> for ChannelTag {
    fn from(c: &ChannelTx) -> Self {
        ChannelTag {
            role: c.role,
            channel_point: c.channel_point.clone(),
            peer: c.peer.clone(),
            capacity: c.capacity,
        }
    }
}

/// `txid:vout` checked: the txid 64 hex (lowercased), the vout a `u32` without a sign or
/// leading zeros. Returns `(txid, vout)`.
pub fn check_outpoint(text: &str) -> Option<(String, u32)> {
    let (txid, vout) = text.trim().split_once(':')?;
    let txid = txid.to_ascii_lowercase();
    let digits = !vout.is_empty() && vout.bytes().all(|b| b.is_ascii_digit());
    if !util::is_txid(&txid) || !digits || (vout.len() > 1 && vout.starts_with('0')) {
        return None;
    }
    Some((txid, vout.parse().ok()?))
}

/// One checked row, or none (a value out of range: not tagged).
fn row(
    txid: &str,
    role: Role,
    channel_point: &str,
    peer: &str,
    capacity: u64,
    facts: Facts,
) -> Option<ChannelTx> {
    let txid = txid.to_ascii_lowercase();
    let (point_txid, vout) = check_outpoint(channel_point)?;
    if !util::is_txid(&txid) || capacity > MAX_SATS {
        return None;
    }
    Some(ChannelTx {
        txid,
        role,
        channel_point: format!("{point_txid}:{vout}"),
        peer: check_pubkey(peer).ok()?,
        capacity,
        public: facts.public,
        taproot: facts.taproot,
    })
}

/// The channel txs the node's channel lists name (module docs) — what one poll round already
/// fetched; a list the credential doesn't allow is `None` and adds nothing. Sorted, no repeats:
/// duplicate rows coalesce `public` and `taproot` independently, keeping known `false` values.
pub fn from_node(
    channels: Option<&[Channel]>,
    pending: Option<&PendingChannels>,
    closed: Option<&[ClosedChannel]>,
) -> Vec<ChannelTx> {
    let funding = |point: &str| check_outpoint(point).map(|(txid, _)| txid);
    let mut rows = Vec::new();
    for c in channels.unwrap_or_default() {
        let facts = Facts {
            public: Some(!c.private),
            taproot: c.taproot,
        };
        if let Some(txid) = funding(&c.channel_point) {
            rows.extend(row(
                &txid,
                Role::Open,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
    }
    for c in pending.map(|p| p.channels.as_slice()).unwrap_or_default() {
        let facts = Facts {
            public: c.private.map(|private| !private),
            taproot: c.taproot,
        };
        if let Some(txid) = funding(&c.channel_point) {
            rows.extend(row(
                &txid,
                Role::Open,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
        if let Some(close) = &c.closing_txid {
            rows.extend(row(
                close,
                Role::Close,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
    }
    // A closed channel's summary says neither Taproot nor (for LND) private: unknown — what was
    // recorded while it was open stays, `store` never overwrites a known value with NULL. Core
    // Lightning's closed-channel list does say `private`, so its publicity maps too (D62 §6).
    for c in closed.unwrap_or_default() {
        let facts = Facts {
            public: c.private.map(|private| !private),
            taproot: None,
        };
        if let Some(txid) = funding(&c.channel_point) {
            rows.extend(row(
                &txid,
                Role::Open,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
        if let Some(close) = &c.closing_txid {
            rows.extend(row(
                close,
                Role::Close,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
        for sweep in &c.sweeps {
            rows.extend(row(
                sweep,
                Role::Sweep,
                &c.channel_point,
                &c.remote_pubkey,
                c.capacity,
                facts,
            ));
        }
    }
    rows.sort();
    rows.dedup_by(|a, b| {
        if (&a.txid, a.role, &a.channel_point) != (&b.txid, b.role, &b.channel_point) {
            return false;
        }
        b.public = b.public.or(a.public);
        b.taproot = b.taproot.or(a.taproot);
        true
    });
    rows
}

/// Spread every known fact within its channel, without correlated lookups or rewriting rows whose
/// facts stay unknown. The aggregate and the update both use the v15 (node, channel point) index.
const SPREAD_FACTS_SQL: &str = "UPDATE ln_channel_txs AS t SET \
   public = COALESCE(t.public, known.public), \
   taproot = COALESCE(t.taproot, known.taproot) \
 FROM (SELECT channel_point, MAX(public) AS public, MAX(taproot) AS taproot \
       FROM ln_channel_txs WHERE node_pubkey = ?1 GROUP BY channel_point \
       HAVING public IS NOT NULL OR taproot IS NOT NULL) AS known \
 WHERE t.node_pubkey = ?1 AND t.channel_point = known.channel_point \
   AND ((t.public IS NULL AND known.public IS NOT NULL) \
     OR (t.taproot IS NULL AND known.taproot IS NOT NULL))";

/// Store the rows for the node `pubkey` (insert, or update peer and capacity), in one SQL
/// transaction. Rows the node no longer lists stay: they are history (purged with the node).
/// `public` and `taproot` (D50) are only ever *learnt*: a known value is kept when a later
/// list doesn't say (a channel that closed), and spread to every row of the same channel —
/// so its close and sweeps know what its open knew.
pub fn store(
    conn: &mut Connection,
    pubkey: &str,
    rows: &[ChannelTx],
) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?;
    {
        let mut put = sql.prepare_cached(
            "INSERT INTO ln_channel_txs (node_pubkey, txid, role, channel_point, peer_pubkey, \
               capacity, public, taproot) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT (node_pubkey, txid, role, channel_point) DO UPDATE SET \
               peer_pubkey = excluded.peer_pubkey, capacity = excluded.capacity, \
               public = COALESCE(excluded.public, public), \
               taproot = COALESCE(excluded.taproot, taproot)",
        )?;
        for r in rows {
            put.execute(params![
                pubkey,
                r.txid,
                r.role.as_str(),
                r.channel_point,
                r.peer,
                r.capacity,
                r.public,
                r.taproot
            ])?;
        }
        // Spread what any row of a channel knows to its rows that don't (a close or sweep
        // first listed after the channel closed), only where a fact is learnt.
        sql.prepare_cached(SPREAD_FACTS_SQL)?.execute([pubkey])?;
    }
    sql.commit()?;
    Ok(())
}

/// Every stored row, of the node the rows belong to (`lightning::store` keeps only one).
fn all(conn: &Connection) -> Result<Vec<ChannelTx>, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(
        "SELECT txid, role, channel_point, peer_pubkey, capacity, public, taproot \
           FROM ln_channel_txs ORDER BY txid, role, channel_point",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, u64>(4)?,
                r.get::<_, Option<bool>>(5)?,
                r.get::<_, Option<bool>>(6)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter_map(
            |(txid, role, channel_point, peer, capacity, public, taproot)| {
                Some(ChannelTx {
                    txid,
                    role: Role::parse(&role)?,
                    channel_point,
                    peer,
                    capacity,
                    public,
                    taproot,
                })
            },
        )
        .collect())
}

/// Every channel tx, ready for lookups: the rows by txid, the channel points, the closes.
/// Small (a few rows per channel), read whole once per request.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ChannelIndex {
    /// txid → its rows (open before close before sweep).
    by_txid: BTreeMap<String, Vec<ChannelTx>>,
    /// channel point (`txid:vout`) → its open row.
    points: HashMap<(String, u32), ChannelTx>,
    /// close txid → its close row.
    closes: HashMap<String, ChannelTx>,
    /// channel point (as stored) → what any of its rows knows (D50).
    facts: HashMap<String, Facts>,
}

impl ChannelIndex {
    /// Build from rows (tests build one by hand; [`index`] reads the DB).
    pub fn new(rows: Vec<ChannelTx>) -> Self {
        let mut ix = ChannelIndex::default();
        for r in rows {
            let known = ix.facts.entry(r.channel_point.clone()).or_default();
            known.public = known.public.or(r.public);
            known.taproot = known.taproot.or(r.taproot);
            if let Some(point) = check_outpoint(&r.channel_point) {
                match r.role {
                    Role::Open => {
                        ix.points.entry(point).or_insert_with(|| r.clone());
                    }
                    Role::Close => {
                        ix.closes.entry(r.txid.clone()).or_insert_with(|| r.clone());
                    }
                    Role::Sweep => {}
                }
            }
            ix.by_txid.entry(r.txid.clone()).or_default().push(r);
        }
        for rows in ix.by_txid.values_mut() {
            rows.sort();
        }
        ix
    }

    /// The channel whose funding output `(txid, vout)` is — what a close spends.
    pub fn channel_at(&self, txid: &str, vout: u32) -> Option<ChannelTag> {
        self.points
            .get(&(txid.to_string(), vout))
            .map(ChannelTag::from)
    }

    /// Is `txid` a close (its outputs come from a channel)?
    pub fn close(&self, txid: &str) -> Option<ChannelTag> {
        self.closes.get(txid).map(ChannelTag::from)
    }

    /// Does `txid` fund a channel? Its open row.
    pub fn open(&self, txid: &str) -> Option<ChannelTag> {
        self.opens(txid).next()
    }

    /// Every channel `txid` funds (a batch open funds several), in channel-point order.
    pub fn opens(&self, txid: &str) -> impl Iterator<Item = ChannelTag> + '_ {
        self.by_txid
            .get(txid)
            .into_iter()
            .flatten()
            .filter(|r| r.role == Role::Open)
            .map(ChannelTag::from)
    }

    /// Every channel point with the tx that funded it, in txid order (D50).
    pub fn fundings(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.by_txid
            .values()
            .flatten()
            .filter(|r| r.role == Role::Open)
            .map(|r| (r.txid.as_str(), r.channel_point.as_str()))
    }

    /// Is the channel at `channel_point` announced (D50)? `None` = not known (closed before it
    /// was recorded): it may have been.
    pub fn public(&self, channel_point: &str) -> Option<bool> {
        self.facts.get(channel_point).and_then(|f| f.public)
    }

    /// Is the channel at `channel_point` a Taproot channel (D50)? `None` = not known.
    pub fn taproot(&self, channel_point: &str) -> Option<bool> {
        self.facts.get(channel_point).and_then(|f| f.taproot)
    }
}

/// The stored channel txs as a [`ChannelIndex`].
pub fn index(conn: &Connection) -> Result<ChannelIndex, Box<dyn Error>> {
    Ok(ChannelIndex::new(all(conn)?))
}

/// The tag of one tx (`txid`, the spent outpoints of inputs that aren't yours): its own row,
/// else a sweep of a close — two indexed lookups, no whole-table read (Activity asks this per
/// listed row). Only a close's output that isn't yours is a sweep: a spend of a close's output
/// that is yours is an ordinary payment.
pub fn tag_of<'s>(
    conn: &Connection,
    txid: &str,
    spends: impl IntoIterator<Item = (&'s str, u32)>,
) -> Result<Option<ChannelTag>, Box<dyn Error>> {
    let mut own = conn.prepare_cached(
        "SELECT role, channel_point, peer_pubkey, capacity FROM ln_channel_txs WHERE txid = ?1",
    )?;
    let mut rows: Vec<ChannelTag> = own
        .query_map([txid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|(role, channel_point, peer, capacity)| {
            Some(ChannelTag {
                role: Role::parse(&role)?,
                channel_point,
                peer,
                capacity,
            })
        })
        .collect();
    rows.sort_by(|a, b| (a.role, &a.channel_point).cmp(&(b.role, &b.channel_point)));
    if let Some(first) = rows.into_iter().next() {
        return Ok(Some(first));
    }
    let mut close = conn.prepare_cached(
        "SELECT channel_point, peer_pubkey, capacity FROM ln_channel_txs \
         WHERE txid = ?1 AND role = 'close' ORDER BY channel_point LIMIT 1",
    )?;
    for (prev, _) in spends {
        if !util::is_txid(prev) {
            continue; // a coinbase input
        }
        let found = close
            .query_map([prev], |r| {
                Ok(ChannelTag {
                    role: Role::Sweep,
                    channel_point: r.get(0)?,
                    peer: r.get(1)?,
                    capacity: r.get(2)?,
                })
            })?
            .next()
            .transpose()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
