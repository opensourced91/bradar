use super::*;
use crate::lightning::history::{InvoiceStatus, PaymentStatus};
use crate::lightning::store;
use crate::testing::fake_lnd::demo_node;
use crate::util::TempPath;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A test-only 2 MiB answer cap: a page of `kind` starting below `below_offset` that asks for
/// more than `above_max` entries fails as too large.
#[derive(Clone, Copy)]
struct TooLargePage {
    kind: &'static str,
    below_offset: u64,
    above_max: u32,
}

/// An in-memory node: answers from a fixed snapshot, or fails as told; its payments and
/// invoices are paged the way LND documents it. The poll loop can't tell it from LND —
/// that is the point of the trait.
struct MemoryNode {
    info: Mutex<Result<NodeInfo, NodeError>>,
    channels: Result<Vec<Channel>, NodeError>,
    calls: AtomicUsize,
    payments: Mutex<Vec<Payment>>,
    invoices: Mutex<Vec<Invoice>>,
    /// Every page asked for, in order.
    pages: Mutex<Vec<(&'static str, PageRequest)>>,
    /// Answer pages that repeat the offset (not exclusive): a node this app can't page.
    bad_paging: AtomicBool,
    /// Test-only: a page matching this rule fails with [`NodeError::TooLarge`].
    too_large: Mutex<Option<TooLargePage>>,
    /// This node's payments use Core Lightning's grouped-payment history.
    grouped: AtomicBool,
}

impl MemoryNode {
    fn new() -> Self {
        let demo = demo_node();
        MemoryNode {
            info: Mutex::new(Ok(demo.info)),
            channels: Ok(demo.channels),
            calls: AtomicUsize::new(0),
            payments: Mutex::new(Vec::new()),
            invoices: Mutex::new(Vec::new()),
            pages: Mutex::new(Vec::new()),
            bad_paging: AtomicBool::new(false),
            too_large: Mutex::new(None),
            grouped: AtomicBool::new(false),
        }
    }
    fn count(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
    fn pages(&self) -> Vec<(&'static str, PageRequest)> {
        locked(&self.pages).clone()
    }
    fn check_too_large(&self, kind: &'static str, page: PageRequest) -> Result<(), NodeError> {
        if let Some(rule) = *locked(&self.too_large)
            && rule.kind == kind
            && page.offset < rule.below_offset
            && page.max > rule.above_max
        {
            return Err(NodeError::TooLarge(
                "your node's answer is larger than 2 MiB".into(),
            ));
        }
        Ok(())
    }
}

/// LND's paging over `list`: exclusive offset, ascending; reversed = the `max` entries just
/// before the offset (offset 0 = the newest).
fn page_of<T: Clone>(list: &[T], index: impl Fn(&T) -> u64, req: PageRequest, bad: bool) -> Vec<T> {
    let mut sorted = list.to_vec();
    sorted.sort_by_key(&index);
    let max = req.max as usize;
    if bad {
        return sorted
            .into_iter()
            .filter(|e| index(e) >= req.offset)
            .take(max)
            .collect();
    }
    if req.reversed {
        let before: Vec<T> = sorted
            .into_iter()
            .filter(|e| req.offset == 0 || index(e) < req.offset)
            .collect();
        before[before.len().saturating_sub(max)..].to_vec()
    } else {
        sorted
            .into_iter()
            .filter(|e| index(e) > req.offset)
            .take(max)
            .collect()
    }
}

impl LightningNode for Arc<MemoryNode> {
    fn history_mode(&self) -> HistoryMode {
        let grouped = self.grouped.load(Ordering::SeqCst);
        HistoryMode {
            backwards: !grouped,
            absence_is_canceled: !grouped,
            absence_marks_deleted: grouped,
            grouped_payments: grouped,
            invoice_page_max: if grouped {
                history::CLN_INVOICE_PAGE_MAX
            } else {
                history::PAGE_MAX
            },
        }
    }

