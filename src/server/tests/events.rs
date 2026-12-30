//! The event stream: its gate, following the engine, heartbeats, limits, and its end.

use super::*;

/// An unlocked state (stream timings `sse`) over `config`, and its session cookie.
fn unlocked_with(config: Config, path: &TempPath, sse: SseTiming) -> (Arc<AppState>, Creds) {
    let state = Arc::new(AppState {
        sse,
        ..test_state()
    });
    let db = storage::store::open(path, &storage::db_key::DbKey::test()).unwrap();
    let jar = test_session(&state, config, db);
    (state, jar)
}

/// The `state` event's view.
fn state_of(event: &str) -> serde_json::Value {
    assert_eq!(field(event, "event"), Some("state"), "{event}");
    serde_json::from_str(field(event, "data").unwrap()).unwrap()
}

/// The session's engine (test access).
fn poke(state: &AppState) {
    locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref())
        .unwrap()
        .poke();
}

#[tokio::test]
async fn events_need_a_session() {
    let path = TempPath::db("main_sse_gate");
    let (state, _jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let stranger = stranger();
    for jar in [Creds::default(), stranger] {
        assert_eq!(
            open_events(&state, &jar).await.err(),
            Some(StatusCode::UNAUTHORIZED)
        );
    }
    assert_eq!(state.streams.load(Ordering::SeqCst), 0);
}

// The first event is the current state at once (id = version, retry 3000); a burst of
// changes becomes ONE event after the coalescing window carrying the latest version; a real
// change on the node (a payment) is pushed too.
#[tokio::test]
async fn events_follow_the_engine_and_coalesce_bursts() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_sse_events");
    let (state, jar) = unlocked_with(demo_config(node.proxy()), &path, sse_timing(300, 60_000));
    let first_view = wait_view(&state, "live", |v| v.phase == "live").await;
    let mut body = open_events(&state, &jar).await.unwrap();
    let first = next_event(&mut body, Duration::from_secs(5)).await.unwrap();
    let sent = Instant::now();
    assert_eq!(
        field(&first, "id"),
        Some(first_view.version.to_string().as_str())
    );
    assert_eq!(field(&first, "retry"), Some("3000"));
    let view = state_of(&first);
    assert_eq!(
        (
            view["phase"].as_str(),
            view["tip"].as_u64(),
            view["checked_tip"].as_u64()
        ),
        (Some("live"), Some(140), Some(140))
    );
    for key in [
        "store_version",
        "pending",
        "progress",
        "last_contact",
        "error",
    ] {
        assert!(view.get(key).is_some(), "{key} missing: {view}");
    }

    for _ in 0..20 {
        poke(&state);
    }
    let latest = live_view(&state).unwrap().version;
    let burst = next_event(&mut body, Duration::from_secs(5)).await.unwrap();
    assert!(
        sent.elapsed() >= Duration::from_millis(280),
        "{:?}",
        sent.elapsed()
    );
    assert_eq!(field(&burst, "id"), Some(latest.to_string().as_str()));
    assert_eq!(
        next_event(&mut body, Duration::from_millis(700)).await,
        None,
        "twenty changes, one event"
    );

    node.pay(&fake::address(&fake::segwit_descriptor(), 0, 5), 4_000);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let event = next_event(&mut body, Duration::from_secs(15))
            .await
            .unwrap();
        let view = state_of(&event);
        if view["pending"][0]["sats"] == 7_000 {
            break;
        }
        assert!(Instant::now() < deadline, "no pending 7000 event");
    }
    lock_session(&state).await;
    expect_locked(&mut body).await;
}

// Silence → a heartbeat comment.
#[tokio::test]
async fn a_quiet_stream_sends_heartbeats() {
    let path = TempPath::db("main_sse_heartbeat");
    let (state, jar) = unlocked_with(
        demo_config("127.0.0.1:9".into()),
        &path,
        sse_timing(50, 150),
    );
    let mut body = open_events(&state, &jar).await.unwrap();
    next_event(&mut body, Duration::from_secs(5)).await.unwrap();
    let mut beats = 0;
    while beats < 2 {
        let event = next_event(&mut body, Duration::from_secs(5)).await.unwrap();
        if event.starts_with(':') {
            assert_eq!(event, ": heartbeat\n\n");
            beats += 1;
        }
    }
    lock_session(&state).await;
}

