//! Setup, unlock and logout; the live engine's lifecycle (start, restart, stop) and the
//! session's end; activity and auto-lock.

use crate::server::blocking::{kdf_permit, run_blocking, throttle};
use crate::server::gate::{Creds, SessionKey, open_session, session_config};
use crate::server::routes::config::ConfigPayload;
#[cfg(test)]
use crate::server::setup_validation_paused;
use crate::server::{AppError, AppState, Unlocked};
use crate::storage::access::AccessError;
use crate::util::locked;
use crate::wallet::config::Config;
use crate::{chain, lightning, storage};
use axum::{Form, Json, body::Bytes, extract::State, http::StatusCode, response::Redirect};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use rusqlite::Connection;
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::OwnedSemaphorePermit;
use zeroize::Zeroizing;

/// How long Lock / logout / auto-lock / config save wait for the live engine's thread to end
/// before detaching it (its write gate already refuses every write, D27). Bounds the response.
const ENGINE_STOP_WAIT: Duration = Duration::from_secs(5);

/// How often the auto-lock task checks for inactivity (D28).
const AUTO_LOCK_CHECK: Duration = Duration::from_secs(30);

/// Slack added to the auto-lock setting: the page reports activity at most once per minute,
/// so the last report can be up to this much older than the last real keypress or move (D28).
const ACTIVITY_GRACE: Duration = Duration::from_secs(60);

/// Setup's answer when a vault already exists (409).
const VAULT_EXISTS: &str = "A vault already exists — unlock it instead.";

/// Create the vault from the entered config (names included), then open a session.
///
/// The body is taken as raw bytes (≤ [`CONFIG_BODY_LIMIT`](super::CONFIG_BODY_LIMIT)) so an existing vault is refused
/// (409) before anything is parsed. The KDF slot is taken before validation (429 if busy), and
/// the blocking task owns it throughout validation and vault creation (D44). No session is needed
/// here, so a local process must not be able to multiply expensive setup work.
pub(super) async fn setup(
    State(state): State<Arc<AppState>>,
    jar: CookieJar,
    body: Bytes,
) -> Result<(CookieJar, Json<SessionKey>), AppError> {
    if storage::vault::exists(&state.paths.vault) {
        return Err(AppError(StatusCode::CONFLICT, VAULT_EXISTS.into()));
    }
    let permit = kdf_permit(&state)?;
    #[cfg(test)]
    setup_validation_paused(&state).await;
    let (validated, permit) = run_blocking(permit, move || {
        let Json(payload) = Json::<ConfigPayload>::from_bytes(&body)
            .map_err(|e| AppError(e.status(), e.body_text()))?;
        payload.into_parts(None)
    })
    .await?;
    let (passphrase, config) = validated?;
    storage::access::check_new_passphrase(&passphrase).map_err(AppError::from_access)?;
    let paths = state.paths.clone();
    // The passphrase moves into the closure and is scrubbed when it ends; we only lend `&str`.
    let (created, _permit) = run_blocking(permit, move || {
        let (config, mut db) = storage::access::create(&paths, config, &passphrase)?;
        reconcile_ownership(&mut db, &config);
        Ok::<_, AccessError>((config, db))
    })
    .await?;
    let (config, db) = created.map_err(AppError::from_access)?;
    touch(&state);
    let (jar, key) = open_session(&state, config, db, jar);
    Ok((jar, Json(SessionKey { key })))
}

