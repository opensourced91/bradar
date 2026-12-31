//! Your Lightning node, read-only (D45, D46, D62): what the app shows of the node you configured
//! — the node, its channels and their balances, your payments and invoices — fetched over Tor
//! while the app is unlocked.
//!
//! ```text
//!   main (HTTP) ──owns──► Lightning { hub, task, db }      GET /api/lightning ◄── hub.view()
//!                              │                           /api/events "lightning" ◄── hub.version
//!                              ▼ tokio task                GET /api/transactions ◄── store (D58)
//!                      poll::<N: LightningNode>(node) ──every 60 s──► hub.publish(view)
//!                              │        └─ history::sync ──pages──► history.db (store)
//!                     node for the config's kind (kind.rs): SOCKS5 → TLS → HTTP, the credential
//! ```
//!
//! - **[`LightningNode`]** is what the app needs from a node — seven reads, and its
//!   [`HistoryMode`]. The poll loop is written against the trait, not against one node's HTTP:
//!   the tests drive the loop with an in-memory node. (Dependency inversion: the policy — when
//!   to poll, what "offline" means, what a refused credential does, how to page — doesn't know
//!   HTTP exists.)
//! - **The neutral seam** ([`kind`], D62): the config's [`NodeKind`] chooses the node and checks
//!   its credential; [`Call`] and [`Allowed`] name what the app reads and what the credential
//!   allows, with that kind's own names and words. Each kind's own module implements the arms;
//!   the rest of the app uses only this seam.
//! - **The credential is checked before anything is sent** ([`NodeKind::validate_credential`]):
//!   only the app's calls. A call the credential doesn't allow is not made; its feature says so
//!   ([`Unavailable`]). The eighth, `Accounts`, is not the poll loop's: it is asked only when you
//!   choose to watch the node's on-chain wallet ([`accounts`], D48).
//! - **The snapshot in memory, the history on disk.** The node, its channels and balances live
//!   in the session's [`Hub`]; Lock drops them. A poll publishes the snapshot as soon as the
//!   node reads finish, before the history sync; the history summary and latest movements follow
//!   when the sync returns, and a failed sync leaves the snapshot shown. Payments, invoices and
//!   channel transactions are stored in the encrypted `history.db` ([`history`],
//!   `crate::lightning::store`), so Activity reads them locally.
//! - **A write gate.** Every task carries the hub's generation; a config save, a rescan or dropping
//!   [`Lightning`] (Lock, session replacement) moves it on. A stale task's late publish — or a DB
//!   step still queued in [`history::HistoryDb`] — is dropped. The one step that already passed the
//!   check under the DB lock may finish; within one session, a config save or rescan's purge takes
//!   that same lock, so the running commit precedes the purge. Lock or session replacement may
//!   return while that one step finishes, but no later step starts and its DB/hub clones die with it.
//!
//! Files: `accounts`, `history`, `kind`, `lnd`, `macaroon`, `rune`, `tls`, `transport` (above);
//! `cln` — the Core Lightning client (D62); `store` — payments and invoices in `history.db`;
//! `channels` — your channels' on-chain transactions (D48).

pub mod accounts;
pub mod channels;
pub mod cln;
pub mod history;
pub mod kind;
pub mod lnd;
pub mod macaroon;
pub mod rune;
pub mod store;
pub mod tls;
pub mod transport;

pub use kind::{AccountsError, Allowed, Call, NodeKind};

use crate::lightning::store::Movement;
use crate::util::locked;
use crate::wallet::config::{Config, LightningConfig};
use history::{HistoryDb, HistoryMode, HistorySummary, Invoice, PageRequest, Payment, SyncState};
use rusqlite::Connection;
use serde::Serialize;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

// ---------- what the app reads from a node ----------

/// The node itself.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct NodeInfo {
    pub alias: String,
    pub pubkey: String,
    pub version: String,
    pub block_height: u32,
    pub synced_to_chain: bool,
    /// Whether the node reports being synced to the network graph; `None` when the node has no
    /// such state (D62), never invented as `true`.
    pub synced_to_graph: Option<bool>,
    pub active_channels: u32,
    pub inactive_channels: u32,
    pub pending_channels: u32,
    /// The network the node reports; the app accepts exactly `"mainnet"`.
    pub network: String,
    /// The addresses the node announces to the network (`uris`), counted by kind (D50) — never
    /// the addresses themselves: the page and the logs only ever see these counts.
    pub announced: AddressCounts,
}

