//! The live engine (D27): while the app is unlocked, keep the store a mirror of the chain —
//! automatically, driven by the node's own notifications.
//!
//! One dedicated `std::thread` per unlocked session owns ONE long-lived [`ElectrumClient`]:
//!
//! ```text
//!              ┌──────────── reconnect (backoff 5 s → 5 min, jitter) ◄────────────┐
//!              ▼                                                                   │ error
//! Connecting ──► CatchingUp ──► Live { tip } ── overflow / Rescan ──► CatchingUp   │
//!     │              │               │                                             │
//!     └──────────────┴───────────────┴──────────────────────────────────► Offline ─┘
//! CatchingUp / Live (a gap extension) ── over MAX_SUBSCRIPTIONS ──► TooManyAddresses (D47:
//!   no backoff; waits for a Rescan, which walks again, or a Stop)
//! a panic anywhere, or a thread that could not start ──► Failed (until a Rescan — the pill's
//!   Restart — restarts it) · Stop (Lock) ──► thread ends
//! ```
//!
//! The API names the phases `connecting`, `catching_up`, `live`, `offline`, `failed`,
//! `too_many_addresses`. A Rescan asked during a catch-up runs right after it, then both are
//! answered; in `Live` it runs a catch-up on the same connection; in `Offline` it cuts the
//! backoff short.
//!
//! - **Catch-up** (at open, after every reconnect, after a queue overflow, and as a rescan):
//!   subscribe to headers (the tip); walk
//!   every chain with the shared gap walk whose probe is a batched
//!   `blockchain.scripthash.subscribe` (status + subscription in one call), starting each
//!   chain's gap window at the higher of the probed used addresses and the highest recorded
//!   index for that wallet and chain; extend the window before processing; process only the
//!   addresses whose status differs from the stored one (NULL stored = always); then seed the
//!   pending overlay: one batched `get_balance` + `listunspent` over
//!   the used addresses, and the history of each one showing mempool activity (D31).
//! - **Live**: wait for notifications (≤ 1 s at a time, so `Stop` is seen within a second),
//!   coalesce them per scripthash for ~1 s, then process the changed addresses; a new tip
//!   updates the tip and starts the settle time (`block_settle`), and a quiet moment after it
//!   names the tip as the checked block (a node may send the changed statuses after the header).
//!   History fetches keep the 600-per-sliding-minute ceiling: surplus targets
//!   stay deduplicated in the watched-address-bound work set and wait for room, without going
//!   `Offline` or changing phase. An address in the gap window becoming used subscribes further
//!   addresses, so `gap_limit` unused ones always follow the last used one. `server.ping` after
//!   60 s of silence. A notification-queue overflow triggers a full re-check (a catch-up).
//! - **Processing an address**: fetch its history, check it hashes to the announced status
//!   (bounded retries), then [`sync::apply_histories`] — the store's correction rules and the
//!   new status in one SQL transaction. Mempool entries never enter the store; they feed the
//!   in-memory **pending overlay** ([`Pending`]): over the addresses with mempool entries only,
//!   a batched `get_balance` (pending sats per wallet) and a batched `listunspent` (incoming
//!   unconfirmed coins as pending UTXO rows; stored coins it no longer lists are being spent).
//! - **Pending transactions (D31)**: every mempool txid the watched histories list is fetched
//!   (verified against its txid), its spent coins resolved (store → memory → fetched parents) and
//!   classified for the history view ([`crate::wallet::pending_tx`]). In memory only. A tx that
//!   confirms leaves the pending set in the same locked step that stores it, so a reader never
//!   sees it in both places or in neither.
//! - **Bounds**: live history fetches are paced to their per-minute ceiling (the surplus waits
//!   in the deduplicated work set); total subscriptions, the bounded notification queue and
//!   overflow re-checks per minute still bound the node — exceeding those is "misbehaving" →
//!   disconnect.
//! - **Never panics outward**: errors → counts-only log + `Offline` + reconnect; a panic is
//!   caught → `Failed`. Every DB write passes a **write gate** checked under the DB lock, so an
//!   engine that outlives its `Stop` (stuck in a slow call) can never write after a Lock.
//!
//! - **Publishing (D30)**: every change bumps the state's `version` and publishes the new
//!   [`LiveView`] on a `tokio::sync::watch` channel ([`Engine::subscribe`]) — the source of the
//!   page's Server-Sent Events. A watch keeps only the **latest** value: a slow reader skips
//!   intermediate states instead of queueing them. `store_version` moves only when the store
//!   changed, `checked_tip` is the block the store was last completely checked up to, `progress`
//!   counts the catch-up, `last_contact` dates the last message from the node. Stop closes the
//!   channel, so a reader learns the engine is gone.
//! - **Only a config that passes D29** reaches the engine (`wallet/config.rs`'s header says why);
//!   [`Worker::run`] checks again before connecting — a breach panics, so `Failed`, nothing sent.
//!
//! The HTTP layer talks to it through [`Engine`]: [`Engine::view`] (shared [`LiveState`]),
//! [`Engine::subscribe`] (the event stream), [`Engine::rescan`] (`POST /rescan`) and
//! [`Engine::stop`].

