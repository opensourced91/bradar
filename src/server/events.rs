//! `GET /api/events` — the page's live updates as Server-Sent Events (D30).

use crate::chain;
use crate::server::gate::{Creds, token_eq};
use crate::server::session::restarting_view;
use crate::server::{AppError, AppState};
use crate::util::locked;
use axum::{
    extract::State,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
};
use futures_util::Stream;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::watch;

/// Most event streams (`GET /api/events`) one session may hold open — a few tabs (D30).
pub(super) const MAX_STREAMS_PER_SESSION: usize = 4;

/// Most event streams open in total.
pub(super) const MAX_STREAMS: usize = 8;

/// 429 body when a stream limit is reached.
const TOO_MANY_STREAMS: &str = "too many open live-update streams — close a tab";

/// How long a browser waits before reconnecting a dropped event stream (the SSE `retry:`).
const SSE_RETRY: Duration = Duration::from_millis(3_000);

/// The event stream's timings (D30). [`SSE_TIMING`] is production; tests shrink them.
#[derive(Clone, Copy)]
pub(crate) struct SseTiming {
    /// At most one `state` event per this window: a burst of changes becomes one event.
    pub(super) coalesce: Duration,
    /// A comment line after this much silence, so a dead connection is noticed (and proxies
    /// keep the stream open).
    pub(super) heartbeat: Duration,
    /// While a config save restarts the engine, how often the stream looks for the new one.
    pub(super) resubscribe: Duration,
}

pub(crate) const SSE_TIMING: SseTiming = SseTiming {
    coalesce: Duration::from_millis(500),
    heartbeat: Duration::from_secs(15),
    resubscribe: Duration::from_millis(200),
};