/// What kind of address a node announces (D50): an observer can reach — and locate — a
/// clearnet IP; an onion hides where the node runs.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AddressKind {
    /// A v3 `.onion` address.
    Onion,
    /// A clearnet IPv4 address.
    Ipv4,
    /// A clearnet IPv6 address.
    Ipv6,
    /// Anything else: a DNS name, an old onion, something unreadable.
    Other,
}

impl AddressKind {
    /// The kind of one announced uri, `pubkey@host:port` (the `pubkey@` part optional). The IP
    /// forms are parsed by `std::net` (`1.2.3.4:9735`, `[2001:db8::1]:9735`); a v3 onion by
    /// D29's rule ([`crate::wallet::config::is_v3_onion`]); everything else is [`AddressKind::Other`].
    pub fn of_uri(uri: &str) -> AddressKind {
        use std::net::SocketAddr;
        let address = uri.rsplit_once('@').map_or(uri, |(_, a)| a).trim();
        match address.parse::<SocketAddr>() {
            Ok(SocketAddr::V4(_)) => AddressKind::Ipv4,
            Ok(SocketAddr::V6(_)) => AddressKind::Ipv6,
            Err(_) => match address.rsplit_once(':') {
                Some((host, port))
                    if port.parse::<u16>().is_ok() && crate::wallet::config::is_v3_onion(host) =>
                {
                    AddressKind::Onion
                }
                _ => AddressKind::Other,
            },
        }
    }
}

/// The node's announced addresses, counted by [`AddressKind`].
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct AddressCounts {
    pub onion: u32,
    pub ipv4: u32,
    pub ipv6: u32,
    pub other: u32,
}

impl AddressCounts {
    /// Count `uris` by kind. Borrowing: each uri is only read (`&str`); nothing of it is kept.
    pub fn of_uris<'u>(uris: impl IntoIterator<Item = &'u str>) -> AddressCounts {
        let mut counts = AddressCounts::default();
        for uri in uris {
            let slot = match AddressKind::of_uri(uri) {
                AddressKind::Onion => &mut counts.onion,
                AddressKind::Ipv4 => &mut counts.ipv4,
                AddressKind::Ipv6 => &mut counts.ipv6,
                AddressKind::Other => &mut counts.other,
            };
            *slot = slot.saturating_add(1);
        }
        counts
    }

    /// Clearnet IP addresses (v4 and v6).
    pub fn clearnet(&self) -> u32 {
        self.ipv4.saturating_add(self.ipv6)
    }
}

/// One open channel.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Channel {
    pub remote_pubkey: String,
    /// The peer's alias, when the node knows it; else empty.
    pub peer_alias: String,
    pub channel_point: String,
    pub capacity: u64,
    /// What you can send through it.
    pub local: u64,
    /// What you can receive through it.
    pub remote: u64,
    pub active: bool,
    pub private: bool,
    /// A Taproot channel or a classic one; `None` when the node doesn't say (D50: recorded with
    /// the channel's transactions).
    pub taproot: Option<bool>,
}

/// A channel being opened or closed.
///
/// `ChannelBalance` excludes `kind: "unknown"` (a Core Lightning state a later release added,
/// D62 §5): the node still has the channel, but since the app doesn't know what the state
/// means it stays out of the open channels and the balance sums.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct PendingChannel {
    /// "opening", "closing" (cooperative close, while it confirms or the node still lists it),
    /// "force_closing" (funds time-locked until maturity), or "unknown" (the node's state
    /// isn't known to this app; `state` carries its name).
    pub kind: &'static str,
    /// The node's own state name when `kind` is `"unknown"` (D62 §5); `None` otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub remote_pubkey: String,
    /// The funding outpoint, or empty while a Core Lightning open has no funding point yet.
    pub channel_point: String,
    pub capacity: u64,
    pub local: u64,
    pub remote: u64,
    /// Sats on their way back on-chain (closing channels).
    pub limbo: u64,
    /// Force-closing: blocks until your funds can be swept; `None` otherwise.
    pub blocks_til_maturity: Option<i32>,
    /// The locked amount (`limbo`) is approximate — fees and pending HTLCs aren't counted
    /// (Core Lightning's `to_us_msat`); `false` for LND's exact balance (D62).
    pub approximate: bool,
    /// Closing: the closing transaction's id, when the node names it (D48: tagged in Activity).
    pub closing_txid: Option<String>,
    /// Not announced to the network; `None` when the node doesn't say (D50).
    pub private: Option<bool>,
    /// A Taproot channel or a classic one; `None` when the node doesn't say (D50).
    pub taproot: Option<bool>,
}