use crate::chain::gap_walk::{self, AddressUse};
#[cfg(test)]
use crate::chain::provider::MAX_REMOTE_ERROR_BYTES;
use crate::chain::provider::{
    ElectrumClient, Notification, ReplyBudget, ServerError, Stopped, WALK_WINDOW,
    truncate_remote_error, unix_now,
};
use crate::chain::sync::{self, AddressHistory};
use crate::privacy::next_spend::{self, Ask, Checked, State};
use crate::storage::store::{self, OwnedAddress};
use crate::util::locked;
use crate::wallet::config::Config;
use crate::wallet::derivation::{advance_index, descriptor_address, scripthash};
use crate::wallet::pending_tx::{self, OwnerTag, PendingTx};
use bitcoin::secp256k1::{All, Secp256k1};
use bitcoin::{Address, OutPoint, Transaction, Txid};
use miniscript::{Descriptor, DescriptorPublicKey};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How often a fetched history may disagree with its announced status before the node is
/// declared misbehaving. Activity landing between a notification and our fetch legitimately
/// causes one mismatch; each retry re-reads the current status first.
pub const STATUS_RETRIES: u32 = 3;

/// Most address histories the live loop fetches per sliding minute. A larger legitimate burst
/// is deduplicated and deferred until the window has room; the first catch-up and a rescan are
/// unthrottled because their address walk bounds them.
pub const MAX_HISTORY_FETCHES_PER_MINUTE: usize = 600;

/// Most addresses watched (subscribed) at once — far above a personal wallet's used addresses
/// plus their gap windows, yet a bound on what a session can grow to. The unused addresses the
/// walk checks past each chain's last used one count too (it probes in windows of up to
/// [`WALK_WINDOW`]): 19,000 used addresses over 10 chains fit exactly, one more doesn't.
/// Reaching it is [`TooManyAddresses`]: the engine stops in [`Phase::TooManyAddresses`]
/// instead of retrying (D47).
pub const MAX_SUBSCRIPTIONS: usize = 20_000;

/// Most full re-checks (after a notification-queue overflow) per minute.
pub const MAX_RECHECKS_PER_MINUTE: usize = 3;

/// Most outputs the pending overlay takes from `listunspent` (over the addresses with mempool
/// activity) in one update. A personal wallet has a handful; a node reporting more is flooding
/// us — and every one would become a row on the page.
pub const MAX_OVERLAY_OUTPUTS: usize = 10_000;

/// Most pending transactions tracked at once (D31). A personal wallet has a handful in the
/// mempool; a node reporting more is flooding us.
pub const MAX_PENDING_TXS: usize = 1_000;

/// Most bytes the tracked pending transactions may take together (their serialized size, D31).
/// A thousand ordinary transactions are well under 1 MiB.
pub const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;

/// Most inputs one pending update resolves (each may cost a parent fetch, D31).
pub const MAX_PENDING_INPUTS: usize = 10_000;

/// Most `listunspent` entries the catch-up's seed reads over every used address (D31): a bound
/// on what one answer can make us hold, far above a personal wallet's coins.
pub const MAX_SEED_OUTPUTS: usize = 100_000;

/// One minute — the window of the rate bounds above.
const MINUTE: Duration = Duration::from_secs(60);

/// The sliding history-fetch window, shortened for the pacing regression tests.
#[cfg(not(test))]
const FETCH_WINDOW: Duration = MINUTE;
#[cfg(test)]
const FETCH_WINDOW: Duration = Duration::from_millis(200);

/// The window of the next-spend budget ([`next_spend::MAX_CHECKS_PER_HOUR`]).
const HOUR: Duration = Duration::from_secs(3_600);

/// The source of every [`LiveState::version`], process-wide: a restarted engine (config save,
/// unlock after a lock) continues above every version an earlier engine handed out, so a page
/// comparing versions never mistakes a restart for "nothing changed".
static NEXT_VERSION: AtomicU64 = AtomicU64::new(0);

/// Where the engine is. Shared with the HTTP layer through [`LiveState`].
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Opening the Tor connection to the node.
    Connecting,
    /// Comparing every address's status with the store and processing what changed.
    CatchingUp,
    /// Caught up; following notifications. `tip` is the current chain tip.
    Live {
        /// Current tip height.
        tip: u32,
    },
    /// The connection failed; the engine reconnects at `retry_at` (or at a Rescan).
    Offline {
        /// When the next attempt starts.
        retry_at: Instant,
        /// The same moment as unix seconds (what the page counts down to).
        retry_unix: u64,
        /// Why the last attempt ended (shown to the signed-in user).
        error: String,
    },
    /// An internal error (a caught panic) stopped the engine; a Rescan restarts it.
    Failed {
        /// What went wrong.
        error: String,
    },
    /// The wallets need more watched addresses than [`MAX_SUBSCRIPTIONS`] (D47): retrying
    /// can't help, so the engine waits — for a Rescan, or a config save (fewer wallets, a lower
    /// gap limit), which starts a new engine. The stored history stays readable.
    TooManyAddresses {
        /// The ceiling that was reached.
        limit: usize,
        /// The same, said for the page.
        error: String,
    },
}

impl Phase {
    /// The phase's name in the API.
    fn name(&self) -> &'static str {
        match self {
            Phase::Connecting => "connecting",
            Phase::CatchingUp => "catching_up",
            Phase::Live { .. } => "live",
            Phase::Offline { .. } => "offline",
            Phase::Failed { .. } => "failed",
            Phase::TooManyAddresses { .. } => "too_many_addresses",
        }
    }
}

/// How far a catch-up got (D30) — the pill's "walking 120 addresses…" then "120 / 340".
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum Progress {
    /// Comparing every address's status with the store: `checked` addresses so far.
    Walking {
        /// Addresses subscribed and compared so far.
        checked: usize,
    },
    /// Fetching and storing what changed: `done` of `total` changed addresses.
    Processing {
        /// Addresses processed so far.
        done: usize,
        /// Addresses found changed so far (grows if a gap window extends).
        total: usize,
    },
}

