//! The Receive view (D32): `GET /api/receive` (which address to hand out) and
//! `GET /api/receive/qr` (that address as an SVG QR code).
//!
//! **Which wallets.** Not your Lightning node's (D49: the node only sees payments to addresses
//! it derived itself — [`NODE_WALLET`]), and not a wallet that is only a change chain
//! ([`CHANGE_ONLY`]). The receive chain is the wallet's chain 0
//! ([`crate::wallet::config::Wallet::receive_chain`]).
//!
//! **Which address.** The lowest *unused* address on the wallet's receive chain (chain 0):
//! not recorded in the store's `addresses` table (every address ever used, D21) and not paid by
//! anything the live engine sees in the mempool. With `index=n`, the first unused one at or
//! after `n` — the "Next address" button. The server keeps no state for that: the page passes
//! the index it shows, plus one (**stateless next-address**).
//!
//! **Never past the gap limit.** The app (and any wallet restoring from the same descriptor)
//! finds a payment only on addresses within `gap_limit` of the last used receive address. So
//! the highest index handed out is `last used + gap_limit` (or `gap_limit − 1` when nothing is
//! used yet) — exactly the window the live engine watches. Past it, the request is refused
//! ([`Pick::AtLimit`], HTTP 409) instead of handing out an address a sync would not find.
//!
//! **The QR code** encodes the uppercase BIP21 URI `BITCOIN:<ADDRESS>` for a bech32/bech32m
//! address: QR's *alphanumeric* mode holds only upper-case letters, digits and a few symbols,
//! packing more data per module than byte mode — a smaller, more scannable code — and bech32 is
//! case-insensitive by design. A base58 address (legacy, nested) is case-sensitive, so it stays
//! as it is, in lowercase-scheme form. Rendered by the maintained `qrcode` crate; this module
//! never encodes anything but an address it derived itself.

use crate::wallet::derivation::{MAX_ADDRESS_INDEX, descriptor_address};
use crate::wallet::transactions::BadRequest;
use bitcoin::Address;
use bitcoin::secp256k1::Secp256k1;
use miniscript::{Descriptor, DescriptorPublicKey};
use qrcode::QrCode;
use qrcode::render::svg;
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};
use std::error::Error;

/// The receive chain of a descriptor: `<0;1>` → chain 0.
pub const RECEIVE_CHAIN: u32 = 0;

/// Why Receive gives no address for your node's wallet (D49): LND only sees payments to
/// addresses it derived itself, and this app can't tell which ones it has.
pub const NODE_WALLET: &str = "This is your Lightning node's wallet: take its addresses from \
     your node (for example `lncli newaddress p2tr`). Your node only watches addresses it \
     derived itself, so it might not see a payment to one handed out here.";

/// Why Receive gives no address for a wallet that is only a change chain (D49).
pub const CHANGE_ONLY: &str = "This wallet holds change addresses only; they are not handed \
     out to be paid. Pick another wallet.";

/// Pixels per QR module in the SVG. The page scales the image (it has a `viewBox`); this only
/// sets its intrinsic size.
const QR_MODULE_PX: u32 = 8;

/// `GET /api/receive` body.
#[derive(Serialize, Debug, PartialEq)]
pub struct ReceiveAddress {
    /// The wallet's id.
    pub wallet: String,
    /// The address's index on the receive chain.
    pub index: u32,
    /// The address.
    pub address: String,
    /// The BIP21 link to copy: `bitcoin:<address>` (lowercase scheme, address as derived).
    pub uri: String,
    /// The highest index the gap limit allows right now ("Next address" stops there).
    pub max_index: u32,
    /// Your label for this address (D34), if you gave it one.
    pub label: Option<String>,
}

/// What [`pick`] found.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// The first unused address at or after the start: its index and the address.
    Found(u32, Address),
    /// Nothing unused between the start and the gap limit; carries that limit.
    AtLimit(u32),
}

/// What the receive chain has already used: indices from the store (and the engine's pending
/// coins), plus addresses a pending transaction pays (their index is not at hand).
#[derive(Debug, Default)]
pub struct Used {
    /// Used indices on the receive chain.
    pub indices: BTreeSet<u32>,
    /// Used receive addresses known only by their text.
    pub addresses: HashSet<String>,
}

/// Check the optional `index` query value: ASCII digits only (no sign, no spaces), at most
/// [`MAX_ADDRESS_INDEX`].
pub fn parse_index(text: Option<&str>) -> Result<Option<u32>, BadRequest> {
    let Some(text) = text else {
        return Ok(None);
    };
    text.parse::<u32>()
        .ok()
        .filter(|n| {
            !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && *n <= MAX_ADDRESS_INDEX
        })
        .map(Some)
        .ok_or_else(|| {
            BadRequest(format!(
                "index must be a number from 0 to {MAX_ADDRESS_INDEX}"
            ))
        })
}

/// The highest index that may be handed out: `gap_limit` past the last used one, or the first
/// `gap_limit` addresses when none is used — the live engine's watch window (D27). Capped below
/// [`MAX_ADDRESS_INDEX`], where every walk stops.
pub fn max_index(last_used: Option<u32>, gap_limit: u32) -> u32 {
    let end = match last_used {
        Some(used) => used.saturating_add(gap_limit),
        None => gap_limit.saturating_sub(1),
    };
    end.min(MAX_ADDRESS_INDEX - 1)
}

/// The first unused address of `chain` (a single-path receive descriptor) at or after `from`,
/// never past [`max_index`]. Derives only candidates whose index isn't known to be used.
pub fn pick(
    chain: &Descriptor<DescriptorPublicKey>,
    used: &Used,
    gap_limit: u32,
    from: u32,
) -> Result<Pick, Box<dyn Error>> {
    let limit = max_index(used.indices.last().copied(), gap_limit);
    let secp = Secp256k1::new();
    for index in from..=limit {
        if used.indices.contains(&index) {
            continue;
        }
        let address = descriptor_address(chain, &secp, index)?;
        if !used.addresses.contains(&address.to_string()) {
            return Ok(Pick::Found(index, address));
        }
    }
    Ok(Pick::AtLimit(limit))
}

/// The BIP21 URI the QR code carries: `BITCOIN:<UPPERCASE ADDRESS>` for a segwit (bech32 /
/// bech32m) address — QR alphanumeric mode, a smaller code — else `bitcoin:<address>`, since a
/// base58 address is case-sensitive.
pub fn qr_uri(address: &Address) -> String {
    if address.witness_program().is_some() {
        format!("BITCOIN:{}", address.to_string().to_uppercase())
    } else {
        format!("bitcoin:{address}")
    }
}

/// The BIP21 link the page copies: `bitcoin:<address>`.
pub fn copy_uri(address: &Address) -> String {
    format!("bitcoin:{address}")
}

/// `data` as an SVG QR code (black on white, with the standard 4-module quiet zone), rendered
/// by the `qrcode` crate.
pub fn qr_svg(data: &str) -> Result<String, Box<dyn Error>> {
    let code = QrCode::new(data.as_bytes())?;
    Ok(code
        .render::<svg::Color<'_>>()
        .quiet_zone(true)
        .module_dimensions(QR_MODULE_PX, QR_MODULE_PX)
        .build())
}

#[cfg(test)]
pub(crate) mod tests;