/// Channels being opened or closed, and the sats in limbo meanwhile.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct PendingChannels {
    pub channels: Vec<PendingChannel>,
    pub total_limbo: u64,
}

/// A closed channel.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct ClosedChannel {
    pub remote_pubkey: String,
    pub channel_point: String,
    pub capacity: u64,
    /// What came back to you on-chain.
    pub settled: u64,
    pub time_locked: u64,
    /// Block height the close confirmed at; `None` when the node doesn't know (a Core Lightning
    /// close with no recorded `channel_close` move, D62).
    pub close_height: Option<u32>,
    /// The node's close type, e.g. "COOPERATIVE_CLOSE", "LOCAL_FORCE_CLOSE".
    pub close_type: String,
    /// The closing transaction's id (D48), when the node names one.
    pub closing_txid: Option<String>,
    /// The transactions that swept this channel's outputs back to your wallet, when the node names
    /// them (D48).
    pub sweeps: Vec<String>,
    /// Not announced to the network; `None` when the node's closed-channel list doesn't say
    /// (LND, D50) and Core Lightning's list does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
}

/// The channel totals, in sats.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct ChannelBalance {
    /// What you hold in open channels, reserve included: the total balance counts this amount.
    /// Outgoing HTLCs (money leaving) are left out. For LND it equals `local` (`local_balance`
    /// includes the reserve); for Core Lightning it is `to_us_msat` less outgoing HTLCs (or
    /// `spendable_msat` when a channel has no `to_us_msat`), so when this node opened the channel
    /// the commitment fee stays in while `local` (`spendable_msat`) leaves it out (D62).
    pub owned: u64,
    /// Outbound: what you can send.
    pub local: u64,
    /// Inbound: what you can receive.
    pub remote: u64,
    /// Outgoing HTLCs in flight, in sats: what you are sending (out; both node kinds map their
    /// outgoing direction here).
    pub unsettled_local: u64,
    /// Incoming HTLCs in flight, in sats: what is arriving (in; both node kinds map their
    /// incoming direction here).
    pub unsettled_remote: u64,
    pub pending_open_local: u64,
    pub pending_open_remote: u64,
}

/// Why a call failed.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeError {
    /// No answer: Tor, the onion, TLS (a certificate that doesn't match), a timeout.
    Unreachable(String),
    /// The node refused the credential itself (unknown root key, bad signature, expired).
    Refused(String),
    /// The node said this call is not permitted.
    Denied(String),
    /// The node answered something this app can't read or use (not the expected JSON, a value out
    /// of range, a page out of order, a network other than mainnet).
    Invalid(String),
    /// The answer is larger than the response cap (a page is asked again, smaller).
    TooLarge(String),
}

impl std::fmt::Display for NodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NodeError::Unreachable(m)
            | NodeError::Refused(m)
            | NodeError::Denied(m)
            | NodeError::Invalid(m)
            | NodeError::TooLarge(m) => f.write_str(m),
        }
    }
}