/// An incoming coin still in the mempool, at one of our addresses (D30).
#[derive(Clone, Debug, PartialEq)]
pub struct PendingUtxo {
    /// The owning wallet's id.
    pub wallet_id: String,
    /// 0 = receive, 1 = change.
    pub chain: u32,
    /// Derivation index on that chain.
    pub index: u32,
    /// The address it pays.
    pub address: String,
    /// The unconfirmed transaction that creates it.
    pub txid: String,
    /// Its output index.
    pub vout: u32,
    /// Value in sats.
    pub value: u64,
    /// Change by the one rule (`classify::is_change`): its tx spends coins of yours.
    pub change: bool,
}

/// The in-memory pending overlay: what the mempool changes on top of the (confirmed) store.
/// Built only from the addresses with mempool activity. Never stored (D18).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pending {
    /// Net pending sats per wallet id (Electrum's signed `unconfirmed`); non-zero only.
    pub amounts: BTreeMap<String, i64>,
    /// Incoming unconfirmed coins.
    pub utxos: Vec<PendingUtxo>,
    /// Per address with mempool activity: every outpoint the node still lists as unspent. A
    /// stored coin at such an address that is NOT listed is being spent by a mempool tx.
    pub unspent: BTreeMap<String, BTreeSet<(String, u32)>>,
}

impl Pending {
    /// Is the stored coin `txid:vout` at `address` being spent by a mempool transaction?
    pub fn is_spending(&self, address: &str, txid: &str, vout: u32) -> bool {
        self.unspent
            .get(address)
            .is_some_and(|listed| !listed.contains(&(txid.to_string(), vout)))
    }
}

/// What the engine shares with the HTTP layer, behind a (poison-tolerant) lock.
#[derive(Debug)]
pub struct LiveState {
    phase: Phase,
    tip: Option<u32>,
    /// The block up to which the store was last completely checked (see [`LiveView::checked_tip`]).
    checked_tip: Option<u32>,
    /// The pending overlay (amounts, pending coins, coins being spent).
    pending: Pending,
    /// The pending transactions (D31), by txid.
    pending_txs: Vec<PendingTx>,
    /// The `version` of the last change of `pending_txs`: the page reloads the list on it.
    pending_version: u64,
    /// Bumped on every change — phase, tip, store, pending, progress — so a page can tell
    /// "something changed" from one number. Monotonic across engine restarts within the process.
    version: u64,
    /// The `version` of the last store change (D30): the page reloads the chart and the
    /// transaction list only when this moves.
    store_version: u64,
    /// The catch-up's progress; `None` outside a catch-up.
    progress: Option<Progress>,
    /// Unix time of the last message from the node. Updated silently (no version bump: it
    /// would publish every second); it rides along with the next change, e.g. going Offline.
    last_contact: Option<u64>,
    /// Where each new view is published; `None` once the engine was told to stop (dropping
    /// the sender closes the channel for every reader).
    events: Option<watch::Sender<LiveView>>,
    /// Test support: every progress value set, in order (a watch keeps only the latest).
    #[cfg(test)]
    progress_log: Vec<Progress>,
}

impl LiveState {
    fn new() -> Self {
        let version = NEXT_VERSION.load(Ordering::SeqCst);
        LiveState {
            phase: Phase::Connecting,
            tip: None,
            checked_tip: None,
            pending: Pending::default(),
            pending_txs: Vec::new(),
            pending_version: version,
            version,
            store_version: version,
            progress: None,
            last_contact: None,
            events: None,
            #[cfg(test)]
            progress_log: Vec::new(),
        }
    }

    /// Record a change: the version only ever grows — across engines too ([`NEXT_VERSION`]).
    fn bump(&mut self) {
        self.version = NEXT_VERSION
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
    }

    /// Record a store change: a new version, and the store version follows it.
    fn bump_store(&mut self) {
        self.bump();
        self.store_version = self.version;
    }

    /// Leaving the catch-up phase ends its progress.
    fn set_phase(&mut self, phase: Phase) {
        if self.phase != phase {
            if phase != Phase::CatchingUp {
                self.progress = None;
            }
            self.phase = phase;
            self.bump();
        }
    }

    fn set_progress(&mut self, progress: Option<Progress>) {
        if self.progress != progress {
            #[cfg(test)]
            self.progress_log.extend(progress);
            self.progress = progress;
            self.bump();
        }
    }

    /// Publish the current view, if anyone may listen.
    fn publish(&self) {
        if let Some(events) = &self.events {
            events.send_replace(self.view());
        }
    }

    fn set_tip(&mut self, tip: u32) {
        if self.tip != Some(tip) {
            self.tip = Some(tip);
            if let Phase::Live { tip: shown } = &mut self.phase {
                *shown = tip;
            }
            self.bump();
        }
    }

    /// Record the block up to which the store was last completely checked; `None` clears it
    /// when a rescan from scratch begins. A change bumps the version (and so publishes).
    fn set_checked_tip(&mut self, tip: Option<u32>) {
        if self.checked_tip != tip {
            self.checked_tip = tip;
            self.bump();
        }
    }

    fn set_pending(&mut self, pending: Pending) {
        if self.pending != pending {
            self.pending = pending;
            self.bump();
        }
    }

    fn set_pending_txs(&mut self, txs: Vec<PendingTx>) {
        if self.pending_txs != txs {
            self.pending_txs = txs;
            self.bump();
            self.pending_version = self.version;
        }
    }