    async fn info(&self) -> Result<NodeInfo, NodeError> {
        self.count();
        locked(&self.info).clone()
    }
    async fn channels(&self) -> Result<Vec<Channel>, NodeError> {
        self.count();
        self.channels.clone()
    }
    async fn pending_channels(&self) -> Result<PendingChannels, NodeError> {
        self.count();
        Ok(demo_node().pending)
    }
    async fn closed_channels(&self) -> Result<Vec<ClosedChannel>, NodeError> {
        self.count();
        Err(NodeError::Denied("permission denied".into()))
    }
    async fn balance(&self) -> Result<ChannelBalance, NodeError> {
        self.count();
        Ok(demo_node().balance)
    }
    async fn payments(&self, page: PageRequest) -> Result<Vec<Payment>, NodeError> {
        self.count();
        locked(&self.pages).push(("payments", page));
        self.check_too_large("payments", page)?;
        let bad = self.bad_paging.load(Ordering::SeqCst);
        Ok(page_of(&locked(&self.payments), |p| p.index, page, bad))
    }
    async fn invoices(&self, page: PageRequest) -> Result<Vec<Invoice>, NodeError> {
        self.count();
        locked(&self.pages).push(("invoices", page));
        self.check_too_large("invoices", page)?;
        let bad = self.bad_paging.load(Ordering::SeqCst);
        Ok(page_of(&locked(&self.invoices), |i| i.index, page, bad))
    }
}

const T0: i64 = 1_700_000_000;

/// D50: an announced uri's kind — IPs parsed by `std::net`, a v3 onion by D29's rule,
/// everything else (a name, an old onion, no port, garbage) "other".
#[test]
fn announced_addresses_are_told_apart_by_kind() {
    let key = format!("02{}", "ab".repeat(32));
    let onion = crate::testing::fake_lnd::FAKE_NODE_ONION;
    for (uri, kind) in [
        (format!("{key}@203.0.113.7:9735"), AddressKind::Ipv4),
        (format!("{key}@[2001:db8::7]:9735"), AddressKind::Ipv6),
        (format!("{key}@{onion}:9735"), AddressKind::Onion),
        (
            format!("{key}@{}:9735", onion.to_uppercase()),
            AddressKind::Onion,
        ),
        (format!("{onion}:9735"), AddressKind::Onion),
        (format!("{key}@{onion}"), AddressKind::Other),
        (
            format!("{key}@expyuzz4wqqyqhjn.onion:9735"),
            AddressKind::Other,
        ),
        (format!("{key}@node.example.com:9735"), AddressKind::Other),
        (format!("{key}@2001:db8::7:9735"), AddressKind::Other),
        (format!("{key}@203.0.113.7"), AddressKind::Other),
        (format!("{key}@999.1.1.1:9735"), AddressKind::Other),
        (format!("{key}@{onion}:99999"), AddressKind::Other),
        (String::new(), AddressKind::Other),
        ("@".to_string(), AddressKind::Other),
    ] {
        assert_eq!(AddressKind::of_uri(&uri), kind, "{uri}");
    }
    let counts = AddressCounts::of_uris(["1.2.3.4:1", "[::1]:2", "x"]);
    assert_eq!(
        (counts.ipv4, counts.ipv6, counts.other, counts.clearnet()),
        (1, 1, 1, 2)
    );
}

fn payment(index: u64, status: PaymentStatus) -> Payment {
    Payment {
        index,
        hash: format!("{:064x}", 1_000 + index),
        amount_msat: 1_000 * index,
        fee_msat: 1,
        status,
        created: T0 + index as i64,
        settled: None,
        destination: None,
        groupid: None,
    }
}

fn invoice(index: u64, status: InvoiceStatus) -> Invoice {
    Invoice {
        index,
        hash: format!("{:064x}", 2_000 + index),
        amount_msat: 5_000,
        status,
        created: T0 + index as i64,
        settled: (status == InvoiceStatus::Settled).then_some(T0 + index as i64 + 1),
        expires: i64::MAX / 2, // never, for these tests
        memo: Some(format!("invoice {index}")),
        keysend: false,
        route_hints: 0,
    }
}

fn expired_open_invoice(index: u64) -> Invoice {
    Invoice {
        expires: T0 + 3_600,
        ..invoice(index, InvoiceStatus::Open)
    }
}

fn fast() -> Timing {
    Timing {
        refresh: Duration::from_millis(30),
        backoff_min: Duration::from_millis(10),
        backoff_max: Duration::from_millis(40),
        refused_retry: Duration::from_millis(50),
        catch_up: Duration::from_millis(5),
    }
}

/// A fresh `history.db` for a test (the guard first: it drops last).
/// A fresh hub and the history writer for its current generation over `db`. Keep the hub
/// bound for the whole test, as the writer reports to it.
fn history_fixture(db: &Arc<Mutex<Connection>>) -> (Arc<Hub>, HistoryDb) {
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    let history = HistoryDb::new(Arc::clone(db), Arc::clone(&hub), generation);
    (hub, history)
}

fn test_db(tag: &str) -> (TempPath, Arc<Mutex<Connection>>) {
    let path = TempPath::db(&format!("lightning_{tag}"));
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    (path, Arc::new(Mutex::new(conn)))
}

/// A poll task for `node` at a new generation of `hub`.
fn spawn_poll(
    node: &Arc<MemoryNode>,
    hub: &Arc<Hub>,
    db: &Arc<Mutex<Connection>>,
    allowed: Allowed,
    fresh: bool,
) -> tokio::task::JoinHandle<()> {
    let generation = hub.reset(State::Connecting);
    tokio::spawn(
        Poll {
            node: Arc::clone(node),
            allowed,
            hub: Arc::clone(hub),
            generation,
            timing: fast(),
            db: HistoryDb::new(Arc::clone(db), Arc::clone(hub), generation),
            fresh,
        }
        .run(),
    )
}

async fn wait_for(hub: &Hub, what: &str, ready: impl Fn(&LightningView) -> bool) -> LightningView {
    for _ in 0..1000 {
        let v = hub.view();
        if ready(&v) {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("timed out waiting for {what}: {:?}", hub.view());
}

fn rows(db: &Arc<Mutex<Connection>>, table: &str) -> i64 {
    locked(db)
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn invoice_status(db: &Arc<Mutex<Connection>>, index: u64) -> String {
    locked(db)
        .query_row(
            "SELECT status FROM ln_invoices WHERE idx = ?1",
            [index],
            |r| r.get(0),
        )
        .unwrap()
}

fn payment_status(db: &Arc<Mutex<Connection>>, index: u64) -> String {
    locked(db)
        .query_row(
            "SELECT status FROM ln_payments WHERE idx = ?1",
            [index],
            |r| r.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn the_loop_fetches_marks_denied_features_and_goes_offline_and_back() {
    let (_path, db) = test_db("loop");
    let node = Arc::new(MemoryNode::new());
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    let v = wait_for(&hub, "connected", |v| {
        v.state == State::Connected && v.history.is_some()
    })
    .await;
    assert_eq!(v.node.as_ref().unwrap().alias, "fake-node");
    assert_eq!(v.channels.as_ref().unwrap().len(), 3);
    assert!(v.closed.is_none());
    assert_eq!(v.unavailable[0].feature, "closed");
    assert!(v.last_contact.is_some() && v.error.is_none());
    let summary = v.history.expect("a history summary");
    assert_eq!((summary.payments, summary.invoices), (0, 0));

    // The node goes away: offline, with the last data kept and a retry time.
    *locked(&node.info) = Err(NodeError::Unreachable("tor: host unreachable".into()));
    let v = wait_for(&hub, "offline", |v| v.state == State::Offline).await;
    assert_eq!(v.error.as_deref(), Some("tor: host unreachable"));
    assert!(v.retry_at.is_some() && v.channels.is_some());

    // And back: connected again, the error gone.
    *locked(&node.info) = Ok(demo_node().info);
    let v = wait_for(&hub, "connected again", |v| v.state == State::Connected).await;
    assert!(v.error.is_none() && v.retry_at.is_none());
    task.abort();
}

#[tokio::test]
async fn a_subset_macaroon_skips_the_calls_it_does_not_allow() {
    use crate::testing::fake_lnd::{bake, uri_ops};
    let allowed = macaroon::check(&bake(
        &uri_ops(&[macaroon::GET_INFO, macaroon::CHANNEL_BALANCE]),
        &[],
    ))
    .unwrap();
    let node = Arc::new(MemoryNode::new());
    let fetched = fetch_all(&node, allowed).await.unwrap();
    assert_eq!(
        node.calls.load(Ordering::SeqCst),
        2,
        "only GetInfo and ChannelBalance are called"
    );
    assert!(fetched.balance.is_some() && fetched.channels.is_none());
    let features: Vec<_> = fetched.unavailable.iter().map(|u| u.feature).collect();
    assert_eq!(features, ["channels", "pending", "closed"]);
    assert!(
        fetched.unavailable[0]
            .reason
            .contains("doesn't allow ListChannels")
    );
}

/// A macaroon baked for the first five calls: channels as before, no payment or invoice
/// is asked for, and both lists say which call is missing.
#[tokio::test]
async fn a_five_call_macaroon_reads_no_payments_and_says_so() {
    use crate::testing::fake_lnd::{bake, uri_ops};
    let allowed = macaroon::check(&bake(&uri_ops(&macaroon::CALLS[..5]), &[])).unwrap();
    let (_path, db) = test_db("five");
    let node = Arc::new(MemoryNode::new());
    locked(&node.payments).push(payment(1, PaymentStatus::Succeeded));
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, allowed, false);
    let v = wait_for(&hub, "connected", |v| {
        v.state == State::Connected
            && v.unavailable.iter().any(|u| u.feature == "payments")
            && v.unavailable.iter().any(|u| u.feature == "invoices")
    })
    .await;
    task.abort();
    assert!(node.pages().is_empty(), "no ListPayments / ListInvoices");
    assert!(v.history.is_none() && v.channels.is_some());
    let missing: Vec<_> = v
        .unavailable
        .iter()
        .filter(|u| u.feature == "payments" || u.feature == "invoices")
        .map(|u| u.reason.as_str())
        .collect();
    assert_eq!(missing.len(), 2);
    assert!(
        missing[0].contains("doesn't allow ListPayments"),
        "{missing:?}"
    );
    assert!(
        missing[1].contains("doesn't allow ListInvoices"),
        "{missing:?}"
    );
    assert_eq!(rows(&db, "ln_payments"), 0);
}

#[tokio::test]
async fn a_denied_get_info_or_a_refused_macaroon_is_refused() {
    let (_path, db) = test_db("refused");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.info) = Err(NodeError::Denied("permission denied".into()));
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    let v = wait_for(&hub, "refused", |v| v.state == State::Refused).await;
    assert!(v.error.unwrap().contains(macaroon::BAKE_COMMAND));
    task.abort();
}

/// The first sync over several rounds: the newest page first (reversed from offset 0),
/// then older pages before the lowest stored index until a short page; then new entries
/// after the highest. Progress shows while loading.
#[tokio::test]
async fn the_first_sync_pages_back_across_rounds_then_forwards() {
    let (_path, db) = test_db("first_sync");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=23)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    *locked(&node.invoices) = (1..=3)
        .map(|i| invoice(i, InvoiceStatus::Settled))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    // Round 1: 5 pages of 5 payments budget — 4 full pages + the short last one = all 23.
    let one = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let back: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(k, _)| *k == "payments")
        .map(|(_, p)| (p.offset, p.reversed))
        .collect();
    assert_eq!(
        back,
        [(0, true), (19, true), (14, true), (9, true), (4, true)]
    );
    let summary = one.summary.unwrap();
    assert_eq!((summary.payments, summary.invoices), (23, 3));
    assert!(!one.more && !summary.loading, "the beginning was reached");
    assert_eq!(one.latest.len(), 3);
    // New payments come: the next round asks after the highest index, forwards.
    locked(&node.payments).extend((24..=26).map(|i| payment(i, PaymentStatus::Succeeded)));
    locked(&node.pages).clear();
    let two = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(
        node.pages()[0],
        (
            "payments",
            PageRequest {
                offset: 24,
                max: 1,
                reversed: true
            }
        ),
        "the one-entry numbering check at the stored top comes first"
    );
    assert_eq!(
        node.pages()[1],
        (
            "payments",
            PageRequest {
                offset: 23,
                max: 5,
                reversed: false
            }
        )
    );
    assert_eq!(two.summary.unwrap().payments, 26);
    assert_eq!(rows(&db, "ln_payments"), 26);
}

/// More than a round's budget: the round stops with `more` (the loop comes back soon) and
/// the view says it is still loading; the next rounds finish it.
#[tokio::test]
async fn a_long_history_takes_several_rounds_and_says_loading() {
    let (_path, db) = test_db("long");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=60)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    let first = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(first.more && first.summary.as_ref().unwrap().loading);
    assert_eq!(first.summary.unwrap().payments, 25);
    let mut rounds = 1;
    loop {
        let s = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
        rounds += 1;
        if !s.more {
            assert_eq!(s.summary.unwrap().payments, 60);
            break;
        }
    }
    assert_eq!(rounds, 3);
}

/// In flight → succeeded, open → settled: the re-read of unfinished entries picks the
/// change up in place, starting from the lowest unfinished index.
#[tokio::test]
async fn unfinished_entries_are_read_again_until_final() {
    let (_path, db) = test_db("reread");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=12)
        .map(|i| {
            let status = if i == 3 {
                PaymentStatus::InFlight
            } else {
                PaymentStatus::Succeeded
            };
            payment(i, status)
        })
        .collect();
    *locked(&node.invoices) = vec![
        invoice(1, InvoiceStatus::Settled),
        invoice(2, InvoiceStatus::Open),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let status = |table: &str, idx: u64| -> String {
        locked(&db)
            .query_row(
                &format!("SELECT status FROM {table} WHERE idx = ?1"),
                [idx],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(status("ln_payments", 3), "in_flight");
    assert_eq!(status("ln_invoices", 2), "open");
    // The node finishes them.
    locked(&node.payments)[2].status = PaymentStatus::Succeeded;
    {
        let mut invoices = locked(&node.invoices);
        invoices[1].status = InvoiceStatus::Settled;
        invoices[1].settled = Some(T0 + 99);
    }
    locked(&node.pages).clear();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(
        node.pages().contains(&(
            "payments",
            PageRequest {
                offset: 2,
                max: 2,
                reversed: false
            }
        )),
        "re-read from just before the lowest unfinished: {:?}",
        node.pages()
    );
    assert_eq!(status("ln_payments", 3), "succeeded");
    assert_eq!(status("ln_invoices", 2), "settled");
    assert!(
        synced
            .latest
            .iter()
            .any(|m| m.kind == "received" && m.time == T0 + 99)
    );
    // Nothing unfinished: the next round re-reads nothing.
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let pages = node.pages();
    assert!(
        !pages.iter().any(|(k, p)| *k == "payments" && p.offset < 12)
            && !pages.iter().any(|(k, p)| *k == "invoices" && p.offset < 2),
        "only the forward pages after the highest index: {pages:?}"
    );
}

/// One old open invoice with 600 newer entries costs a reread of a few entries, not a full
/// page: the page asks through the last unfinished index within one page plus one more entry.
#[tokio::test]
async fn an_old_open_invoice_costs_a_reread_of_a_few_entries() {
    let (_path, db) = test_db("old_open_invoice");
    let node = Arc::new(MemoryNode::new());
    let mut invoices = vec![invoice(1, InvoiceStatus::Open)];
    invoices.extend((2..=601).map(|i| invoice(i, InvoiceStatus::Settled)));
    *locked(&node.invoices) = invoices;
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(500, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    assert_eq!(rows(&db, "ln_invoices"), 601);
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 602,
                max: 1,
                reversed: true,
            },
            PageRequest {
                offset: 601,
                max: 500,
                reversed: false,
            },
            PageRequest {
                offset: 0,
                max: 2,
                reversed: false,
            },
        ],
        "the numbering check, one newer page and a two-entry reread of the one old open invoice"
    );
    assert_eq!(invoice_status(&db, 1), "open");
}

/// Reread pages cover gaps in the node's indexes and several open entries within one page;
/// absence is still proven from the first unfinished index through the page's last index
/// (canceled for LND), while open entries beyond it stay open. A deleted open invoice is
/// canceled, a settled one is updated, and no other row changes.
#[tokio::test]
async fn a_reread_with_gaps_and_several_open_entries_keeps_its_absence_proof() {
    let (_path, db) = test_db("reread_gaps");
    let node = Arc::new(MemoryNode::new());
    let gaps = [
        2, 5, 6, 7, 20, 21, 22, 23, 24, 25, 38, 39, 41, 46, 47, 48, 49,
    ];
    *locked(&node.invoices) = (1..=100)
        .filter(|i| !gaps.contains(i))
        .map(|i| {
            let status = if matches!(i, 3 | 40 | 44 | 90) {
                InvoiceStatus::Open
            } else {
                InvoiceStatus::Settled
            };
            invoice(i, status)
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(50, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    let before = rows(&db, "ln_invoices");
    assert_eq!(
        (invoice_status(&db, 3), invoice_status(&db, 40)),
        ("open".into(), "open".into())
    );
    assert_eq!(
        (invoice_status(&db, 44), invoice_status(&db, 90)),
        ("open".into(), "open".into())
    );
    {
        let mut invoices = locked(&node.invoices);
        invoices.retain(|inv| inv.index != 40);
        let settled = invoices
            .iter_mut()
            .find(|inv| inv.index == 44)
            .expect("open invoice 44");
        settled.status = InvoiceStatus::Settled;
        settled.settled = Some(T0 + 500);
    }
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(
        (
            invoice_status(&db, 3),
            invoice_status(&db, 40),
            invoice_status(&db, 44),
            invoice_status(&db, 90),
        ),
        (
            "open".into(),
            "canceled".into(),
            "settled".into(),
            "open".into(),
        ),
        "open 3 and 90 stay, deleted 40 cancels, settled 44 updates"
    );
    assert_eq!(rows(&db, "ln_invoices"), before, "no other row changes");
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages[0],
        PageRequest {
            offset: 101,
            max: 1,
            reversed: true,
        },
        "the numbering check at the stored top comes first"
    );
    assert_eq!(
        invoice_pages[2..],
        [
            PageRequest {
                offset: 2,
                max: 43,
                reversed: false,
            },
            PageRequest {
                offset: 89,
                max: 2,
                reversed: false,
            },
        ],
        "the reread covers through open 44 (44 - 3 + 2), then through open 90"
    );
}

/// Open entries more than a page apart are each reread by their own small page in the same
/// round, without asking for a full page for the first one.
#[tokio::test]
async fn reread_reaches_open_entries_more_than_a_page_apart() {
    let (_path, db) = test_db("reread_apart");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=15)
        .map(|i| {
            let status = if matches!(i, 1 | 12) {
                InvoiceStatus::Open
            } else {
                InvoiceStatus::Settled
            };
            invoice(i, status)
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 16,
                max: 1,
                reversed: true,
            },
            PageRequest {
                offset: 15,
                max: 5,
                reversed: false,
            },
            PageRequest {
                offset: 0,
                max: 2,
                reversed: false,
            },
            PageRequest {
                offset: 11,
                max: 2,
                reversed: false,
            },
        ],
        "the numbering check, the newer page and one two-entry reread page for each open entry"
    );
    assert_eq!(invoice_status(&db, 1), "open");
    assert_eq!(invoice_status(&db, 12), "open");
}

/// A small reread page answered over 2 MiB halves only the request, down to one entry,
/// without shrinking the kind's page size; both open entries are still reached and stay open.
/// Regression test for the small-reread halving in `fetch_page`.
#[tokio::test]
async fn a_small_invoice_reread_over_two_megabytes_halves_only_itself() {
    let (_path, db) = test_db("small_reread_too_large_invoices");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=60)
        .map(|i| {
            let status = if matches!(i, 1 | 40) {
                InvoiceStatus::Open
            } else {
                InvoiceStatus::Settled
            };
            invoice(i, status)
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(50, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    assert_eq!(rows(&db, "ln_invoices"), 60);

    *locked(&node.too_large) = Some(TooLargePage {
        kind: "invoices",
        below_offset: 60,
        above_max: 15,
    });
    locked(&node.pages).clear();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(
        (invoice_status(&db, 1), invoice_status(&db, 40)),
        ("open".into(), "open".into()),
        "the halved rereads reached both open invoices"
    );
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| (page.offset, page.max))
        .collect();
    assert_eq!(
        invoice_pages,
        [(61, 1), (60, 50), (0, 41), (0, 20), (0, 10), (39, 2)],
        "the numbering check at the stored top, the newer page and the oversized reread halving only itself to reach open 1 and 40"
    );

    *locked(&node.too_large) = None;
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| (page.offset, page.max))
        .collect();
    assert_eq!(
        invoice_pages,
        [(60, 50), (0, 41)],
        "the next newer page still asks the full 50-entry page size"
    );
}

/// The same small-reread halving on the grouped-payment path (`fetch_payment_page`): the
/// halved reread still reaches both open groups and leaves the kind's page size at 50.
/// Regression test for the small-reread halving in `fetch_payment_page`.
#[tokio::test]
async fn a_small_payment_reread_over_two_megabytes_halves_only_itself() {
    let (_path, db) = test_db("small_reread_too_large_payments");
    let node = Arc::new(MemoryNode::new());
    node.grouped.store(true, Ordering::SeqCst);
    *locked(&node.payments) = (1..=60)
        .map(|i| {
            let status = if matches!(i, 1 | 40) {
                PaymentStatus::InFlight
            } else {
                PaymentStatus::Succeeded
            };
            Payment {
                groupid: Some(i),
                ..payment(i, status)
            }
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(50, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    assert_eq!(rows(&db, "ln_payments"), 60);

    *locked(&node.too_large) = Some(TooLargePage {
        kind: "payments",
        below_offset: 60,
        above_max: 15,
    });
    locked(&node.pages).clear();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(
        (payment_status(&db, 1), payment_status(&db, 40)),
        ("in_flight".into(), "in_flight".into()),
        "the halved rereads reached both open payments"
    );
    let payment_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "payments")
        .map(|(_, page)| (page.offset, page.max))
        .collect();
    assert_eq!(
        payment_pages,
        [(0, 1), (60, 50), (0, 41), (0, 20), (0, 10), (39, 2)],
        "the numbering check, the newer page and the oversized reread halving only itself to reach open 1 and 40"
    );

    *locked(&node.too_large) = None;
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let payment_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "payments")
        .map(|(_, page)| (page.offset, page.max))
        .collect();
    assert_eq!(
        payment_pages,
        [(60, 50), (0, 41)],
        "the next newer page still asks the full 50-entry page size"
    );
}

/// LND stores an accepted hold invoice as `Open`: expiry doesn't stop its later settlement
/// from being synchronized and shown as received.
#[tokio::test]
async fn an_expired_accepted_hold_invoice_is_reread_when_settled() {
    let (_path, db) = test_db("expired_accepted_settled");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = vec![expired_open_invoice(1)];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "open");

    // ACCEPTED -> SETTLED at the same add index, after the invoice's expiry.
    {
        let mut invoices = locked(&node.invoices);
        invoices[0].status = InvoiceStatus::Settled;
        invoices[0].settled = Some(T0 + 7_200);
    }
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "settled");
    assert!(
        synced
            .latest
            .iter()
            .any(|m| m.kind == "received" && m.time == T0 + 7_200)
    );
}

/// The canceled counterpart: an expired accepted hold invoice reaches its terminal state too.
#[tokio::test]
async fn an_expired_accepted_hold_invoice_is_reread_when_canceled() {
    let (_path, db) = test_db("expired_accepted_canceled");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = vec![expired_open_invoice(1)];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "open");

