//! The chain: reaching your node and keeping the store a mirror of it.
//!
//! - `provider` — the Electrum client, the only code that talks to your node.
//! - `socks5` — a minimal SOCKS5 client, enough to reach an onion service through Tor.
//! - `gap_walk` — the gap-limit walk: which addresses of a chain are used.
//! - `sync` — the store side of syncing: address histories from the node into the store.
//! - `live` — the live engine (D27): while unlocked, keep the store a mirror of the chain.

pub(crate) mod gap_walk;
pub(crate) mod live;
pub(crate) mod provider;
pub(crate) mod socks5;
pub(crate) mod sync;