/// What the app needs from a Lightning node: seven reads, nothing that changes anything.
///
/// Each method returns a future that is `Send`, so the poll loop can run in a spawned tokio task
/// on any worker thread. Implementations write them as plain `async fn`s.
pub trait LightningNode: Send + Sync + 'static {
    /// How this backend's history lists page and treat absent invoices (D62).
    fn history_mode(&self) -> HistoryMode;
    /// The node itself.
    fn info(&self) -> impl Future<Output = Result<NodeInfo, NodeError>> + Send;
    /// Open channels and their balances.
    fn channels(&self) -> impl Future<Output = Result<Vec<Channel>, NodeError>> + Send;
    /// Channels being opened or closed.
    fn pending_channels(&self) -> impl Future<Output = Result<PendingChannels, NodeError>> + Send;
    /// Closed channels.
    fn closed_channels(&self)
    -> impl Future<Output = Result<Vec<ClosedChannel>, NodeError>> + Send;
    /// The channel balance totals.
    fn balance(&self) -> impl Future<Output = Result<ChannelBalance, NodeError>> + Send;
    /// One page of payments (failed and in-flight ones included), every value checked
    /// ([`history`]'s rules).
    fn payments(
        &self,
        page: PageRequest,
    ) -> impl Future<Output = Result<Vec<Payment>, NodeError>> + Send;
    /// One page of payments with the node's raw page size and highest raw index (D62 choice 4:
    /// a backend may skip an entry without an exact amount). Defaults to [`Self::payments`].
    fn payments_page(
        &self,
        page: PageRequest,
    ) -> impl Future<Output = Result<history::PaymentPage, NodeError>> + Send {
        async move {
            let rows = self.payments(page).await?;
            let raw_count = u32::try_from(rows.len()).unwrap_or(u32::MAX);
            let seen = rows.iter().map(|p| p.index).max().unwrap_or(0);
            Ok(history::PaymentPage {
                rows,
                raw_count,
                seen,
            })
        }
    }
    /// Remember stored invoice metadata (index, created time, route-hint count) so `invoices`
    /// need not decode those entries again (D62). Only called when
    /// [`Self::caches_invoice_metadata`] is true.
    fn seed_invoice_metadata(&self, _rows: &[(u64, i64, u32)]) {}
    /// Whether [`Self::seed_invoice_metadata`] is used by this backend (Core Lightning decodes
    /// invoices in memory; LND reads them directly). Defaults to false, so LND does no extra
    /// DB read.
    fn caches_invoice_metadata(&self) -> bool {
        false
    }
    /// One page of invoices, every value checked.
    fn invoices(
        &self,
        page: PageRequest,
    ) -> impl Future<Output = Result<Vec<Invoice>, NodeError>> + Send;
}

// ---------- what the page sees ----------

/// The connection's state, as the Lightning tab and the Overview card show it.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// No Lightning node in the config.
    NotConfigured,
    /// The first fetch is under way.
    Connecting,
    /// Reachable and in sync with the chain.
    Connected,
    /// Reachable, but the node is still catching up with the chain.
    Syncing,
    /// Not reachable: retrying (the last data, if any, stays shown).
    Offline,
    /// The credential was refused (by this app's check or by the node).
    Refused,
}

/// A feature without data, and why: the credential doesn't allow its call, or the node said no.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Unavailable {
    /// "channels", "pending", "closed", "balance", "payments" or "invoices".
    pub feature: &'static str,
    pub reason: String,
}

/// `GET /api/lightning`: the connection state and the last data fetched. No secret: never the
/// credential, the certificate or the onion address.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LightningView {
    /// Which node implementation the configured node is (`lnd` or `cln`). LND while no node is
    /// configured, and the kind's own wording on the page follows it (D62).
    pub kind: NodeKind,
    pub state: State,
    /// The last error, for offline/refused.
    pub error: Option<String>,
    /// Offline: when the next attempt starts (unix time).
    pub retry_at: Option<u64>,
    /// When the node last answered (unix time).
    pub last_contact: Option<u64>,
    pub node: Option<NodeInfo>,
    pub balance: Option<ChannelBalance>,
    pub channels: Option<Vec<Channel>>,
    pub pending: Option<PendingChannels>,
    pub closed: Option<Vec<ClosedChannel>>,
    /// How far the copy of your payments and invoices is (D46); `None` before the first sync,
    /// or when the credential allows neither list. `payments_inexact` says some payments were
    /// skipped for lack of an exact amount (D62 choice 4); the page says so.
    pub history: Option<HistorySummary>,
    /// The newest movements, for the Overview card (at most 3; failed payments left out).
    pub latest: Vec<Movement>,
    pub unavailable: Vec<Unavailable>,
    /// Moves on every change (the event stream's `lightning` event carries it).
    pub version: u64,
}

