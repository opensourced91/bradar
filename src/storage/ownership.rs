//! Keeping the history DB's ownership in step with the config (D21).
//!
//! The DB knows a wallet only by its stable id ([`crate::wallet::config::Wallet::id`]); the config decides
//! which wallets exist. This module bridges the two:
//! - [`forgotten_ids`] — which wallets a config edit removes (editing a descriptor = remove + add);
//! - [`reconcile`] — run whenever the DB is opened with a config (unlock, setup): forgets the
//!   recorded wallets the config no longer has **and the pending removal mark names** (a
//!   confirmed removal whose purge was interrupted, D21/D44) — gives single-path wallets the
//!   chain the config says ([`align_chains`], D49) — and drops next-spend results left without
//!   their spend. An unlisted wallet no mark explains is refused before this runs, by
//!   [`crate::storage::access::check_listed`].

use crate::storage::store;
use crate::wallet::config::Config;
use rusqlite::Connection;
use std::collections::HashSet;
use std::error::Error;

/// Ids of the wallets in `old` that are not in `new` — the ones saving `new` forgets. A wallet
/// whose descriptor doesn't parse has no id and so nothing recorded to forget; it is skipped
/// rather than blocking the edit that fixes it.
pub fn forgotten_ids(old: &Config, new: &Config) -> Result<Vec<String>, Box<dyn Error>> {
    let keep: HashSet<String> = new.wallet_ids()?.into_iter().collect();
    Ok(old
        .wallets
        .iter()
        .filter_map(|w| w.id().ok())
        .filter(|id| !keep.contains(id))
        .collect())
}

/// Bring the DB's ownership in line with `config`, locally (no network): forget every recorded
/// wallet id the config no longer has **and** the pending-removal mark names ([`store::pending_forget`]),
/// with its history and labels ([`store::forget_wallets`]); align the chains ([`align_chains`]);
/// and drop every next-spend result left without its spend ([`store::purge_next_spends`], D53).
/// A recorded wallet the config lacks but the mark does not name is left alone (the unlock
/// refuses it before this runs, [`crate::storage::access::check_listed`]).
pub fn reconcile(conn: &mut Connection, config: &Config) -> Result<(), Box<dyn Error>> {
    let keep: HashSet<String> = config.wallet_ids()?.into_iter().collect();
    let pending = store::pending_forget(conn)?;
    let stale: Vec<String> = store::recorded_wallet_ids(conn)?
        .into_iter()
        .filter(|id| !keep.contains(id) && pending.contains(id))
        .collect();
    if !stale.is_empty() {
        store::forget_wallets(conn, &stale, &crate::labels::store::config_xpubs(config))?;
        eprintln!("history: forgot {} removed wallet(s)", stale.len());
    }
    align_chains(conn, config)?;
    // D53: a next-spend result whose spend is gone (written just as a reorg removed it).
    let orphans = store::purge_next_spends(conn)?;
    if orphans > 0 {
        eprintln!("history: {orphans} next-spend result(s) without their spend removed");
    }
    Ok(())
}

/// Make the stored chain of every single-path wallet's addresses the one [`Wallet::chains`]
/// gives it (D49), in one SQL transaction ([`store::set_chains`]): a change wallet recorded as
/// chain 0 before its marker was set becomes chain 1, so its coins are change. Run by a config
/// save right after the vault write, and at every unlock ([`reconcile`]) to finish one that
/// failed. Returns how many address rows changed (0 once aligned).
///
/// [`Wallet::chains`]: crate::wallet::config::Wallet::chains
pub fn align_chains(conn: &mut Connection, config: &Config) -> Result<usize, Box<dyn Error>> {
    let mut single = Vec::new();
    for wallet in &config.wallets {
        if let [(chain, _)] = wallet.chains()?.as_slice() {
            single.push((wallet.id()?, *chain));
        }
    }
    let changed = store::set_chains(conn, &single)?;
    if changed > 0 {
        eprintln!("history: {changed} address(es) given the chain their wallet now says");
    }
    Ok(changed)
}

#[cfg(test)]
mod tests;
