use super::*;
use crate::lightning::history::{HistoryDb, PAGE_MIN, SyncState};
use crate::lightning::store;
use crate::lightning::{Hub, Poll, State, Timing};
use crate::testing::fake_electrum::FAKE_ONION;
use crate::testing::fake_lnd::{self, FakeLnd, Mode, TestCert, demo_node};
use bitcoin::hex::DisplayHex;
use serde_json::{Value, json};

fn config(fake: &FakeLnd, pin: Option<&TestCert>) -> LightningConfig {
    LightningConfig {
        kind: Default::default(),
        onion: FAKE_ONION.into(),
        port: fake_lnd::LND_PORT,
        macaroon: Zeroizing::new(fake.macaroon_hex()),
        rune: None,
        cert: pin.map(|c| c.der.to_lower_hex_string()),
    }
}

fn lnd(fake: &FakeLnd, pin: Option<&TestCert>) -> Lnd {
    Lnd::new(&config(fake, pin), &fake.proxy()).unwrap().0
}

/// The whole path: SOCKS5 by name → TLS (no pin, an onion) → the channel GETs on ONE
/// connection, each carrying the macaroon; the answers decoded into the app's types.
#[tokio::test]
async fn reads_the_fake_node_through_socks_and_tls() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let node = lnd(&fake, None);
    let demo = demo_node();
    assert_eq!(node.info().await.unwrap(), demo.info);
    assert_eq!(node.channels().await.unwrap(), demo.channels);
    assert_eq!(node.pending_channels().await.unwrap(), demo.pending);
    assert_eq!(node.closed_channels().await.unwrap(), demo.closed);
    assert_eq!(node.balance().await.unwrap(), demo.balance);
    let requests = fake.requests();
    let paths: Vec<_> = requests.iter().map(|r| r.path.as_str()).collect();
    let expected: Vec<_> = Endpoint::ALL[..5].iter().map(|e| e.path()).collect();
    assert_eq!(paths, expected);
    assert!(requests.iter().all(|r| r.method == "GET"), "GET only");
    assert!(
        requests.iter().all(|r| r.macaroon == fake.macaroon_hex()),
        "the macaroon header"
    );
    assert_eq!(
        fake.targets(),
        vec![format!("{FAKE_ONION}:{}", fake_lnd::LND_PORT)],
        "one connection, by name"
    );
}

/// LND adds incoming HTLCs to `unsettled_local_balance` and outgoing ones to
/// `unsettled_remote_balance`; the app's two fields mean out (`unsettled_local`, what you are
/// sending) and in (`unsettled_remote`, what is arriving).
#[tokio::test]
async fn in_flight_htlcs_map_outgoing_and_incoming_to_the_right_sides() {
    let fake = FakeLnd::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.unsettled_incoming_sat = 5_000;
        ledger.unsettled_outgoing_sat = 7_000;
    }
    let balance = lnd(&fake, None).balance().await.unwrap();
    assert_eq!(
        (balance.unsettled_local, balance.unsettled_remote),
        (7_000, 5_000),
        "outgoing 7,000 sats is out; incoming 5,000 sats is in"
    );
    assert_eq!((balance.local, balance.remote), (1_880_000, 1_560_000));
}

#[tokio::test]
async fn refuses_non_mainnet_or_missing_lnd_networks() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let cases = [
        (
            "testnet",
            Some(json!([{ "chain": "bitcoin", "network": "testnet" }])),
        ),
        (
            "signet",
            Some(json!([{ "chain": "bitcoin", "network": "signet" }])),
        ),
        (
            "regtest",
            Some(json!([{ "chain": "bitcoin", "network": "regtest" }])),
        ),
        (
            "unknown",
            Some(json!([{ "chain": "bitcoin", "network": "unknown" }])),
        ),
        (
            "empty network",
            Some(json!([{ "chain": "bitcoin", "network": "" }])),
        ),
        ("missing network", Some(json!([{ "chain": "bitcoin" }]))),
        ("empty chains", Some(json!([]))),
        ("missing chains", None),
    ];
    for (name, chains) in cases {
        let mut info = fake_lnd::info_json();
        if let Some(chains) = chains {
            info["chains"] = chains;
        } else {
            info.as_object_mut().unwrap().remove("chains");
        }
        fake.set_answer("/v1/getinfo", info);
        let err = lnd(&fake, None).info().await.unwrap_err();
        assert!(
            matches!(&err, NodeError::Invalid(message) if message.contains("mainnet only")),
            "{name}: {err:?}"
        );
    }
    fake.set_answer("/v1/getinfo", fake_lnd::info_json());
    assert_eq!(lnd(&fake, None).info().await.unwrap().network, "mainnet");
}

#[tokio::test]
async fn a_pinned_certificate_is_required_to_match() {
    let fake = FakeLnd::start(Mode::Normal).await;
    assert!(
        lnd(&fake, Some(fake.cert())).info().await.is_ok(),
        "the right pin"
    );
    let other = TestCert::new();
    let e = lnd(&fake, Some(&other)).info().await.unwrap_err();
    assert_eq!(
        e,
        NodeError::Unreachable(
            "the node's TLS certificate isn't the one you entered (LND may have made a new one: \
             enter its current tls.cert in Settings → Node)"
                .into()
        )
    );
}