impl LightningView {
    /// An empty view in `state` (the privacy tests build one by hand, D50).
    pub(crate) fn new(state: State) -> Self {
        LightningView {
            kind: NodeKind::Lnd,
            state,
            error: None,
            retry_at: None,
            last_contact: None,
            node: None,
            balance: None,
            channels: None,
            pending: None,
            closed: None,
            history: None,
            latest: Vec::new(),
            unavailable: Vec::new(),
            version: 0,
        }
    }
}

// ---------- the hub: one session's snapshot ----------

/// One session's Lightning snapshot, shared by the poll task (writer) and the HTTP layer
/// (readers). The `generation` is the write gate: only the current task's publishes land.
pub struct Hub {
    state: Mutex<HubState>,
    /// The view's version, for the event stream (only the latest is kept).
    version: watch::Sender<u64>,
}

struct HubState {
    generation: u64,
    view: LightningView,
}

impl Hub {
    fn new() -> Self {
        Hub {
            state: Mutex::new(HubState {
                generation: 0,
                view: LightningView::new(State::NotConfigured),
            }),
            version: watch::channel(0).0,
        }
    }

    /// Start a new generation with a fresh LND view for `state`; returns the generation. Any
    /// older task's writes are refused from now on.
    fn reset(&self, state: State) -> u64 {
        self.reset_for(state, NodeKind::Lnd)
    }

    /// Start a new generation with a fresh view for `state` and `kind`; returns the generation.
    /// Any older task's writes are refused from now on.
    fn reset_for(&self, state: State, kind: NodeKind) -> u64 {
        let mut s = locked(&self.state);
        s.generation += 1;
        let version = s.view.version + 1;
        s.view = LightningView::new(state);
        s.view.kind = kind;
        s.view.version = version;
        self.version.send_replace(version);
        s.generation
    }

    /// Change the view, if `generation` is still current; publish a new version if anything but
    /// `last_contact` changed (that one moves on every answer and is read, not pushed).
    fn update(&self, generation: u64, change: impl FnOnce(&mut LightningView)) {
        let mut s = locked(&self.state);
        if s.generation != generation {
            return; // a stale task: a config save or Lock replaced it
        }
        let before = s.view.clone();
        change(&mut s.view);
        let mut quiet = s.view.clone();
        quiet.last_contact = before.last_contact;
        if quiet != before {
            s.view.version = before.version + 1;
            self.version.send_replace(s.view.version);
        }
    }

    /// A new generation that keeps the view as it is (a task restarted for the same node: a
    /// config save, a rescan); returns it. Older tasks' writes are refused from now on.
    fn regenerate(&self) -> u64 {
        let mut s = locked(&self.state);
        s.generation += 1;
        s.generation
    }

    /// Is `generation` still the current one? ([`history::HistoryDb`] asks under the DB lock.)
    pub fn is_current(&self, generation: u64) -> bool {
        locked(&self.state).generation == generation
    }

    /// The current view.
    pub fn view(&self) -> LightningView {
        locked(&self.state).view.clone()
    }

    /// A reader of the view's version (the event stream's nudge).
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }
}

// ---------- the session's Lightning: hub + task ----------

/// What the session keeps: the hub, the history DB and, when a node is configured, the poll
/// task.
pub struct Lightning {
    hub: Arc<Hub>,
    task: Option<Task>,
    /// The config the task runs for (to tell whether a save changed it).
    running: Option<(LightningConfig, String)>,
    /// The task was stopped by [`Lightning::suspend`]: the next [`Lightning::apply`] restarts it.
    suspended: bool,
    /// The session's `history.db` (shared with the live engine and the HTTP layer).
    db: Arc<Mutex<Connection>>,
}

/// The poll task's handle: dropping it aborts the task.
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Drop for Lightning {
    /// Close the generation gate before aborting the task. A queued DB step then finds itself
    /// stale; the one step already inside its DB closure may finish.
    fn drop(&mut self) {
        self.hub.regenerate();
        self.task.take(); // abort only after the gate is closed
    }
}

impl Lightning {
    /// Start for `config` (inside the tokio runtime): a poll task if a node is configured, else
    /// just the "not configured" view. `db` is the session's `history.db`.
    pub fn start(config: &Config, db: Arc<Mutex<Connection>>) -> Self {
        let mut lightning = Lightning {
            hub: Arc::new(Hub::new()),
            task: None,
            running: None,
            suspended: false,
            db,
        };
        lightning.apply(config);
        lightning
    }

