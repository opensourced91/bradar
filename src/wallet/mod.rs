//! The wallet: what you watch and what it means — pure, no SQL server and no network.
//!
//! - `config` — the configuration data model: which wallets to watch and how to reach your node.
//! - `feed` — the Activity feed (D58): on-chain and Lightning merged by time, one cursor.
//! - `derivation` — descriptor → address derivation, and the Electrum `scripthash`.
//! - `classify` — what a transaction means for you (D25), stored or pending (D31).
//! - `pending_tx` — pending (mempool) transactions for the history view (D31).
//! - `portfolio` — the dashboard's balances and UTXOs, folded from the stored graph.
//! - `receive` — the Receive view (D32): which address to hand out.
//! - `transactions` — the transaction-history view (D25): pages and one transaction's detail.

pub(crate) mod classify;
pub(crate) mod config;
pub(crate) mod derivation;
pub(crate) mod feed;
pub(crate) mod pending_tx;
pub(crate) mod portfolio;
pub(crate) mod receive;
pub(crate) mod transactions;