/// Run [`storage::ownership::reconcile`] right after the DB is opened with a config (finish the
/// removals a pending mark names; align chains). A failure is logged, not fatal: unlocking must
/// still work so the config can be fixed, and the next unlock retries. Once both reconciles
/// succeed the pending-removal mark is cleared.
pub(super) fn reconcile_ownership(db: &mut Connection, config: &Config) {
    let mut done = true;
    // D46: no node configured → no Lightning history (finishes a removal whose purge failed;
    // `lightning::store::reconcile` purges only when the pending mark names `lightning`).
    if let Err(e) = lightning::store::reconcile(db, config.lightning.is_some()) {
        done = false;
        eprintln!("history: the Lightning history could not be checked yet: {e}");
    }
    if let Err(e) = storage::ownership::reconcile(db, config) {
        done = false;
        eprintln!("history: ownership check failed (retried at next unlock): {e}");
    }
    if done {
        match storage::store::pending_forget(db) {
            Ok(marked) if !marked.is_empty() => {
                if let Err(e) = storage::store::set_pending_forget(db, &Default::default()) {
                    eprintln!("history: a finished removal's mark could not be cleared yet: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("history: the pending removal mark could not be read: {e}"),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct UnlockForm {
    pub(super) passphrase: String,
}

/// Decrypt the vault and open the DB with the key it holds (`storage::access::open`) — or refuse
/// data this app doesn't open, unchanged, with a 409 saying what to do (D38). `open` checks
/// through a read-only connection before any migration that the history holds no wallets or
/// Lightning rows the vault doesn't list unless a pending-removal mark explains them, and
/// refuses unchanged (428) otherwise; then [`reconcile_ownership`] finishes marked removals.
/// Right passphrase → 200 with the session cookie and the page key in the body
/// ([`SessionKey`], D44); wrong → 401 after a 1 s throttle; another passphrase operation in
/// progress → 429.
pub(super) async fn unlock(
    State(state): State<Arc<AppState>>,
    jar: CookieJar,
    Form(form): Form<UnlockForm>,
) -> Result<(CookieJar, Json<SessionKey>), AppError> {
    // Scrub our owned copy of the passphrase on drop; hand it on as `&str` only.
    let passphrase = Zeroizing::new(form.passphrase);
    let permit = kdf_permit(&state)?;
    let paths = state.paths.clone();
    let (opened, permit) = run_blocking(permit, move || {
        let (config, mut db) = storage::access::open(&paths, &passphrase)?;
        reconcile_ownership(&mut db, &config);
        Ok::<_, AccessError>((config, db))
    })
    .await?;
    match opened {
        Ok((config, db)) => {
            touch(&state);
            let (jar, key) = open_session(&state, config, db, jar);
            Ok((jar, Json(SessionKey { key })))
        }
        Err(AccessError::WrongPassphrase) => {
            throttle(permit).await;
            Err(AppError(
                StatusCode::UNAUTHORIZED,
                "wrong passphrase — try again".into(),
            ))
        }
        Err(e) => Err(AppError::from_access(e)),
    }
}

/// Lock: stop the live engine, forget the in-memory config, close the DB and clear the session
/// cookie — only for the session holder: without a valid session this just redirects to `/` and
/// changes nothing, so no other page or process can lock you out.
pub(super) async fn logout(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    jar: CookieJar,
) -> (CookieJar, Redirect) {
    if session_config(&state, &creds).is_none() {
        return (jar, Redirect::to("/"));
    }
    lock_session(&state).await;
    let mut gone = Cookie::new(state.cookie_name.clone(), "");
    gone.set_path("/");
    (jar.remove(gone), Redirect::to("/"))
}

/// A saved config drops the labels import waiting for its confirm (D34): it was checked against
/// the wallets of before — a removed wallet's labels must not come back. (The confirm checks
/// ownership again as well, inside its write.) Only if this DB's session is still the one.
pub(super) fn drop_pending_import(state: &AppState, db: &Arc<Mutex<Connection>>) {
    if let Some(u) = locked(&state.unlocked).as_mut()
        && Arc::ptr_eq(&u.db, db)
    {
        u.pending_import = None;
    }
}

/// Take the engine out of this DB's session (to stop it), if that session is still unlocked.
/// A config save revalidates this identity after taking the KDF slot; checking it again here
/// keeps even the engine-removal mutation scoped to the session that started the save.
pub(super) fn take_engine(
    state: &AppState,
    db: &Arc<Mutex<Connection>>,
) -> Option<chain::live::Engine> {
    let mut session = locked(&state.unlocked);
    let u = session.as_mut()?;
    if !Arc::ptr_eq(&u.db, db) {
        return None;
    }
    u.engine.take()
}

/// Stop the Lightning task before a config save's vault write ([`lightning::Lightning::suspend`]),
/// if this DB's session is still the one.
pub(super) fn suspend_lightning(state: &AppState, db: &Arc<Mutex<Connection>>) {
    if let Some(u) = locked(&state.unlocked).as_mut()
        && Arc::ptr_eq(&u.db, db)
    {
        u.lightning.suspend();
    }
}

/// Put `config` in force and start an engine for it — if this DB's session is still unlocked
/// (a Lock may have happened meanwhile: then nothing starts). Putting a different config in
/// force raises the session's revision so a save based on older settings is refused; a failed
/// save puts the same config back, keeping the revision. The Lightning task follows the config
/// too (restarted when its section changed).
pub(super) fn restart_engine(state: &AppState, db: &Arc<Mutex<Connection>>, config: Arc<Config>) {
    if let Some(u) = locked(&state.unlocked).as_mut()
        && Arc::ptr_eq(&u.db, db)
    {
        if !Arc::ptr_eq(&u.config, &config) {
            u.config_revision += 1;
        }
        u.config = Arc::clone(&config);
        // D45: restarted only if the node's settings (or the Tor proxy) changed.
        u.lightning.apply(&config);
        if let Some(stale) = u
            .engine
            .replace(chain::live::Engine::start(config, Arc::clone(db)))
        {
            drop(stale); // signals Stop; can't normally happen (we took it out)
        }
    }
}

/// Stop an engine on the blocking pool, waiting at most [`ENGINE_STOP_WAIT`].
pub(super) async fn stop_engine(engine: Option<chain::live::Engine>) {
    if let Some(engine) = engine {
        let stopped = tokio::task::spawn_blocking(move || engine.stop(ENGINE_STOP_WAIT)).await;
        if !matches!(stopped, Ok(true)) {
            eprintln!(
                "live: the previous connection is still waiting on the node; it will close by itself and can't write anything"
            );
        }
    }
}

/// THE lock path (Lock button, logout, auto-lock): drop the decrypted state and the session —
/// its event streams get `locked` and end at once — stop the engine (bounded wait), and close
/// the DB.
pub(super) async fn lock_session(state: &AppState) {
    let taken = locked(&state.unlocked).take();
    end_session(taken).await;
}

/// [`lock_session`], but only if the session is still the one of `db`: a save that failed
/// unexpectedly locks its own session, never a later one.
pub(super) async fn lock_session_of(state: &AppState, db: &Arc<Mutex<Connection>>) {
    let taken = {
        let mut unlocked = locked(&state.unlocked);
        let ours = unlocked.as_ref().is_some_and(|u| Arc::ptr_eq(&u.db, db));
        if ours { unlocked.take() } else { None }
    };
    end_session(taken).await;
}

/// End a session taken out of the state: streams first, then the engine, then the DB.
async fn end_session(taken: Option<Unlocked>) {
    if let Some(Unlocked {
        alive,
        engine,
        db,
        lightning,
        ..
    }) = taken
    {
        drop(alive); // first: the streams must not wait for the engine to stop
        drop(lightning); // invalidate queued history writes, abort the task; one running DB step may finish
        stop_engine(engine).await;
        drop(db); // the last reference unless an engine had to be detached
    }
}

/// Error mapping for passphrase checks inside a session (save config, change passphrase): a
/// wrong passphrase is 403 — not 401, which would mean "locked" to the page — after the same 1 s
/// throttle as unlock; everything else maps as usual and frees the KDF slot at once.
pub(super) async fn signed_in_failure(e: AccessError, permit: OwnedSemaphorePermit) -> AppError {
    match e {
        AccessError::WrongPassphrase => {
            throttle(permit).await;
            AppError(StatusCode::FORBIDDEN, "wrong passphrase".into())
        }
        other => AppError::from_access(other),
    }
}

/// What `/api/live` says in the moment a config save restarts the engine.
pub(super) fn restarting_view() -> chain::live::LiveView {
    chain::live::LiveView {
        phase: "connecting",
        tip: None,
        checked_tip: None,
        version: 0,
        store_version: 0,
        pending_version: 0,
        pending: Vec::new(),
        progress: None,
        last_contact: None,
        retry_at: None,
        address_limit: None,
        error: None,
    }
}

/// The engine's tip + pending overlay, if Live.
pub(super) fn engine_overlay(state: &AppState) -> Option<chain::live::Overlay> {
    locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref())
        .and_then(chain::live::Engine::overlay)
}

/// `POST /api/activity` (D28): the page's heartbeat on real input (keys, pointer, wheel),
/// at most once a minute. Resets the idle timer. Gated (401 when locked → the page redirects).
pub(super) async fn activity(State(state): State<Arc<AppState>>, creds: Creds) -> StatusCode {
    if session_config(&state, &creds).is_none() {
        return StatusCode::UNAUTHORIZED;
    }
    touch(&state);
    StatusCode::NO_CONTENT
}

/// A point in time on two clocks. `Instant` stops while the computer sleeps (macOS and Linux);
/// `SystemTime` counts sleep but can be set by hand. Idle time is the larger of the two.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(crate) struct Moment {
    pub(super) uptime: Instant,
    pub(super) wall: SystemTime,
}

impl Moment {
    pub(crate) fn now() -> Self {
        Moment {
            uptime: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    /// Time since `earlier`: the larger of the two clocks. A wall clock set backwards counts as
    /// zero, so the uptime clock decides then.
    fn since(self, earlier: Moment) -> Duration {
        let wall = self.wall.duration_since(earlier.wall).unwrap_or_default();
        self.uptime
            .saturating_duration_since(earlier.uptime)
            .max(wall)
    }
}

/// Record human activity now (D28).
pub(super) fn touch(state: &AppState) {
    *locked(&state.last_activity) = Moment::now();
}

/// Idle longer than the setting (plus [`ACTIVITY_GRACE`])? Pure, so it's unit-tested.
pub(super) fn idle_too_long(last_activity: Moment, now: Moment, minutes: u32) -> bool {
    now.since(last_activity) > Duration::from_secs(u64::from(minutes) * 60) + ACTIVITY_GRACE
}

/// One auto-lock check at `now` (a parameter, so tests use a fake clock): lock — exactly the
/// Lock path — when unlocked and idle too long. Returns whether it locked. The line is printed
/// before the lock path awaits the engine: a tick run by the session gate is aborted when the
/// page leaves, which must not lose it.
pub(super) async fn auto_lock_tick(state: &AppState, now: Moment) -> bool {
    let due = {
        let guard = locked(&state.unlocked);
        guard.as_ref().is_some_and(|u| {
            idle_too_long(
                *locked(&state.last_activity),
                now,
                u.config.auto_lock_minutes,
            )
        })
    };
    if due {
        eprintln!("locked after inactivity");
        lock_session(state).await;
    }
    due
}

/// The auto-lock task (D28): every [`AUTO_LOCK_CHECK`], [`auto_lock_tick`].
pub(crate) async fn auto_lock_task(state: Arc<AppState>) {
    let mut every = tokio::time::interval(AUTO_LOCK_CHECK);
    loop {
        every.tick().await;
        auto_lock_tick(&state, Moment::now()).await;
    }
}

/// The session engine's pending-tx reader, if an engine runs.
pub(super) fn pending_reader(state: &AppState) -> Option<chain::live::PendingReader> {
    locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref().map(chain::live::Engine::pending_reader))
}
