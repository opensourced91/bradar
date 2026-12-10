//! The HTTP routes, one file per area.
//!
//! - `config` — Settings: the config editor and the passphrase.
//! - `activity` — the portfolio, the history, a transaction's detail, rescan, the live status.
//! - `receive` — the Receive view (D32).
//! - `privacy` — the Privacy report and a coin's history (D41).
//! - `lightning` — your Lightning node (D45, D46, D48).
//! - `labels` — the labels (D34).

pub(crate) mod activity;
pub(crate) mod config;
pub(crate) mod labels;
pub(crate) mod lightning;
pub(crate) mod privacy;
pub(crate) mod receive;
