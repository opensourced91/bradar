//! The portfolio, the transaction history and one transaction's detail; rescan and the live
//! status.

use crate::server::blocking::{read_db, run_history};
use crate::server::gate::{Creds, session_config, session_full};
use crate::server::routes::privacy::config_wallet_ids;
use crate::server::session::{pending_reader, restarting_view, touch};
use crate::server::{AppError, AppState};
use crate::util::locked;
use crate::wallet::portfolio::Portfolio;
use crate::wallet::transactions::{InputView, OutputView, TxDetail};
use crate::{chain, labels, lightning, privacy, server, storage, wallet};
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// 409 body of `POST /rescan` when no engine runs (a config save is restarting it) or a rescan
/// is already under way.
const RESCAN_BUSY: &str = "A rescan is already running, or the connection is restarting after a \
     save — watch the status at the top.";

/// Portfolio built from the stored graph (D17 store-first) — instant, no network, no Tor. While
/// the live engine is Live (D27) it adds real confirmation counts and the pending overlay:
/// pending sats, pending coins, coins being spent (D30). The page's only portfolio source: it
/// reloads it when an event says the engine's state changed.
pub(crate) async fn portfolio_stored(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<Portfolio>, AppError> {
    #[cfg(test)]
    let result = portfolio_stored_inner(State(state), creds, None).await;
    #[cfg(not(test))]
    let result = portfolio_stored_inner(State(state), creds).await;
    result
}

/// Barrier-controlled pause between the route's stored reads and its overlay read, while the DB
/// lock is held. The test proves that a confirmation commit cannot land between those reads.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct PortfolioPause {
    pub(crate) reached: std::sync::Barrier,
    pub(crate) resume: std::sync::Barrier,
}

#[cfg(test)]
pub(crate) async fn portfolio_stored_paused(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    pause: Arc<PortfolioPause>,
) -> Result<Json<Portfolio>, AppError> {
    portfolio_stored_inner(State(state), creds, Some(pause)).await
}

async fn portfolio_stored_inner(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    #[cfg(test)] pause: Option<Arc<PortfolioPause>>,
) -> Result<Json<Portfolio>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    // Take the reader here, but lock the DB first and the live state second inside the DB read.
    let reader = pending_reader(&state);
    let portfolio = run_history(&state, move || {
        // One coherent stored + overlay snapshot. The test pause is between the reads, with the
        // DB lock still held; both locks are released before the (CPU-only) fold.
        let (utxos, ix, overlay) = {
            let conn = locked(&db);
            let utxos = storage::store::current_utxos(&conn).map_err(|e| e.to_string())?;
            let ix = labels::store::index(&conn).map_err(|e| e.to_string())?;
            #[cfg(test)]
            if let Some(pause) = &pause {
                pause.reached.wait();
                pause.resume.wait();
            }
            let overlay = reader
                .as_ref()
                .and_then(chain::live::PendingReader::overlay);
            (utxos, ix, overlay)
        };
        let mut portfolio =
            wallet::portfolio::portfolio_from_stored(&config, &utxos, overlay.as_ref())
                .map_err(|e| e.to_string())?;
        // D34: each coin's shown label — own, else its address's, else its transaction's.
        for u in &mut portfolio.utxos {
            let address = (!u.address.is_empty()).then_some(u.address.as_str());
            u.label = ix.coin_inherited(&u.txid, u.vout, address);
        }
        Ok(portfolio)
    })
    .await?
    .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(portfolio))
}