/// A node that presents a certificate but signs with another key: the handshake signature
/// check fails — with the certificate pinned, and with none (the onion case) alike.
#[tokio::test]
async fn a_certificate_without_its_key_fails_the_handshake() {
    let fake = FakeLnd::start(Mode::WrongKey).await;
    for pin in [Some(fake.cert()), None] {
        let e = lnd(&fake, pin).info().await.unwrap_err();
        let NodeError::Unreachable(text) = &e else {
            panic!("{e:?}")
        };
        assert!(
            text.starts_with("TLS with your Lightning node failed"),
            "{text}"
        );
    }
    assert!(fake.requests().is_empty(), "no request was sent");
}

#[tokio::test]
async fn permission_denied_and_refused_macaroons_are_told_apart() {
    let fake = FakeLnd::start(Mode::DenyClosed).await;
    let node = lnd(&fake, None);
    assert!(matches!(
        node.closed_channels().await,
        Err(NodeError::Denied(_))
    ));
    assert!(node.info().await.is_ok());
    let fake = FakeLnd::start(Mode::RefuseMacaroon).await;
    let e = lnd(&fake, None).info().await.unwrap_err();
    assert!(
        matches!(&e, NodeError::Refused(m) if m.contains("verification failed")),
        "{e:?}"
    );
}

#[tokio::test]
async fn an_oversized_answer_is_refused() {
    let fake = FakeLnd::start(Mode::Huge).await;
    let e = lnd(&fake, None).channels().await.unwrap_err();
    assert!(
        matches!(&e, NodeError::TooLarge(m) if m.contains("larger than 2 MiB")),
        "{e:?}"
    );
}

#[tokio::test]
async fn a_silent_node_times_out() {
    let fake = FakeLnd::start(Mode::Silent).await;
    let node = lnd(&fake, None).with_request_timeout(Duration::from_millis(300));
    let e = node.info().await.unwrap_err();
    assert!(
        matches!(&e, NodeError::Unreachable(m) if m.contains("didn't answer")),
        "{e:?}"
    );
}

#[tokio::test]
async fn a_trickling_socks_setup_stops_at_the_request_deadline() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    let proxy = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).unwrap();
        stream.write_all(&[5]).unwrap();
        stream.flush().unwrap();
        // Each byte arrives well inside the 60 s per-operation timeout, but the second one
        // arrives after the whole request's deadline.
        std::thread::sleep(Duration::from_millis(300));
        if stream.write_all(&[0]).is_err() {
            return false;
        }
        let mut head = [0; 5];
        if stream.read_exact(&mut head).is_err() {
            return false;
        }
        let mut rest = vec![0; usize::from(head[4]) + 2];
        stream.read_exact(&mut rest).is_ok()
    });

    let fake = FakeLnd::start(Mode::Normal).await;
    let node = Lnd::new(&config(&fake, None), &proxy_addr.to_string())
        .unwrap()
        .0
        .with_request_timeout(Duration::from_millis(150));
    let err = node.info().await.unwrap_err();
    assert!(matches!(err, NodeError::Unreachable(_)), "{err:?}");
    let sent_connect = tokio::task::spawn_blocking(move || proxy.join().unwrap())
        .await
        .unwrap();
    assert!(
        !sent_connect,
        "the blocking SOCKS setup sent CONNECT after the async request deadline"
    );
}

