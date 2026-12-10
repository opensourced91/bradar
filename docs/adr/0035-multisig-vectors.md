# D35 — Multisig verified against Bitcoin Core v31.2.0 vectors, at five indexes, with public test keys only
Status: Accepted · Date: 2026-11-03 · Supersedes —

## Context

Multisig descriptors were accepted (D32 added the type label and the first receive address) but no
test compared the derived addresses with an independent implementation, so the user guide said
*not yet verified*.

## Decision

- **Vectors from Bitcoin Core v31.2.0.** The vectors were produced with Bitcoin Core v31.2.0
  (`bitcoin-cli`): `getdescriptorinfo` for each descriptor's checksum, then
  `deriveaddresses "<desc>#<checksum>" "[0,4]"`. Five 2-of-3 descriptors over one public key set:
  `wsh(sortedmulti)`, `wsh(multi)` in the order A, B, C and again in the order C, A, B,
  `sh(wsh(sortedmulti))` and `tr(I, multi_a)`.
- **Stored and compiled in.** The output is stored verbatim, with the commands, in
  `tests/vectors/multisig_core.json` and compiled into the tests with `include_str!` (no network,
  no file path at run time; parsed with `serde_json`).
- **Tested through the real paths**, not only `derivation::descriptor_address`: `Config::validate`
  (with and without Core's `#checksum`; one changed checksum character refused), `wallet_kind`
  ("Multisig 2-of-3 · SegWit / · Nested SegWit / · Taproot"), `first_receive_address`, the multipath
  split (`…/<0;1>/*` → two branches, chain 0 = Core's addresses), the gap walk, `GET /api/receive`
  at indexes 0..4 and `GET /api/config`.
- **Why five indexes, and both `multi` and `sortedmulti`.** The common real mistake is a `multi` /
  `sortedmulti` mix-up or a key-order change: valid-looking addresses that nobody can spend. For
  three keys, unsorted `multi` coincides with `sortedmulti` whenever the derived child keys already
  happen to be in sorted order — about one index in six. In the vectors they coincide at indexes
  **1 and 2** and differ at 0, 3 and 4; a test pins exactly that. So one matching address proves
  nothing; five indexes, one of which differs, catch the mix-up. The key-order tests also show
  unsorted `multi` with reordered keys differs at every index here, and `sortedmulti` gives Core's
  addresses for all six key orders (computed; Core's vector is the canonical order). The user guide
  and the Receive warning say to compare more than one address on the coordinator.
- **Why test-only keys.** The cosigners are child keys `/0`, `/1`, `/2` (and `/3` for the Taproot
  internal key) of the public BIP84 test-vector xpub: anyone can re-run the commands on any Bitcoin
  Core node and get the same file, and no real wallet — nor any key with value — is in the
  repository.

## Alternatives considered

- **Check one address at index 0.** Rejected: for three keys an unsorted `multi` coincides with
  `sortedmulti` about one index in six, so one match proves nothing.
- **Test only `derivation::descriptor_address`.** Rejected: it would not cover the config
  validation, the type label, the multipath split, the gap walk or the receive route that the app
  actually uses.

## Consequences

The supported multisig forms are compared with an independent implementation at five indexes, with
both `multi` and `sortedmulti`, so a key-order or sorting mistake is caught. The vectors are
public, reproducible on any Bitcoin Core node, and compiled in, so the tests need no network or
data file. Verified: `wsh(sortedmulti/multi)`, `sh(wsh(sortedmulti))` and `tr(KEY, multi_a)`. Not
covered by vectors: bare `sh(multi)` (legacy P2SH multisig), other Taproot trees and other
miniscript policies — they are still accepted and derived by the same code, and the advice to
check on the coordinator stays for every multisig.
