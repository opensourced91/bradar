//! The Privacy routes (D41): the report, a coin's history and the sources linked to a coin.

use crate::server::blocking::run_history;
use crate::server::gate::{Creds, session_full};
use crate::server::routes::lightning::lightning_view;
use crate::server::session::pending_reader;
use crate::server::{AppError, AppState};
use crate::util::locked;
use crate::wallet::config::Config;
use crate::{chain, labels, lightning, privacy, wallet};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
};
use rusqlite::Connection;
use serde::Deserialize;
use std::sync::{Arc, Mutex};

/// What `privacy_report` and `coin_history` read under the DB lock: every stored tx's rows,
/// the labels, the stored next-spend answers (D53), and the engine's pending txs — the snapshot taken under the lock too, so a tx is
/// never both missing and pending. The analysis runs after the lock is released.
type HistoryRows = (
    Vec<privacy::history::StoredRows>,
    labels::LabelIndex,
    privacy::next_spend::NextSpends,
    Vec<wallet::pending_tx::PendingTx>,
);

/// Read [`HistoryRows`] (three one-pass queries and the labels, [`privacy::history::load`]).
fn load_privacy_rows(
    db: &Mutex<Connection>,
    reader: Option<chain::live::PendingReader>,
) -> Result<HistoryRows, String> {
    let conn = locked(db);
    Ok((
        privacy::history::load(&conn).map_err(|e| e.to_string())?,
        labels::store::index(&conn).map_err(|e| e.to_string())?,
        privacy::next_spend::load(&conn).map_err(|e| e.to_string())?,
        reader.and_then(|r| r.snapshot()).unwrap_or_default(),
    ))
}

/// Your coins' privacy (D40, D41): each unspent coin's notes, the groups an observer could
/// link, and what you can do — [`privacy::report_with`], one computation over the whole stored
/// history plus the engine's pending txs (while Live), with your labels' origin tags. Computed on
/// request, nothing persisted, no network request; fetched by the Coins and Privacy tabs only, so
/// the portfolio and the live updates never wait for it. The DB lock is held only while the rows
/// are read ([`load_privacy_rows`]) — the analysis runs after it is released. Gated, read-only.
pub(crate) async fn privacy_report(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<privacy::Report>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let reader = pending_reader(&state);
    let ln_view = lightning_view(&state, &config);
    let settings = privacy::Settings {
        dust_threshold_sats: config.dust_threshold_sats,
    };
    let report = run_history(&state, move || {
        let (stored, labels, checked, pending) = load_privacy_rows(&db, reader)?;
        // D50: your node's channel txs (their notes join the coins'), and what the node shows.
        let (channels, node) = {
            let conn = locked(&db);
            let channels = lightning::channels::index(&conn).map_err(|e| e.to_string())?;
            let node = ln_view
                .as_ref()
                .map(|v| privacy::history::lightning_facts(&conn, v, &config, &labels, &channels))
                .transpose()
                .map_err(|e| e.to_string())?;
            (channels, node)
        };
        // The views borrow `stored` and `pending`, which live to the end of this closure; the
        // report owns its strings, so it can leave it.
        let txs = privacy::history::views(&stored, &pending);
        // D67 §2: the deposit rule needs your node's channel funding txids as data.
        let fundings = privacy::history::fundings(&channels);
        // D43/D59: one full fingerprint pass per report, shared by its change habits and the
        // wallets it shows.
        let wallets = privacy::fingerprint::profiles(&txs);
        let sides = privacy::fingerprint::change_sides_of(&wallets);
        let index = privacy::history::full_index_with_sides(
            &txs, &labels, &config, &checked, sides, &fundings,
        );
        Ok::<_, String>(privacy::report_with(
            &txs,
            &index,
            &settings,
            &channels,
            node.as_ref(),
            wallets,
        ))
    })
    .await?
    .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(report))
}

/// `GET /api/privacy/history` query parameters, raw: checked by [`coin_history`], so a bad
/// value is a readable 400.
#[derive(Deserialize)]
pub(crate) struct CoinHistoryParams {
    pub(crate) coin: Option<String>,
}