    // ACCEPTED -> CANCELED at the same add index, with no newer invoice to fetch.
    locked(&node.invoices)[0].status = InvoiceStatus::Canceled;
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "canceled");
}

/// Ordinary expired invoices are also reread until LND reports CANCELED. With 27 of them and
/// five-entry pages, one round rereads at most REREAD_PAGES pages; the next round finishes.
#[tokio::test]
async fn expired_open_invoices_finish_canceled_within_the_reread_budget() {
    let (_path, db) = test_db("expired_reread_budget");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=27).map(expired_open_invoice).collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    assert_eq!(rows(&db, "ln_invoices"), 27);
    let invoice_pages = || {
        node.pages()
            .into_iter()
            .filter(|(kind, _)| *kind == "invoices")
            .map(|(_, page)| page)
            .collect::<Vec<_>>()
    };

    for invoice in locked(&node.invoices).iter_mut() {
        invoice.status = InvoiceStatus::Canceled;
    }
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let pages = invoice_pages();
    assert_eq!(
        pages[0],
        PageRequest {
            offset: 27,
            max: 5,
            reversed: false
        },
        "the newer-entry page"
    );
    let reread = &pages[1..];
    assert_eq!(reread.len(), history::REREAD_PAGES);
    assert_eq!(
        reread.iter().map(|p| p.offset).collect::<Vec<_>>(),
        [0, 5, 10, 15, 20]
    );
    assert!(reread.iter().all(|p| p.max == 5 && !p.reversed));
    let open: i64 = locked(&db)
        .query_row(
            "SELECT COUNT(*) FROM ln_invoices WHERE status = 'open'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(open, 2, "the remaining invoices wait for the next round");

    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let pages = invoice_pages();
    assert_eq!(
        pages.iter().map(|p| p.offset).collect::<Vec<_>>(),
        [27, 25],
        "one newer-entry page and the final reread page"
    );
    let canceled: i64 = locked(&db)
        .query_row(
            "SELECT COUNT(*) FROM ln_invoices WHERE status = 'canceled'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(canceled, 27);
}

/// LND deletes canceled invoices. A checked reread page that proves an open invoice is gone
/// finishes its stored row. It leaves the unfinished rotation; while it is the highest stored
/// invoice, the separate canceled-top reread watches for native SQLite reusing its index.
#[tokio::test]
async fn a_deleted_open_invoice_is_canceled_and_not_reread_as_unfinished() {
    let (_path, db) = test_db("deleted_invoice");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = vec![invoice(1, InvoiceStatus::Open)];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "open");

    locked(&node.invoices).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "canceled");

    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 1,
                max: 5,
                reversed: false,
            },
            PageRequest {
                offset: 2,
                max: 25,
                reversed: true,
            },
        ],
        "the newer-entry page and the canceled-top reread, but no unfinished reread"
    );
}

/// Native SQLite can reuse the highest deleted invoice index. The replacement has a different
/// payment hash, so it must replace the canceled row and appear as a received payment.
#[tokio::test]
async fn a_reused_highest_invoice_index_is_discovered() {
    let (_path, db) = test_db("reused_invoice_index");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = vec![
        invoice(1, InvoiceStatus::Settled),
        invoice(2, InvoiceStatus::Settled),
        invoice(3, InvoiceStatus::Canceled),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 3), "canceled");

    let mut replacement = invoice(3, InvoiceStatus::Settled);
    replacement.hash = format!("{:064x}", 9_999);
    replacement.amount_msat = 123_456;
    replacement.created = T0 + 10;
    replacement.settled = Some(T0 + 11);
    replacement.memo = Some("replacement invoice".into());
    {
        let mut invoices = locked(&node.invoices);
        invoices.retain(|invoice| invoice.index != 3);
        invoices.push(replacement.clone());
    }
    locked(&node.pages).clear();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 3,
                max: 1,
                reversed: true,
            },
            PageRequest {
                offset: 3,
                max: 5,
                reversed: false,
            },
            PageRequest {
                offset: 4,
                max: 25,
                reversed: true,
            },
        ],
        "the numbering check anchored at settled invoice 2 matches on its one-entry page, then the newer page and the canceled top's one reversed reread that includes index 3",
    );

    let stored: (String, String, u64, Option<i64>) = locked(&db)
        .query_row(
            "SELECT payment_hash, status, amount_msat, settled FROM ln_invoices WHERE idx = 3",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        (
            replacement.hash.clone(),
            "settled".into(),
            replacement.amount_msat,
            replacement.settled,
        ),
        "invoice pages requested after reuse: {:?}",
        node.pages(),
    );
    let history_page = store::list(
        &locked(&db),
        &pubkey,
        &store::ListQuery {
            filter: store::Filter::Received,
            cursor: None,
            limit: 100,
            failed: false,
        },
    )
    .unwrap();
    assert!(history_page.rows.iter().any(|movement| {
        movement.amount_msat == Some(replacement.amount_msat) && movement.memo == replacement.memo
    }));
    assert!(synced.latest.iter().any(|movement| {
        movement.kind == "received"
            && movement.amount_msat == Some(replacement.amount_msat)
            && movement.memo == replacement.memo
    }));

    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [PageRequest {
            offset: 3,
            max: 5,
            reversed: false,
        }],
        "a settled top has no canceled-top reread",
    );
}