    /// After a config save: restart the task if the node's settings (or the Tor proxy it is
    /// reached through) changed — or if [`Lightning::suspend`] stopped it (then for the same
    /// node the view is kept: no "connecting" flash after saving another section).
    pub fn apply(&mut self, config: &Config) {
        let wanted = config
            .lightning
            .as_ref()
            .map(|ln| (ln.clone(), config.tor_proxy.clone()));
        let same = wanted == self.running;
        if same && !self.suspended {
            return;
        }
        let resume = same && self.suspended;
        self.suspended = false;
        self.task = None; // abort the old one first
        self.running = wanted.clone();
        let Some((ln, proxy)) = wanted else {
            self.hub.reset(State::NotConfigured);
            return;
        };
        let kind = ln.kind;
        let generation = if resume {
            self.hub.regenerate()
        } else {
            self.hub.reset_for(State::Connecting, kind)
        };
        self.spawn(&ln, &proxy, generation, false);
    }

    /// Before a config save writes the vault (and then perhaps purges the history): stop the
    /// task and move the generation on, so nothing it still has in flight can write after the
    /// purge. The view stays; [`Lightning::apply`] restarts the task with the config in force.
    pub fn suspend(&mut self) {
        if self.task.take().is_some() {
            self.hub.regenerate();
            self.suspended = true;
        }
    }

    /// Rescan from scratch: forget the stored payments, invoices, channel transactions and `ln_`
    /// marks, then fetch the history again (a new task, whose first step is the purge). Nothing
    /// to do without a node.
    pub fn rescan(&mut self) {
        let Some((ln, proxy)) = self.running.clone() else {
            return;
        };
        self.task = None;
        self.suspended = false;
        let generation = self.hub.regenerate();
        self.spawn(&ln, &proxy, generation, true);
    }

    /// Start a poll task for `ln` at `generation` (`fresh`: forget the stored history first): the
    /// node and its credential check are chosen by the config's kind ([`kind`], D62).
    fn spawn(&mut self, ln: &LightningConfig, proxy: &str, generation: u64, fresh: bool) {
        let hub = Arc::clone(&self.hub);
        match ln.kind.spawn_poll(
            ln,
            proxy,
            Arc::clone(&hub),
            generation,
            Arc::clone(&self.db),
            fresh,
        ) {
            Ok(handle) => self.task = Some(Task(handle)),
            // Defense in depth: a stored config passed this check when it was saved.
            Err(refusal) => hub.update(generation, |v| {
                v.state = State::Refused;
                v.error = Some(refusal);
            }),
        }
    }

    /// The current view (`GET /api/lightning`).
    pub fn view(&self) -> LightningView {
        self.hub.view()
    }

    /// A reader of the view's version, for the event stream.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.hub.subscribe()
    }

    /// Test access to this session's current history writer, for forced teardown interleavings.
    #[cfg(test)]
    pub(crate) fn history_db(&self) -> HistoryDb {
        let generation = locked(&self.hub.state).generation;
        HistoryDb::new(Arc::clone(&self.db), Arc::clone(&self.hub), generation)
    }

    /// Test access to a weak hub handle, to prove an aborted idle task releases its clone.
    #[cfg(test)]
    pub(crate) fn hub_weak(&self) -> std::sync::Weak<Hub> {
        Arc::downgrade(&self.hub)
    }
}

// ---------- the poll loop: policy only, against the trait ----------

/// The loop's timings. [`Timing::default`] is production; tests shrink them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Between two fetches while the node answers.
    pub refresh: Duration,
    /// First retry delay when offline; doubles per failure…
    pub backoff_min: Duration,
    /// …up to this.
    pub backoff_max: Duration,
    /// After the node refused the credential: try again this much later (it may be fixed on the
    /// node, e.g. a restored root key).
    pub refused_retry: Duration,
    /// While the payment history is still being fetched: the next round this much later.
    pub catch_up: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            refresh: Duration::from_secs(60),
            backoff_min: Duration::from_secs(15),
            backoff_max: Duration::from_secs(300),
            refused_retry: Duration::from_secs(600),
            catch_up: Duration::from_secs(2),
        }
    }
}

