//! Test-only code, never compiled into the release binary (`#[cfg(test)]` in `main.rs`).
//!
//! - `fake_electrum` — a fake Electrum server and SOCKS5 proxy (also built into `examples/fake_electrum.rs`).
//! - `fake_lnd` — a fake LND and its SOCKS5 stub (D45; also built into `examples/fake_lnd.rs`).
//! - `fake_cln` — a fake Core Lightning (clnrest) node behind the same SOCKS5 stub (D62; also
//!   built into `examples/fake_cln.rs`).
//! - `large_fixtures` — deterministic S/M/L wallet and Lightning histories for the opt-in runner.
//! - `measurement` — DB-lock, RSS and scratch support shared with `examples/measure_large.rs`.
//! - `multisig_vectors` — the Bitcoin Core multisig vectors (D35), embedded from `tests/vectors/`.

pub(crate) mod fake_cln;
pub(crate) mod fake_electrum;
pub(crate) mod fake_lnd;
pub(crate) mod large_fixtures;
#[allow(dead_code)] // most helpers are used only by examples/measure_large.rs
pub(crate) mod measurement;
pub(crate) mod multisig_vectors;
