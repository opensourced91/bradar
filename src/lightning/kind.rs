//! The neutral node-kind and credential seam (D62).
//!
//! Everything outside a node's own module uses these types instead of a node's RPC names,
//! credential format or per-kind wording:
//! - [`NodeKind`] is the config's kind: it chooses how the node is checked, built and read.
//! - [`Call`] names what the app reads from a node; [`Allowed`] is what a checked credential
//!   allows, with per-kind names and error words.
//! - [`AccountsError`] is the one-off on-chain-wallet read's failure.
//!
//! There is no generic multi-node abstraction: one kind is configured at a time, and each
//! operation is a `match` on the kind whose arm calls that kind's own code (`lnd.rs`,
//! `macaroon.rs`; `cln.rs`, `rune.rs`).

use super::history::HistoryDb;
use super::{Hub, NodeError, Poll, Timing};
use super::{cln, lnd, rune};
use crate::wallet::config::LightningConfig;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Which Lightning node implementation the config describes (D62): defaults to LND, and an LND
/// config is written without it, so older vaults round-trip unchanged.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    /// LND's REST interface (`lnd.rs`, `macaroon.rs`).
    #[default]
    Lnd,
    /// Core Lightning's clnrest interface (`cln.rs`, `rune.rs`).
    Cln,
}

impl NodeKind {
    /// The default kind: LND. Serde leaves the field out for it, keeping older vaults
    /// byte-compatible.
    pub fn is_default(&self) -> bool {
        *self == NodeKind::Lnd
    }

    /// Check and normalize the stored credential for this kind (its refusal text is the error).
    pub fn validate_credential(self, ln: &mut LightningConfig) -> Result<(), String> {
        match self {
            NodeKind::Lnd => lnd::normalize_credential(ln),
            NodeKind::Cln => rune::normalize_credential(ln),
        }
    }

    /// What the stored credential allows (`None` if it doesn't pass its kind's check).
    pub fn allowed(self, ln: &LightningConfig) -> Option<Allowed> {
        match self {
            NodeKind::Lnd => lnd::allowed(ln),
            NodeKind::Cln => rune::allowed(ln),
        }
    }

    /// The call's name in this kind's own protocol.
    pub fn call_name(self, call: Call) -> &'static str {
        match self {
            NodeKind::Lnd => lnd::call_name(call),
            NodeKind::Cln => rune::call_name(call),
        }
    }

    /// Every call in [`Call::ALL`] order, in this kind's names, each name once.
    pub fn call_names(self) -> Vec<&'static str> {
        distinct(Call::ALL.into_iter().map(|c| self.call_name(c)).collect())
    }

    /// The short word an error uses for a call (e.g. `ListChannels`).
    pub fn call_label(self, call: Call) -> &'static str {
        match self {
            NodeKind::Lnd => lnd::call_label(call),
            NodeKind::Cln => rune::call_label(call),
        }
    }

    /// What this kind calls its credential in messages.
    pub fn credential_noun(self) -> &'static str {
        match self {
            NodeKind::Lnd => lnd::credential_noun(),
            NodeKind::Cln => rune::credential_noun(),
        }
    }

    /// What to do when the node refuses the credential.
    pub fn renew_hint(self) -> String {
        match self {
            NodeKind::Lnd => lnd::renew_hint(),
            NodeKind::Cln => rune::renew_hint(),
        }
    }

    /// Spawn the poll task for `ln` (fresh: forget the stored history first). The node's concrete
    /// type stays inside its kind's module; the poll loop only sees [`super::LightningNode`].
    pub(super) fn spawn_poll(
        self,
        ln: &LightningConfig,
        proxy: &str,
        hub: Arc<Hub>,
        generation: u64,
        db: Arc<Mutex<Connection>>,
        fresh: bool,
    ) -> Result<tokio::task::JoinHandle<()>, String> {
        match self {
            NodeKind::Lnd => {
                let (node, allowed) = lnd::connect(ln, proxy)?;
                let db = HistoryDb::new(db, Arc::clone(&hub), generation);
                let task = Poll {
                    node,
                    allowed,
                    hub,
                    generation,
                    timing: Timing::default(),
                    db,
                    fresh,
                };
                Ok(tokio::spawn(task.run()))
            }
            NodeKind::Cln => {
                let (node, allowed) = cln::connect(ln, proxy)?;
                let db = HistoryDb::new(db, Arc::clone(&hub), generation);
                let task = Poll {
                    node,
                    allowed,
                    hub,
                    generation,
                    timing: Timing::default(),
                    db,
                    fresh,
                };
                Ok(tokio::spawn(task.run()))
            }
        }
    }

    /// Read this kind's on-chain wallet accounts for the Settings button (D48): one operation,
    /// only when asked, never the poll loop.
    pub async fn accounts(
        self,
        ln: &LightningConfig,
        proxy: &str,
    ) -> Result<Vec<super::accounts::NodeAccount>, AccountsError> {
        match self {
            NodeKind::Lnd => lnd::accounts(ln, proxy).await,
            NodeKind::Cln => Err(AccountsError::Setup(
                "the node's on-chain wallet is unavailable on Core Lightning".into(),
            )),
        }
    }
}