/// The canceled-top page stays small even when the normal page is larger. Deleted indexes do
/// not occupy that page: a reused index below 29 deleted canceled rows is still returned.
#[tokio::test]
async fn canceled_top_reread_is_small_and_skips_a_long_deleted_run() {
    let (_path, db) = test_db("canceled_top_small_page");
    let node = Arc::new(MemoryNode::new());
    let mut initial: Vec<_> = (1..=3)
        .map(|index| invoice(index, InvoiceStatus::Settled))
        .collect();
    initial.extend((4..=32).map(|index| invoice(index, InvoiceStatus::Canceled)));
    *locked(&node.invoices) = initial;
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(50, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 32), "canceled");

    // Deleting 4..=32 leaves 3 as the node's highest old id, so native SQLite reuses 4.
    // The deleted run (29 rows) is longer than the 25-entry canceled-top page.
    let mut replacement = invoice(4, InvoiceStatus::Settled);
    replacement.hash = format!("{:064x}", 9_998);
    replacement.amount_msat = 654_321;
    replacement.created = T0 + 100;
    replacement.settled = Some(T0 + 101);
    replacement.memo = Some("below the deleted run".into());
    *locked(&node.invoices) = vec![
        invoice(1, InvoiceStatus::Settled),
        invoice(2, InvoiceStatus::Settled),
        invoice(3, InvoiceStatus::Settled),
        replacement.clone(),
    ];
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();

    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 4,
                max: 1,
                reversed: true,
            },
            PageRequest {
                offset: 32,
                max: 50,
                reversed: false,
            },
            PageRequest {
                offset: 33,
                max: 25,
                reversed: true,
            },
        ],
        "the numbering check anchored at settled invoice 3 matches on its one-entry page, then the fixed small page skips the deleted run and includes the reused index",
    );
    let stored: (String, String, u64) = locked(&db)
        .query_row(
            "SELECT payment_hash, status, amount_msat FROM ln_invoices WHERE idx = 4",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        stored,
        (replacement.hash, "settled".into(), replacement.amount_msat),
    );
}

/// An open top is covered by the ordinary unfinished reread, not the canceled-top reread.
#[tokio::test]
async fn an_open_top_invoice_has_no_canceled_top_reread() {
    let (_path, db) = test_db("open_top_invoice");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = vec![invoice(1, InvoiceStatus::Open)];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    locked(&node.pages).clear();

    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice_pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        invoice_pages,
        [
            PageRequest {
                offset: 2,
                max: 1,
                reversed: true,
            },
            PageRequest {
                offset: 1,
                max: 5,
                reversed: false,
            },
            PageRequest {
                offset: 0,
                max: 2,
                reversed: false,
            },
        ],
        "the numbering check, then only the newer page and the ordinary unfinished reread",
    );
}

/// A full page proves absence only through its last returned index. With one-entry pages,
/// the reread budget stops before invoice 7, which must stay open for the next round.
#[tokio::test]
async fn a_full_reread_page_leaves_invoices_beyond_its_last_index_open() {
    let (_path, db) = test_db("full_reread_page");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=7).map(|i| invoice(i, InvoiceStatus::Open)).collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(1, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }

    locked(&node.invoices).retain(|invoice| invoice.index != 2);
    state = SyncState::small(1, 1_000);
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 2), "canceled");
    assert_eq!(invoice_status(&db, 7), "open");
    let offsets: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page.offset)
        .collect();
    assert_eq!(offsets, [8, 7, 0, 1, 3, 4, 5]);
}

/// A short page reaches the end of the node's list: every stored open invoice from the
/// reread's first index onward that isn't in the page was deleted after cancellation.
#[tokio::test]
async fn a_short_reread_page_cancels_every_absent_open_invoice() {
    let (_path, db) = test_db("short_reread_page");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=5).map(|i| invoice(i, InvoiceStatus::Open)).collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }

    locked(&node.invoices).retain(|invoice| invoice.index == 1);
    state = SyncState::small(5, 1_000);
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 1), "open");
    for index in 2..=5 {
        assert_eq!(invoice_status(&db, index), "canceled", "invoice {index}");
    }
    let offsets: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "invoices")
        .map(|(_, page)| page.offset)
        .collect();
    assert_eq!(offsets, [6, 5, 0]);
}

/// The row cap: the newest are kept, the older ones aren't fetched, the view says so.
#[tokio::test]
async fn the_row_cap_keeps_the_newest() {
    let (_path, db) = test_db("cap");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=30)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 12);
    let mut synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    let summary = synced.summary.unwrap();
    assert_eq!(summary.payments, 12);
    assert!(summary.capped && !summary.loading);
    let lowest: u64 = locked(&db)
        .query_row("SELECT MIN(idx) FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(lowest, 19, "the newest 12: 19..=30");
    // New ones still come; the oldest go to stay at the cap.
    locked(&node.payments).extend((31..=33).map(|i| payment(i, PaymentStatus::Succeeded)));
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let (n, lowest): (u64, u64) = locked(&db)
        .query_row("SELECT COUNT(*), MIN(idx) FROM ln_payments", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!((n, lowest), (12, 22));
}

/// A node whose pages repeat the offset can't be paged safely: nothing is stored, and the
/// list says why.
#[tokio::test]
async fn a_node_that_pages_otherwise_is_refused() {
    let (_path, db) = test_db("bad_paging");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=8)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(rows(&db, "ln_payments"), 8);
    locked(&node.payments).extend((9..=20).map(|i| payment(i, PaymentStatus::Succeeded)));
    node.bad_paging.store(true, Ordering::SeqCst);
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(rows(&db, "ln_payments"), 8, "nothing of the bad page");
    let u = synced
        .unavailable
        .iter()
        .find(|u| u.feature == "payments")
        .expect("marked");
    assert!(u.reason.contains("doesn't page the way"), "{}", u.reason);
}

/// A failed invoice write names invoices, while a shared failure in the same round stays
/// filed under payments.
#[tokio::test]
async fn a_failed_invoice_write_is_filed_and_named_as_invoices() {
    let (_path, db) = test_db("invoice_write_fails");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![payment(1, PaymentStatus::Succeeded)];
    *locked(&node.invoices) = vec![invoice(1, InvoiceStatus::Open)];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let first = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    locked(&db).execute_batch("DROP TABLE ln_invoices").unwrap();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let invoice = synced
        .unavailable
        .iter()
        .find(|u| u.feature == "invoices")
        .expect("the invoice list's failure is filed under invoices");
    assert!(
        invoice
            .reason
            .starts_with("Your invoices couldn't be stored ("),
        "{}",
        invoice.reason
    );
    assert!(
        invoice.reason.contains("no such table: ln_invoices"),
        "{}",
        invoice.reason
    );
    let shared = synced
        .unavailable
        .iter()
        .find(|u| u.feature == "payments")
        .expect("the shared summary failure stays under payments");
    assert!(
        shared
            .reason
            .starts_with("Your payments couldn't be stored ("),
        "{}",
        shared.reason
    );
    assert_eq!(synced.unavailable.len(), 2, "{:?}", synced.unavailable);
}

/// The write gate reaches the DB: once the generation moved on (a config save, a rescan,
/// Lock), the old task's writes are refused — checked under the DB lock.
#[tokio::test]
async fn a_stale_task_cannot_write_the_history() {
    let (_path, db) = test_db("stale");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![payment(1, PaymentStatus::Succeeded)];
    let hub = Arc::new(Hub::new());
    let old = hub.reset(State::Connecting);
    let history = HistoryDb::new(Arc::clone(&db), Arc::clone(&hub), old);
    let lightning = Lightning {
        hub: Arc::clone(&hub),
        task: None,
        running: None,
        suspended: false,
        db: Arc::clone(&db),
    };
    drop(lightning); // every teardown must move the generation on, including Lock
    let pubkey = demo_node().info.pubkey;
    let synced = history::sync(
        &node,
        Allowed::all(),
        &history,
        &pubkey,
        &mut SyncState::default(),
    )
    .await
    .unwrap();
    assert!(synced.summary.is_none());
    assert_eq!(rows(&db, "ln_payments"), 0);
    assert_eq!(store::node(&locked(&db)).unwrap(), None, "not even bound");
}

/// A different pubkey behind the configured node: the old node's rows go first.
#[tokio::test]
async fn another_node_behind_the_address_purges_the_old_rows() {
    let (_path, db) = test_db("other_node");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![payment(1, PaymentStatus::Succeeded)];
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    wait_for(&hub, "stored", |v| {
        v.history.as_ref().is_some_and(|h| h.payments == 1)
    })
    .await;
    task.abort();
    let mut other = demo_node().info;
    other.pubkey = format!("03{}", "e".repeat(64));
    *locked(&node.info) = Ok(other.clone());
    *locked(&node.payments) = vec![payment(7, PaymentStatus::Failed)];
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    let v = wait_for(&hub, "the other node", |v| {
        v.node.as_ref().is_some_and(|n| n.pubkey == other.pubkey) && v.history.is_some()
    })
    .await;
    task.abort();
    assert_eq!(v.history.unwrap().payments, 1);
    let idx: u64 = locked(&db)
        .query_row("SELECT idx FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(idx, 7, "only the new node's");
    assert_eq!(store::node(&locked(&db)).unwrap(), Some(other.pubkey));
}

/// A rescan from scratch: the new task forgets the history first, then fetches it again.
#[tokio::test]
async fn a_fresh_task_forgets_then_refetches() {
    let (_path, db) = test_db("fresh");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=3)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    wait_for(&hub, "stored", |v| {
        v.history.as_ref().is_some_and(|h| h.payments == 3)
    })
    .await;
    task.abort();
    // The node lost payment 2 meanwhile (e.g. deleted there): only a rescan notices.
    locked(&node.payments).remove(1);
    locked(&node.pages).clear();
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), true);
    wait_for(&hub, "refetched", |v| {
        v.history.as_ref().is_some_and(|h| h.payments == 2)
    })
    .await;
    task.abort();
    assert_eq!(
        node.pages()[0].1,
        PageRequest {
            offset: 0,
            max: history::PAGE_MAX,
            reversed: true
        }
    );
    assert_eq!(rows(&db, "ln_payments"), 2);
}