    /// A store round committed (called under the DB lock, D31): every txid it saw confirmed
    /// leaves the pending set (and its pending coins), and the store change — all in ONE new
    /// version, so the page never sees a tx both pending and stored, nor in neither place.
    /// Subtract each confirmed transaction's owned-input/output net from the wallet amounts;
    /// unrelated wallets and transactions still pending keep theirs. A missing amount is zero,
    /// so a still-pending spend remains negative after an exactly cancelling receipt confirms.
    /// With an unresolved input, or a confirmed coin whose transaction isn't available, only
    /// the amounts of wallets involved in that transaction are dropped until the following
    /// overlay update.
    fn commit(&mut self, confirmed: &HashSet<&str>, store_changed: bool) {
        let mut deltas = BTreeMap::<String, i64>::new();
        let mut unknown = BTreeSet::<String>::new();
        for tx in self
            .pending_txs
            .iter()
            .filter(|tx| confirmed.contains(tx.txid.as_str()))
        {
            let mut involved = BTreeSet::new();
            let mut unresolved = false;
            for input in &tx.inputs {
                if let Some(wallet) = &input.owner {
                    involved.insert(wallet.clone());
                    if let Some(value) = input.value {
                        let delta = deltas.entry(wallet.clone()).or_insert(0);
                        match delta.checked_sub(value) {
                            Some(value) => *delta = value,
                            None => {
                                unknown.insert(wallet.clone());
                            }
                        }
                    } else {
                        unknown.insert(wallet.clone());
                    }
                } else if input.value.is_none() {
                    unresolved = true;
                }
            }
            for output in &tx.outputs {
                if let Some(wallet) = &output.owner {
                    involved.insert(wallet.clone());
                    let delta = deltas.entry(wallet.clone()).or_insert(0);
                    match delta.checked_add(output.value) {
                        Some(value) => *delta = value,
                        None => {
                            unknown.insert(wallet.clone());
                        }
                    }
                }
            }
            if unresolved {
                unknown.extend(involved);
            }
        }
        let known: HashSet<&str> = self.pending_txs.iter().map(|tx| tx.txid.as_str()).collect();
        for coin in self.pending.utxos.iter().filter(|coin| {
            confirmed.contains(coin.txid.as_str()) && !known.contains(coin.txid.as_str())
        }) {
            unknown.insert(coin.wallet_id.clone());
        }

        let before = self.pending_txs.len();
        self.pending_txs
            .retain(|p| !confirmed.contains(p.txid.as_str()));
        let txs_changed = self.pending_txs.len() != before;
        let coins = self.pending.utxos.len();
        self.pending
            .utxos
            .retain(|u| !confirmed.contains(u.txid.as_str()));
        let coins_changed = coins != self.pending.utxos.len();
        for (wallet, delta) in deltas {
            if unknown.contains(&wallet) {
                continue;
            }
            let current = self.pending.amounts.get(&wallet).copied().unwrap_or(0);
            match current.checked_sub(delta) {
                Some(0) | None => {
                    self.pending.amounts.remove(&wallet);
                }
                Some(amount) => {
                    self.pending.amounts.insert(wallet, amount);
                }
            }
        }
        for wallet in unknown {
            self.pending.amounts.remove(&wallet);
        }
        if !(store_changed || txs_changed || coins_changed) {
            return;
        }
        self.bump();
        if store_changed {
            self.store_version = self.version;
        }
        if txs_changed {
            self.pending_version = self.version;
        }
    }

    /// The pending transactions — only while `Live` (otherwise they may be stale): `None` =
    /// unavailable, never an empty list pretending nothing is pending.
    fn pending_txs(&self) -> Option<Vec<PendingTx>> {
        matches!(self.phase, Phase::Live { .. }).then(|| self.pending_txs.clone())
    }

    /// The `GET /api/live` body — and each event of `GET /api/events`.
    pub fn view(&self) -> LiveView {
        let error = match &self.phase {
            Phase::Offline { error, .. }
            | Phase::Failed { error }
            | Phase::TooManyAddresses { error, .. } => Some(truncate_remote_error(error)),
            _ => None,
        };
        let address_limit = match self.phase {
            Phase::TooManyAddresses { limit, .. } => Some(limit),
            _ => None,
        };
        let retry_at = match &self.phase {
            Phase::Offline { retry_unix, .. } => Some(*retry_unix),
            _ => None,
        };
        LiveView {
            phase: self.phase.name(),
            tip: self.tip,
            checked_tip: self.checked_tip,
            version: self.version,
            store_version: self.store_version,
            pending_version: self.pending_version,
            progress: self.progress,
            last_contact: self.last_contact,
            retry_at,
            address_limit,
            pending: self
                .pending
                .amounts
                .iter()
                .map(|(wallet, sats)| PendingAmount {
                    wallet: wallet.clone(),
                    sats: *sats,
                })
                .collect(),
            error,
        }
    }

    /// The tip and the pending overlay — only while `Live` (otherwise they may be stale).
    pub fn overlay(&self) -> Option<Overlay> {
        match self.phase {
            Phase::Live { tip } => Some(Overlay {
                tip,
                pending: self.pending.clone(),
            }),
            _ => None,
        }
    }
}