/// `names` without repeats, keeping the first occurrence of each (a kind may back several calls
/// with one protocol method).
fn distinct(mut names: Vec<&'static str>) -> Vec<&'static str> {
    let mut seen = Vec::with_capacity(names.len());
    names.retain(|name| {
        if seen.contains(name) {
            false
        } else {
            seen.push(*name);
            true
        }
    });
    names
}

/// The app's reads from a node, in the order [`Allowed`] stores them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    /// The node itself: alias, pubkey, version, height, sync state and announced addresses.
    Info,
    /// Your open channels and their balances.
    Channels,
    /// Channels being opened or closed.
    PendingChannels,
    /// Channels closed in the past.
    ClosedChannels,
    /// The channel balance totals.
    Balance,
    /// The payments you sent.
    Payments,
    /// The invoices you made.
    Invoices,
    /// The node's on-chain wallet accounts, asked only when you choose to watch the wallet.
    Accounts,
}

impl Call {
    /// Every call, in the bit order [`Allowed`] uses.
    pub const ALL: [Call; 8] = [
        Call::Info,
        Call::Channels,
        Call::PendingChannels,
        Call::ClosedChannels,
        Call::Balance,
        Call::Payments,
        Call::Invoices,
        Call::Accounts,
    ];

    /// Its position in [`Call::ALL`], which is also its bit in [`Allowed`].
    pub(crate) const fn bit(self) -> u8 {
        let i = match self {
            Call::Info => 0,
            Call::Channels => 1,
            Call::PendingChannels => 2,
            Call::ClosedChannels => 3,
            Call::Balance => 4,
            Call::Payments => 5,
            Call::Invoices => 6,
            Call::Accounts => 7,
        };
        1 << i
    }
}

/// What a checked credential allows — a subset of [`Call::ALL`] that contains [`Call::Info`] —
/// and which kind of credential it is (for its own call names and error wording).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowed {
    kind: NodeKind,
    /// Bit `i` set = `Call::ALL[i]` allowed.
    bits: u8,
}

impl Allowed {
    /// The credential that allows the calls in `bits`, for `kind`.
    pub(crate) fn new(kind: NodeKind, bits: u8) -> Self {
        Allowed { kind, bits }
    }

    /// Does the credential allow `call`?
    pub fn grants(self, call: Call) -> bool {
        self.bits & call.bit() != 0
    }

    /// Does the credential allow `call`, named as this kind names it? (Tests.)
    #[cfg(test)]
    pub fn allows(self, call: &str) -> bool {
        Call::ALL
            .into_iter()
            .any(|c| self.grants(c) && self.kind.call_name(c) == call)
    }

    /// The allowed calls, in [`Call::ALL`] order, in this kind's names, each name once.
    pub fn calls(self) -> Vec<&'static str> {
        distinct(
            Call::ALL
                .into_iter()
                .filter(|c| self.grants(*c))
                .map(|c| self.kind.call_name(c))
                .collect(),
        )
    }

    /// The calls of [`Call::ALL`] it does not allow, in this kind's names, each name once.
    pub fn missing(self) -> Vec<&'static str> {
        distinct(
            Call::ALL
                .into_iter()
                .filter(|c| !self.grants(*c))
                .map(|c| self.kind.call_name(c))
                .collect(),
        )
    }

    /// What this kind calls its credential in messages.
    pub fn credential_noun(self) -> &'static str {
        self.kind.credential_noun()
    }

    /// The short word an error uses for `call`.
    pub fn call_label(self, call: Call) -> &'static str {
        self.kind.call_label(call)
    }

    /// What to do when the node refuses the credential.
    pub fn renew_hint(self) -> String {
        self.kind.renew_hint()
    }

    /// Every call allowed (tests and the fake node).
    #[cfg(test)]
    pub fn all() -> Self {
        Allowed {
            kind: NodeKind::Lnd,
            bits: u8::MAX,
        }
    }
}

/// Why the one-off accounts read failed: setting up the node from the config, or its answer.
#[derive(Debug, PartialEq)]
pub enum AccountsError {
    /// The stored config didn't pass its kind's check or TLS setup.
    Setup(String),
    /// The node was reached and failed.
    Node(NodeError),
}