/// D50: invoices stored before their route hints were recorded (NULL, schema v12) stay
/// unknown — settled ones are never re-read — until a rescan from scratch refetches them;
/// then every one is known. The channel txs learn the publicity of the open channels.
#[tokio::test]
async fn a_rescan_fills_in_the_invoices_route_hints() {
    let (_path, db) = test_db("hints");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=3)
        .map(|i| Invoice {
            route_hints: u32::try_from(i - 1).unwrap(),
            ..invoice(i, InvoiceStatus::Settled)
        })
        .collect();
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    wait_for(&hub, "stored", |v| {
        v.history.as_ref().is_some_and(|h| h.invoices == 3)
    })
    .await;
    task.abort();
    let pubkey = demo_node().info.pubkey;
    let hints = |db: &Arc<Mutex<Connection>>| store::invoice_hints(&locked(db), &pubkey).unwrap();
    assert_eq!((hints(&db).with_hints, hints(&db).unchecked), (2, 0));
    // As an older build left them.
    locked(&db)
        .execute("UPDATE ln_invoices SET route_hints = NULL", [])
        .unwrap();
    assert_eq!(hints(&db).unchecked, 3);
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    tokio::time::sleep(Duration::from_millis(100)).await;
    task.abort();
    assert_eq!(hints(&db).unchecked, 3, "settled invoices aren't re-read");
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), true);
    for _ in 0..1000 {
        if hints(&db).unchecked == 0 && hints(&db).with_hints == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    task.abort();
    assert_eq!((hints(&db).with_hints, hints(&db).unchecked), (2, 0));
    let channels = crate::lightning::channels::index(&locked(&db)).unwrap();
    for c in demo_node().channels {
        assert_eq!(channels.public(&c.channel_point), Some(!c.private));
    }
}

/// The write gate: after a reset, an older generation's update is dropped.
#[test]
fn a_stale_generation_cannot_publish() {
    let hub = Hub::new();
    let old = hub.reset(State::Connecting);
    let rx = hub.subscribe();
    let new = hub.reset(State::NotConfigured);
    let version = *rx.borrow();
    hub.update(old, |v| v.state = State::Connected);
    assert_eq!(hub.view().state, State::NotConfigured);
    assert_eq!(*rx.borrow(), version, "no new version");
    hub.update(new, |v| v.state = State::Offline);
    assert_eq!(hub.view().state, State::Offline);
    assert_eq!(*rx.borrow(), version + 1);
    // regenerate: a new generation, the view kept.
    let newer = hub.regenerate();
    assert!(!hub.is_current(new) && hub.is_current(newer));
    assert_eq!(hub.view().state, State::Offline);
}

/// A refresh that changes only `last_contact` publishes no new version.
#[test]
fn last_contact_alone_does_not_nudge_the_page() {
    let hub = Hub::new();
    let g = hub.reset(State::Connecting);
    hub.update(g, |v| v.state = State::Connected);
    let version = hub.view().version;
    hub.update(g, |v| v.last_contact = Some(1));
    assert_eq!(hub.view().version, version);
    assert_eq!(hub.view().last_contact, Some(1));
}

/// A failed payment is removed on the node when it is retried under a new index. An in-flight
/// row a checked reread page proves gone, while the same hash is stored under a higher index,
/// was retried and becomes failed: one failed and one successful row, none in flight.
#[tokio::test]
async fn a_payment_retried_between_polls_is_marked_failed_beside_its_retry() {
    let (_path, db) = test_db("retry_new_index");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![
        payment(1, PaymentStatus::Succeeded),
        payment(2, PaymentStatus::InFlight),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(payment_status(&db, 2), "in_flight");

    // Between polls the attempt failed; the node removed its index and the retry got the next.
    let mut retry = payment(2, PaymentStatus::Succeeded);
    retry.index = 3;
    retry.settled = Some(T0 + 500);
    *locked(&node.payments) = vec![payment(1, PaymentStatus::Succeeded), retry];
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(payment_status(&db, 2), "failed");
    assert_eq!(payment_status(&db, 3), "succeeded");
    assert_eq!(rows(&db, "ln_payments"), 3);
    // Nothing is left unfinished: the next round asks only for entries after the newest.
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "payments")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        pages,
        [PageRequest {
            offset: 3,
            max: 5,
            reversed: false
        }]
    );
}

/// A poll that saw the first try fail stores it failed; the retry then gets a new index and
/// the next poll shows one failed and one successful row.
#[tokio::test]
async fn a_payment_retried_after_a_poll_saw_it_failed_shows_both_rows() {
    let (_path, db) = test_db("retry_after_failed");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![
        payment(1, PaymentStatus::Succeeded),
        payment(2, PaymentStatus::Failed),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(payment_status(&db, 2), "failed");
    let mut retry = payment(2, PaymentStatus::Succeeded);
    retry.index = 3;
    retry.settled = Some(T0 + 600);
    *locked(&node.payments) = vec![payment(1, PaymentStatus::Succeeded), retry];
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(payment_status(&db, 2), "failed");
    assert_eq!(payment_status(&db, 3), "succeeded");
}

/// Native SQLite gives a retried payment its old index back when its failed try was the newest
/// row. While the newest stored payment is failed, the newer page starts one index earlier, so
/// the retry replaces that row in the same request.
#[tokio::test]
async fn a_retried_payment_that_reuses_its_failed_index_is_seen() {
    let (_path, db) = test_db("retry_same_index");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![
        payment(1, PaymentStatus::Succeeded),
        payment(2, PaymentStatus::Failed),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(payment_status(&db, 2), "failed");
    let mut retry = payment(2, PaymentStatus::Succeeded);
    retry.settled = Some(T0 + 700);
    locked(&node.payments)[1] = retry;
    locked(&node.pages).clear();
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(payment_status(&db, 2), "succeeded");
    let pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "payments")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        pages,
        [
            PageRequest {
                offset: 2,
                max: 1,
                reversed: true
            },
            PageRequest {
                offset: 1,
                max: 5,
                reversed: false
            }
        ],
        "the numbering check anchored at the last succeeded payment, then one index earlier while the top stored payment is failed"
    );
    locked(&node.pages).clear();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let pages: Vec<_> = node
        .pages()
        .into_iter()
        .filter(|(kind, _)| *kind == "payments")
        .map(|(_, page)| page)
        .collect();
    assert_eq!(
        pages,
        [PageRequest {
            offset: 2,
            max: 5,
            reversed: false
        }],
        "the top is successful now: the ordinary newer offset"
    );
}