/// `GET /api/live` and every `GET /api/events` event: where the engine is, and what's pending
/// per wallet. Nothing about addresses, coins or transactions.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LiveView {
    /// `connecting` · `catching_up` · `live` · `offline` · `failed` · `too_many_addresses`.
    pub phase: &'static str,
    /// Chain tip height, once known (kept while Offline: the pill's "last seen block N",
    /// confirmations and the overlay).
    pub tip: Option<u32>,
    /// The block up to which the store was last completely checked: the tip a catch-up compared
    /// every address against when it ended well; while Live, a new block's tip only once
    /// [`Timing::block_settle`] has passed since its header and a quiet moment has no notification
    /// queued (every changed address announced before then is stored), because a node may send
    /// the changed statuses after the header; cleared when a rescan from scratch begins; kept
    /// while Offline. `None` after an unlock or a restart, until a check completes. The total's
    /// age names this block, never `tip`.
    pub checked_tip: Option<u32>,
    /// Grows on every change.
    pub version: u64,
    /// The `version` of the last store change: the stored history changed iff this moved.
    pub store_version: u64,
    /// The `version` of the last change of the pending transactions (D31): the list's pending
    /// rows changed iff this moved.
    pub pending_version: u64,
    /// Pending sats per wallet (non-zero only).
    pub pending: Vec<PendingAmount>,
    /// The catch-up's progress; `null` outside a catch-up.
    pub progress: Option<Progress>,
    /// Unix time of the last message from the node, once there was one.
    pub last_contact: Option<u64>,
    /// While Offline: when the next attempt starts (unix time).
    pub retry_at: Option<u64>,
    /// While `too_many_addresses`: the most addresses the app watches ([`MAX_SUBSCRIPTIONS`]).
    pub address_limit: Option<usize>,
    /// Why the engine is offline or failed, with remote text capped at
    /// `MAX_REMOTE_ERROR_BYTES` on a UTF-8 boundary.
    pub error: Option<String>,
}

/// One wallet's pending (mempool) amount.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PendingAmount {
    /// The wallet's id.
    pub wallet: String,
    /// Net pending sats (negative when spending unconfirmed).
    pub sats: i64,
}

/// What the store-first portfolio adds while Live: real confirmation counts and the pending
/// overlay (amounts, pending coins, coins being spent).
pub struct Overlay {
    /// Current tip height.
    pub tip: u32,
    /// The pending overlay.
    pub pending: Pending,
}

/// A command to the engine thread.
pub enum Command {
    /// Stop for good (Lock, logout, auto-lock, config save).
    Stop,
    /// Forget every stored status and run a full catch-up; `reply` gets the outcome. Also
    /// restarts a `Failed` engine and cuts an `Offline` wait short.
    Rescan {
        /// Where the outcome goes.
        reply: Sender<Result<(), String>>,
    },
}

/// The engine's timings and bounds. [`Timing::default`] is production; tests shrink them.
#[derive(Clone)]
pub struct Timing {
    /// Longest idle wait between command checks (Stop responsiveness).
    pub poll: Duration,
    /// How long notifications are gathered before processing.
    pub coalesce: Duration,
    /// How long after a new block's header the live loop waits before naming that block as
    /// checked: a node may send the header first and compute the changed statuses afterwards
    /// (ElectrumX, within 30 s), so it names the block only once this long has passed since the
    /// header and a quiet moment has no notification queued. A connection lost sooner names the
    /// previous block, which is true.
    pub block_settle: Duration,
    /// Silence after which the link is pinged.
    pub ping_after: Duration,
    /// First reconnect delay; doubles per failure…
    pub backoff_min: Duration,
    /// …up to this.
    pub backoff_max: Duration,
    /// See [`MAX_HISTORY_FETCHES_PER_MINUTE`].
    pub max_fetches_per_minute: usize,
    /// See [`MAX_SUBSCRIPTIONS`].
    pub max_subscriptions: usize,
    /// The notification queue's bound.
    pub queue_cap: usize,
    /// Per-call deadline of the engine's connection.
    pub call_deadline: Duration,
    /// Template for the reply budget shared by one 100-address catch-up round.
    pub round_budget: crate::chain::provider::ReplyBudget,
    /// Template for the reply budget shared by one pending refresh, parents included.
    pub pending_budget: crate::chain::provider::ReplyBudget,
    /// See [`next_spend::MAX_CHECKS_PER_HOUR`].
    pub max_next_spend_checks: usize,
    /// Test hook: panic at the next catch-up (proves a panic becomes `Failed`).
    #[cfg(test)]
    pub panic_once: Option<Arc<AtomicBool>>,
    /// Test hook: when each limited history-fetch slot is accounted, before its network call.
    #[cfg(test)]
    pub fetch_log: Option<Arc<Mutex<Vec<Instant>>>>,
    /// Test hook: pause in [`Worker::reply_rescans`] after the waiting replies are sent.
    #[cfg(test)]
    pub rescan_reply_hook: Option<Arc<RescanReplyHook>>,
}

/// Test hook for [`Worker::reply_rescans`]: after waking the waiting callers it reports on
/// `reached` and waits on `release` until the test lets it go on. One-shot: `armed` is consumed
/// by the first pause.
#[cfg(test)]
pub struct RescanReplyHook {
    /// Set by the test to arm the next pause.
    pub armed: AtomicBool,
    /// The worker reports here when it has sent the waiting replies.
    pub reached: Sender<()>,
    /// The worker waits on this receiver until the test releases it.
    pub release: Mutex<Receiver<()>>,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            poll: Duration::from_secs(1),
            coalesce: Duration::from_secs(1),
            block_settle: Duration::from_secs(30),
            ping_after: Duration::from_secs(60),
            backoff_min: Duration::from_secs(5),
            backoff_max: Duration::from_secs(300),
            max_fetches_per_minute: MAX_HISTORY_FETCHES_PER_MINUTE,
            max_subscriptions: MAX_SUBSCRIPTIONS,
            queue_cap: crate::chain::provider::NOTIFICATION_QUEUE,
            call_deadline: crate::chain::provider::CALL_DEADLINE,
            round_budget: crate::chain::provider::ReplyBudget::catch_up(),
            pending_budget: crate::chain::provider::ReplyBudget::pending(),
            max_next_spend_checks: next_spend::MAX_CHECKS_PER_HOUR,
            #[cfg(test)]
            panic_once: None,
            #[cfg(test)]
            fetch_log: None,
            #[cfg(test)]
            rescan_reply_hook: None,
        }
    }
}

