//! Off the async runtime: SQLite reads, blocking work, the KDF and whole-history slots, and the
//! failed-passphrase delay.

use crate::server::{AppError, AppState};
use crate::util::locked;
use axum::http::StatusCode;
use rusqlite::Connection;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OwnedSemaphorePermit;

/// After a wrong passphrase, the KDF slot stays closed this long. With the KDF itself taking
/// about a second, guessing is throttled to roughly one try every ~2 s.
const FAILED_PASSPHRASE_DELAY: Duration = Duration::from_secs(1);

/// 429 body when another passphrase operation holds the KDF slot.
const KDF_BUSY: &str = "busy — try again in a moment";

/// Four whole-history blocking jobs may run at once. The large-history measurement's L privacy
/// request grew RSS by 325.5 MiB at C4 (p95 7.48 s) and 474.1 MiB at C16 (p95 20.02 s): four keeps
/// the single-user C4 wave unqueued while putting a ceiling on excess whole-history copies.
pub(crate) const MAX_HISTORY_WORK: usize = 4;

/// Run a read-only `query` on the history DB, on the blocking pool, under the DB lock. Any
/// error is a 500.
pub(super) async fn read_db<T: Send + 'static>(
    db: Arc<Mutex<Connection>>,
    query: impl FnOnce(&Connection) -> Result<T, Box<dyn std::error::Error>> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(move || query(&locked(&db)).map_err(|e| e.to_string()))
        .await
        .map_err(AppError::internal)?
        .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// Take the KDF slot, or fail fast with 429 if another passphrase operation holds it.
pub(super) fn kdf_permit(state: &AppState) -> Result<OwnedSemaphorePermit, AppError> {
    Arc::clone(&state.kdf)
        .try_acquire_owned()
        .map_err(|_| AppError(StatusCode::TOO_MANY_REQUESTS, KDF_BUSY.into()))
}

/// Run blocking `work` on tokio's blocking pool while `guard` (a single-flight permit or flag)
/// stays held until the work itself has finished, then hand the guard back.
///
/// Why move the guard *into* the task: if the browser disconnects, axum drops this handler's
/// future — a guard held here would be released at once while the KDF kept running, and
/// a client could start a second one by simply aborting. The task owns the guard instead, so the
/// slot frees only when the work does.
pub(super) async fn run_blocking<G, T>(
    guard: G,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<(T, G), AppError>
where
    G: Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || (work(), guard))
        .await
        .map_err(AppError::internal)
}

/// Run one whole-history job after taking a shared slot; extra requests wait before entering the
/// blocking pool. The task owns the slot until the work ends, including when its client disconnects.
pub(super) async fn run_history<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let permit = Arc::clone(&state.history_work)
        .acquire_owned()
        .await
        .map_err(AppError::internal)?;
    let (result, _permit) = run_blocking(permit, work).await?;
    Ok(result)
}

/// After a wrong passphrase, keep the KDF slot closed for [`FAILED_PASSPHRASE_DELAY`]. The sleep
/// runs in its own spawned task that owns the permit, so it completes even if the client aborts
/// the request — the next guess still has to wait.
pub(super) async fn throttle(permit: OwnedSemaphorePermit) {
    let hold = tokio::spawn(async move {
        tokio::time::sleep(FAILED_PASSPHRASE_DELAY).await;
        drop(permit);
    });
    let _ = hold.await;
}

/// Run `f` on the blocking pool and wait for it — CPU work (parsing and validating a config)
/// that must not hold one of the async runtime's few worker threads (D44).
pub(super) async fn off_runtime<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(AppError::internal(e)))
}