/// One fetch's outcome.
#[derive(Debug, PartialEq)]
struct Fetched {
    node: NodeInfo,
    balance: Option<ChannelBalance>,
    channels: Option<Vec<Channel>>,
    pending: Option<PendingChannels>,
    closed: Option<Vec<ClosedChannel>>,
    unavailable: Vec<Unavailable>,
}

/// What a missing call means, in the feature's words.
fn not_allowed(allowed: Allowed, call: Call) -> String {
    format!(
        "Your {} doesn't allow {}, so this isn't shown.",
        allowed.credential_noun(),
        allowed.call_label(call)
    )
}

/// One optional call: `Ok(None)` + an [`Unavailable`] when the credential doesn't allow it or the
/// node denies it; an unreachable node fails the whole fetch.
async fn optional<T>(
    allowed: Allowed,
    call: Call,
    feature: &'static str,
    unavailable: &mut Vec<Unavailable>,
    fetch: impl Future<Output = Result<T, NodeError>>,
) -> Result<Option<T>, NodeError> {
    if !allowed.grants(call) {
        unavailable.push(Unavailable {
            feature,
            reason: not_allowed(allowed, call),
        });
        return Ok(None);
    }
    match fetch.await {
        Ok(data) => Ok(Some(data)),
        Err(NodeError::Denied(m) | NodeError::Invalid(m) | NodeError::TooLarge(m)) => {
            unavailable.push(Unavailable { feature, reason: m });
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// One full fetch: the node itself (required), then each allowed call in turn — one at a time,
/// on the one connection (over Tor, parallel requests buy little and cost circuits).
async fn fetch_all<N: LightningNode>(node: &N, allowed: Allowed) -> Result<Fetched, NodeError> {
    let info = match node.info().await {
        Ok(info) => info,
        // The node's own state is required: a denial of it means the credential doesn't work here.
        Err(NodeError::Denied(m)) => return Err(NodeError::Refused(m)),
        Err(e) => return Err(e),
    };
    let mut unavailable = Vec::new();
    let u = &mut unavailable;
    let balance = optional(allowed, Call::Balance, "balance", u, node.balance()).await?;
    let channels = optional(allowed, Call::Channels, "channels", u, node.channels()).await?;
    let pending = optional(
        allowed,
        Call::PendingChannels,
        "pending",
        u,
        node.pending_channels(),
    )
    .await?;
    let closed = optional(
        allowed,
        Call::ClosedChannels,
        "closed",
        u,
        node.closed_channels(),
    )
    .await?;
    Ok(Fetched {
        node: info,
        balance,
        channels,
        pending,
        closed,
        unavailable,
    })
}

/// Keep the channel txs this round's lists name (D48, `crate::lightning::channels`): bound to the node
/// first (another node's rows go), then upserted — through the write gate like every DB step.
/// A failure is logged and the next round tries again; nothing is shown for it.
///
/// Borrowing: `fetched` is only *read* (`&Fetched`) — the rows are new owned values built from
/// it, moved into the blocking step — so the caller still owns the lists and publishes them.
async fn store_channel_txs(db: &HistoryDb, pubkey: &str, fetched: &Fetched) {
    let rows = crate::lightning::channels::from_node(
        fetched.channels.as_deref(),
        fetched.pending.as_ref(),
        fetched.closed.as_deref(),
    );
    if rows.is_empty() {
        return;
    }
    let key = pubkey.to_string();
    let step = db
        .run(move |c| {
            crate::lightning::store::bind_node(c, &key)?;
            crate::lightning::channels::store(c, &key, &rows)
        })
        .await;
    if let Err(history::DbStop::Failed(e)) = step {
        eprintln!("lightning: the channel transactions couldn't be stored yet: {e}");
    }
}

/// A poll task's parts: the node, what its credential allows, where it publishes and writes.
pub struct Poll<N: LightningNode> {
    pub node: N,
    pub allowed: Allowed,
    pub hub: Arc<Hub>,
    pub generation: u64,
    pub timing: Timing,
    pub db: HistoryDb,
    /// Forget the stored history first (a rescan from scratch).
    pub fresh: bool,
}

/// Whether an unavailable feature is one of the history lists (replaced by each history sync).
fn is_history_feature(feature: &str) -> bool {
    history::Kind::ALL.iter().any(|k| k.name() == feature)
}

impl<N: LightningNode> Poll<N> {
    /// The poll loop: fetch at once, then every [`Timing::refresh`] (every
    /// [`Timing::catch_up`] while the payment history is still coming); offline → retry with
    /// backoff (the last data stays); the node refusing the credential → "refused", retried
    /// slowly. A round publishes the node, channels and balance as soon as the snapshot is
    /// fetched, before the history sync starts, then publishes the history summary and latest
    /// movements when that sync returns; a failed sync keeps the snapshot and shows offline or
    /// refused. Ends only when its task is aborted (a config save, a rescan, Lock). Generic over
    /// the node: see [`LightningNode`].
    ///
    /// Ownership: `run` takes `self` by value — the task owns its node, its hub handle and its
    /// DB handle for as long as it lives; nothing outside can reach into it but the abort.
    pub async fn run(self) {
        let Poll {
            node,
            allowed,
            hub,
            generation,
            timing,
            db,
            fresh,
        } = self;
        if fresh
            && db
                .run(|c| crate::lightning::store::forget(c).map(|_| ()))
                .await
                .is_err()
        {
            return; // stale already, or the DB refused: a later rescan tries again
        }
        let mut sync = SyncState::default();
        let mut backoff = timing.backoff_min;
        loop {
            let round = async {
                let fetched = fetch_all(&node, allowed).await?;
                let pubkey = history::check_pubkey(&fetched.node.pubkey);
                if let Ok(pubkey) = &pubkey {
                    store_channel_txs(&db, pubkey, &fetched).await;
                }
                let Fetched {
                    node: info,
                    balance,
                    channels,
                    pending,
                    closed,
                    unavailable,
                } = fetched;
                // Publish the snapshot before the history sync: the first sync can take
                // minutes, and the page already handles `history` and `latest` being absent
                // or from the previous round.
                hub.update(generation, |v| {
                    v.state = if info.synced_to_chain {
                        State::Connected
                    } else {
                        State::Syncing
                    };
                    v.error = None;
                    v.retry_at = None;
                    v.last_contact = Some(crate::chain::provider::unix_now());
                    v.node = Some(info);
                    v.balance = balance;
                    v.channels = channels;
                    v.pending = pending;
                    v.closed = closed;
                    // Snapshot-unavailable reasons replace the last round's; history reasons
                    // stay until this round's sync replaces them.
                    v.unavailable.retain(|u| is_history_feature(u.feature));
                    v.unavailable.splice(0..0, unavailable);
                });
                let synced = match pubkey {
                    Ok(pubkey) => history::sync(&node, allowed, &db, &pubkey, &mut sync).await?,
                    Err(e) => history::Synced {
                        summary: None,
                        latest: Vec::new(),
                        unavailable: vec![Unavailable {
                            feature: "payments",
                            reason: format!("Your node's identity couldn't be read ({e})."),
                        }],
                        more: false,
                    },
                };
                Ok::<_, NodeError>(synced)
            };
            let wait = match round.await {
                Ok(synced) => {
                    backoff = timing.backoff_min;
                    let wait = if synced.more {
                        timing.catch_up
                    } else {
                        timing.refresh
                    };
                    hub.update(generation, |v| {
                        v.last_contact = Some(crate::chain::provider::unix_now());
                        v.history = synced.summary;
                        v.latest = synced.latest;
                        v.unavailable.retain(|u| !is_history_feature(u.feature));
                        v.unavailable.extend(synced.unavailable);
                    });
                    wait
                }
                Err(NodeError::Refused(m)) => {
                    hub.update(generation, |v| {
                        v.state = State::Refused;
                        v.error = Some(format!(
                            "Your node refused the {}: {m}. {}",
                            allowed.credential_noun(),
                            allowed.renew_hint()
                        ));
                        v.retry_at = Some(
                            crate::chain::provider::unix_now() + timing.refused_retry.as_secs(),
                        );
                    });
                    timing.refused_retry
                }
                Err(e) => {
                    sync.node_was_away();
                    let wait = backoff;
                    backoff = (backoff * 2).min(timing.backoff_max);
                    hub.update(generation, |v| {
                        v.state = State::Offline;
                        v.error = Some(e.to_string());
                        v.retry_at = Some(crate::chain::provider::unix_now() + wait.as_secs());
                    });
                    wait
                }
            };
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests;
