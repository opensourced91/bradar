//! The dashboard's [`Portfolio`] (balances + UTXOs), folded from the stored graph (D17
//! store-first) — `GET /api/portfolio/stored`, the page's only portfolio source since D30.
//!
//! [`portfolio_from_stored`] is a pure fold over the UTXOs already in the encrypted history DB —
//! no network, instant. While the live engine is Live (D27) its [`Overlay`] adds real
//! confirmation counts (from the tip), each wallet's pending sats, the incoming unconfirmed
//! coins as **pending** rows and marks the stored coins a mempool tx spends as **spending**
//! (D30).

use crate::chain::live::Overlay;
use crate::storage::store::StoredUtxo;
use crate::wallet::config::Config;
use serde::Serialize;
use std::collections::HashMap;

/// One unspent output, ready to show in the UTXO table.
#[derive(Serialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct Utxo {
    /// Which wallet (0-based position in `Config::wallets`).
    pub wallet: usize,
    /// 0 = receive, 1 = change.
    pub chain: usize,
    /// Change by the one rule (D25, `classify::is_change`): on the change chain AND made by a
    /// transaction that spends coins of yours — not merely any coin on chain 1.
    pub change: bool,
    /// Address index on that chain.
    pub index: u32,
    /// The address holding the coin (empty if the stored script had no standard address).
    pub address: String,
    /// Id of the transaction that created the coin — the UTXO's "view transaction" link.
    pub txid: String,
    /// The coin's output index in that transaction.
    pub vout: u32,
    /// Value in sats.
    pub value: u64,
    /// `Some(0)` = pending (an incoming coin still in the mempool); `Some(n)` = live
    /// confirmation count; `None` = confirmed, depth unknown (the engine isn't Live).
    pub confirmations: Option<u32>,
    /// A confirmed coin that a mempool transaction is spending (D30).
    pub spending: bool,
    /// Unix time of the block that confirmed the coin (the Coins view's **age**); `None` for a
    /// pending coin (or a block without a time).
    pub time: Option<i64>,
    /// The coin's label (D34) with full inheritance — own, else its address's, else its
    /// transaction's; set by the HTTP layer from the labels ([`crate::labels::LabelIndex`]).
    pub label: Option<crate::labels::CoinLabel>,
}

/// Per-wallet summary line.
#[derive(Serialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct WalletSummary {
    /// 0-based position in `Config::wallets`.
    pub wallet: usize,
    /// The wallet's stable [`crate::wallet::config::Wallet::id`] — what `/api/transactions` filters on.
    pub id: String,
    /// The user-given wallet name.
    pub name: String,
    /// The wallet type label, from the parsed descriptor ([`crate::wallet::config::wallet_kind`]).
    pub kind: String,
    /// A multisig wallet: the Receive view asks to verify its addresses on another device.
    pub multisig: bool,
    /// Your Lightning node's wallet (D49): Settings tags it, Receive leaves it out.
    pub node: bool,
    /// Receive may hand out its addresses (D49): a wallet of yours with a receive chain — not
    /// the node's, not a change-only one.
    pub receive: bool,
    /// Confirmed balance in sats (coins being spent included, as Electrum counts it).
    pub confirmed: u64,
    /// Pending sats; negative when spending. 0 unless the engine is Live.
    pub unconfirmed: i64,
}

/// The whole portfolio — what the JSON endpoint and the page render.
#[derive(Serialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub struct Portfolio {
    /// One summary per configured wallet, in config order.
    pub wallets: Vec<WalletSummary>,
    /// Every unspent output across all wallets: stored ones, then pending ones, per wallet.
    pub utxos: Vec<Utxo>,
    /// Sum of confirmed sats across all wallets.
    pub total_confirmed: u64,
    /// Sum of pending sats (signed).
    pub total_unconfirmed: i64,
}

const OVERFLOW: &str = "portfolio: balance total overflowed — impossible amounts";

/// Confirmations of an output at `height` with the chain tip at `tip`: 0 while unconfirmed
/// (height 0), else `tip − height + 1` (saturating: a height above the tip gets 1, never an
/// underflow).
fn confirmations(tip: u32, height: u32) -> u32 {
    if height == 0 {
        0
    } else {
        tip.saturating_sub(height) + 1
    }
}

