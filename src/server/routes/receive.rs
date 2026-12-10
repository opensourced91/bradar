//! The Receive routes (D32): which address to hand out, an address, its QR code.

use crate::server::assets::SVG;
use crate::server::blocking::read_db;
use crate::server::gate::{Creds, session_full};
use crate::server::routes::privacy::config_wallet_ids;
use crate::server::session::{engine_overlay, pending_reader};
use crate::server::{AppError, AppState};
use crate::{labels, storage, wallet};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::sync::Arc;

/// `GET /api/receive` and `GET /api/receive/qr` query parameters, raw: checked by
/// [`receive_pick`], so a bad value is a readable 400.
#[derive(Deserialize)]
pub(crate) struct ReceiveParams {
    pub(crate) wallet: Option<String>,
    pub(crate) index: Option<String>,
}

/// The address the Receive view shows (D32): the lowest unused receive address of `wallet`, or
/// with `index` the first unused one at or after it — never past the gap limit
/// ([`wallet::receive::max_index`]). "Used" = recorded in the store, or (while Live) paid by a pending
/// coin or a pending transaction the engine sees. Missing/unknown wallet or a malformed index →
/// 400; your node's wallet or a change-only wallet (D49) → 409 saying why
/// ([`wallet::receive::NODE_WALLET`], [`wallet::receive::CHANGE_ONLY`]); nothing unused before the gap limit →
/// 409. The work (DB read + derivation) runs on the
/// blocking pool.
async fn receive_pick(
    state: &AppState,
    creds: &Creds,
    params: Result<Query<ReceiveParams>, QueryRejection>,
) -> Result<(wallet::receive::ReceiveAddress, bitcoin::Address), AppError> {
    let (config, db) = session_full(state, creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let bad = |m: &str| AppError::bad(m);
    let wallet_id = params.wallet.ok_or_else(|| bad("wallet is required"))?;
    let from = wallet::receive::parse_index(params.index.as_deref())
        .map_err(AppError::from)?
        .unwrap_or(0);
    let ids = config_wallet_ids(&config)?;
    let position = ids
        .iter()
        .position(|id| *id == wallet_id)
        .ok_or_else(|| bad("unknown wallet"))?;
    // D49: a node wallet's addresses come from the node; a change-only wallet has none to give.
    let wallet = &config.wallets[position];
    if wallet.is_node() {
        return Err(AppError(
            StatusCode::CONFLICT,
            wallet::receive::NODE_WALLET.into(),
        ));
    }
    let chain = wallet
        .receive_chain()
        .map_err(AppError::internal)?
        .ok_or_else(|| AppError(StatusCode::CONFLICT, wallet::receive::CHANGE_ONLY.into()))?;
    // While Live: what the mempool already pays on this chain (D30/D31).
    let mut used = wallet::receive::Used::default();
    if let Some(overlay) = engine_overlay(state) {
        used.indices.extend(
            overlay
                .pending
                .utxos
                .iter()
                .filter(|u| u.wallet_id == wallet_id && u.chain == wallet::receive::RECEIVE_CHAIN)
                .map(|u| u.index),
        );
    }
    let pending = pending_reader(state).and_then(|r| r.snapshot());
    used.addresses
        .extend(pending.iter().flatten().flat_map(|p| {
            p.outputs
                .iter()
                .filter(|o| {
                    o.owner.as_deref() == Some(wallet_id.as_str())
                        && o.chain == wallet::receive::RECEIVE_CHAIN
                })
                .filter_map(|o| o.address.clone())
        }));
    let gap_limit = config.gap_limit;
    let picked = read_db(db, move |conn| {
        used.indices.extend(storage::store::used_indices(
            conn,
            &wallet_id,
            wallet::receive::RECEIVE_CHAIN,
        )?);
        let picked = wallet::receive::pick(&chain, &used, gap_limit, from)?;
        let max_index = wallet::receive::max_index(used.indices.last().copied(), gap_limit);
        // D34: the label you gave this address, if any.
        let label = match &picked {
            wallet::receive::Pick::Found(_, address) => {
                labels::store::get(conn, labels::LabelType::Addr, &address.to_string())?
                    .and_then(|l| l.label)
            }
            wallet::receive::Pick::AtLimit(_) => None,
        };
        Ok((wallet_id, picked, max_index, label))
    })
    .await?;
    match picked {
        (wallet, wallet::receive::Pick::Found(index, address), max_index, label) => Ok((
            wallet::receive::ReceiveAddress {
                wallet,
                index,
                uri: wallet::receive::copy_uri(&address),
                address: address.to_string(),
                max_index,
                label,
            },
            address,
        )),
        (_, wallet::receive::Pick::AtLimit(limit), _, _) => Err(AppError(
            StatusCode::CONFLICT,
            format!(
                "no unused address up to index {limit}: that is the gap limit past your last \
                 used address — an address beyond it would not be found by a sync. Use an \
                 earlier one, or wait until one of them receives a payment."
            ),
        )),
    }
}

/// `GET /api/receive?wallet=<id>&index=<n>` — see [`receive_pick`]. Gated, read-only.
pub(crate) async fn receive_address(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<ReceiveParams>, QueryRejection>,
) -> Result<Json<wallet::receive::ReceiveAddress>, AppError> {
    let (picked, _) = receive_pick(&state, &creds, params).await?;
    Ok(Json(picked))
}

/// `GET /api/receive/qr?wallet=<id>&index=<n>` — the same address as [`receive_address`], as an
/// SVG QR code of its uppercase BIP21 URI ([`wallet::receive::qr_uri`]): `Content-Type: image/svg+xml`,
/// `no-store` like every response. It only ever encodes an address the server derived. Gated.
pub(crate) async fn receive_qr(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<ReceiveParams>, QueryRejection>,
) -> Result<Response, AppError> {
    let (_, address) = receive_pick(&state, &creds, params).await?;
    let svg =
        wallet::receive::qr_svg(&wallet::receive::qr_uri(&address)).map_err(AppError::internal)?;
    Ok(([(header::CONTENT_TYPE, SVG)], svg).into_response())
}
