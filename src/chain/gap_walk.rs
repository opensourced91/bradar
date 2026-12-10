//! The gap-limit walk — ONE definition of "which addresses of a chain are used", shared by every
//! caller (D24).
//!
//! A wallet hands out addresses in order (index 0, 1, 2, …), so its used addresses are found by
//! walking a chain until `gap_limit` **consecutive** addresses are unused. What "used" means
//! depends on who asks; the walk takes it as a pluggable, **batched** probe:
//!
//! | Caller | Probe (one call per window of addresses) | Payload |
//! |---|---|---|
//! | live engine catch-up (`live.rs`, D27) | `ElectrumClient::subscribe_scripthashes` — status + subscription in one call | `()` (the statuses are kept by the probe itself) |
//!
//! Batching never changes the result: the gap counter carries across windows, and addresses a
//! window probed past the end of the gap are ignored, exactly as a one-at-a-time walk would
//! never have reached them. Pure and local itself — any I/O lives in the probe.

use crate::wallet::derivation::{MAX_ADDRESS_INDEX, advance_index};
use std::error::Error;

/// What a probe learned about one address.
#[derive(Debug, PartialEq)]
pub enum AddressUse<T> {
    /// Never used: it counts toward the gap.
    Unused,
    /// Used; carries whatever the probe found out on the way (a history, a status hash, …) so
    /// the caller needn't ask again.
    Used(T),
}

/// One used address the walk found.
#[derive(Debug, PartialEq)]
pub struct Found<A, T> {
    /// Its derivation index on the chain.
    pub index: u32,
    /// The address, as `derive` produced it.
    pub address: A,
    /// The probe's payload for it.
    pub payload: T,
}

/// Walk one chain: derive addresses `0, 1, 2, …` in windows of `batch`, ask `probe` about each
/// window in ONE call, and return every used address (in index order) until `gap_limit`
/// consecutive ones are unused.
///
/// - `derive(index)` builds the address at `index` (cheap and local).
/// - `probe(window)` must return exactly one [`AddressUse`] per address, **in the same order**;
///   any other count is an error (a buggy or hostile source must not shift results onto the
///   wrong addresses). It is `FnMut` so it can hold a connection or a cached statement, and the
///   payload type `T` is the caller's (the live engine's subscribe probe keeps every status it
///   sees itself, unused addresses included, so it needs no payload).
/// - Passing [`MAX_ADDRESS_INDEX`] is an **error** (via [`advance_index`]), never a silent stop
///   that could hide coins. A `gap_limit` or `batch` of 0 is an error too (no walk could end).
pub fn walk<A, T>(
    mut derive: impl FnMut(u32) -> Result<A, Box<dyn Error>>,
    mut probe: impl FnMut(&[A]) -> Result<Vec<AddressUse<T>>, Box<dyn Error>>,
    gap_limit: u32,
    batch: u32,
) -> Result<Vec<Found<A, T>>, Box<dyn Error>> {
    if gap_limit == 0 || batch == 0 {
        return Err("gap walk: gap limit and batch size must be at least 1".into());
    }
    let mut found = Vec::new();
    let (mut index, mut gap) = (0u32, 0u32);
    while gap < gap_limit {
        // The window [index, end): `batch` addresses, shortened so it stops AT the cap — the walk
        // only errors if it actually needs index MAX_ADDRESS_INDEX (then step = 1 and
        // advance_index refuses).
        let step = batch.min(MAX_ADDRESS_INDEX.saturating_sub(index)).max(1);
        let end = advance_index(index, step)?;
        let window = (index..end)
            .map(&mut derive)
            .collect::<Result<Vec<A>, _>>()?;
        let uses = probe(&window)?;
        if uses.len() != window.len() {
            return Err(format!(
                "gap walk: probe answered {} of {} addresses",
                uses.len(),
                window.len()
            )
            .into());
        }
        for ((i, address), usage) in (index..end).zip(window).zip(uses) {
            match usage {
                AddressUse::Used(payload) => {
                    gap = 0;
                    found.push(Found {
                        index: i,
                        address,
                        payload,
                    });
                }
                AddressUse::Unused => {
                    gap += 1;
                    if gap >= gap_limit {
                        break; // the rest of this window lies past the gap: never reached
                    }
                }
            }
        }
        index = end;
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