/// `POST /rescan` — **Rescan from scratch** (D30; the Maintenance section, and the pill's
/// Restart): the live engine forgets every stored status and runs a full catch-up. Fire and
/// forget: 202 at once; progress and outcome show in the status pill (via the event stream).
/// 409 while a config save restarts the engine or an earlier rescan is still unanswered. A
/// user action: counts as activity (D28). Gated; Origin-guarded like every POST.
pub(crate) async fn rescan_now(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<StatusCode, AppError> {
    if session_config(&state, &creds).is_none() {
        return Err(AppError::locked());
    }
    touch(&state);
    let mut unlocked = locked(&state.unlocked);
    let Some(u) = unlocked.as_mut() else {
        return Err(AppError::locked());
    };
    // The outcome receiver is dropped: the engine's answer is the pill, not this response.
    match u.engine.as_ref().and_then(chain::live::Engine::rescan) {
        Some(_outcome) => {
            // D46: the Lightning history is forgotten and fetched again too.
            u.lightning.rescan();
            Ok(StatusCode::ACCEPTED)
        }
        None => Err(AppError(StatusCode::CONFLICT, RESCAN_BUSY.into())),
    }
}

/// `GET /api/live` (D27): the engine's phase, tip, version, pending amounts per wallet and
/// error — the same view each event of `/api/events` carries. Gated; carries no address or
/// coin (only the `error` text may name a txid, for the signed-in user). The page asks it when its event stream fails (401 → the unlock screen).
pub(crate) async fn live_status(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<chain::live::LiveView>, AppError> {
    if session_config(&state, &creds).is_none() {
        return Err(AppError::locked());
    }
    let view = locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref().map(chain::live::Engine::view))
        .unwrap_or_else(restarting_view);
    Ok(Json(view))
}

/// Balance-over-time points `(unix_time, cumulative_sats)` from the stored graph. Gated.
pub(crate) async fn history(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<Vec<(i64, i64)>>, AppError> {
    let (_config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let points = read_db(db, storage::store::balance_over_time).await?;
    Ok(Json(points))
}

/// `GET /api/transactions` query parameters, raw: every one is checked by
/// [`wallet::transactions::parse_list_query`] and [`wallet::feed::parse_query`], so a bad value
/// is a readable 400, never a silent default.
#[derive(Deserialize)]
pub(crate) struct TxListParams {
    pub(crate) wallet: Option<String>,
    /// `received` · `sent` · `internal` (D32).
    #[serde(rename = "type")]
    pub(crate) tx_type: Option<String>,
    /// The feed's cursor (D58): `o:<height:txid>|l:<time:kind:index>`.
    pub(crate) before: Option<String>,
    pub(crate) limit: Option<String>,
    /// A label search (D34): only transactions whose labels contain it.
    pub(crate) q: Option<String>,
    /// `all` · `onchain` · `lightning` (D58).
    pub(crate) source: Option<String>,
    /// `1` = include failed Lightning payments.
    pub(crate) failed: Option<String>,
}

/// `GET /api/transactions` body: a page of the feed, and on the FIRST page (no `before`) the
/// pending ones — on-chain txs (D31; `pending_available: false` and no `pending` unless the
/// engine is Live) and unpaid invoices (`waiting`, D58).
#[derive(Serialize)]
pub(crate) struct TxListBody {
    #[serde(flatten)]
    pub(crate) page: wallet::feed::Page,
    /// Pending txs, newest first (first page, on-chain listed, while Live only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending: Option<Vec<wallet::pending_tx::PendingSummary>>,
    /// Whether `pending` could be told (first page, on-chain listed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_available: Option<bool>,
    /// Your open invoices not yet expired, newest first (first page, Lightning listed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) waiting: Option<Vec<lightning::store::Waiting>>,
    /// Of the payments and invoices calls, the ones the stored credential doesn't allow (first
    /// page, Lightning asked for and a node configured; absent when none is missing), in the
    /// node kind's own names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) ln_missing: Vec<&'static str>,
    /// With a label search, on the first page: how many transactions match it (stored and
    /// pending, under the same filters).
    #[serde(skip_serializing_if = "Option::is_none")]
    match_count: Option<usize>,
}

/// A page of the Activity feed (D25, D58), newest first: on-chain transactions and Lightning
/// payments merged by time (`source=all|onchain|lightning`, [`wallet::feed`]), optionally for one
/// wallet (on-chain only: Lightning is the node's) and of one type
/// (`type=received|sent|internal`, D32 — for Lightning received / sent / to yourself);
/// `failed=1` adds failed payments. The first page also carries the pending txs (D31) under
/// the same filters — read under the same DB lock as the page, so a tx is never in both lists
/// nor in neither — and the unpaid invoices. A label search (`q`) lists on-chain only. Gated,
/// read-only. A malformed cursor, a limit outside 1..=200, a wallet id not in the config, any
/// other `type`, `source` or `failed` → 400. The query is extracted as a `Result` so the
/// session is checked before anything else.
pub(crate) async fn transactions_page(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<TxListParams>, QueryRejection>,
) -> Result<Json<TxListBody>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let order = config_wallet_ids(&config)?;
    let list = wallet::transactions::parse_list_query(
        params.wallet.as_deref(),
        params.tx_type.as_deref(),
        None,
        params.limit.as_deref(),
        &order,
    )
    .map_err(AppError::from)?;
    let query = wallet::feed::parse_query(
        list,
        params.source.as_deref(),
        params.failed.as_deref(),
        params.before.as_deref(),
    )
    .map_err(AppError::from)?;
    let folded = labels::parse_query(params.q.as_deref()).map_err(|e| AppError::bad(e.0))?;
    // Lightning: only with a node configured; the calls its credential lacks, said on page one.
    let configured = config.lightning.is_some();
    let ln_missing = match config.lightning.as_ref() {
        Some(ln) if query.source.lightning() && query.first() => {
            let allowed = ln.allowed();
            [lightning::Call::Payments, lightning::Call::Invoices]
                .into_iter()
                .filter(|c| !allowed.is_some_and(|a| a.grants(*c)))
                .map(|c| ln.kind.call_name(c))
                .collect()
        }
        _ => Vec::new(),
    };
    let now = i64::try_from(chain::provider::unix_now()).unwrap_or(i64::MAX);
    let reader = pending_reader(&state);
    let body = read_db(db, move |conn| {
        let ix = labels::store::index(conn)?;
        let only = server::routes::labels::search_set(conn, &ix, folded.as_deref())?;
        let node = lightning::store::node(conn)?.filter(|_| configured);
        let page = wallet::feed::list(conn, &order, &query, &ix, only.as_ref(), node.as_deref())?;
        if !query.first() {
            return Ok(TxListBody {
                page,
                pending: None,
                pending_available: None,
                waiting: None,
                ln_missing,
                match_count: None,
            });
        }
        let waiting = match node.as_deref() {
            Some(node) if query.lightning_listed(Some(node), only.is_some()) => {
                Some(lightning::store::waiting(conn, node, now)?)
            }
            _ => None,
        };
        if !query.source.onchain() {
            return Ok(TxListBody {
                page,
                pending: None,
                pending_available: None,
                waiting,
                ln_missing,
                match_count: None,
            });
        }
        // Still under the DB lock: consistent with the page just read.
        let pending = reader.and_then(|r| r.snapshot());
        let mut rows = pending
            .as_deref()
            .map(|p| {
                // D48: each pending tx's channel tag, read under the same lock.
                let mut channels = std::collections::HashMap::new();
                for tx in p {
                    if let Some(tag) = wallet::transactions::channel_of(conn, &tx.txid, &tx.inputs)?
                    {
                        channels.insert(tx.txid.clone(), tag);
                    }
                }
                wallet::pending_tx::summaries(
                    p,
                    &order,
                    query.list.wallet.as_deref(),
                    query.list.tx_type,
                    &channels,
                )
            })
            .transpose()?;
        if let (Some(rows), Some(pending)) = (rows.as_mut(), pending.as_deref()) {
            wallet::pending_tx::apply_labels(rows, pending, &ix, folded.as_deref())?;
        }
        let match_count = match &only {
            Some(set) => Some(
                wallet::transactions::count_matching(conn, &query.list, set, &page.candidates)?
                    + rows.as_ref().map_or(0, Vec::len),
            ),
            None => None,
        };
        Ok(TxListBody {
            page,
            pending_available: Some(rows.is_some()),
            pending: rows,
            waiting,
            ln_missing,
            match_count,
        })
    })
    .await?;
    Ok(Json(body))
}

/// A stored tx's detail, or a pending one's (D31).
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum AnyTxDetail {
    Stored(TxDetail),
    Pending(wallet::pending_tx::PendingDetail),
}

impl AnyTxDetail {
    /// The txid and the rows, whichever kind it is.
    fn rows(&self) -> (&str, &[InputView], &[OutputView]) {
        match self {
            AnyTxDetail::Stored(d) => (&d.txid, &d.inputs, &d.outputs),
            AnyTxDetail::Pending(d) => (&d.txid, &d.inputs, &d.outputs),
        }
    }

    /// What the raw tx says beyond its coins, for the wallet fingerprint (D43): a stored tx's
    /// locktime is compared to its block, a pending one's to the tip it was seen at; the fee
    /// (whoever paid it) and the size give the fee rate (D52).
    fn meta(&self) -> privacy::fingerprint::TxMeta {
        match self {
            AnyTxDetail::Stored(d) => privacy::fingerprint::TxMeta {
                version: d.version,
                locktime: d.locktime,
                height: Some(d.height),
                fee: d.tx_fee.and_then(|f| u64::try_from(f).ok()),
                vsize: d.vsize.and_then(|v| u64::try_from(v).ok()),
            },
            AnyTxDetail::Pending(d) => privacy::fingerprint::TxMeta {
                version: Some(d.version),
                locktime: Some(d.locktime),
                height: Some(d.tip),
                fee: d.tx_fee.and_then(|f| u64::try_from(f).ok()),
                vsize: u64::try_from(d.vsize).ok(),
            },
        }
    }
}

/// `GET /api/transactions/{txid}` body: the detail, plus its labels (D34) and its privacy
/// findings (D37; always present, maybe empty).
#[derive(Serialize)]
pub(crate) struct LabelledDetail {
    #[serde(flatten)]
    pub(crate) detail: AnyTxDetail,
    labels: server::routes::labels::DetailLabels,
    privacy: Vec<privacy::Finding>,
    /// It opened, closed or swept a channel of your node (D48): the channel point, its peer
    /// and capacity; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<lightning::channels::ChannelTag>,
}

/// One transaction in detail (D25): inputs and outputs with owner and change flags, plus type,
/// nets and fee — a stored tx, or else a pending one while Live (D31: `pending: true`,
/// `first_seen`, `replaceable`, `height`; unknown input values `null`) — with its labels (D34)
/// and its privacy findings (D37: [`privacy::analyze`] over the same rows — a few indexed
/// counts, no network). The rows are loaded under the DB lock, which is released before the
/// views, fingerprinting and next-spend assessment run (D59). Gated, read-only. Malformed txid
/// → 400; neither stored nor pending → 404.
pub(crate) async fn transaction_detail(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    Path(txid): Path<String>,
) -> Result<Json<LabelledDetail>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    wallet::transactions::parse_txid(&txid).map_err(AppError::from)?;
    let order = config_wallet_ids(&config)?;
    let reader = pending_reader(&state);
    let settings = privacy::Settings {
        dust_threshold_sats: config.dust_threshold_sats,
    };
    let found = run_history(&state, move || -> Result<Option<LabelledDetail>, String> {
        // DB → live state: the label index, the pending snapshot and every row the findings
        // need are read under the lock, in that order; everything after it is pure CPU and runs
        // with the lock released, so a sync write never waits for the fingerprinting.
        let (ix, pending, detail, channel, fundings, rows) = {
            let conn = locked(&db);
            let ix = labels::store::index(&conn).map_err(|e| e.to_string())?;
            let pending = reader.and_then(|r| r.snapshot());
            let pending_txs = pending.as_deref().unwrap_or_default();
            let detail = match wallet::transactions::detail(&conn, &order, &txid)
                .map_err(|e| e.to_string())?
            {
                Some(stored) => AnyTxDetail::Stored(stored),
                None => {
                    let Some(p) = pending_txs.iter().find(|p| p.txid == txid) else {
                        return Ok(None);
                    };
                    AnyTxDetail::Pending(
                        wallet::pending_tx::detail(p, &order).map_err(|e| e.to_string())?,
                    )
                }
            };
            let (txid, inputs, outputs) = detail.rows();
            let channel =
                wallet::transactions::channel_of(&conn, txid, inputs).map_err(|e| e.to_string())?;
            // D67 §2: a coin's origin can depend on whether its creating tx is a deposit (and
            // not a channel funding), so the fundings come in as data.
            let channels = lightning::channels::index(&conn).map_err(|e| e.to_string())?;
            let fundings = privacy::history::fundings(&channels);
            let view = privacy::TxView::new(inputs, outputs)
                .with_meta(detail.meta())
                .with_txid(txid);
            let rows = privacy::history::load_index(&conn, &view, pending_txs)
                .map_err(|e| e.to_string())?;
            (ix, pending, detail, channel, fundings, rows)
        };
        // The view borrows the detail's rows; the findings own their data, so the borrow ends
        // here and `detail` can move into the body below.
        let (labels, privacy) = {
            let (txid, inputs, outputs) = detail.rows();
            let view = privacy::TxView::new(inputs, outputs)
                .with_meta(detail.meta())
                .with_txid(txid);
            let index = privacy::history::index_from(
                rows,
                &view,
                pending.as_deref().unwrap_or_default(),
                &config,
                &ix,
                &fundings,
            );
            (
                server::routes::labels::detail_labels(&ix, txid, inputs, outputs),
                privacy::analyze(&view, &index, &settings),
            )
        };
        Ok(Some(LabelledDetail {
            detail,
            labels,
            privacy,
            channel,
        }))
    })
    .await?
    .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    found.map(Json).ok_or_else(|| {
        AppError(
            StatusCode::NOT_FOUND,
            "transaction not in your stored history, nor pending".into(),
        )
    })
}