/// A payment a checked reread proves missing, with no newer stored try of the same hash, is
/// not inferred failed: it stays in flight. A higher-index payment with another hash is not
/// a retry either.
#[tokio::test]
async fn a_missing_payment_without_a_newer_try_stays_in_flight() {
    let (_path, db) = test_db("pruned_no_retry");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![
        payment(1, PaymentStatus::Succeeded),
        payment(2, PaymentStatus::InFlight),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::small(5, 1_000);
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    locked(&node.payments).truncate(1);
    let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(
        payment_status(&db, 2),
        "in_flight",
        "absent without a newer try of the same hash proves nothing"
    );
    locked(&node.payments).push(payment(3, PaymentStatus::Succeeded));
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert_eq!(
        payment_status(&db, 2),
        "in_flight",
        "a different hash under a higher index is not a retry"
    );
}

/// Only a checked reread page that proves the first try gone marks it failed: an entry the page
/// returned, or one past the end of a full page, stays in flight even beside a newer try.
#[test]
fn a_retry_marks_only_first_tries_the_page_proves_gone() {
    let (_path, db) = test_db("retry_proven_gone");
    let pubkey = demo_node().info.pubkey;
    let mut conn = locked(&db);
    let mut batch = vec![
        payment(2, PaymentStatus::InFlight),
        payment(4, PaymentStatus::InFlight),
    ];
    for (first, newer) in [(2, 6), (4, 7)] {
        let mut retry = payment(first, PaymentStatus::Succeeded);
        retry.index = newer;
        batch.push(retry);
    }
    let batch = history::Batch::Payments(batch);
    store::store(&mut conn, &pubkey, &batch, store::Mark::Newer, 1_000).unwrap();
    let status = |conn: &rusqlite::Connection, idx: u64| -> String {
        conn.query_row(
            "SELECT status FROM ln_payments WHERE idx = ?1",
            [idx],
            |r| r.get(0),
        )
        .unwrap()
    };
    // A full page 2..=3 that still lists 2: neither 2 (listed) nor 4 (not covered) is gone.
    assert_eq!(
        store::fail_retried(&conn, &pubkey, 2, Some(3), &[2, 3]).unwrap(),
        0
    );
    assert_eq!(status(&conn, 2), "in_flight");
    assert_eq!(status(&conn, 4), "in_flight");
    // A short page that lists only 2 covers the rest of the list: 4 is gone.
    assert_eq!(
        store::fail_retried(&conn, &pubkey, 2, None, &[2]).unwrap(),
        1
    );
    assert_eq!(status(&conn, 2), "in_flight");
    assert_eq!(status(&conn, 4), "failed");
}

fn stored_payment_rows(db: &Arc<Mutex<Connection>>) -> Vec<(u64, String, String)> {
    let c = locked(db);
    let mut s = c
        .prepare("SELECT idx, status, payment_hash FROM ln_payments ORDER BY idx")
        .unwrap();
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn stored_invoice_rows(db: &Arc<Mutex<Connection>>) -> Vec<(u64, String, String)> {
    let c = locked(db);
    let mut s = c
        .prepare("SELECT idx, status, payment_hash FROM ln_invoices ORDER BY idx")
        .unwrap();
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn as_index(mut p: Payment, index: u64) -> Payment {
    p.index = index;
    p
}

async fn memory_round(node: &Arc<MemoryNode>, history: &HistoryDb) -> history::Synced {
    let pubkey = demo_node().info.pubkey;
    history::sync(
        node,
        Allowed::all(),
        history,
        &pubkey,
        &mut SyncState::default(),
    )
    .await
    .unwrap()
}

async fn same_state_round(
    node: &Arc<MemoryNode>,
    history: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) {
    let synced = history::sync(node, Allowed::all(), history, pubkey, state)
        .await
        .unwrap();
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
}

fn numbering_checks(node: &MemoryNode, kind: &'static str) -> usize {
    node.pages()
        .into_iter()
        .filter(|(k, r)| *k == kind && r.reversed && r.max == 1)
        .count()
}

/// Honest changes to a numbered list (new entries, a deleted top, holes, all deleted, the KV
/// numbering going on, and a SQLite reused top) are accepted; each round still makes the
/// one-entry check.
#[tokio::test]
async fn the_numbering_check_accepts_honest_payment_lists() {
    let settled = |i| payment(i, PaymentStatus::Succeeded);
    let cases: Vec<(&str, Vec<Payment>)> = vec![
        ("unchanged", (1..=40).map(settled).collect()),
        ("new entries", (1..=43).map(settled).collect()),
        ("top deleted", (1..=30).map(settled).collect()),
        (
            "holes",
            (1..=40).filter(|i| i % 3 == 0).map(settled).collect(),
        ),
        ("all deleted", vec![]),
        ("all deleted, KV numbering goes on", vec![settled(1_041)]),
        (
            "top deleted, 2 indexes reused (SQLite)",
            (1..=30)
                .map(settled)
                .chain([31, 32].map(|i| as_index(settled(500 + i), i)))
                .collect(),
        ),
    ];
    for (what, list) in cases {
        let (_path, db) = test_db("honest");
        let node = Arc::new(MemoryNode::new());
        *locked(&node.payments) = (1..=40).map(settled).collect();
        let (_hub, history) = history_fixture(&db);
        let pubkey = demo_node().info.pubkey;
        history::sync(
            &node,
            Allowed::all(),
            &history,
            &pubkey,
            &mut SyncState::default(),
        )
        .await
        .unwrap();
        *locked(&node.payments) = list;
        locked(&node.pages).clear();
        let synced = memory_round(&node, &history).await;
        assert!(
            synced.unavailable.is_empty(),
            "{what}: {:?}",
            synced.unavailable
        );
        assert_eq!(
            numbering_checks(&node, "payments"),
            1,
            "{what}: the one-entry numbering check ran"
        );
    }
}

/// A single invoice index deleted and reused (its old row open or canceled) is honest: the
/// check accepts it and the reread or canceled-top step replaces it.
#[tokio::test]
async fn the_numbering_check_accepts_a_reused_only_invoice() {
    for status in [InvoiceStatus::Open, InvoiceStatus::Canceled] {
        let (_path, db) = test_db("reused_only_invoice");
        let node = Arc::new(MemoryNode::new());
        *locked(&node.invoices) = vec![invoice(1, status)];
        let (_hub, history) = history_fixture(&db);
        let pubkey = demo_node().info.pubkey;
        history::sync(
            &node,
            Allowed::all(),
            &history,
            &pubkey,
            &mut SyncState::default(),
        )
        .await
        .unwrap();
        let mut reused = invoice(1, InvoiceStatus::Settled);
        reused.hash = "ee".repeat(32);
        *locked(&node.invoices) = vec![reused];
        locked(&node.pages).clear();
        let synced = memory_round(&node, &history).await;
        assert!(
            synced.unavailable.is_empty(),
            "{status:?}: {:?}",
            synced.unavailable
        );
        assert_eq!(
            numbering_checks(&node, "invoices"),
            1,
            "{status:?}: the one-entry numbering check ran"
        );
        assert_eq!(invoice_status(&db, 1), "settled");
    }
}

/// A renumbered list (payments and invoices) stops both lists, says why and what a rescan
/// deletes, and leaves every stored row untouched; a rescan repairs the copy.
#[tokio::test]
async fn a_renumbered_payment_and_invoice_list_is_noticed_and_stops_the_sync() {
    let (_path, db) = test_db("renumbered");
    let node = Arc::new(MemoryNode::new());
    let old: Vec<Payment> = [1_001, 2_001, 3_001]
        .into_iter()
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    *locked(&node.payments) = old.clone();
    *locked(&node.invoices) = vec![
        invoice(50, InvoiceStatus::Settled),
        invoice(60, InvoiceStatus::Open),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let first = memory_round(&node, &history).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before_payments = stored_payment_rows(&db);
    let before_invoices = stored_invoice_rows(&db);
    {
        let mut p = locked(&node.payments);
        *p = old
            .iter()
            .cloned()
            .zip(1..)
            .map(|(p, i)| as_index(p, i))
            .collect();
        let mut new = payment(4, PaymentStatus::Succeeded);
        new.created = T0 + 9_000;
        p.push(new);
        let mut i = locked(&node.invoices);
        i[0].index = 1;
        i[1].index = 2;
    }
    let second = memory_round(&node, &history).await;
    let reasons: Vec<&str> = second
        .unavailable
        .iter()
        .map(|u| u.reason.as_str())
        .collect();
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("numbers its payments differently")),
        "{reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("numbers its invoices differently")),
        "{reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .all(|r| r.contains("Rescan from scratch") && r.contains("deleted")),
        "{reasons:?}"
    );
    assert_eq!(
        stored_payment_rows(&db),
        before_payments,
        "payments unchanged"
    );
    assert_eq!(
        stored_invoice_rows(&db),
        before_invoices,
        "invoices unchanged"
    );
    assert_eq!(
        invoice_status(&db, 60),
        "open",
        "the open invoice stays open"
    );

    store::forget(&mut locked(&db)).unwrap();
    let mut rescued = SyncState::default();
    let third = history::sync(&node, Allowed::all(), &history, &pubkey, &mut rescued)
        .await
        .unwrap();
    assert!(third.unavailable.is_empty(), "{:?}", third.unavailable);
    let hashes: std::collections::BTreeSet<String> =
        stored_payment_rows(&db).into_iter().map(|p| p.2).collect();
    assert_eq!(
        hashes.len(),
        4,
        "the payment made after the renumbering is there"
    );
    assert_eq!(stored_payment_rows(&db).len(), 4, "and nothing twice");
    assert!(
        !stored_invoice_rows(&db).iter().any(|i| i.1 == "canceled"),
        "nothing falsely canceled"
    );
}

/// A node rebuilt from its seed under the same key: both lists stop before any cancellation or
/// deletion can run, and the old rows (including the open invoice) stay.
#[tokio::test]
async fn a_rebuilt_node_is_noticed_before_an_open_invoice_is_canceled() {
    let (_path, db) = test_db("rebuilt");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=10)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    *locked(&node.invoices) = (1..=10)
        .map(|i| {
            invoice(
                i,
                if i == 9 {
                    InvoiceStatus::Open
                } else {
                    InvoiceStatus::Settled
                },
            )
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let first = memory_round(&node, &history).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before_payments = stored_payment_rows(&db);
    let before_invoices = stored_invoice_rows(&db);
    let fresh = |i: u64| {
        let mut p = payment(i, PaymentStatus::Succeeded);
        p.hash = format!("{:064x}", 0xf000 + i);
        p.created = T0 + 90_000;
        p
    };
    {
        let mut inv = invoice(1, InvoiceStatus::Settled);
        inv.hash = format!("{:064x}", 0xe000 + 1);
        inv.created = T0 + 90_000;
        *locked(&node.payments) = vec![fresh(1), fresh(2)];
        *locked(&node.invoices) = vec![inv];
    }
    let second = memory_round(&node, &history).await;
    assert_eq!(second.unavailable.len(), 2, "{:?}", second.unavailable);
    assert_eq!(stored_payment_rows(&db), before_payments);
    assert_eq!(stored_invoice_rows(&db), before_invoices);
    assert_eq!(
        invoice_status(&db, 9),
        "open",
        "not canceled on a rebuilt node"
    );
}

/// An empty node proves nothing until its first new entry: the check passes on an empty list,
/// then the first new payment or invoice under an index that was stored is proof.
#[tokio::test]
async fn an_empty_node_proves_nothing_until_its_first_new_entry() {
    let (_path, db) = test_db("empty_then_new");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=10)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    *locked(&node.invoices) = (1..=10)
        .map(|i| invoice(i, InvoiceStatus::Settled))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let first = memory_round(&node, &history).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before_payments = stored_payment_rows(&db);
    let before_invoices = stored_invoice_rows(&db);

    *locked(&node.payments) = vec![];
    *locked(&node.invoices) = vec![];
    let empty = memory_round(&node, &history).await;
    assert!(empty.unavailable.is_empty(), "{:?}", empty.unavailable);
    assert_eq!(stored_payment_rows(&db), before_payments);
    assert_eq!(stored_invoice_rows(&db), before_invoices);

    let mut p = payment(1, PaymentStatus::Succeeded);
    p.hash = format!("{:064x}", 0xf001);
    p.created = T0 + 90_000;
    *locked(&node.payments) = vec![p];
    let payment_only = memory_round(&node, &history).await;
    assert_eq!(
        payment_only.unavailable.len(),
        1,
        "{:?}",
        payment_only.unavailable
    );
    assert!(
        payment_only.unavailable[0]
            .reason
            .contains("numbers its payments differently")
    );
    assert_eq!(stored_payment_rows(&db), before_payments);
    assert_eq!(stored_invoice_rows(&db), before_invoices);

    let mut inv = invoice(1, InvoiceStatus::Settled);
    inv.hash = format!("{:064x}", 0xe001);
    inv.created = T0 + 90_000;
    *locked(&node.invoices) = vec![inv];
    let both = memory_round(&node, &history).await;
    assert_eq!(both.unavailable.len(), 2, "{:?}", both.unavailable);
    assert_eq!(stored_payment_rows(&db), before_payments);
    assert_eq!(stored_invoice_rows(&db), before_invoices);
}

/// The numbering check runs at the start and then once every 60 rounds (an hour at the
/// ordinary minute refresh), not on every round.
#[tokio::test]
async fn the_numbering_check_runs_once_an_hour_not_every_round() {
    let (_path, db) = test_db("check_schedule");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=3)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    same_state_round(&node, &history, &pubkey, &mut state).await;
    assert_eq!(numbering_checks(&node, "payments"), 0, "nothing stored yet");
    for _ in 0..60 {
        same_state_round(&node, &history, &pubkey, &mut state).await;
    }
    assert_eq!(
        numbering_checks(&node, "payments"),
        1,
        "once at the start and once 60 rounds later"
    );
    same_state_round(&node, &history, &pubkey, &mut state).await;
    assert_eq!(numbering_checks(&node, "payments"), 2);
}

/// A stopped list stays stopped and makes no more node requests while it keeps reporting the
/// same reason every round.
#[tokio::test]
async fn a_stopped_list_stays_stopped_without_asking_again() {
    let (_path, db) = test_db("stopped_list");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=10)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    let mut fresh = payment(1, PaymentStatus::Succeeded);
    fresh.hash = format!("{:064x}", 0xf001);
    fresh.created = T0 + 90_000;
    *locked(&node.payments) = vec![fresh];
    for round in 0..2 {
        locked(&node.pages).clear();
        let synced = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
            .await
            .unwrap();
        assert_eq!(synced.unavailable.len(), 1, "round {round}");
        assert!(
            synced.unavailable[0]
                .reason
                .contains("numbers its payments differently")
        );
        if round == 1 {
            let payment_pages: Vec<_> = node
                .pages()
                .into_iter()
                .filter(|(kind, _)| *kind == "payments")
                .collect();
            assert!(
                payment_pages.is_empty(),
                "a stopped list makes no further requests: {payment_pages:?}"
            );
        }
    }
    // A rescan's purge clears the stop even on the same task's state.
    store::forget(&mut locked(&db)).unwrap();
    let rescued = history::sync(&node, Allowed::all(), &history, &pubkey, &mut state)
        .await
        .unwrap();
    assert!(rescued.unavailable.is_empty(), "{:?}", rescued.unavailable);
    assert_eq!(stored_payment_rows(&db).len(), 1);
}