#[tokio::test]
async fn the_poll_loop_over_the_real_client() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("poll_real");
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    let task = tokio::spawn(
        Poll {
            node,
            allowed,
            hub: Arc::clone(&hub),
            generation,
            timing: Timing::default(),
            db: HistoryDb::new(Arc::clone(&db), Arc::clone(&hub), generation),
            fresh: false,
        }
        .run(),
    );
    for _ in 0..400 {
        let v = hub.view();
        if v.state == State::Connected && v.history.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let view = hub.view();
    assert_eq!(view.state, State::Connected);
    assert_eq!(view.balance, Some(demo_node().balance));
    // The demo ledger, stored: 5 payments, 6 invoices; the newest three movements.
    let history = view.history.expect("synced");
    assert_eq!((history.payments, history.invoices), (5, 6));
    let kinds: Vec<_> = view.latest.iter().map(|m| m.kind).collect();
    assert_eq!(kinds, ["sent", "received", "self"], "{:?}", view.latest);
    assert_eq!(view.latest[0].status, "in_flight");
    assert!(view.latest[1].keysend && view.latest[1].memo.is_none());
    assert_eq!(
        view.latest[2].memo.as_deref(),
        Some("Move to the savings channel")
    );
    task.abort();
    // D48: the channel txs the lists name, stored for the node — 3 open + 1 opening +
    // 1 force-closing (open, close) + 2 closed (open, close; one with LND's sweep).
    let roles: Vec<(String, String)> = {
        let conn = db.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT role, node_pubkey FROM ln_channel_txs ORDER BY role, txid")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let count = |role: &str| roles.iter().filter(|(r, _)| r == role).count();
    assert_eq!((count("open"), count("close"), count("sweep")), (7, 3, 1));
    assert!(roles.iter().all(|(_, n)| *n == demo_node().info.pubkey));
}

fn test_db(
    tag: &str,
) -> (
    crate::util::TempPath,
    Arc<std::sync::Mutex<rusqlite::Connection>>,
) {
    let path = crate::util::TempPath::db(&format!("lnd_{tag}"));
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    (path, Arc::new(std::sync::Mutex::new(conn)))
}

fn page(offset: u64, max: u32, reversed: bool) -> PageRequest {
    PageRequest {
        offset,
        max,
        reversed,
    }
}

/// Payments and invoices through the real client: the documented query, LND's JSON read
/// into checked values — the invoice hash out of base64, the destination the succeeded
/// attempt's last hop, no preimage or payment request anywhere.
#[tokio::test]
async fn payments_and_invoices_are_read_and_checked() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let node = lnd(&fake, None);
    let payments = node.payments(page(0, 500, true)).await.unwrap();
    assert_eq!(
        payments.iter().map(|p| p.index).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5]
    );
    let p3 = &payments[2];
    assert_eq!((p3.amount_msat, p3.fee_msat), (120_500_250, 15_410));
    assert_eq!(p3.status, PaymentStatus::Succeeded);
    assert_eq!(
        p3.destination.as_deref(),
        Some(format!("02{}", "77".repeat(32)).as_str())
    );
    assert!(p3.settled.is_some_and(|t| t == p3.created + 4));
    assert_eq!(payments[1].status, PaymentStatus::Failed);
    assert_eq!(payments[1].destination, None, "no succeeded attempt");
    assert_eq!(payments[4].status, PaymentStatus::InFlight);
    let invoices = node.invoices(page(2, 3, false)).await.unwrap();
    assert_eq!(
        invoices.iter().map(|i| i.index).collect::<Vec<_>>(),
        [3, 4, 5]
    );
    assert_eq!(invoices[0].hash, "43".repeat(32), "base64 bytes → hex");
    // D50: route hints counted — invoice 3 carried two, 4 and 5 none.
    assert_eq!(
        invoices.iter().map(|i| i.route_hints).collect::<Vec<_>>(),
        [2, 0, 0]
    );
    assert_eq!(invoices[0].status, InvoiceStatus::Open);
    assert_eq!(invoices[0].expires, invoices[0].created + 3288 * 86_400);
    assert_eq!(invoices[1].amount_msat, 30_000_000);
    assert_eq!(invoices[2].status, InvoiceStatus::Canceled);
    let keysend = &node.invoices(page(1, 1, false)).await.unwrap()[0];
    assert!(keysend.keysend && keysend.memo.is_none());
    assert_eq!(
        keysend.amount_msat, 2_100_000,
        "what was paid, not the (empty) ask"
    );
    let paths: Vec<_> = fake.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(
        paths,
        [
            "/v1/payments?include_incomplete=true&index_offset=0&max_payments=500&reversed=true",
            "/v1/invoices?index_offset=2&num_max_invoices=3",
            "/v1/invoices?index_offset=1&num_max_invoices=1",
        ]
    );
}

/// One hostile value makes the whole page unreadable (nothing of it is stored).
#[tokio::test]
async fn a_page_with_a_value_out_of_range_is_refused() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let node = lnd(&fake, None);
    let good = fake_lnd::payment_json(
        9,
        "SUCCEEDED",
        1_000,
        0,
        1_700_000_000,
        &"ab".repeat(32),
        &format!("03{}", "cd".repeat(32)),
    );
    let mut cases: Vec<(&str, Value)> = Vec::new();
    let mut with = |what: &'static str, key: &str, value: Value| {
        let mut p = good.clone();
        p["payment_index"] = json!("10");
        p[key] = value;
        cases.push((what, p));
    };
    with("negative amount", "value_msat", json!("-1"));
    with("huge amount", "value_msat", json!("2100000000000000001"));
    with("bad hex", "payment_hash", json!("zz".repeat(32)));
    with("short hash", "payment_hash", json!("ab"));
    with("no index", "payment_index", json!("0"));
    with(
        "time before Bitcoin",
        "creation_time_ns",
        json!("1000000000"),
    );
    with(
        "time far ahead",
        "creation_time_ns",
        json!(((u64::MAX / 2) as u128).to_string()),
    );
    with("fractional fee", "fee_msat", json!("1.5"));
    let mut bad_hop = good.clone();
    bad_hop["payment_index"] = json!("10");
    bad_hop["htlcs"][0]["route"]["hops"][1]["pub_key"] = json!("<script>");
    cases.push(("bad destination", bad_hop));
    for (what, hostile) in cases {
        fake.ledger().payments = vec![good.clone(), hostile];
        // Reversed from 0: every entry, an index of 0 too.
        let e = node.payments(page(0, 10, true)).await.unwrap_err();
        // A value the JSON reader refuses (negative, fractional) or a rule refuses.
        assert!(matches!(&e, NodeError::Invalid(_)), "{what}: {e:?}");
    }
    let mut invoice = fake_lnd::invoice_json(1, "OPEN", 1_000, "x", 1_700_000_000, 60, 1, false);
    invoice["r_hash"] = json!("not base64!");
    fake.ledger().invoices = vec![invoice];
    assert!(matches!(
        node.invoices(page(0, 10, false)).await,
        Err(NodeError::Invalid(_))
    ));
    // A memo of 5,000 bytes with a line break and a direction override: kept, cut, tidy.
    let memo = format!("Rent\n\u{202E}{}", "é".repeat(2_500));
    fake.ledger().invoices = vec![fake_lnd::invoice_json(
        1,
        "SETTLED",
        1_000,
        &memo,
        1_700_000_000,
        60,
        1,
        false,
    )];
    let read = node.invoices(page(0, 10, false)).await.unwrap();
    let kept = read[0].memo.as_deref().unwrap();
    assert!(
        kept.len() <= 1_024 && kept.starts_with("Rent  é"),
        "{kept:.20}"
    );
}

