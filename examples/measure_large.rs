//! Opt-in large-history measurement runner. See `docs/architecture/testing.md` § Measuring.
//!
//! The example compiles the production modules with an instrumented `util::locked`. It never
//! changes production code, uses only the public test xpub and made-up Lightning data, and binds
//! its HTTP server and fake nodes to loopback on OS-assigned ports.

#![allow(dead_code)]

use std::error::Error;
use std::net::Ipv4Addr;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, Request, StatusCode, header};
use chain::live::Engine;
use futures_util::future::join_all;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use rusqlite::Connection;
use serde_json::Value;
use testing::fake_electrum::FakeElectrum;
use testing::fake_lnd::{FakeLnd, LND_PORT, Mode};
use testing::large_fixtures::{HonestFixture, Tier, fixture};
use testing::measurement::{
    DbMetrics, RssSampler, ScratchDir, db_metrics, percentile, reset_db_metrics,
};
use tokio::sync::Semaphore;
use wallet::config::{Config, LightningConfig, Wallet};
use zeroize::Zeroizing;

// The one root item the HTTP guard imports from main.rs.
const BIND_IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[path = "../src/chain/mod.rs"]
mod chain;
#[path = "../src/labels/mod.rs"]
mod labels;
#[path = "../src/lightning/mod.rs"]
mod lightning;
#[path = "../src/privacy/mod.rs"]
mod privacy;
#[path = "../src/server/mod.rs"]
mod server;
#[path = "../src/storage/mod.rs"]
mod storage;
#[rustfmt::skip]
#[path = "../src/util.rs"]
mod util_real;
mod util {
    pub use super::util_real::*;

    use crate::testing::measurement::MeasuredGuard;
    use std::sync::Mutex;

    pub fn locked<T>(m: &Mutex<T>) -> MeasuredGuard<'_, T> {
        MeasuredGuard::lock(m)
    }
}
#[path = "../src/testing"]
mod testing {
    pub mod fake_electrum;
    pub mod fake_lnd;
    pub mod large_fixtures;
    pub mod measurement;
    pub mod multisig_vectors;
}
#[path = "../src/wallet/mod.rs"]
mod wallet;

const PASS: &str = "measurement passphrase";
const CONCURRENCIES: [usize; 3] = [1, 4, 16];
/// Two independent waves at each concurrency give p50/p95 samples without an open-ended run.
const WAVES: usize = 2;
/// A measurement fails rather than waiting forever if a fake or the app deadlocks.
const SYNC_DEADLINE: Duration = Duration::from_secs(30 * 60);
/// One in-flight Electrum call has a 120 s deadline; allow that plus a margin at teardown.
const ENGINE_STOP_WAIT: Duration = Duration::from_secs(130);
/// Unlock performs a no-change catch-up and a Lightning reread before HTTP timing starts.
const HTTP_READY_DEADLINE: Duration = Duration::from_secs(10 * 60);
/// Small JSON responses retained for readiness checks; large measured responses are discarded.
const MAX_SMALL_BODY: usize = 1024 * 1024;

type AnyResult<T> = Result<T, Box<dyn Error>>;

struct Prepared {
    // Drop the connection before the scratch directory that contains it.
    db: Arc<Mutex<Connection>>,
    config: Arc<Config>,
    paths: storage::paths::Paths,
    dir: ScratchDir,
}

impl Prepared {
    fn new(config: &Config, tag: &str) -> AnyResult<Self> {
        let dir = ScratchDir::new(tag)?;
        let paths = storage::paths::Paths::in_dir(dir.path().to_path_buf());
        let (config, db) = storage::access::create(&paths, config.clone(), PASS)
            .map_err(|e| format!("could not create the measurement vault: {e:?}"))?;
        Ok(Prepared {
            db: Arc::new(Mutex::new(db)),
            config: Arc::new(config),
            paths,
            dir,
        })
    }
}

fn prepare_many(config: &Config, count: usize, tag: &str) -> AnyResult<Vec<Prepared>> {
    (0..count)
        .map(|n| Prepared::new(config, &format!("{tag}_{n}")))
        .collect()
}

