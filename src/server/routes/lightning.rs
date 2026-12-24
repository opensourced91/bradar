//! The Lightning routes (D45, D48): the node's status and its on-chain accounts. Its payments
//! are listed by the Activity feed (`GET /api/transactions`, D58).

use crate::server::blocking::read_db;
use crate::server::gate::{Creds, session_full};
use crate::server::{AppError, AppState};
use crate::util::locked;
use crate::wallet::config::Config;
use crate::{labels, lightning, privacy, storage};
use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use std::sync::Arc;

/// The session's Lightning view, when a node is configured (D50: what the privacy findings
/// read of the node — taken from memory, never fetched for this).
pub(super) fn lightning_view(
    state: &AppState,
    config: &Config,
) -> Option<lightning::LightningView> {
    config.lightning.as_ref()?;
    locked(&state.unlocked).as_ref().map(|u| u.lightning.view())
}

/// `GET /api/lightning` body: the view, and how many findings the Privacy tab shows about the
/// node (D50) — absent without a node, or when they couldn't be worked out.
#[derive(Serialize)]
pub(crate) struct LightningStatus {
    #[serde(flatten)]
    view: lightning::LightningView,
    #[serde(skip_serializing_if = "Option::is_none")]
    privacy_findings: Option<u32>,
}

/// `GET /api/lightning` (D45): your Lightning node's state and the last data fetched from it —
/// node, balances, channels — from memory (the poll task's snapshot; nothing is stored). Never
/// the credential, the certificate or the onion. Gated; the page fetches it at start and when the
/// event stream sends `lightning`. With a node, also the count of the Privacy tab's findings
/// about it (D50: [`privacy::lightning::node_findings`] over the same facts; a few indexed
/// queries, no history scan) — a failure there only leaves the count out.
pub(crate) async fn lightning_status(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<LightningStatus>, AppError> {
    let (view, config, db) = {
        let guard = locked(&state.unlocked);
        match guard.as_ref() {
            Some(u) if creds.matches(u) => (u.lightning.view(), u.config.clone(), u.db.clone()),
            _ => return Err(AppError::locked()),
        }
    };
    if config.lightning.is_none() {
        return Ok(Json(LightningStatus {
            view,
            privacy_findings: None,
        }));
    }
    // The view goes into the blocking task and comes back with the count: moved, not cloned.
    let (view, counted) = tokio::task::spawn_blocking(move || {
        let counted = (|| {
            let conn = locked(&db);
            let labels = labels::store::index(&conn)?;
            let channels = lightning::channels::index(&conn)?;
            let facts =
                privacy::history::lightning_facts(&conn, &view, &config, &labels, &channels)?;
            let n = privacy::lightning::node_findings(&facts).len();
            Ok::<_, Box<dyn std::error::Error>>(u32::try_from(n).unwrap_or(u32::MAX))
        })()
        // The error becomes its text inside the task: a `Box<dyn Error>` isn't `Send`.
        .map_err(|e| e.to_string());
        (view, counted)
    })
    .await
    .map_err(AppError::internal)?;
    let privacy_findings = counted
        .map_err(|e| eprintln!("lightning: the privacy findings couldn't be counted: {e}"))
        .ok();
    Ok(Json(LightningStatus {
        view,
        privacy_findings,
    }))
}

/// `GET /api/lightning/accounts` body (D48, D62 §7).
#[derive(Serialize)]
pub(crate) struct LnAccountsBody {
    /// The app's accounts call the stored credential lacks (LND:
    /// `/walletrpc.WalletKit/ListAccounts`; Core Lightning: `unavailable on Core Lightning`);
    /// then nothing was asked and `proposal` is `null`.
    missing: Option<&'static str>,
    proposal: Option<lightning::accounts::Proposal>,
}

/// `GET /api/lightning/accounts` (D48, D62 §7): read your node's on-chain wallet accounts **now**
/// (`WalletKit.ListAccounts`, over Tor — only when the user presses *Watch the node's on-chain
/// wallet*, never by the poll loop) and answer what the app would add: per account its type,
/// path, derived counts, the descriptor(s), whether each is already watched, and a gap-limit
/// warning ([`lightning::accounts::propose`]). **Changes nothing**: the page saves the ticked
/// wallets through the normal config save. Gated; no node → 404; one at a time (429); a
/// credential without the call → 200 with `missing` (nothing sent) — for Core Lightning that is
/// `"unavailable on Core Lightning"`, as its on-chain wallet has no watchable descriptor or xpub
/// (D62 §7); the node unreachable or refusing → 502 with its reason. Not counted as activity (a
/// GET). The operation task owns the single-flight permit until the node read and proposal both
/// finish, even if the browser disconnects and drops this handler.
pub(crate) async fn lightning_accounts(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<LnAccountsBody>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Some(ln) = config.lightning.clone() else {
        return Err(AppError(
            StatusCode::NOT_FOUND,
            "No Lightning node is connected.".into(),
        ));
    };
    let call = lightning::Call::Accounts;
    if !ln.allowed().is_some_and(|a| a.grants(call)) {
        return Ok(Json(LnAccountsBody {
            missing: Some(ln.kind.call_name(call)),
            proposal: None,
        }));
    }
    let slot = Arc::clone(&state.ln_accounts)
        .try_acquire_owned()
        .map_err(|_| {
            AppError(
                StatusCode::TOO_MANY_REQUESTS,
                "Your node's accounts are being read already.".into(),
            )
        })?;
    let kind = ln.kind;
    // A disconnected browser drops only the JoinHandle: the operation keeps its permit until
    // all of its blocking and async work has ended.
    tokio::spawn(async move {
        let _slot = slot;
        let accounts = kind
            .accounts(&ln, &config.tor_proxy)
            .await
            .map_err(|e| match e {
                lightning::AccountsError::Setup(m) => AppError(StatusCode::CONFLICT, m),
                lightning::AccountsError::Node(e) => {
                    AppError(StatusCode::BAD_GATEWAY, e.to_string())
                }
            })?;
        let proposal = read_db(db, move |conn| {
            let last_used =
                |wallet: &str, chain: u32| -> Result<Option<u32>, Box<dyn std::error::Error>> {
                    Ok(storage::store::used_indices(conn, wallet, chain)?
                        .last()
                        .copied())
                };
            lightning::accounts::propose(&accounts, &config, &last_used)
        })
        .await?;
        Ok(Json(LnAccountsBody {
            missing: None,
            proposal: Some(proposal),
        }))
    })
    .await
    .map_err(AppError::internal)?
}