// At most 4 streams per session (429 beyond); a closed one frees its place. The global
// bound of 8 is the same mechanism, checked on the slot itself.
#[tokio::test]
async fn event_streams_are_limited() {
    let path = TempPath::db("main_sse_limits");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let mut open = Vec::new();
    for _ in 0..MAX_STREAMS_PER_SESSION {
        open.push(open_events(&state, &jar).await.unwrap());
    }
    assert_eq!(
        open_events(&state, &jar).await.err(),
        Some(StatusCode::TOO_MANY_REQUESTS)
    );
    drop(open.pop()); // the client went away
    assert!(open_events(&state, &jar).await.is_ok());
    drop(open);
    assert_eq!(state.streams.load(Ordering::SeqCst), 0);

    let all = Arc::new(AtomicUsize::new(MAX_STREAMS));
    let session = Arc::new(AtomicUsize::new(0));
    assert!(StreamSlot::claim(&all, &session).is_none());
    assert_eq!(session.load(Ordering::SeqCst), 0); // nothing taken on refusal
    all.store(MAX_STREAMS - 1, Ordering::SeqCst);
    let slot = StreamSlot::claim(&all, &session).unwrap();
    assert_eq!(
        (all.load(Ordering::SeqCst), session.load(Ordering::SeqCst)),
        (MAX_STREAMS, 1)
    );
    drop(slot);
    assert_eq!(
        (all.load(Ordering::SeqCst), session.load(Ordering::SeqCst)),
        (MAX_STREAMS - 1, 0)
    );
}

// Every way a session ends sends `locked` and ends the stream: Lock (the lock path),
// logout (the Lock button's POST), and a new unlock (the token rotates).
#[tokio::test]
async fn lock_logout_and_a_new_unlock_end_the_streams() {
    for how in ["lock", "logout", "unlock"] {
        let path = TempPath::db("main_sse_end");
        let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
        let mut body = open_events(&state, &jar).await.unwrap();
        next_event(&mut body, Duration::from_secs(5)).await.unwrap();
        let second = TempPath::db("main_sse_end_2");
        match how {
            "lock" => lock_session(&state).await,
            "logout" => {
                drop(logout(State(Arc::clone(&state)), jar.clone(), CookieJar::new()).await)
            }
            _ => {
                let db = storage::store::open(&second, &storage::db_key::DbKey::test()).unwrap();
                let new_jar = test_session(&state, demo_config("127.0.0.1:9".into()), db);
                // The new session streams on its own; the old cookie is refused.
                assert!(open_events(&state, &new_jar).await.is_ok());
                assert_eq!(
                    open_events(&state, &jar).await.err(),
                    Some(StatusCode::UNAUTHORIZED)
                );
            }
        }
        expect_locked(&mut body).await;
        lock_session(&state).await;
    }
}

// An open stream is not activity (D28): the idle clock (a fake one here) runs on, the
// auto-lock fires — and that ends the stream with `locked`.
#[tokio::test]
async fn an_open_stream_is_not_activity_and_auto_lock_ends_it() {
    let path = TempPath::db("main_sse_idle");
    let mut cfg = demo_config("127.0.0.1:9".into());
    cfg.auto_lock_minutes = 1;
    let (state, jar) = unlocked_with(cfg, &path, sse_timing(20, 50));
    let old = Moment::now() - Duration::from_secs(5);
    *locked(&state.last_activity) = old;
    let mut body = open_events(&state, &jar).await.unwrap();
    for _ in 0..4 {
        next_event(&mut body, Duration::from_secs(5)).await.unwrap(); // state, heartbeats
    }
    poke(&state);
    assert_eq!(*locked(&state.last_activity), old);
    assert!(auto_lock_tick(&state, old + Duration::from_secs(121)).await);
    expect_locked(&mut body).await;
}

// A config save replaces the engine: the stream stays open and follows the new one.
#[tokio::test]
async fn a_stream_follows_the_engine_across_a_restart() {
    let path = TempPath::db("main_sse_restart");
    let (state, jar) = unlocked_with(
        demo_config("127.0.0.1:9".into()),
        &path,
        sse_timing(20, 60_000),
    );
    let mut body = open_events(&state, &jar).await.unwrap();
    let first = state_of(&next_event(&mut body, Duration::from_secs(5)).await.unwrap());
    let (config, db) = session_full(&state, &jar).unwrap();
    stop_engine(take_engine(&state, &db)).await;
    tokio::time::sleep(Duration::from_millis(100)).await; // the stream looks for it meanwhile
    restart_engine(&state, &db, config);
    let event = next_event(&mut body, Duration::from_secs(5)).await.unwrap();
    let next = state_of(&event);
    assert!(
        next["version"].as_u64() >= first["version"].as_u64(),
        "{next}"
    );
    lock_session(&state).await;
    expect_locked(&mut body).await;
}

// ---- the real router: removed routes, guards, the stream over HTTP ----