/// An answer over 2 MiB: the sync asks again with smaller pages until it fits.
#[tokio::test]
async fn a_too_large_page_is_asked_again_smaller() {
    let fake = FakeLnd::start(Mode::HugePayments).await;
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("huge");
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    let history = HistoryDb::new(Arc::clone(&db), Arc::clone(&hub), generation);
    let synced = crate::lightning::history::sync(
        &node,
        allowed,
        &history,
        &demo_node().info.pubkey,
        &mut SyncState::default(),
    )
    .await
    .unwrap();
    assert_eq!(synced.summary.unwrap().payments, 5);
    let sizes: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/v1/payments"))
        .map(|r| {
            r.path
                .split("max_payments=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(
        sizes[..6],
        [
            "500",
            "250",
            "125",
            "62",
            "31",
            PAGE_MIN.to_string().as_str()
        ]
    );
}

/// D50: a channel's commitment type by name or number — Taproot, classic, or not known;
/// a pending channel's `private` absent (an older LND) is not known, never "public".
#[test]
fn commitment_types_and_publicity_are_read_without_guessing() {
    let read = |json: &str| taproot(&serde_json::from_str::<RawEnum>(json).unwrap());
    assert_eq!(read(r#""SIMPLE_TAPROOT""#), Some(true));
    assert_eq!(read(r#""SIMPLE_TAPROOT_OVERLAY""#), Some(true));
    assert_eq!(read("5"), Some(true));
    for classic in [r#""ANCHORS""#, r#""LEGACY""#, r#""STATIC_REMOTE_KEY""#, "3"] {
        assert_eq!(read(classic), Some(false), "{classic}");
    }
    for unknown in [r#""UNKNOWN_COMMITMENT_TYPE""#, r#""""#, "0", "99"] {
        assert_eq!(read(unknown), None, "{unknown}");
    }
    assert_eq!(taproot(&RawEnum::default()), None, "absent");
    let entry: RawPendingEntry =
        serde_json::from_str(r#"{"channel":{"channel_point":"x:0","commitment_type":"ANCHORS"}}"#)
            .unwrap();
    let pending = pending_channel("opening", entry);
    assert_eq!((pending.private, pending.taproot), (None, Some(false)));
    let entry: RawPendingEntry = serde_json::from_str(r#"{"channel":{"private":true}}"#).unwrap();
    assert_eq!(pending_channel("opening", entry).private, Some(true));
    // The announced addresses are counted, never kept.
    let raw: RawInfo = serde_json::from_str(
        r#"{"uris":["02ab@203.0.113.7:9735","02ab@[2001:db8::7]:9735","nonsense"]}"#,
    )
    .unwrap();
    assert_eq!(
        AddressCounts::of_uris(raw.uris.iter().map(String::as_str)),
        AddressCounts {
            onion: 0,
            ipv4: 1,
            ipv6: 1,
            other: 1
        }
    );
    // Route hints: only counted, whatever their inside.
    let raw: RawInvoice =
        serde_json::from_str(r#"{"route_hints":[{"hop_hints":[]},{"x":1}]}"#).unwrap();
    assert_eq!(raw.route_hints.len(), 2);
}

#[test]
fn lnd_json_numbers_as_strings_or_plain_and_absent_fields() {
    let raw: RawChannels = serde_json::from_str(
        r#"{"channels":[{"capacity":"1000","local_balance":200,"remote_pubkey":"02ab"}]}"#,
    )
    .unwrap();
    assert_eq!(
        (raw.channels[0].capacity, raw.channels[0].local_balance),
        (1000, 200)
    );
    assert_eq!(
        raw.channels[0].remote_balance, 0,
        "absent = 0 (older LND omits zeros)"
    );
    for bad in [
        r#"{"capacity":"-1"}"#,
        r#"{"capacity":"1.5"}"#,
        r#"{"capacity":true}"#,
    ] {
        assert!(serde_json::from_str::<RawChannel>(bad).is_err(), "{bad}");
    }
}

#[test]
fn errors_are_classified_from_lnd_messages() {
    let denied = br#"{"code":2,"message":"permission denied","details":[]}"#;
    assert!(matches!(
        decode::<RawInfo>(StatusCode::INTERNAL_SERVER_ERROR, denied),
        Err(NodeError::Denied(_))
    ));
    let refused = br#"{"code":2,"message":"verification failed: signature mismatch after caveat verification"}"#;
    assert!(matches!(
        decode::<RawInfo>(StatusCode::INTERNAL_SERVER_ERROR, refused),
        Err(NodeError::Refused(_))
    ));
    let other = decode::<RawInfo>(StatusCode::BAD_GATEWAY, b"<html>");
    assert_eq!(
        other.err(),
        Some(NodeError::Invalid(
            "your node answered: HTTP 502 Bad Gateway".into()
        ))
    );
    let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(5000));
    let Err(NodeError::Invalid(m)) = decode::<RawInfo>(StatusCode::BAD_REQUEST, long.as_bytes())
    else {
        panic!()
    };
    assert!(m.len() < MAX_NODE_MESSAGE + 30);
}

/// ListAccounts through the real client: the documented path, LND's JSON (the key as LND
/// spells it, the fingerprint base64, counts as numbers) read into checked accounts.
#[tokio::test]
async fn the_wallet_accounts_are_read_and_checked() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let node = lnd(&fake, None);
    let accounts = node.accounts().await.unwrap();
    let paths: Vec<_> = fake.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/v2/wallet/accounts"]);
    let kinds: Vec<_> = accounts.iter().map(|a| a.address_type.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "HYBRID_NESTED_WITNESS_PUBKEY_HASH",
            "WITNESS_PUBKEY_HASH",
            "TAPROOT_PUBKEY",
            "WITNESS_PUBKEY_HASH"
        ]
    );
    let native = &accounts[1];
    assert!(native.key.starts_with("zpub"));
    assert_eq!(native.fingerprint, Some([0x73, 0xc5, 0xda, 0x0a]));
    assert_eq!(
        (native.path.as_str(), native.external, native.internal),
        ("m/84'/0'/0'", 3, 2)
    );
    assert_eq!(accounts[0].fingerprint, None, "null: none");
    assert!(accounts[3].key.is_empty() && accounts[3].name == "imported");
    // Hostile values: a name with controls is cleaned, too many accounts or an absurd key
    // is refused whole.
    fake.set_accounts(
        json!({ "accounts": [{ "name": "x\u{202E}<b>", "address_type": 1,
        "extended_public_key": "", "external_key_count": "4" }] }),
    );
    let read = node.accounts().await.unwrap();
    assert_eq!(
        (
            read[0].name.as_str(),
            read[0].address_type.as_str(),
            read[0].external
        ),
        ("x <b>", "WITNESS_PUBKEY_HASH", 4)
    );
    fake.set_accounts(json!({ "accounts": vec![json!({}); 65] }));
    assert!(matches!(node.accounts().await, Err(NodeError::Invalid(_))));
    fake.set_accounts(json!({ "accounts": [{ "extended_public_key": "z".repeat(500) }] }));
    assert!(matches!(node.accounts().await, Err(NodeError::Invalid(_))));
    fake.set_accounts(json!({ "accounts": [{ "external_key_count": "-1" }] }));
    assert!(matches!(node.accounts().await, Err(NodeError::Invalid(_))));
}

#[test]
fn a_fingerprint_is_four_bytes_not_all_zero() {
    assert_eq!(
        fingerprint(Some("c8XaCg==")),
        Some([0x73, 0xc5, 0xda, 0x0a])
    );
    for none in [
        None,
        Some(""),
        Some("AAAAAA=="),
        Some("c8XaCgA="),
        Some("!!"),
    ] {
        assert_eq!(fingerprint(none), None, "{none:?}");
    }
}

#[test]
fn every_endpoint_is_one_of_the_eight_calls() {
    let calls: Vec<_> = Endpoint::ALL.iter().map(|e| e.call()).collect();
    assert_eq!(calls, macaroon::CALLS.to_vec());
}

/// One old open invoice with 600 newer entries costs a two-entry reread, not a full 500-entry
/// page; one steady round makes one request to each snapshot endpoint and two invoice pages.
#[tokio::test]
async fn a_steady_round_rereads_one_old_open_invoice_in_two_entries() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments.clear();
        ledger.invoices = (1..=601)
            .map(|i| {
                if i == 1 {
                    fake_lnd::invoice_json(
                        1,
                        "OPEN",
                        1_000,
                        "old open",
                        now,
                        86_400 * 365,
                        1,
                        false,
                    )
                } else {
                    fake_lnd::invoice_json(
                        i,
                        "SETTLED",
                        1_000 * i,
                        "Order",
                        now + i,
                        3_600,
                        (i % 250) as u8,
                        false,
                    )
                }
            })
            .collect();
    }
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("steady_round");
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    let history = HistoryDb::new(Arc::clone(&db), Arc::clone(&hub), generation);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let mut synced = crate::lightning::history::sync(&node, allowed, &history, &pubkey, &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = crate::lightning::history::sync(&node, allowed, &history, &pubkey, &mut state)
            .await
            .unwrap();
    }
    let before = fake.requests().len();
    crate::lightning::fetch_all(&node, allowed).await.unwrap();
    crate::lightning::history::sync(&node, allowed, &history, &pubkey, &mut state)
        .await
        .unwrap();
    let requests = &fake.requests()[before..];
    let paths: Vec<&str> = requests
        .iter()
        .map(|r| r.path.split('?').next().unwrap_or(r.path.as_str()))
        .collect();
    for endpoint in [
        "/v1/getinfo",
        "/v1/channels",
        "/v1/channels/pending",
        "/v1/channels/closed",
        "/v1/balance/channels",
        "/v1/payments",
    ] {
        assert_eq!(
            paths.iter().filter(|p| **p == endpoint).count(),
            1,
            "{endpoint}: {paths:?}"
        );
    }
    let invoices: Vec<&str> = requests
        .iter()
        .filter(|r| r.path.starts_with("/v1/invoices"))
        .map(|r| r.path.as_str())
        .collect();
    assert_eq!(
        invoices,
        [
            "/v1/invoices?index_offset=602&num_max_invoices=1&reversed=true",
            "/v1/invoices?index_offset=601&num_max_invoices=500",
            "/v1/invoices?index_offset=0&num_max_invoices=2",
        ],
        "the numbering check, one newer page and a two-entry reread of the old open invoice"
    );
}

// ---------- honest LND invoice hashes ----------

/// A spontaneous AMP receipt as LND's REST answer carries it: an `is_amp` invoice with no
/// preimage and no payment request, so `r_hash` is empty.
fn amp_receipt(index: u64, created: u64) -> Value {
    let mut invoice = fake_lnd::invoice_json(index, "SETTLED", 7_000, "", created, 0, 0, true);
    invoice["is_keysend"] = json!(false);
    invoice["is_amp"] = json!(true);
    invoice["r_hash"] = json!("");
    invoice["r_preimage"] = json!("");
    invoice["settle_date"] = json!("0");
    invoice
}

/// A hold invoice whose stored request LND 0.22 can no longer decode, with no known preimage:
/// `r_hash` is empty without `is_amp`.
fn undecodable_invoice(index: u64, created: u64) -> Value {
    let mut invoice =
        fake_lnd::invoice_json(index, "OPEN", 9_000, "hold", created, 3_600, 0, false);
    invoice["r_hash"] = json!("");
    invoice["r_preimage"] = json!("");
    invoice["payment_request"] = json!("");
    invoice
}

fn stored_invoices(
    db: &Arc<std::sync::Mutex<rusqlite::Connection>>,
) -> Vec<(u64, String, String, bool)> {
    let conn = crate::util::locked(db);
    let mut stmt = conn
        .prepare("SELECT idx, status, payment_hash, keysend FROM ln_invoices ORDER BY idx")
        .unwrap();
    stmt.query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn stored_payments(db: &Arc<std::sync::Mutex<rusqlite::Connection>>) -> Vec<(u64, String, String)> {
    let conn = crate::util::locked(db);
    let mut stmt = conn
        .prepare("SELECT idx, status, payment_hash FROM ln_payments ORDER BY idx")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn lnd_history(db: &Arc<std::sync::Mutex<rusqlite::Connection>>) -> HistoryDb {
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    HistoryDb::new(Arc::clone(db), hub, generation)
}

async fn sync_until_done(
    node: &Lnd,
    allowed: Allowed,
    history: &HistoryDb,
    pubkey: &str,
    state: &mut SyncState,
) -> crate::lightning::history::Synced {
    let mut synced = crate::lightning::history::sync(node, allowed, history, pubkey, state)
        .await
        .unwrap();
    while synced.more {
        synced = crate::lightning::history::sync(node, allowed, history, pubkey, state)
            .await
            .unwrap();
    }
    synced
}

/// One spontaneous AMP receipt (empty hash) no longer stops the invoice list: it is shown, the
/// open invoice beside it still settles, later invoices still arrive, and a rescan keeps all of
/// them. LND writes `r_hash: ""` when it knows no hash for the invoice.
#[tokio::test]
async fn a_spontaneous_amp_receipt_does_not_stop_the_invoice_list() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let now = 1_700_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.invoices = vec![
            fake_lnd::invoice_json(1, "SETTLED", 1_000, "one", now, 3_600, 1, false),
            fake_lnd::invoice_json(2, "SETTLED", 2_000, "two", now + 1, 3_600, 2, false),
            fake_lnd::invoice_json(3, "OPEN", 3_000, "open", now + 2, 86_400, 3, false),
        ];
    }
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("amp_receipt");
    let history = lnd_history(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let synced = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(stored_invoices(&db).len(), 3);

    // The node receives two spontaneous AMP receipts and a normal settled invoice; open invoice
    // 3 is paid. Every one is stored and the open one updates.
    {
        let mut ledger = fake.ledger();
        ledger.invoices.push(amp_receipt(4, now + 10));
        ledger.invoices.push(amp_receipt(5, now + 11));
        ledger.invoices.push(fake_lnd::invoice_json(
            6,
            "SETTLED",
            6_000,
            "after",
            now + 12,
            3_600,
            6,
            false,
        ));
        ledger.invoices[2] =
            fake_lnd::invoice_json(3, "SETTLED", 3_000, "open", now + 2, 86_400, 3, false);
    }
    let synced = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    let stored = stored_invoices(&db);
    assert_eq!(stored.len(), 6, "{stored:?}");
    assert_eq!(stored[2].1, "settled", "open invoice 3 kept updating");
    assert_eq!(stored[3], (4, "settled".into(), String::new(), true));
    assert_eq!(stored[4], (5, "settled".into(), String::new(), true));
    assert_eq!(stored[5].0, 6);

    // A rescan from scratch fetches them all again.
    store::forget(&mut crate::util::locked(&db)).unwrap();
    let synced = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    assert_eq!(stored_invoices(&db).len(), 6);
}

/// The empty hash is accepted wherever it sits in the list, for several receipts at once, and
/// without depending on `is_amp`.
#[tokio::test]
async fn empty_invoice_hashes_are_listed_in_any_position_and_for_both_causes() {
    let now = 1_700_000_000u64;
    let normal = |i: u64| {
        fake_lnd::invoice_json(i, "SETTLED", 1_000 * i, "n", now + i, 3_600, i as u8, false)
    };
    let cases: Vec<(&str, Vec<Value>, usize)> = vec![
        (
            "top",
            vec![normal(1), normal(2), amp_receipt(3, now + 3)],
            3,
        ),
        (
            "middle",
            vec![normal(1), amp_receipt(2, now + 2), normal(3)],
            3,
        ),
        (
            "first",
            vec![amp_receipt(1, now + 1), normal(2), normal(3)],
            3,
        ),
        ("only", vec![amp_receipt(1, now + 1)], 1),
        (
            "several",
            vec![
                amp_receipt(1, now + 1),
                amp_receipt(2, now + 2),
                normal(3),
                amp_receipt(4, now + 4),
            ],
            4,
        ),
        (
            "not_amp",
            vec![normal(1), undecodable_invoice(2, now + 2), normal(3)],
            3,
        ),
    ];
    let fake = FakeLnd::start(Mode::Normal).await;
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let pubkey = demo_node().info.pubkey;
    for (tag, invoices, expected) in cases {
        fake.ledger().invoices = invoices;
        let (_path, db) = test_db(&format!("amp_position_{tag}"));
        let history = lnd_history(&db);
        let mut state = SyncState::default();
        let synced = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
        assert!(
            synced.unavailable.is_empty(),
            "{tag}: {:?}",
            synced.unavailable
        );
        let stored = stored_invoices(&db);
        assert_eq!(stored.len(), expected, "{tag}: {stored:?}");
    }
}

/// Empty is the one hash read as none: every other wrong length and bad base64 is still refused.
#[tokio::test]
async fn an_empty_invoice_hash_is_kept_and_wrong_hashes_are_refused() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let node = lnd(&fake, None);
    let good = amp_receipt(1, 1_700_000_000);
    fake.ledger().invoices = vec![good.clone()];
    let read = node.invoices(page(0, 10, false)).await.unwrap();
    assert_eq!(read[0].hash, "");
    let plain = undecodable_invoice(1, 1_700_000_000);
    fake.ledger().invoices = vec![plain];
    assert_eq!(node.invoices(page(0, 10, false)).await.unwrap()[0].hash, "");
    let bad: Vec<String> = vec![
        "AAAA".into(), // 3 bytes
        "not base64!".into(),
        " ".into(),
        "=".into(),
        base64::engine::general_purpose::STANDARD.encode([0u8; 31]),
        base64::engine::general_purpose::STANDARD.encode([0u8; 33]),
    ];
    for text in bad {
        let mut invoice = good.clone();
        invoice["r_hash"] = json!(text);
        fake.ledger().invoices = vec![invoice];
        let e = node.invoices(page(0, 10, false)).await.unwrap_err();
        assert!(
            matches!(&e, NodeError::Invalid(m) if m.contains("payment hash")),
            "{text:?}: {e:?}"
        );
    }
}

/// An empty invoice hash never equals a payment's 64-hex hash (no false payment to yourself),
/// and two receipts with empty hashes stay two rows (their indexes differ).
#[tokio::test]
async fn an_empty_invoice_hash_never_matches_a_payment_and_two_receipts_stay_two_rows() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let now = 1_700_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![fake_lnd::payment_json(
            1,
            "SUCCEEDED",
            1_000,
            0,
            now,
            &fake_lnd::hash_hex(0x31),
            &format!("02{}", "a1".repeat(32)),
        )];
        ledger.invoices = vec![amp_receipt(1, now + 1), amp_receipt(2, now + 2)];
    }
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("amp_empty_identity");
    let history = lnd_history(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let synced = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(synced.unavailable.is_empty(), "{:?}", synced.unavailable);
    let stored = stored_invoices(&db);
    assert_eq!(stored.len(), 2, "{stored:?}");
    assert!(
        stored
            .iter()
            .all(|(_, status, hash, keysend)| status == "settled" && hash.is_empty() && *keysend)
    );
    let page = store::list(
        &crate::util::locked(&db),
        &pubkey,
        &store::ListQuery {
            filter: store::Filter::All,
            cursor: None,
            limit: 100,
            failed: true,
        },
    )
    .unwrap();
    assert_eq!(
        page.rows.iter().filter(|m| m.kind == "self").count(),
        0,
        "no false payment to yourself"
    );
    assert_eq!(page.rows.iter().filter(|m| m.kind == "sent").count(), 1);
    assert_eq!(page.rows.iter().filter(|m| m.kind == "received").count(), 2);
}

/// A node whose lists were renumbered from 1: both lists stop, say why and what a rescan
/// deletes, and nothing stored is changed or canceled. A rescan fetches the new numbering.
#[tokio::test]
async fn a_renumbered_lnd_node_stops_both_lists_and_says_so() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let now = 1_700_000_000u64;
    let dest = format!("02{}", "a1".repeat(32));
    let pay = |index, tag: u8, created| {
        fake_lnd::payment_json(
            index,
            "SUCCEEDED",
            1_000,
            0,
            created,
            &fake_lnd::hash_hex(tag),
            &dest,
        )
    };
    let inv = |index, state, tag: u8, created| {
        fake_lnd::invoice_json(
            index,
            state,
            5_000,
            &format!("invoice {tag}"),
            created,
            86_400,
            tag,
            false,
        )
    };
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            pay(1_001, 0x11, now),
            pay(2_001, 0x12, now + 1),
            pay(3_001, 0x13, now + 2),
        ];
        ledger.invoices = vec![
            inv(50, "SETTLED", 0x21, now),
            inv(60, "OPEN", 0x22, now + 1),
        ];
    }
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("renumbered_lnd");
    let history = lnd_history(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let first = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    assert_eq!(stored_payments(&db).len(), 3);
    assert_eq!(stored_invoices(&db).len(), 2);

    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            pay(1, 0x11, now),
            pay(2, 0x12, now + 1),
            pay(3, 0x13, now + 2),
            pay(4, 0x14, now + 3),
        ];
        ledger.invoices = vec![inv(1, "SETTLED", 0x21, now), inv(2, "OPEN", 0x22, now + 1)];
    }
    let before_payments = stored_payments(&db);
    let before_invoices = stored_invoices(&db);
    let second = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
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
        "the message says what a rescan deletes: {reasons:?}"
    );
    assert_eq!(
        stored_payments(&db),
        before_payments,
        "nothing stored changed"
    );
    assert_eq!(
        stored_invoices(&db),
        before_invoices,
        "nothing duplicated or canceled"
    );

    // A rescan from scratch starts a fresh task and fetches the new numbering.
    store::forget(&mut crate::util::locked(&db)).unwrap();
    let mut fresh = SyncState::default();
    let rescued = sync_until_done(&node, allowed, &history, &pubkey, &mut fresh).await;
    assert!(rescued.unavailable.is_empty(), "{:?}", rescued.unavailable);
    assert_eq!(stored_payments(&db).len(), 4);
    assert_eq!(stored_invoices(&db).len(), 2);
    assert!(
        stored_invoices(&db)
            .iter()
            .any(|(idx, status, _, _)| *idx == 2 && status == "open"),
        "the new invoice 2 is open"
    );
}