/// The handle the HTTP layer keeps while unlocked. Dropping it stops the engine (without
/// waiting); [`Engine::stop`] stops it and waits, boundedly.
pub struct Engine {
    commands: Sender<Command>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<LiveState>>,
    /// Set from a Rescan request until the engine answers it: a second request meanwhile is
    /// refused ([`Engine::rescan`] → `None`), so a double click can't queue two. Cleared before
    /// the waiting replies are sent. A failed command send clears it again.
    rescanning: Arc<AtomicBool>,
    /// Disconnects when the thread ends — however it ends (its sender lives in the thread).
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// Start the engine for this config and DB (call after unlock/setup and `reconcile`).
    pub fn start(config: Arc<Config>, db: Arc<Mutex<Connection>>) -> Self {
        Self::start_with(config, db, Timing::default())
    }

    /// [`Engine::start`] with explicit timings.
    pub fn start_with(config: Arc<Config>, db: Arc<Mutex<Connection>>, timing: Timing) -> Self {
        let (commands, inbox) = mpsc::channel();
        let (done_tx, done) = mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        let rescanning = Arc::new(AtomicBool::new(false));
        // A rescan a Lock or a restart interrupted resumes its "store every tx again" (D44).
        let refetch = match store::rescan_pending(&locked(&db)) {
            Ok(pending) => pending,
            Err(e) => {
                eprintln!("live: could not read the rescan mark: {e}");
                false
            }
        };
        let mut initial = LiveState::new();
        initial.events = Some(watch::channel(initial.view()).0);
        let state = Arc::new(Mutex::new(initial));
        let worker = Worker {
            config,
            db,
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
            rescanning: Arc::clone(&rescanning),
            commands: inbox,
            timing,
            rescans: Vec::new(),
            rescan_requested: false,
            refetch,
            fetches: VecDeque::new(),
            rechecks: VecDeque::new(),
            pending_raw: HashMap::new(),
            mempool_seen: HashSet::new(),
            first_seen: HashMap::new(),
            spent: HashMap::new(),
            next_spends: NextSpendWork::default(),
        };
        let spawned = std::thread::Builder::new()
            .name("live-engine".into())
            .spawn(move || {
                let _done = done_tx; // dropped when this closure ends, even by unwinding
                supervise(worker);
            });
        let thread = match spawned {
            Ok(thread) => Some(thread),
            Err(e) => {
                update_state(&state, |s| {
                    s.set_phase(Phase::Failed {
                        error: format!("could not start the live engine: {e}"),
                    });
                });
                None
            }
        };
        Engine {
            commands,
            stop,
            state,
            rescanning,
            done,
            thread,
        }
    }

    /// A snapshot for `GET /api/live` (with the latest `last_contact`).
    pub fn view(&self) -> LiveView {
        locked(&self.state).view()
    }

    /// A reader of the published views (D30): it sees the current one at once and is woken on
    /// every later change — only the latest is kept. `None` once the engine was stopped; a
    /// reader's channel closes then too.
    pub fn subscribe(&self) -> Option<watch::Receiver<LiveView>> {
        locked(&self.state)
            .events
            .as_ref()
            .map(watch::Sender::subscribe)
    }

    /// Tip + pending while Live, for the store-first portfolio.
    pub fn overlay(&self) -> Option<Overlay> {
        locked(&self.state).overlay()
    }

    /// A reader of the pending state (D31) that the HTTP layer can take into a blocking DB read:
    /// reading it **while holding the DB lock** gives a view consistent with the store.
    pub fn pending_reader(&self) -> PendingReader {
        PendingReader(Arc::clone(&self.state))
    }

    /// Ask for a rescan from scratch; the receiver gets its outcome (or disconnects if the
    /// engine stops first or its inbox is already closed). `None` while an earlier rescan is
    /// still unanswered. The worker clears that single-flight flag before it sends a rescan's
    /// replies, so a caller woken by its reply can call this again at once; a rescan asked in
    /// that gap is queued as a new request. A failed command send clears the flag.
    pub fn rescan(&self) -> Option<Receiver<Result<(), String>>> {
        self.rescanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()?;
        let (reply, outcome) = mpsc::channel();
        if self.commands.send(Command::Rescan { reply }).is_err() {
            self.rescanning.store(false, Ordering::SeqCst);
        }
        Some(outcome)
    }