/// Fold the stored unspent outputs into a [`Portfolio`] — no network, no Tor (D17 store-first).
///
/// The store holds only confirmed transactions (D18). Without an `overlay` every UTXO is
/// confirmed with an unknown depth (`confirmations: None`) and all pending amounts are 0. With
/// the live engine's overlay (only while it is Live) each stored UTXO gets its real count from
/// the tip and its `spending` mark, each wallet its pending sats, and each incoming mempool coin
/// a row of its own (`confirmations: Some(0)`). Each coin carries its wallet's stable id (D21);
/// its display position is looked up in the **current** config here, so renaming or
/// reordering wallets never misattributes a coin; an id the config doesn't know is skipped.
pub fn portfolio_from_stored(
    config: &Config,
    s_utxos: &[StoredUtxo],
    overlay: Option<&Overlay>,
) -> Result<Portfolio, Box<dyn std::error::Error>> {
    let ids = config.wallet_ids()?;
    let position: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let mut by_wallet: Vec<Vec<Utxo>> = config.wallets.iter().map(|_| Vec::new()).collect();

    for s in s_utxos {
        // `addresses` only ever holds configured wallets (D21), so this always finds one; an
        // id it can't place is skipped rather than shown under the wrong wallet.
        let Some(&wallet) = position.get(s.wallet_id.as_str()) else {
            continue;
        };
        let address = s.address.clone().unwrap_or_default();
        let vout = u32::try_from(s.vout)?;
        let (confirmations, spending) = match overlay {
            Some(o) => (
                Some(confirmations(o.tip, u32::try_from(s.height)?)),
                o.pending.is_spending(&address, &s.txid, vout),
            ),
            None => (None, false),
        };
        let chain = u32::try_from(s.chain)?;
        by_wallet[wallet].push(Utxo {
            wallet,
            chain: usize::try_from(chain)?,
            change: crate::wallet::classify::is_change(Some(chain), s.made_by_your_spend),
            index: u32::try_from(s.addr_index)?,
            address,
            txid: s.txid.clone(),
            vout,
            value: u64::try_from(s.value)?,
            confirmations,
            spending,
            time: s.time,
            label: None,
        });
    }
    for p in overlay.iter().flat_map(|o| &o.pending.utxos) {
        let Some(&wallet) = position.get(p.wallet_id.as_str()) else {
            continue;
        };
        by_wallet[wallet].push(Utxo {
            wallet,
            chain: usize::try_from(p.chain)?,
            change: p.change,
            index: p.index,
            address: p.address.clone(),
            txid: p.txid.clone(),
            vout: p.vout,
            value: p.value,
            confirmations: Some(0),
            spending: false,
            time: None,
            label: None,
        });
    }

    let mut wallets = Vec::with_capacity(config.wallets.len());
    let mut total_confirmed = 0u64;
    let mut total_unconfirmed = 0i64;
    for (wallet_i, ((wallet, id), utxos)) in
        config.wallets.iter().zip(ids).zip(&by_wallet).enumerate()
    {
        let mut confirmed = 0u64;
        // Pending rows are not confirmed sats: their value is in `unconfirmed` (Electrum).
        for u in utxos.iter().filter(|u| u.confirmations != Some(0)) {
            confirmed = confirmed.checked_add(u.value).ok_or(OVERFLOW)?;
        }
        total_confirmed = total_confirmed.checked_add(confirmed).ok_or(OVERFLOW)?;
        let unconfirmed = overlay
            .and_then(|o| o.pending.amounts.get(&id).copied())
            .unwrap_or(0);
        total_unconfirmed = total_unconfirmed.checked_add(unconfirmed).ok_or(OVERFLOW)?;
        let kind = wallet.kind()?;
        let receive = !wallet.is_node() && wallet.receive_chain()?.is_some();
        wallets.push(WalletSummary {
            wallet: wallet_i,
            id,
            name: wallet.name.clone(),
            kind: kind.label,
            multisig: kind.multisig,
            node: wallet.is_node(),
            receive,
            confirmed,
            unconfirmed,
        });
    }
    Ok(Portfolio {
        wallets,
        utxos: by_wallet.into_iter().flatten().collect(),
        total_confirmed,
        total_unconfirmed,
    })
}

#[cfg(test)]
mod tests;