/// A node rebuilt from its seed under the same key: the old rows stay (including an open
/// invoice), both lists say why before any reread can cancel or delete anything, and new
/// entries are not stored.
#[tokio::test]
async fn a_rebuilt_lnd_node_stops_both_lists_before_canceling_anything() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let now = 1_700_000_000u64;
    let dest = format!("02{}", "b1".repeat(32));
    let old_pay = |index: u64| {
        fake_lnd::payment_json(
            index,
            "SUCCEEDED",
            1_000,
            0,
            now + index,
            &fake_lnd::hash_hex(0x10 + index as u8),
            &dest,
        )
    };
    let old_inv = |index: u64| {
        fake_lnd::invoice_json(
            index,
            if index == 9 { "OPEN" } else { "SETTLED" },
            5_000,
            &format!("old {index}"),
            now + index,
            86_400,
            0x20 + index as u8,
            false,
        )
    };
    {
        let mut ledger = fake.ledger();
        ledger.payments = (1..=10).map(old_pay).collect();
        ledger.invoices = (1..=10).map(old_inv).collect();
    }
    let (node, allowed) = Lnd::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("rebuilt_lnd");
    let history = lnd_history(&db);
    let pubkey = demo_node().info.pubkey;
    let mut state = SyncState::default();
    let first = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before_payments = stored_payments(&db);
    let before_invoices = stored_invoices(&db);
    assert_eq!(before_payments.len(), 10);
    assert_eq!(before_invoices.len(), 10);
    assert_eq!(before_invoices.iter().find(|i| i.0 == 9).unwrap().1, "open");

    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            fake_lnd::payment_json(
                1,
                "SUCCEEDED",
                2_000,
                0,
                now + 100,
                &fake_lnd::hash_hex(0xa1),
                &dest,
            ),
            fake_lnd::payment_json(
                2,
                "SUCCEEDED",
                2_000,
                0,
                now + 101,
                &fake_lnd::hash_hex(0xa2),
                &dest,
            ),
        ];
        ledger.invoices = vec![fake_lnd::invoice_json(
            1,
            "SETTLED",
            6_000,
            "new",
            now + 100,
            86_400,
            0xb1,
            false,
        )];
    }
    let second = sync_until_done(&node, allowed, &history, &pubkey, &mut state).await;
    assert_eq!(second.unavailable.len(), 2, "{:?}", second.unavailable);
    assert_eq!(
        stored_payments(&db),
        before_payments,
        "old payments stay and new ones are not stored"
    );
    assert_eq!(
        stored_invoices(&db),
        before_invoices,
        "nothing is duplicated, canceled or deleted"
    );
    assert_eq!(
        stored_invoices(&db).iter().find(|i| i.0 == 9).unwrap().1,
        "open",
        "the open invoice is not canceled on a rebuilt node"
    );
}

/// A settled invoice counts what was paid (`amt_paid_msat`), also when that is more than the
/// `value_msat` asked; an open invoice shows the ask.
#[tokio::test]
async fn a_settled_invoice_reads_what_was_paid_and_an_open_invoice_the_ask() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let mut paid =
        fake_lnd::invoice_json(1, "SETTLED", 1_000, "overpaid", 1_700_000_000, 60, 1, false);
    paid["amt_paid_msat"] = json!("1500");
    let open = fake_lnd::invoice_json(2, "OPEN", 2_000, "open", 1_700_000_000, 60, 2, false);
    fake.ledger().invoices = vec![paid, open];
    let read = lnd(&fake, None).invoices(page(0, 10, false)).await.unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].amount_msat, 1_500, "settled: what was paid");
    assert_eq!(read[1].amount_msat, 2_000, "open: the ask");
}