/// `GET /api/events` — the page's live updates as **Server-Sent Events** (D30). Each event is
/// `event: state`, `id:` = its version, `data:` = the [`chain::live::LiveView`] JSON (exactly what
/// `/api/live` shows — nothing about addresses or coins); `retry: 3000`. At most one per
/// [`SseTiming::coalesce`]; a comment line after [`SseTiming::heartbeat`] of silence. When the
/// session ends — Lock, logout, auto-lock, a new unlock — the stream sends `event: locked` and
/// ends. Gated (401); never counts as activity (D28); at most [`MAX_STREAMS_PER_SESSION`] per
/// session and [`MAX_STREAMS`] in all (429). Same-origin `EventSource`: the CSP's
/// `connect-src 'self'` already covers it.
pub(super) async fn events(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Response, AppError> {
    let opened = {
        let guard = locked(&state.unlocked);
        match guard.as_ref() {
            Some(u) if creds.matches(u) => Some((
                u.token.clone(),
                u.alive.subscribe(),
                Arc::clone(&u.streams),
                u.engine.as_ref().and_then(chain::live::Engine::subscribe),
                u.lightning.subscribe(),
            )),
            _ => None,
        }
    };
    let (token, alive, session_streams, live, lightning) = opened.ok_or_else(AppError::locked)?;
    let slot = StreamSlot::claim(&state.streams, &session_streams)
        .ok_or_else(|| AppError(StatusCode::TOO_MANY_REQUESTS, TOO_MANY_STREAMS.into()))?;
    let stream = EventStream {
        timing: state.sse,
        state,
        token,
        alive,
        live,
        lightning: Some(lightning),
        _slot: slot,
        last_state: None,
        last_emit: tokio::time::Instant::now(),
        done: false,
    };
    Ok(Sse::new(stream.into_stream()).into_response())
}

/// One open event stream's place in the limits: claimed when it opens, given back when it is
/// dropped — however it ends (the client went away, the session ended).
pub(super) struct StreamSlot {
    all: Arc<AtomicUsize>,
    session: Arc<AtomicUsize>,
}

impl StreamSlot {
    /// Take one place in both counts, or `None` (taking nothing) if either is full.
    pub(super) fn claim(all: &Arc<AtomicUsize>, session: &Arc<AtomicUsize>) -> Option<Self> {
        if !take_one(all, MAX_STREAMS) {
            return None;
        }
        if !take_one(session, MAX_STREAMS_PER_SESSION) {
            all.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(StreamSlot {
            all: Arc::clone(all),
            session: Arc::clone(session),
        })
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        self.all.fetch_sub(1, Ordering::SeqCst);
        self.session.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Add one to `count` unless it is at `max` — one atomic step, so two openers can't both
/// squeeze past the limit.
fn take_one(count: &AtomicUsize, max: usize) -> bool {
    count
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < max).then_some(n + 1)
        })
        .is_ok()
}

/// What woke an event stream up.
enum Wake {
    /// The session ended.
    Ended,
    /// The engine published a new view.
    Changed,
    /// The engine's channel closed (a config save replaced it).
    EngineGone,
    /// The Lightning snapshot changed (D45).
    Lightning,
    /// The Lightning channel closed (the session is ending).
    LightningGone,
    /// Silence long enough for a heartbeat.
    Heartbeat,
}

/// Where a stream finds the session's engine.
enum Lookup {
    /// The session is gone (or is another one now).
    Ended,
    /// A config save is restarting the engine: look again shortly.
    Restarting,
    /// The engine's view channel.
    Engine(watch::Receiver<chain::live::LiveView>),
}

/// The state of one event stream: which session it belongs to, the engine's view channel, and
/// its timing marks. Owned by the stream, so dropping the stream (the client left) drops it all.
struct EventStream {
    state: Arc<AppState>,
    /// The session it was opened in; a new unlock (a new token) ends it.
    token: String,
    /// Closes when the session ends.
    alive: watch::Receiver<()>,
    /// The engine's views; `None` while a config save restarts the engine.
    live: Option<watch::Receiver<chain::live::LiveView>>,
    /// The Lightning snapshot's version (D45): a change is sent as `event: lightning`. Lives
    /// with the session (a config save restarts only its task), so it is never resubscribed;
    /// `None` once its channel closed.
    lightning: Option<watch::Receiver<u64>>,
    timing: SseTiming,
    _slot: StreamSlot,
    /// When the last `state` event went out (`None` before the first).
    last_state: Option<tokio::time::Instant>,
    /// When anything (a heartbeat too) last went out.
    last_emit: tokio::time::Instant,
    /// `locked` was sent: the stream ends.
    done: bool,
}

impl EventStream {
    /// The stream of events: each item is [`EventStream::next_event`]; `None` ends it.
    fn into_stream(self) -> impl Stream<Item = Result<Event, Infallible>> {
        futures_util::stream::unfold(self, |mut s| async move {
            let event = s.next_event().await?;
            Some((Ok(event), s))
        })
    }

    /// Wait for the next thing to send: the first state at once, then a (coalesced) state on
    /// every change, a heartbeat after silence, `locked` when the session ends — then `None`.
    async fn next_event(&mut self) -> Option<Event> {
        if self.done {
            return None;
        }
        loop {
            if self.live.is_none() && !self.resubscribe().await {
                return Some(self.locked());
            }
            let Some(live) = self.live.as_mut() else {
                continue;
            };
            if self.last_state.is_none() {
                return Some(self.state_event());
            }
            let heartbeat_at = self.last_emit + self.timing.heartbeat;
            // Two disjoint fields borrowed mutably at once (`live` above, `lightning` here):
            // the borrow checker allows it because they are different fields of `self`.
            let lightning = self.lightning.as_mut();
            // `biased`: the session's end wins over everything else that is ready.
            let wake = tokio::select! {
                biased;
                _ = self.alive.changed() => Wake::Ended,
                changed = live.changed() => match changed {
                    Ok(()) => Wake::Changed,
                    Err(_) => Wake::EngineGone,
                },
                changed = async {
                    match lightning {
                        Some(rx) => rx.changed().await,
                        None => std::future::pending().await,
                    }
                } => match changed {
                    Ok(()) => Wake::Lightning,
                    Err(_) => Wake::LightningGone,
                },
                () = tokio::time::sleep_until(heartbeat_at) => Wake::Heartbeat,
            };
            match wake {
                Wake::Ended => return Some(self.locked()),
                Wake::EngineGone => self.live = None, // look for the restarted one
                Wake::LightningGone => self.lightning = None,
                Wake::Lightning => return Some(self.lightning_event()),
                Wake::Heartbeat => {
                    self.last_emit = tokio::time::Instant::now();
                    return Some(Event::default().comment("heartbeat"));
                }
                Wake::Changed => {
                    // Coalesce: wait out the rest of the window; whatever arrives meanwhile is
                    // folded in, since the channel keeps only the latest view.
                    if let Some(sent) = self.last_state {
                        tokio::select! {
                            biased;
                            _ = self.alive.changed() => return Some(self.locked()),
                            () = tokio::time::sleep_until(sent + self.timing.coalesce) => {}
                        }
                    }
                    return Some(self.state_event());
                }
            }
        }
    }

    /// Find the session's (new) engine; `false` if the session ended first. The new channel
    /// is marked changed, so its current view goes out next.
    async fn resubscribe(&mut self) -> bool {
        loop {
            match self.lookup() {
                Lookup::Ended => return false,
                Lookup::Engine(mut rx) => {
                    rx.mark_changed();
                    self.live = Some(rx);
                    return true;
                }
                Lookup::Restarting => {}
            }
            tokio::select! {
                biased;
                _ = self.alive.changed() => return false,
                () = tokio::time::sleep(self.timing.resubscribe) => {}
            }
        }
    }

    fn lookup(&self) -> Lookup {
        let guard = locked(&self.state.unlocked);
        match guard.as_ref() {
            Some(u) if token_eq(&u.token, &self.token) => u
                .engine
                .as_ref()
                .and_then(chain::live::Engine::subscribe)
                .map_or(Lookup::Restarting, Lookup::Engine),
            _ => Lookup::Ended,
        }
    }

    /// `event: state` with the latest view (marking it seen).
    fn state_event(&mut self) -> Event {
        let view = self
            .live
            .as_mut()
            .map_or_else(restarting_view, |rx| rx.borrow_and_update().clone());
        let now = tokio::time::Instant::now();
        self.last_state = Some(now);
        self.last_emit = now;
        Event::default()
            .event("state")
            .id(view.version.to_string())
            .retry(SSE_RETRY)
            .json_data(&view)
            .unwrap_or_else(|_| Event::default().comment("state not serializable"))
    }

    /// `event: lightning` with the snapshot's version (D45): a nudge only — the page fetches
    /// `GET /api/lightning` for the data.
    fn lightning_event(&mut self) -> Event {
        let version = self
            .lightning
            .as_mut()
            .map_or(0, |rx| *rx.borrow_and_update());
        self.last_emit = tokio::time::Instant::now();
        Event::default()
            .event("lightning")
            .data(version.to_string())
    }

    /// `event: locked` — the last one.
    fn locked(&mut self) -> Event {
        self.done = true;
        Event::default().event("locked").data("locked")
    }
}
