//! Storage: the data at rest and where it lives.
//!
//! - `store` — the encrypted, versioned history store (SQLCipher); its schema in `store/migrations.rs`.
//! - `vault` — the encrypted vault (D15, D23): the wallet config and the history DB's key.
//! - `db_key` — the history database's key (D23).
//! - `access` — getting at the data at rest with a passphrase (D23).
//! - `paths` — where the app keeps its files (D22).
//! - `ownership` — keeping the history DB's ownership in step with the config (D21).

pub(crate) mod access;
pub(crate) mod db_key;
pub(crate) mod ownership;
pub(crate) mod paths;
pub(crate) mod store;
pub(crate) mod vault;