#[derive(Clone, Debug)]
struct Auth {
    cookie: String,
    key: String,
}

struct HttpAnswer {
    status: StatusCode,
    cookie: Option<String>,
    body: Vec<u8>,
    bytes: usize,
}

#[derive(Debug)]
struct Measurement {
    tier: Tier,
    workload: &'static str,
    concurrency: usize,
    samples: usize,
    p50_ms: f64,
    p95_ms: f64,
    start_rss_mib: f64,
    peak_rss_mib: f64,
    db: DbMetrics,
    electrum_rpc: usize,
    lnd_rpc: usize,
    response_bytes: usize,
}

impl Measurement {
    #[allow(clippy::too_many_arguments)]
    fn new(
        tier: Tier,
        workload: &'static str,
        concurrency: usize,
        mut latencies_ms: Vec<f64>,
        rss: &RssSampler,
        start_rss_mib: f64,
        electrum_before: usize,
        lnd_before: usize,
        electrum: &FakeElectrum,
        lnd: &FakeLnd,
        response_bytes: usize,
    ) -> Self {
        Measurement {
            tier,
            workload,
            concurrency,
            samples: latencies_ms.len(),
            p50_ms: percentile(&mut latencies_ms, 0.50),
            p95_ms: percentile(&mut latencies_ms, 0.95),
            start_rss_mib,
            peak_rss_mib: rss.peak_mib(),
            db: db_metrics(),
            electrum_rpc: electrum.requests().saturating_sub(electrum_before),
            lnd_rpc: lnd.requests().len().saturating_sub(lnd_before),
            response_bytes,
        }
    }

    fn print(&self) {
        fn ms(d: Duration) -> f64 {
            d.as_secs_f64() * 1_000.0
        }
        println!(
            "RESULT\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.1}\t{:.1}\t{:.1}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{}\t{}\t{}",
            self.tier.name(),
            self.workload,
            self.concurrency,
            self.samples,
            self.p50_ms,
            self.p95_ms,
            self.start_rss_mib,
            self.peak_rss_mib,
            (self.peak_rss_mib - self.start_rss_mib).max(0.0),
            self.db.sections,
            ms(self.db.wait_total),
            ms(self.db.wait_max),
            ms(self.db.hold_total),
            ms(self.db.hold_max),
            self.electrum_rpc,
            self.lnd_rpc,
            self.response_bytes,
        );
    }
}

fn print_header() {
    println!(
        "# columns: tier, workload, concurrency, samples, p50_ms, p95_ms, start_rss_MiB, \
         sampled_peak_rss_MiB, sampled_rss_growth_MiB, db_sections, db_wait_total_ms, \
         db_wait_max_ms, db_hold_total_ms, db_hold_max_ms, electrum_rpc, lnd_rpc, response_bytes"
    );
    println!(
        "# DB timings include all sessions in the workload; HTTP timings also include any steady-state poll."
    );
    println!(
        "# SQL statement/row-read counters are not available without rusqlite's trace feature; DBROWS gives cheap stored-row counts."
    );
}