/// An outage resets the once-an-hour schedule: the first successful round after the node is
/// back checks the numbering and notices a rebuilt node at once.
#[tokio::test]
async fn the_numbering_check_runs_after_an_outage() {
    let (_path, db) = test_db("after_outage");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=10)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let hub = Arc::new(Hub::new());
    let task = spawn_poll(&node, &hub, &db, Allowed::all(), false);
    wait_for(&hub, "first history", |v| {
        v.history.as_ref().is_some_and(|h| h.payments == 10)
    })
    .await;
    *locked(&node.info) = Err(NodeError::Unreachable("down".into()));
    wait_for(&hub, "offline", |v| v.state == State::Offline).await;
    let mut fresh = payment(1, PaymentStatus::Succeeded);
    fresh.hash = format!("{:064x}", 0xf001);
    fresh.created = T0 + 90_000;
    *locked(&node.payments) = vec![fresh];
    *locked(&node.info) = Ok(demo_node().info);
    for _ in 0..400 {
        if hub.view().unavailable.iter().any(|u| {
            u.feature == "payments" && u.reason.contains("numbers its payments differently")
        }) {
            task.abort();
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    task.abort();
    panic!("not noticed after an outage: {:?}", hub.view());
}

fn new_pay(i: u64) -> Payment {
    let mut p = payment(i, PaymentStatus::Succeeded);
    p.hash = format!("{:064x}", 0xf000 + i);
    p.created = T0 + 90_000;
    p
}

fn new_inv(i: u64) -> Invoice {
    let mut v = invoice(i, InvoiceStatus::Settled);
    v.hash = format!("{:064x}", 0xe000 + i);
    v.created = T0 + 90_000;
    v
}

/// A rebuilt node that already made more entries than were stored is compared at the entries
/// at or below the stored top: both lists stop and nothing stored is overwritten.
#[tokio::test]
async fn a_rebuilt_node_past_the_stored_top_is_noticed() {
    let (_path, db) = test_db("rebuilt_past_top");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=3)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    *locked(&node.invoices) = vec![
        invoice(1, InvoiceStatus::Settled),
        invoice(2, InvoiceStatus::Open),
        invoice(3, InvoiceStatus::Settled),
    ];
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let before = (stored_payment_rows(&db), stored_invoice_rows(&db));
    *locked(&node.payments) = (1..=5).map(new_pay).collect();
    *locked(&node.invoices) = (1..=5).map(new_inv).collect();
    let r = memory_round(&node, &history).await;
    let again = memory_round(&node, &history).await;
    assert_eq!(r.unavailable.len(), 2, "not noticed: {:?}", r.unavailable);
    assert_eq!(
        again.unavailable.len(),
        2,
        "stopped: {:?}",
        again.unavailable
    );
    assert_eq!((stored_payment_rows(&db), stored_invoice_rows(&db)), before);
}

/// A renumbered list whose newest entry is new and lands on a stored failed payment's index:
/// the larger page holds the proof.
#[tokio::test]
async fn a_renumbered_newest_on_a_stored_failed_row_is_noticed() {
    let (_path, db) = test_db("newest_failed_row");
    let node = Arc::new(MemoryNode::new());
    let s = |i| payment(i, PaymentStatus::Succeeded);
    *locked(&node.payments) = vec![
        s(1),
        payment(2, PaymentStatus::Failed),
        payment(3, PaymentStatus::Failed),
        s(1_001),
    ];
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.payments) = vec![s(1), as_index(s(1_001), 2), new_pay(3)];
    let r = memory_round(&node, &history).await;
    assert_eq!(r.unavailable.len(), 1, "not noticed: {:?}", r.unavailable);
}

/// A renumbered node with a capped stored history is noticed through the hashes stored under
/// the old numbering.
#[tokio::test]
async fn a_renumbered_capped_history_is_noticed() {
    let (_path, db) = test_db("renumbered_capped");
    let node = Arc::new(MemoryNode::new());
    let s = |i| payment(i, PaymentStatus::Succeeded);
    let old: Vec<Payment> = (1..=40).map(|i| s(i + 1_000)).collect();
    *locked(&node.payments) = old.clone();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::small(5, 10);
    for _ in 0..12 {
        history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
    }
    assert_eq!(stored_payment_rows(&db).len(), 10);
    let mut moved: Vec<Payment> = old
        .into_iter()
        .zip(1..)
        .map(|(p, i)| as_index(p, i))
        .collect();
    moved.push(new_pay(41));
    *locked(&node.payments) = moved;
    let mut st = SyncState::small(5, 10);
    let r = history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
        .await
        .unwrap();
    assert_eq!(r.unavailable.len(), 1, "not noticed: {:?}", r.unavailable);
}

/// A rebuilt node is first seen empty: the open invoice stays open instead of being marked
/// canceled, and the empty list isn't reported.
#[tokio::test]
async fn a_rebuilt_node_seen_empty_first_keeps_the_open_invoice() {
    let (_path, db) = test_db("rebuilt_seen_empty");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=10)
        .map(|i| {
            invoice(
                i,
                if i == 9 {
                    InvoiceStatus::Open
                } else {
                    InvoiceStatus::Settled
                },
            )
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.invoices) = vec![];
    let r = memory_round(&node, &history).await;
    assert!(r.unavailable.is_empty(), "{:?}", r.unavailable);
    assert_eq!(invoice_status(&db, 9), "open");
}

/// The same task: empty at the check after the outage, then the new entries arrive before the
/// next hourly check. The list is checked again each round while empty, so the first new entry
/// is noticed.
#[tokio::test]
async fn an_empty_node_is_checked_again_within_the_hour() {
    let (_path, db) = test_db("empty_hour");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=3)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
        .await
        .unwrap();
    *locked(&node.payments) = vec![];
    st.node_was_away();
    let mut noticed = 0;
    for n in 0..200u64 {
        if n % 10 == 5 && n < 60 {
            locked(&node.payments).push(new_pay(n / 10 + 1));
        }
        let r = history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
        noticed += r.unavailable.len();
    }
    assert!(noticed > 0, "never noticed in 200 rounds");
}

/// A Core Lightning rebuilt invoice list seen empty first is not marked `deleted_unknown`;
/// the next new invoice proves the changed numbering and stops the list.
#[tokio::test]
async fn a_rebuilt_cln_invoice_list_seen_empty_first_stays_open() {
    let (_path, db) = test_db("cln_rebuilt_empty");
    let node = Arc::new(MemoryNode::new());
    node.grouped.store(true, Ordering::SeqCst);
    *locked(&node.invoices) = (1..=10)
        .map(|i| {
            invoice(
                i,
                if i == 9 {
                    InvoiceStatus::Open
                } else {
                    InvoiceStatus::Settled
                },
            )
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    let first = memory_round(&node, &history).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before = stored_invoice_rows(&db);
    *locked(&node.invoices) = vec![];
    let empty = memory_round(&node, &history).await;
    assert!(empty.unavailable.is_empty(), "{:?}", empty.unavailable);
    assert_eq!(invoice_status(&db, 9), "open", "not marked deleted_unknown");
    *locked(&node.invoices) = vec![new_inv(1)];
    let noticed = memory_round(&node, &history).await;
    assert_eq!(noticed.unavailable.len(), 1, "{:?}", noticed.unavailable);
    assert!(
        noticed.unavailable[0]
            .reason
            .contains("numbers its invoices differently"),
        "{:?}",
        noticed.unavailable
    );
    assert_eq!(stored_invoice_rows(&db), before);
    assert_eq!(invoice_status(&db, 9), "open");
}

/// A spontaneous AMP receipt (LND lists it with an empty hash) sits at the stored top: it is
/// listed, but never a match, so the larger page is requested and notices the rebuild.
#[tokio::test]
async fn an_empty_hash_at_the_stored_top_requests_the_larger_page() {
    let (_path, db) = test_db("empty_hash_top");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = (1..=3)
        .map(|i| invoice(i, InvoiceStatus::Settled))
        .collect();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let mut now: Vec<Invoice> = (1..=5).map(new_inv).collect();
    now[2].hash = String::new();
    *locked(&node.invoices) = now;
    let r = memory_round(&node, &history).await;
    let again = memory_round(&node, &history).await;
    assert_eq!(r.unavailable.len(), 1, "not noticed: {:?}", r.unavailable);
    assert_eq!(
        again.unavailable.len(),
        1,
        "stopped: {:?}",
        again.unavailable
    );
}

fn mixed_invoices(canceled: &[u64], open: &[u64], top: u64) -> Vec<Invoice> {
    (1..=top)
        .map(|i| {
            invoice(
                i,
                if canceled.contains(&i) {
                    InvoiceStatus::Canceled
                } else if open.contains(&i) {
                    InvoiceStatus::Open
                } else {
                    InvoiceStatus::Settled
                },
            )
        })
        .collect()
}

/// The rebuilt node's first invoice has the index of a stored canceled one, and the stored
/// settled invoice at the anchor is missing: the change is proved at once and the stored open
/// invoice stays open.
#[tokio::test]
async fn a_rebuilt_first_invoice_on_a_canceled_row_is_proved() {
    let (_path, db) = test_db("first_on_canceled");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[1], &[9], 10);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.invoices) = vec![new_inv(1)];
    let r = memory_round(&node, &history).await;
    assert_eq!(r.unavailable.len(), 1, "{:?}", r.unavailable);
    assert!(
        r.unavailable[0]
            .reason
            .contains("numbers its invoices differently"),
        "{:?}",
        r.unavailable
    );
    assert_eq!(invoice_status(&db, 9), "open");
}

async fn replaced_invoice_list(name: &str, stored: Vec<Invoice>, open_top: bool) {
    let (_path, db) = test_db(name);
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = stored;
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let before = stored_invoice_rows(&db);
    let mut noticed = 0;
    for n in 1..=8 {
        locked(&node.invoices).clear();
        *locked(&node.invoices) = (1..=n).map(new_inv).collect();
        noticed += memory_round(&node, &history).await.unavailable.len();
    }
    assert!(noticed > 0, "never noticed (open_top={open_top})");
    assert_eq!(stored_invoice_rows(&db), before);
}

#[tokio::test]
async fn a_rebuilt_first_invoice_on_an_open_row_is_not_overwritten() {
    replaced_invoice_list("first_on_open", mixed_invoices(&[], &[1], 10), true).await;
}

#[tokio::test]
async fn a_rebuilt_first_invoice_with_a_canceled_top_is_not_overwritten() {
    replaced_invoice_list(
        "first_on_canceled_top",
        mixed_invoices(&[1, 10], &[], 10),
        false,
    )
    .await;
}

