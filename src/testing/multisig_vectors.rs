//! Independent multisig test vectors (D35), test-only.
//!
//! `tests/vectors/multisig_core.json` holds what **Bitcoin Core v31.2.0** printed for five
//! 2-of-3 descriptors over public test keys (`getdescriptorinfo` for the checksum,
//! `deriveaddresses [0,4]` for the addresses): `wsh(sortedmulti)`, `wsh(multi)` in two key
//! orders, `sh(wsh(sortedmulti))` and `tr(…, multi_a)`. The file is compiled into the test
//! binary with `include_str!`, so the tests need neither the network nor a path at run time.
//!
//! This module loads the file and checks its own invariants plus the key-order facts that make
//! "compare several addresses" the right advice. The app's real paths are checked against the
//! same vectors where they live: validation, type labels and the first receive address in
//! `config`, the backfill walk in `ownership`, `GET /api/receive` and `GET /api/config` in
//! `main`.

use serde::Deserialize;

/// The vector file, embedded at compile time (the path is relative to this source file).
const JSON: &str = include_str!("../../tests/vectors/multisig_core.json");

/// The whole vector file.
#[derive(Deserialize)]
pub(crate) struct CoreVectors {
    /// Which tool and version produced the vectors.
    pub source: String,
    /// The shell commands that produced them, for re-running on another node.
    pub commands: Vec<String>,
    /// The public test xpub every cosigner key is derived from.
    pub xpub: String,
    /// One entry per descriptor.
    pub descriptors: Vec<CoreDescriptor>,
}

/// One descriptor as Bitcoin Core saw it.
#[derive(Deserialize)]
pub(crate) struct CoreDescriptor {
    /// A short handle for the tests (`wsh_sortedmulti`, …).
    pub name: String,
    /// The descriptor without its checksum, single-path (`…/0/*` on every key).
    pub descriptor: String,
    /// The BIP-380 checksum `getdescriptorinfo` returned.
    pub checksum: String,
    /// `deriveaddresses` at indexes 0, 1, 2, 3, 4.
    pub addresses: Vec<String>,
}

/// Parse the embedded file. Panics on a malformed file: that is a broken test fixture.
pub(crate) fn core() -> CoreVectors {
    serde_json::from_str(JSON).expect("tests/vectors/multisig_core.json is valid")
}

impl CoreVectors {
    /// The descriptor called `name`.
    pub(crate) fn get(&self, name: &str) -> &CoreDescriptor {
        self.descriptors
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("no vector named {name}"))
    }
}

impl CoreDescriptor {
    /// `descriptor#checksum`, exactly what Core derived from.
    pub(crate) fn with_checksum(&self) -> String {
        format!("{}#{}", self.descriptor, self.checksum)
    }

    /// The multipath form a wallet exports: `…/<0;1>/*` in place of `…/0/*` on every key. Its
    /// receive branch (chain 0) is the vector's descriptor.
    pub(crate) fn multipath(&self) -> String {
        self.descriptor.replace("/0/*", "/<0;1>/*")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::derivation::descriptor_address;
    use bitcoin::secp256k1::Secp256k1;
    use miniscript::{Descriptor, DescriptorPublicKey};
    use std::str::FromStr;

    /// Indexes 0..5 of a single-path descriptor, derived by the app.
    fn derive(descriptor: &str) -> Vec<String> {
        let d = Descriptor::<DescriptorPublicKey>::from_str(descriptor).unwrap();
        let secp = Secp256k1::new();
        (0..5)
            .map(|i| descriptor_address(&d, &secp, i).unwrap().to_string())
            .collect()
    }

    /// The three cosigner keys (`xpub/0/0/*`, `xpub/1/0/*`, `xpub/2/0/*`).
    fn cosigners(v: &CoreVectors) -> [String; 3] {
        [0, 1, 2].map(|k| format!("{}/{k}/0/*", v.xpub))
    }

    // The file is what Core printed: five descriptors, five addresses each, Core's checksums
    // equal to the ones miniscript computes, and every address reproduced by the app.
    #[test]
    fn the_file_holds_core_vectors_the_app_reproduces() {
        let v = core();
        assert!(v.source.contains("Bitcoin Core v31.2.0"), "{}", v.source);
        assert!(v.commands.iter().any(|c| c.contains("deriveaddresses")));
        assert_eq!(v.descriptors.len(), 5);
        for d in &v.descriptors {
            assert_eq!(d.addresses.len(), 5, "{}", d.name);
            assert!(d.descriptor.contains(&v.xpub), "{}", d.name);
            let mut engine = miniscript::descriptor::checksum::Engine::new();
            engine.input(&d.descriptor).unwrap();
            assert_eq!(engine.checksum().to_string(), d.checksum, "{}", d.name);
            assert_eq!(derive(&d.descriptor), d.addresses, "{}", d.name);
        }
    }

    // Unsorted `multi`: the key order is part of the script. The same three keys in another
    // order (Core vectors `wsh_multi` vs `wsh_multi_reordered`) give other addresses — at
    // index 0 and at every index here.
    #[test]
    fn multi_depends_on_the_key_order() {
        let v = core();
        let (abc, cab) = (v.get("wsh_multi"), v.get("wsh_multi_reordered"));
        assert_ne!(abc.addresses[0], cab.addresses[0]);
        for i in 0..5 {
            assert_ne!(abc.addresses[i], cab.addresses[i], "index {i}");
        }
        // The app derives each order as Core does (no silent sorting of `multi`).
        let [a, b, c] = cosigners(&v);
        assert_eq!(derive(&format!("wsh(multi(2,{c},{a},{b}))")), cab.addresses);
    }

    // `sortedmulti`: keys are sorted per address (BIP67), so any written order gives the same
    // addresses — Core's for the canonical order, computed by the app for the five others.
    #[test]
    fn sortedmulti_ignores_the_key_order() {
        let v = core();
        let [a, b, c] = cosigners(&v);
        let orders = [
            [&a, &b, &c],
            [&a, &c, &b],
            [&b, &a, &c],
            [&b, &c, &a],
            [&c, &a, &b],
            [&c, &b, &a],
        ];
        for [x, y, z] in orders {
            let keys = format!("2,{x},{y},{z}");
            assert_eq!(
                derive(&format!("wsh(sortedmulti({keys}))")),
                v.get("wsh_sortedmulti").addresses,
                "{keys}"
            );
            assert_eq!(
                derive(&format!("sh(wsh(sortedmulti({keys})))")),
                v.get("sh_wsh_sortedmulti").addresses,
                "{keys}"
            );
        }
    }

    // Why one matching address proves nothing: `sortedmulti` and `multi` with the same keys
    // coincide wherever the keys already happen to be in sorted order — here indexes 1 and 2
    // (about 1 chance in 6 per index for three keys) — and differ at 0, 3 and 4. Someone who
    // compared only index 1 or 2 would not notice the mix-up.
    #[test]
    fn multi_and_sortedmulti_coincide_at_some_indexes() {
        let v = core();
        let (sorted, unsorted) = (v.get("wsh_sortedmulti"), v.get("wsh_multi"));
        let same: Vec<usize> = (0..5)
            .filter(|&i| sorted.addresses[i] == unsorted.addresses[i])
            .collect();
        assert_eq!(same, [1, 2]);
    }
}