fn config(node: &FakeElectrum, lnd: &FakeLnd) -> Config {
    Config {
        wallets: vec![Wallet {
            name: "Synthetic SegWit".into(),
            descriptor: testing::fake_electrum::segwit_descriptor(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        }],
        tor_proxy: node.proxy(),
        electrum_onion: testing::fake_electrum::FAKE_ONION.into(),
        electrum_port: 50_001,
        gap_limit: wallet::config::GAP_LIMIT,
        auto_lock_minutes: wallet::config::AUTO_LOCK_MINUTES,
        dust_threshold_sats: wallet::config::DUST_THRESHOLD_SATS,
        check_next_spends: true,
        lightning: Some(LightningConfig {
            kind: Default::default(),
            onion: testing::fake_lnd::FAKE_NODE_ONION.into(),
            port: LND_PORT,
            macaroon: Zeroizing::new(lnd.macaroon_hex()),
            rune: None,
            cert: Some(hex(&lnd.cert().der)),
        }),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn measure_catchup(
    tier: Tier,
    prepared: Vec<Prepared>,
    rss: &RssSampler,
    node: &FakeElectrum,
    lnd: &FakeLnd,
) -> AnyResult<(Vec<Prepared>, Measurement)> {
    let concurrency = prepared.len();
    let start_rss_mib = rss.reset();
    reset_db_metrics();
    let electrum_before = node.requests();
    let lnd_before = lnd.requests().len();
    let mut jobs = Vec::with_capacity(concurrency);
    for p in &prepared {
        let started = Instant::now();
        let engine = Engine::start(Arc::clone(&p.config), Arc::clone(&p.db));
        jobs.push(async move {
            loop {
                if engine.view().phase == "live" {
                    let elapsed = started.elapsed().as_secs_f64() * 1_000.0;
                    if !engine.stop(ENGINE_STOP_WAIT) {
                        return Err("the measured live engine did not stop".into());
                    }
                    return Ok::<f64, Box<dyn Error>>(elapsed);
                }
                if started.elapsed() > SYNC_DEADLINE {
                    engine.stop(ENGINE_STOP_WAIT);
                    return Err("catch-up exceeded the 30-minute measurement deadline".into());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
    }
    let results = join_all(jobs).await;
    let mut latencies = Vec::with_capacity(concurrency);
    for result in results {
        latencies.push(result?);
    }
    let measurement = Measurement::new(
        tier,
        "catch-up",
        concurrency,
        latencies,
        rss,
        start_rss_mib,
        electrum_before,
        lnd_before,
        node,
        lnd,
        0,
    );
    Ok((prepared, measurement))
}

async fn measure_backfill(
    tier: Tier,
    prepared: Vec<Prepared>,
    expected: u64,
    rss: &RssSampler,
    node: &FakeElectrum,
    lnd: &FakeLnd,
) -> AnyResult<(Vec<Prepared>, Measurement)> {
    let concurrency = prepared.len();
    let start_rss_mib = rss.reset();
    reset_db_metrics();
    let electrum_before = node.requests();
    let lnd_before = lnd.requests().len();
    let mut jobs = Vec::with_capacity(concurrency);
    for p in &prepared {
        let started = Instant::now();
        let lightning = lightning::Lightning::start(&p.config, Arc::clone(&p.db));
        jobs.push(async move {
            loop {
                let view = lightning.view();
                let done = view.history.as_ref().is_some_and(|h| {
                    h.payments == expected && h.invoices == expected && !h.loading && !h.capped
                }) && view.closed.as_ref().is_some_and(|c| c.len() == 300);
                if done {
                    let elapsed = started.elapsed().as_secs_f64() * 1_000.0;
                    drop(lightning);
                    return Ok::<f64, Box<dyn Error>>(elapsed);
                }
                if started.elapsed() > SYNC_DEADLINE {
                    let state = view.state;
                    let error = view.error.unwrap_or_default();
                    drop(lightning);
                    return Err(format!(
                        "Lightning backfill exceeded the 30-minute deadline ({state:?}: {error})"
                    )
                    .into());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
    }
    let results = join_all(jobs).await;
    let mut latencies = Vec::with_capacity(concurrency);
    for result in results {
        latencies.push(result?);
    }
    // Aborting a poll does not await a blocking DB step already started. Let that one step finish
    // before the counters and the scratch DB move to another workload.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let measurement = Measurement::new(
        tier,
        "lightning-backfill",
        concurrency,
        latencies,
        rss,
        start_rss_mib,
        electrum_before,
        lnd_before,
        node,
        lnd,
        0,
    );
    Ok((prepared, measurement))
}

async fn http_request(
    addr: std::net::SocketAddr,
    method: Method,
    path: &str,
    body: Vec<u8>,
    content_type: Option<&str>,
    auth: Option<&Auth>,
    keep_body: bool,
) -> AnyResult<HttpAnswer> {
    let tcp = tokio::net::TcpStream::connect(addr).await?;
    let io = TokioIo::new(tcp);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{}", addr.port()))
        .header(header::CONNECTION, "close");
    if method != Method::GET && method != Method::HEAD {
        builder = builder.header(header::ORIGIN, format!("http://127.0.0.1:{}", addr.port()));
    }
    if let Some(content_type) = content_type {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    if let Some(auth) = auth {
        builder = builder
            .header(header::COOKIE, &auth.cookie)
            .header("x-bt-key", &auth.key);
    }
    let request = builder.body(Full::new(Bytes::from(body)))?;
    sender.ready().await?;
    let response = sender.send_request(request).await?;
    let status = response.status();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut incoming = response.into_body();
    let mut body = Vec::new();
    let mut bytes = 0_usize;
    while let Some(frame) = incoming.frame().await {
        let frame = frame?;
        if let Some(data) = frame.data_ref() {
            bytes = bytes.saturating_add(data.len());
            if keep_body {
                if bytes > MAX_SMALL_BODY {
                    return Err("a small JSON response exceeded 1 MiB".into());
                }
                body.extend_from_slice(data);
            }
        }
    }
    Ok(HttpAnswer {
        status,
        cookie,
        body,
        bytes,
    })
}

async fn unlock(addr: std::net::SocketAddr, cookie_name: &str) -> AnyResult<Auth> {
    let answer = http_request(
        addr,
        Method::POST,
        "/unlock",
        b"passphrase=measurement+passphrase".to_vec(),
        Some("application/x-www-form-urlencoded"),
        None,
        true,
    )
    .await?;
    if answer.status != StatusCode::OK {
        return Err(format!(
            "unlock failed with {}: {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        )
        .into());
    }
    let cookie = answer.cookie.ok_or("unlock returned no session cookie")?;
    let pair = cookie.split(';').next().ok_or("empty session cookie")?;
    let (name, _) = pair.split_once('=').ok_or("malformed session cookie")?;
    if name != cookie_name {
        return Err("unlock returned a cookie with the wrong name".into());
    }
    let json: Value = serde_json::from_slice(&answer.body)?;
    let key = json["key"].as_str().ok_or("unlock returned no page key")?;
    Ok(Auth {
        cookie: pair.to_string(),
        key: key.to_string(),
    })
}

async fn get_json(addr: std::net::SocketAddr, auth: &Auth, path: &str) -> AnyResult<Value> {
    let answer = http_request(addr, Method::GET, path, Vec::new(), None, Some(auth), true).await?;
    if answer.status != StatusCode::OK {
        return Err(format!("GET {path} returned {}", answer.status).into());
    }
    Ok(serde_json::from_slice(&answer.body)?)
}

async fn wait_http_ready(
    addr: std::net::SocketAddr,
    auth: &Auth,
    expected_ln: u64,
) -> AnyResult<()> {
    let started = Instant::now();
    loop {
        let live = get_json(addr, auth, "/api/live").await?;
        let ln = get_json(addr, auth, "/api/lightning").await?;
        let ln_done = ln["history"]["payments"].as_u64() == Some(expected_ln)
            && ln["history"]["invoices"].as_u64() == Some(expected_ln)
            && ln["history"]["loading"].as_bool() == Some(false)
            && ln["closed"].as_array().is_some_and(|c| c.len() == 300);
        if live["phase"] == "live" && ln_done {
            return Ok(());
        }
        if started.elapsed() > HTTP_READY_DEADLINE {
            return Err("the unlocked HTTP session did not become ready".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn measure_endpoint(
    tier: Tier,
    name: &'static str,
    path: &str,
    concurrency: usize,
    addr: std::net::SocketAddr,
    auth: &Auth,
    rss: &RssSampler,
    node: &FakeElectrum,
    lnd: &FakeLnd,
) -> AnyResult<Measurement> {
    let start_rss_mib = rss.reset();
    reset_db_metrics();
    let electrum_before = node.requests();
    let lnd_before = lnd.requests().len();
    let mut latencies = Vec::with_capacity(concurrency * WAVES);
    let mut response_bytes = 0_usize;
    for _ in 0..WAVES {
        let mut jobs = Vec::with_capacity(concurrency);
        for _ in 0..concurrency {
            let auth = auth.clone();
            jobs.push(async move {
                let started = Instant::now();
                let answer = http_request(
                    addr,
                    Method::GET,
                    path,
                    Vec::new(),
                    None,
                    Some(&auth),
                    false,
                )
                .await?;
                Ok::<_, Box<dyn Error>>((started.elapsed().as_secs_f64() * 1_000.0, answer))
            });
        }
        for result in join_all(jobs).await {
            let (elapsed, answer) = result?;
            if answer.status != StatusCode::OK {
                return Err(format!(
                    "{name} returned {} at concurrency {concurrency}",
                    answer.status
                )
                .into());
            }
            latencies.push(elapsed);
            response_bytes = response_bytes.saturating_add(answer.bytes);
        }
    }
    Ok(Measurement::new(
        tier,
        name,
        concurrency,
        latencies,
        rss,
        start_rss_mib,
        electrum_before,
        lnd_before,
        node,
        lnd,
        response_bytes,
    ))
}

fn add_search_labels(db: &Arc<Mutex<Connection>>, txids: &[bitcoin::Txid]) -> AnyResult<()> {
    let mut conn = util::locked(db);
    for (n, txid) in txids.iter().step_by(997).enumerate() {
        labels::store::save(
            &mut conn,
            labels::LabelType::Tx,
            &txid.to_string(),
            &format!("measurement-mark-{n}"),
            None,
        )?;
    }
    Ok(())
}

fn print_db_rows(tier: Tier, db: &Arc<Mutex<Connection>>) -> AnyResult<()> {
    let conn = util::locked(db);
    let row = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM txs), (SELECT COUNT(*) FROM inputs), \
         (SELECT COUNT(*) FROM outputs), (SELECT COUNT(*) FROM ln_payments), \
         (SELECT COUNT(*) FROM ln_invoices), (SELECT COUNT(*) FROM ln_channel_txs), \
         (SELECT COUNT(*) FROM labels)",
        [],
        |r| {
            Ok((
                r.get::<_, u64>(0)?,
                r.get::<_, u64>(1)?,
                r.get::<_, u64>(2)?,
                r.get::<_, u64>(3)?,
                r.get::<_, u64>(4)?,
                r.get::<_, u64>(5)?,
                r.get::<_, u64>(6)?,
            ))
        },
    )?;
    println!(
        "DBROWS\t{}\ttxs={}\tinputs={}\toutputs={}\tpayments={}\tinvoices={}\tchannel_txs={}\tlabels={}",
        tier.name(),
        row.0,
        row.1,
        row.2,
        row.3,
        row.4,
        row.5,
        row.6
    );
    Ok(())
}

async fn run(tier: Tier, sync_only: bool, http_only: bool) -> AnyResult<()> {
    println!("# synthetic fixture: no real wallet, node, channel, key or transaction data");
    println!(
        "# build profile: {}; nearest-rank percentiles; {WAVES} waves; RSS sampled every 50 ms",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    print_header();
    let HonestFixture {
        chain,
        wallet_txids,
        detail_txid,
        history_coin,
        ledger,
        closed_channels,
    } = fixture(tier);
    println!(
        "FIXTURE\t{}\twallet_txs={}\tgroups={}\tlightning_per_kind={}\tclosed_channels=300",
        tier.name(),
        wallet_txids.len(),
        tier.groups(),
        tier.lightning_entries()
    );
    let lnd = FakeLnd::start_on(Mode::Normal, 0, 0).await?;
    *lnd.ledger() = ledger;
    lnd.set_answer("/v1/channels/closed", closed_channels);
    let node = FakeElectrum::start(chain)?;
    node.forward(LND_PORT, lnd.server());
    let config = config(&node, &lnd);
    let rss = RssSampler::start()?;

    let mut primary = prepare_many(&config, 1, "primary")?;
    let (returned, measurement) = measure_catchup(tier, primary, &rss, &node, &lnd).await?;
    measurement.print();
    primary = returned;
    if !http_only {
        for concurrency in CONCURRENCIES.into_iter().skip(1) {
            let prepared = prepare_many(&config, concurrency, "catchup")?;
            let (_prepared, measurement) =
                measure_catchup(tier, prepared, &rss, &node, &lnd).await?;
            measurement.print();
        }
    }
    if sync_only && http_only {
        return Err("choose only one of sync-only or http-only".into());
    }

    let (returned, measurement) =
        measure_backfill(tier, primary, tier.lightning_entries(), &rss, &node, &lnd).await?;
    measurement.print();
    primary = returned;
    if !http_only {
        for concurrency in CONCURRENCIES.into_iter().skip(1) {
            let prepared = prepare_many(&config, concurrency, "backfill")?;
            let (_prepared, measurement) =
                measure_backfill(tier, prepared, tier.lightning_entries(), &rss, &node, &lnd)
                    .await?;
            measurement.print();
        }
    }
    if sync_only {
        return Ok(());
    }

    let primary = primary.pop().ok_or("primary session missing")?;
    add_search_labels(&primary.db, &wallet_txids)?;
    print_db_rows(tier, &primary.db)?;
    let Prepared {
        db,
        config: _,
        paths,
        dir: _dir,
    } = primary;
    drop(db);

    let listener = tokio::net::TcpListener::bind((BIND_IP, 0)).await?;
    let addr = listener.local_addr()?;
    let cookie_name = server::gate::cookie_name(addr.port());
    let state = Arc::new(server::AppState {
        unlocked: Mutex::new(None),
        kdf: Arc::new(Semaphore::new(1)),
        history_work: Arc::new(Semaphore::new(server::blocking::MAX_HISTORY_WORK)),
        paths,
        last_activity: Mutex::new(server::session::Moment::now()),
        streams: Arc::new(AtomicUsize::new(0)),
        sse: server::events::SSE_TIMING,
        cookie_name: cookie_name.clone(),
        ln_accounts: Arc::new(Semaphore::new(1)),
        #[cfg(test)]
        save_pause: Mutex::new(None),
        #[cfg(test)]
        save_validation_pause: Mutex::new(None),
    });
    let app = server::router(
        Arc::clone(&state),
        Arc::new(server::gate::Loopback::new(addr.port())),
    );
    let server_task = tokio::spawn(async move {
        let _ = server::serve(listener, app).await;
    });
    let auth = unlock(addr, &cookie_name).await?;
    wait_http_ready(addr, &auth, tier.lightning_entries()).await?;

    let endpoints = [
        ("privacy", "/api/privacy".to_string()),
        (
            "privacy-history",
            format!("/api/privacy/history?coin={history_coin}"),
        ),
        (
            "privacy-sources",
            format!("/api/privacy/sources?coin={history_coin}"),
        ),
        (
            "transaction-detail",
            format!("/api/transactions/{detail_txid}"),
        ),
        ("transactions", "/api/transactions".into()),
        (
            "transactions-q",
            "/api/transactions?q=measurement-mark".into(),
        ),
        ("portfolio", "/api/portfolio/stored".into()),
        ("balance-history", "/api/history".into()),
    ];
    for (name, path) in endpoints {
        // One uncounted warm-up on the new SQLCipher connection; all measured tiers use warm cache.
        let warm = http_request(
            addr,
            Method::GET,
            &path,
            Vec::new(),
            None,
            Some(&auth),
            false,
        )
        .await?;
        if warm.status != StatusCode::OK {
            return Err(format!("warm-up {name} returned {}", warm.status).into());
        }
        for concurrency in CONCURRENCIES {
            let measurement = measure_endpoint(
                tier,
                name,
                &path,
                concurrency,
                addr,
                &auth,
                &rss,
                &node,
                &lnd,
            )
            .await?;
            measurement.print();
        }
    }
    server_task.abort();
    Ok(())
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let tier = args
        .next()
        .as_deref()
        .and_then(Tier::parse)
        .unwrap_or_else(|| {
            eprintln!("usage: measure_large S|M|L [sync-only|http-only]");
            std::process::exit(2);
        });
    let mode = args.next();
    if args.next().is_some() {
        eprintln!("usage: measure_large S|M|L [sync-only|http-only]");
        std::process::exit(2);
    }
    let (sync_only, http_only) = match mode.as_deref() {
        None => (false, false),
        Some("sync-only") => (true, false),
        Some("http-only") => (false, true),
        Some(_) => {
            eprintln!("usage: measure_large S|M|L [sync-only|http-only]");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(tier, sync_only, http_only).await {
        eprintln!("measure_large: {e}");
        std::process::exit(1);
    }
}