    /// Stop the engine and wait up to `wait` for its thread to end. Returns whether it ended;
    /// if not (stuck in a slow network call), it is detached: it ends at its next check, and
    /// its write gate already refuses every write.
    pub fn stop(mut self, wait: Duration) -> bool {
        self.signal_stop();
        match self.done.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => false,
            _ => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                true
            }
        }
    }

    /// Stop flag + command, and close the event channel: no reader waits on a stopped engine,
    /// and an engine that outlives its Stop can't publish any more.
    fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.commands.send(Command::Stop);
        locked(&self.state).events = None;
    }

    /// Test support: record a change (a new version, published) without the node.
    #[cfg(test)]
    pub fn poke(&self) {
        update_state(&self.state, LiveState::bump);
    }

    /// Test support: every catch-up progress value so far, in order.
    #[cfg(test)]
    pub fn progress_log(&self) -> Vec<Progress> {
        locked(&self.state).progress_log.clone()
    }

    /// Test support: poll the view until `ready` holds (or fail after 20 s).
    #[cfg(test)]
    pub fn wait_for(&self, what: &str, ready: impl Fn(&LiveView) -> bool) -> LiveView {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let view = self.view();
            if ready(&view) {
                return view;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {view:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// See [`Engine::pending_reader`].
pub struct PendingReader(Arc<Mutex<LiveState>>);

impl PendingReader {
    /// The pending transactions while Live, else `None` (unavailable). Lock order: a caller
    /// holding the DB lock takes the state lock second — as the engine does when it commits.
    pub fn snapshot(&self) -> Option<Vec<PendingTx>> {
        locked(&self.0).pending_txs()
    }

    /// The tip and pending overlay while Live, under the same DB → state lock order as
    /// [`PendingReader::snapshot`].
    pub fn overlay(&self) -> Option<Overlay> {
        locked(&self.0).overlay()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.signal_stop();
    }
}

/// Change the shared state; if the version moved, publish the new view — under the same lock,
/// so readers see the versions in order.
fn update_state(state: &Mutex<LiveState>, change: impl FnOnce(&mut LiveState)) {
    let mut s = locked(state);
    let before = s.version;
    change(&mut s);
    if s.version != before {
        s.publish();
    }
}

// "Stop was asked" — not an error, the normal way out of the engine's loops: the client's own
// `provider::Stopped`, so a stop seen inside a batch ends the session the same way.

fn is_stop(e: &(dyn Error + 'static)) -> bool {
    e.downcast_ref::<Stopped>().is_some()
}

/// A node that breaks our bounds or lies: disconnect and back off.
fn misbehaving(what: &str) -> Box<dyn Error> {
    format!("node misbehaving: {what}").into()
}

/// An address the engine watches: subscribed on this connection.
struct Watched {
    address: Address,
    owned: OwnedAddress,
}

/// One chain of one wallet: how far it is subscribed.
struct ChainCursor {
    wallet_id: String,
    chain: u32,
    descriptor: Descriptor<DescriptorPublicKey>,
    /// Highest used index seen in this catch-up, or recorded by an earlier session: the gap
    /// window extends `gap_limit` unused addresses past it.
    last_used: Option<u32>,
    /// First index not subscribed yet.
    next: u32,
}

/// What one connection watches. Rebuilt by every catch-up.
struct Watch {
    secp: Secp256k1<All>,
    tip: u32,
    by_scripthash: HashMap<String, Watched>,
    chains: Vec<ChainCursor>,
    /// Per scripthash whose last fetched history has mempool entries: those entries (txid,
    /// height `0`/`-1`). They feed the pending overlay and the pending transactions (D31).
    mempool: HashMap<String, Vec<(String, i64)>>,
}

impl Watch {
    /// Remember the mempool entries (height ≤ 0) of `sh`'s freshly fetched `history`.
    fn note_mempool(&mut self, sh: &str, history: &[(String, i64)]) {
        let entries: Vec<(String, i64)> =
            history.iter().filter(|(_, h)| *h <= 0).cloned().collect();
        if entries.is_empty() {
            self.mempool.remove(sh);
        } else {
            self.mempool.insert(sh.to_string(), entries);
        }
    }

    /// Who owns each watched address — the engine's FULL watched set (fresh gap-window
    /// addresses included, not only the recorded ones), for tagging pending txs (D31).
    fn owners(&self) -> HashMap<&str, (&str, u32, u32)> {
        self.by_scripthash
            .values()
            .map(|w| {
                (
                    w.owned.address.as_str(),
                    (w.owned.wallet_id.as_str(), w.owned.chain, w.owned.index),
                )
            })
            .collect()
    }

    /// Note that `sh` is used: its chain's cursor moves up if needed.
    fn mark_used(&mut self, sh: &str) {
        let Some(w) = self.by_scripthash.get(sh) else {
            return;
        };
        let (wallet_id, chain, index) = (&w.owned.wallet_id, w.owned.chain, w.owned.index);
        if let Some(c) = self
            .chains
            .iter_mut()
            .find(|c| &c.wallet_id == wallet_id && c.chain == chain)
        {
            c.last_used = Some(c.last_used.map_or(index, |u| u.max(index)));
        }
    }
}

/// An address to (maybe) process: its scripthash and the status the node announced.
type Target = (String, Option<String>);

/// A fetched history and the status it was verified to hash to.
type Verified = (crate::chain::provider::AddrHistory, Option<String>);

/// Must an address be processed? `announced` is the node's status; `stored` is the address's
/// row: `None` = not recorded, `Some(None)` = recorded, not processed yet. Pure.
fn needs_processing(announced: &Option<String>, stored: Option<&Option<String>>) -> bool {
    match (announced, stored) {
        (Some(now), Some(Some(was))) => now != was,
        (Some(_), _) => true,    // used, never processed (or not recorded yet)
        (None, Some(_)) => true, // recorded, but its history is now empty: its txs vanished
        (None, None) => false,   // unused, as ever
    }
}

/// Notifications gathered during one coalescing window: the last tip, the last status per
/// scripthash.
#[derive(Default)]
struct Batch {
    tip: Option<u32>,
    statuses: HashMap<String, Option<String>>,
}

impl Batch {
    fn absorb(&mut self, n: Notification) {
        match n {
            Notification::Header { height } => self.tip = Some(height),
            Notification::ScriptHash { scripthash, status } => {
                self.statuses.insert(scripthash, status);
            }
        }
    }
}

/// Reconnect delays: `min`, doubling up to `max`, each with ±20 % jitter (so many clients
/// don't retry in lockstep); reset after a successful catch-up.
struct Backoff {
    next: Duration,
    min: Duration,
    max: Duration,
}

impl Backoff {
    fn new(timing: &Timing) -> Self {
        Backoff {
            next: timing.backoff_min,
            min: timing.backoff_min,
            max: timing.backoff_max,
        }
    }

    fn next(&mut self) -> Duration {
        let base = self.next;
        self.next = (self.next * 2).min(self.max);
        let r = f64::from(rand::random::<u32>()) / f64::from(u32::MAX);
        base.mul_f64(0.8 + 0.4 * r).min(self.max)
    }

    fn reset(&mut self) {
        self.next = self.min;
    }
}

/// The engine thread's own state.
struct Worker {
    config: Arc<Config>,
    db: Arc<Mutex<Connection>>,
    state: Arc<Mutex<LiveState>>,
    stop: Arc<AtomicBool>,
    /// Shared with [`Engine::rescan`]; cleared before the waiting rescans are answered.
    rescanning: Arc<AtomicBool>,
    commands: Receiver<Command>,
    timing: Timing,
    /// Callers waiting for a rescan's outcome.
    rescans: Vec<Sender<Result<(), String>>>,
    /// A rescan was asked and hasn't started yet.
    rescan_requested: bool,
    /// A rescan's catch-up is under way (until one completes): every tx of the processed
    /// histories is fetched and stored again ([`sync::apply_histories`]'s `refetch`, D43). Kept
    /// across a reconnect, so an interrupted rescan still refetches what it hadn't reached —
    /// and across an engine restart too: it is marked in the DB (`store::rescan_pending`, D44).
    refetch: bool,
    /// Recent live history fetches: (when, how many) — the per-minute bound.
    fetches: VecDeque<(Instant, usize)>,
    /// Recent overflow re-checks — the per-minute bound.
    rechecks: VecDeque<Instant>,
    /// The pending transactions tracked (D31), parsed: the memory source of the resolver.
    /// Kept across reconnects (with `first_seen`), pruned to the mempool at every update.
    pending_raw: HashMap<String, Transaction>,
    /// The scripthashes with mempool entries at the last successful update, kept across
    /// reconnects: their histories are read again by the next seed even if nothing else shows
    /// they are active (a coin received and spent in the mempool leaves no balance change).
    mempool_seen: HashSet<String>,
    /// When each tracked pending tx was first seen (unix time).
    first_seen: HashMap<String, u64>,
    /// The resolved coins the tracked pending txs spend.
    spent: HashMap<sync::Outpoint, crate::storage::store::SpentOutput>,
    /// The next-spend checks (D53): what is left to ask, and the hourly budget.
    next_spends: NextSpendWork,
}

/// The next-spend checks' own state (D53, [`Worker::next_spend_step`]).
#[derive(Default)]
struct NextSpendWork {
    /// The tip the queue was worked out at; `None` = work it out again (after every catch-up).
    assessed: Option<u32>,
    /// The payment outputs still to ask about, in [`next_spend::assess`]'s order.
    queue: VecDeque<Ask>,
    /// When each recent check was made — the hourly budget. Kept across reconnects.
    recent: VecDeque<Instant>,
    /// Checks answered since the queue was worked out (logged as a count).
    done: usize,
}

/// The thread body: run the engine; a panic becomes `Failed` (and the thread waits for a
/// Rescan to try again, or a Stop to end).
fn supervise(mut worker: Worker) {
    loop {
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| worker.run()));
        let Err(panicked) = outcome else {
            return; // stopped
        };
        let error = format!("internal error: {}", panic_text(panicked.as_ref()));
        worker.reply_rescans(Err(error.clone()));
        eprintln!("live: engine failed (internal error); Restart (a rescan) restarts it");
        worker.update(|s| {
            s.set_phase(Phase::Failed { error });
            s.set_pending(Pending::default());
            s.set_pending_txs(Vec::new());
        });
        match worker.commands.recv() {
            Ok(Command::Rescan { reply }) => {
                worker.rescans.push(reply);
                worker.rescan_requested = true;
            }
            Ok(Command::Stop) | Err(_) => return,
        }
    }
}

/// A panic's message, if it carried one.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown".into())
}

// The worker's methods, one file per job (D56).
mod catch_up;
mod next_spend_step;
mod pending;
mod worker;

/// The subscription bound was hit (D47): the wallets need more watched addresses — used ones
/// plus every chain's gap window — than [`MAX_SUBSCRIPTIONS`]. Not a connection problem:
/// [`Worker::run`] stops in [`Phase::TooManyAddresses`] instead of retrying.
#[derive(Debug)]
pub struct TooManyAddresses {
    /// The ceiling that was reached.
    pub limit: usize,
}

impl std::fmt::Display for TooManyAddresses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "your wallets need more watched addresses than this app supports ({}) — remove a \
             wallet first, or lower the gap limit",
            group_thousands(self.limit)
        )
    }
}

impl Error for TooManyAddresses {}

/// `20000` → `20,000`.
fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn too_many_addresses(cap: usize) -> Box<dyn Error> {
    Box::new(TooManyAddresses { limit: cap })
}

#[cfg(test)]
mod next_spend_tests;

#[cfg(test)]
mod tests;