/// The same task: an unclear page is held and checked again each round, so the new entries
/// arriving before the next hourly check are still noticed.
#[tokio::test]
async fn an_unclear_node_is_checked_again_within_the_hour() {
    let (_path, db) = test_db("unclear_hour");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = vec![
        payment(1, PaymentStatus::Failed),
        payment(2, PaymentStatus::Succeeded),
        payment(3, PaymentStatus::Succeeded),
    ];
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
        .await
        .unwrap();
    st.node_was_away();
    *locked(&node.payments) = vec![new_pay(1)];
    let mut noticed = 0;
    for n in 0..200u64 {
        if n % 10 == 5 && n < 50 {
            locked(&node.payments).push(new_pay(n / 10 + 2));
        }
        noticed += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    assert!(noticed > 0, "never noticed in 200 rounds");
}

/// Honest: every listed invoice is an AMP receipt with an empty hash; an open one still follows.
#[tokio::test]
async fn an_honest_all_amp_invoice_list_keeps_updating() {
    let (_path, db) = test_db("honest_all_amp");
    let node = Arc::new(MemoryNode::new());
    let mut list: Vec<Invoice> = mixed_invoices(&[], &[1], 40);
    for v in list.iter_mut().skip(1) {
        v.hash = String::new();
    }
    *locked(&node.invoices) = list.clone();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    list[0].status = InvoiceStatus::Settled;
    *locked(&node.invoices) = list;
    let r = memory_round(&node, &history).await;
    assert!(r.unavailable.is_empty(), "{:?}", r.unavailable);
    assert_eq!(invoice_status(&db, 1), "settled");
}

/// Honest: a forward-only node whose oldest invoices the row cap evicted keeps updating.
#[tokio::test]
async fn an_honest_capped_forward_only_invoice_list_keeps_updating() {
    let (_path, db) = test_db("honest_capped_forward");
    let node = Arc::new(MemoryNode::new());
    node.grouped.store(true, Ordering::SeqCst);
    let mut list = mixed_invoices(&[], &[38], 40);
    *locked(&node.invoices) = list.clone();
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::small(5, 10);
    for _ in 0..12 {
        history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
    }
    assert_eq!(stored_invoice_rows(&db).len(), 10);
    assert_eq!(invoice_status(&db, 38), "open");
    list[37].status = InvoiceStatus::Settled;
    *locked(&node.invoices) = list;
    st.node_was_away();
    for _ in 0..3 {
        let r = history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
        assert!(r.unavailable.is_empty(), "{:?}", r.unavailable);
    }
    assert_eq!(invoice_status(&db, 38), "settled");
}

/// A rebuilt LND node over a capped stored history keeps the stored open invoice open.
#[tokio::test]
async fn a_rebuilt_lnd_node_over_a_capped_history_keeps_the_open_invoice() {
    let (_path, db) = test_db("rebuilt_capped");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[], &[38], 40);
    let (_hub, history) = history_fixture(&db);
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::small(5, 10);
    for _ in 0..12 {
        history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
    }
    assert_eq!(invoice_status(&db, 38), "open");
    *locked(&node.invoices) = vec![new_inv(1), new_inv(2)];
    st.node_was_away();
    history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
        .await
        .unwrap();
    assert_eq!(invoice_status(&db, 38), "open");
}

/// A rebuilt node whose new entries at or below the stored top sit on canceled rows, with one
/// above the top: storing the above-top entry during the hold must not make the next check
/// match, and the open invoice stays open.
#[tokio::test]
async fn new_entries_stored_during_a_hold_do_not_hide_a_rebuild() {
    let (_path, db) = test_db("hold_launder");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[1], &[3], 4);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let before = stored_invoice_rows(&db);
    *locked(&node.invoices) = vec![new_inv(1), new_inv(5)];
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    let mut noticed = 0;
    for _ in 0..130 {
        noticed += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    assert!(noticed > 0, "never noticed");
    assert_eq!(invoice_status(&db, 3), "open");
    assert_eq!(stored_invoice_rows(&db), before);
}

/// A rebuilt node past the stored top, with the last 30 stored invoices canceled (no
/// deletions): the check anchors at the last settled row and proves the change.
#[tokio::test]
async fn a_rebuilt_node_past_a_run_of_canceled_invoices_is_noticed() {
    let (_path, db) = test_db("rebuilt_canceled_run");
    let node = Arc::new(MemoryNode::new());
    let canceled: Vec<u64> = (31..=60).collect();
    *locked(&node.invoices) = mixed_invoices(&canceled, &[20], 60);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let before = stored_invoice_rows(&db);
    *locked(&node.invoices) = (1..=62).map(new_inv).collect();
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    let mut noticed = 0;
    for _ in 0..130 {
        noticed += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    assert!(noticed > 0, "never noticed");
    assert_eq!(invoice_status(&db, 20), "open");
    assert_eq!(stored_invoice_rows(&db), before);
}

/// Honest LND on SQLite: 39 canceled invoices deleted, their indexes reused by 29 new ones.
/// The settled anchor invoice 1 still matches, so the list is accepted and the new invoices
/// appear.
#[tokio::test]
async fn an_honest_reused_canceled_run_keeps_showing_new_invoices() {
    let (_path, db) = test_db("honest_canceled_run");
    let node = Arc::new(MemoryNode::new());
    let canceled: Vec<u64> = (2..=40).collect();
    *locked(&node.invoices) = mixed_invoices(&canceled, &[], 40);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let mut list = vec![invoice(1, InvoiceStatus::Settled)];
    list.extend((2..=30).map(new_inv));
    *locked(&node.invoices) = list;
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    let mut said = 0;
    for _ in 0..5 {
        said += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    let shown = (2..=40)
        .filter(|i| invoice_status(&db, *i) == "settled")
        .count();
    assert!(shown >= 25, "only {shown} shown");
    for i in 31..=42 {
        locked(&node.invoices).push(new_inv(i));
        said += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    let later = (2..=42)
        .filter(|i| invoice_status(&db, *i) == "settled")
        .count();
    assert_eq!(said, 0);
    assert!(later >= 37, "only {later} shown");
}

/// A rebuilt payment list past the stored top whose last 30 stored rows failed: anchored at
/// the last succeeded payment, it is noticed.
#[tokio::test]
async fn a_rebuilt_payment_list_past_a_run_of_failed_rows_is_noticed() {
    let (_path, db) = test_db("rebuilt_failed_pay_run");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=60)
        .map(|i| {
            payment(
                i,
                if i > 30 {
                    PaymentStatus::Failed
                } else {
                    PaymentStatus::Succeeded
                },
            )
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.payments) = (1..=62).map(new_pay).collect();
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    let mut noticed = 0;
    for _ in 0..130 {
        noticed += history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    assert!(noticed > 0, "never noticed");
}

/// A rebuilt node seen when it lists only an invoice above the stored top (the ones below
/// were canceled and deleted): the hold keeps step ① waiting for an anchored invoice list and
/// the stored open invoice stays open.
#[tokio::test]
async fn a_rebuilt_invoice_list_only_above_the_top_keeps_the_open_invoice() {
    let (_path, db) = test_db("rebuilt_only_above");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[], &[2], 2);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.invoices) = vec![new_inv(3)];
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    for _ in 0..5 {
        history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
    }
    assert_eq!(invoice_status(&db, 2), "open");
}

/// Honest: 30 failed payments at the top were deleted and their indexes reused by new ones;
/// the settled anchor still matches, so no message is shown.
#[tokio::test]
async fn an_honest_reused_failed_run_is_never_reported() {
    let (_path, db) = test_db("honest_failed_pay_run");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=60)
        .map(|i| {
            payment(
                i,
                if i > 30 {
                    PaymentStatus::Failed
                } else {
                    PaymentStatus::Succeeded
                },
            )
        })
        .collect();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let mut list: Vec<Payment> = (1..=30)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    list.extend((31..=58).map(new_pay));
    *locked(&node.payments) = list;
    let pubkey = demo_node().info.pubkey;
    let mut st = SyncState::default();
    for i in 59..=70 {
        let r = history::sync(&node, Allowed::all(), &history, &pubkey, &mut st)
            .await
            .unwrap();
        assert!(r.unavailable.is_empty(), "{:?}", r.unavailable);
        locked(&node.payments).push(new_pay(i));
    }
}

async fn rounds_noticed(
    node: &Arc<MemoryNode>,
    history: &HistoryDb,
    state: &mut SyncState,
    n: usize,
) -> usize {
    let pubkey = demo_node().info.pubkey;
    let mut said = 0;
    for _ in 0..n {
        said += history::sync(node, Allowed::all(), history, &pubkey, state)
            .await
            .unwrap()
            .unavailable
            .len();
    }
    said
}

fn payment_row_status(db: &Arc<Mutex<Connection>>, idx: u64) -> Option<String> {
    locked(db)
        .query_row(
            "SELECT status FROM ln_payments WHERE idx = ?1",
            [idx],
            |r| r.get(0),
        )
        .ok()
}

/// A rebuilt node with nothing at or below the settled anchor and entries above it is noticed,
/// rather than held for good.
#[tokio::test]
async fn a_rebuilt_invoice_list_only_above_the_anchor_is_noticed() {
    let (_path, db) = test_db("rebuilt_above_anchor");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[], &[2], 2);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    *locked(&node.invoices) = (3..=8).map(new_inv).collect();
    let mut state = SyncState::default();
    let said = rounds_noticed(&node, &history, &mut state, 130).await;
    assert!(said > 0, "never noticed in 130 rounds");
}

/// Honest LND: every payment deleted and the numbering goes on; the next payment is first seen
/// in flight and then succeeds — an empty payment page does not hold the reread.
#[tokio::test]
async fn a_honest_lnd_deleted_payments_keeps_an_in_flight_payment_updated() {
    let (_path, db) = test_db("deleted_payments_in_flight");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.payments) = (1..=10)
        .map(|i| payment(i, PaymentStatus::Succeeded))
        .collect();
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let mut p = new_pay(11);
    p.status = PaymentStatus::InFlight;
    p.settled = None;
    *locked(&node.payments) = vec![p];
    let mut state = SyncState::default();
    let mut said = rounds_noticed(&node, &history, &mut state, 2).await;
    assert_eq!(payment_row_status(&db, 11).as_deref(), Some("in_flight"));
    *locked(&node.payments) = vec![new_pay(11)];
    said += rounds_noticed(&node, &history, &mut state, 130).await;
    assert_eq!(said, 0);
    assert_eq!(
        payment_row_status(&db, 11).as_deref(),
        Some("succeeded"),
        "after 130 rounds"
    );
}

/// Honest LND on SQLite whose only settled invoice is an AMP receipt (no hash): a canceled run
/// is reused and the new invoices still appear.
#[tokio::test]
async fn an_honest_reused_canceled_run_above_an_amp_receipt_shows_invoices() {
    let (_path, db) = test_db("reused_above_amp");
    let node = Arc::new(MemoryNode::new());
    let canceled: Vec<u64> = (2..=40).collect();
    let mut first = mixed_invoices(&canceled, &[], 40);
    first[0].hash = String::new();
    let amp = first[0].clone();
    *locked(&node.invoices) = first;
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    let mut list = vec![amp];
    list.extend((2..=30).map(new_inv));
    *locked(&node.invoices) = list;
    let mut state = SyncState::default();
    let said = rounds_noticed(&node, &history, &mut state, 130).await;
    let shown = (2..=40)
        .filter(|i| invoice_status(&db, *i) == "settled")
        .count();
    assert_eq!(said, 0);
    assert!(shown >= 25, "only {shown} of 29 shown");
}

/// Guard: a completely empty invoice list is held, never reported.
#[tokio::test]
async fn a_wholly_empty_invoice_list_stays_unreported() {
    let (_path, db) = test_db("wholly_empty_invoices");
    let node = Arc::new(MemoryNode::new());
    *locked(&node.invoices) = mixed_invoices(&[], &[2], 2);
    let (_hub, history) = history_fixture(&db);
    memory_round(&node, &history).await;
    locked(&node.invoices).clear();
    let mut state = SyncState::default();
    assert_eq!(rounds_noticed(&node, &history, &mut state, 130).await, 0);
    assert_eq!(invoice_status(&db, 2), "open");
}
