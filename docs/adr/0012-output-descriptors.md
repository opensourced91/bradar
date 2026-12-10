# D12 — Output descriptors replace bare xpubs as the wallet input format
Status: Accepted · Date: 2026-08 · Supersedes —

## Context

Wallets were entered as bare xpubs, with the script type hardcoded to `p2wpkh`, a `zpub→xpub` conversion and manual xpub extraction. That supports one script type and carries conversion code.

## Decision

Accept **output descriptors** (e.g. `wpkh([16eca707/84'/0'/5']xpub…/<0;1>/*)#checksum`), parsed via `rust-miniscript`, instead of bare xpubs. **Descriptor-only, not both** (YAGNI: one unambiguous input, one derivation path). The descriptor states the script type, so drop the hardcoded `p2wpkh`, the `zpub→xpub` conversion and the manual xpub extraction, and gain taproot / wrapped-segwit / multisig for free. The config key `xpubs` becomes `descriptors`. This retires `derive_address` and `Chain::number`; `scripthash`, the Electrum/Tor client and gap-limit scanning stay unchanged.

Implementation was deferred at decision time, with a plan: add miniscript, verify the API from source, swap the config, derive addresses from the descriptor, and rebuild the tests against the BIP84 vectors.

## Alternatives considered

- Accepting both descriptors and bare xpubs was rejected (YAGNI: one unambiguous input, one derivation path).

## Consequences

One input format states its own script type, and taproot, wrapped segwit and multisig work without separate code. The descriptor path replaces the xpub-specific conversion and derivation code.

Implemented in commit `a72d467` with miniscript 13.1.0, which re-exports the project's bitcoin 0.32. `descriptor_address` = `at_derivation_index` → `derived_descriptor(secp)` → address; the multipath split uses `into_single_descriptors`. The config later took the shape `wallets = [{ name, descriptor }]`, kept in the vault (D15) and identified by the descriptor's checksum (D21).
