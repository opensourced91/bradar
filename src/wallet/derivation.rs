//! Descriptor → address derivation, and the Electrum `scripthash` that names an address.
//!
//! Pure and local: nothing here touches the network. Mainnet only (`Network::Bitcoin`).

use bitcoin::hashes::{Hash, sha256};
use bitcoin::hex::DisplayHex;
use bitcoin::key::Secp256k1;
use bitcoin::secp256k1::All;
use bitcoin::{Address, Network};
use miniscript::{Descriptor, DescriptorPublicKey};

/// Hard per-chain ceiling on how far a gap-limit walk may go: addresses `0..MAX_ADDRESS_INDEX`.
/// A real wallet is nowhere near it; a server claiming every address is used (or a gap limit
/// too large) would otherwise keep a walk going forever. Hitting it is an **error**, never a
/// silent stop — stopping early could hide coins.
pub const MAX_ADDRESS_INDEX: u32 = 100_000;

/// Advance a chain walk: the exclusive end `index + step` of the next addresses to derive, or an
/// error if that would pass [`MAX_ADDRESS_INDEX`] (or overflow `u32`).
pub fn advance_index(index: u32, step: u32) -> Result<u32, Box<dyn std::error::Error>> {
    index
        .checked_add(step)
        .filter(|&end| end <= MAX_ADDRESS_INDEX)
        .ok_or_else(|| {
            format!(
                "address walk reached index {MAX_ADDRESS_INDEX} without finding the gap limit; \
                 stopping rather than showing possibly incomplete balances"
            )
            .into()
        })
}

/// Electrum's identifier for an address: reversed SHA256 of its scriptPubKey, as hex
pub fn scripthash(address: &Address) -> String {
    let script = address.script_pubkey();
    let mut bytes = sha256::Hash::hash(script.as_bytes()).to_byte_array();
    bytes.reverse();
    bytes.to_lower_hex_string()
}

/// The address at `index` on a single-path descriptor (script type comes from the descriptor).
pub fn descriptor_address(
    descriptor: &Descriptor<DescriptorPublicKey>,
    secp: &Secp256k1<All>,
    index: u32,
) -> Result<Address, Box<dyn std::error::Error>> {
    let address = descriptor
        .at_derivation_index(index)? // pin the /* wildcard to `index`
        .derived_descriptor(secp) // EC-derive the child pubkey
        .address(Network::Bitcoin)?; // honor the script type
    Ok(address)
}

#[cfg(test)]
mod tests;