/// The history of one coin of yours, held or spent (D42): `?coin=<txid>:<vout>` —
/// [`privacy::provenance::history`] over the same rows as [`privacy_report`] (stored and
/// pending), computed on request, nothing persisted, no network request. Gated (401); a
/// missing or malformed reference → 400 ([`privacy::provenance::parse_coin`]: 64 lowercase
/// hex, `:`, a `u32`); a coin that isn't yours, or isn't in your history → 404. Read-only.
pub(crate) async fn coin_history(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<CoinHistoryParams>, QueryRejection>,
) -> Result<Json<privacy::provenance::CoinHistory>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let raw = params
        .coin
        .ok_or_else(|| AppError::bad("coin is required"))?;
    // `parse_coin` borrows the txid from `raw`; the blocking task needs its own copy.
    let (txid, vout) = privacy::provenance::parse_coin(&raw)
        .map(|(txid, vout)| (txid.to_string(), vout))
        .map_err(AppError::bad)?;
    let reader = pending_reader(&state);
    let settings = privacy::Settings {
        dust_threshold_sats: config.dust_threshold_sats,
    };
    let found = run_history(&state, move || {
        let (stored, labels, checked, pending) = load_privacy_rows(&db, reader)?;
        // D48: your node's channel txs, to name a channel open or close on the way.
        let channels = lightning::channels::index(&locked(&db)).map_err(|e| e.to_string())?;
        let fundings = privacy::history::fundings(&channels);
        let txs = privacy::history::views(&stored, &pending);
        let index = privacy::history::full_index(&txs, &labels, &config, &checked, &fundings);
        Ok::<_, String>(privacy::provenance::history(
            &txs,
            &index,
            &settings,
            &labels,
            &channels,
            (&txid, vout),
        ))
    })
    .await?
    .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    found.map(Json).ok_or_else(|| {
        AppError(
            StatusCode::NOT_FOUND,
            "not a coin of yours in your history".into(),
        )
    })
}

/// `GET /api/privacy/sources` query parameters: the same strict `coin` reference as
/// [`coin_history`], checked in [`coin_sources`] so a bad value is a readable 400.
#[derive(Deserialize)]
pub(crate) struct CoinSourcesParams {
    pub(crate) coin: Option<String>,
}

/// The KYC sources linked to one coin and the reason for each (D67 §3):
/// `?coin=<txid>:<vout>` — [`privacy::sources::reasons`] over the same rows as
/// [`privacy_report`] (stored and pending), computed on request, nothing persisted, no network
/// request. Gated (401); a missing or malformed reference → 400
/// ([`privacy::provenance::parse_coin`]: 64 lowercase hex, `:`, a `u32`); a coin that isn't yours,
/// or isn't in your history → 404. Read-only.
pub(crate) async fn coin_sources(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<CoinSourcesParams>, QueryRejection>,
) -> Result<Json<privacy::sources::CoinSources>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let raw = params
        .coin
        .ok_or_else(|| AppError::bad("coin is required"))?;
    // `parse_coin` borrows the txid from `raw`; the blocking task needs its own copy.
    let (txid, vout) = privacy::provenance::parse_coin(&raw)
        .map(|(txid, vout)| (txid.to_string(), vout))
        .map_err(AppError::bad)?;
    let reader = pending_reader(&state);
    let settings = privacy::Settings {
        dust_threshold_sats: config.dust_threshold_sats,
    };
    let found = run_history(&state, move || {
        let (stored, labels, checked, pending) = load_privacy_rows(&db, reader)?;
        let channels = lightning::channels::index(&locked(&db)).map_err(|e| e.to_string())?;
        let fundings = privacy::history::fundings(&channels);
        let txs = privacy::history::views(&stored, &pending);
        let index = privacy::history::full_index(&txs, &labels, &config, &checked, &fundings);
        let graph = privacy::graph::build(&txs, &index, &settings);
        Ok::<_, String>(privacy::sources::reasons(
            &txs,
            &graph,
            &index,
            (&txid, vout),
        ))
    })
    .await?
    .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    found.map(Json).ok_or_else(|| {
        AppError(
            StatusCode::NOT_FOUND,
            "not a coin of yours in your history".into(),
        )
    })
}

/// The config's wallet ids, in config order. A validated config always has them; failing that
/// is a server error.
pub(super) fn config_wallet_ids(config: &Config) -> Result<Vec<String>, AppError> {
    config.wallet_ids().map_err(AppError::internal)
}
