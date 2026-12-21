use super::*;
use crate::lightning::history::{HistoryDb, PAGE_MAX};
use crate::lightning::{Hub, NodeKind, Poll, State, Timing};
use crate::testing::fake_cln::{self, FakeCln, Mode};
use crate::testing::fake_electrum::FAKE_ONION;
use crate::testing::fake_lnd::TestCert;
use bitcoin::hex::DisplayHex;
use serde_json::{Value, json};
use std::sync::Arc;
use zeroize::Zeroizing;

fn config(fake: &FakeCln, pin: Option<&TestCert>) -> LightningConfig {
    LightningConfig {
        kind: NodeKind::Cln,
        onion: FAKE_ONION.into(),
        port: fake_cln::CLN_PORT,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(fake.rune())),
        cert: pin.map(|c| c.der.to_lower_hex_string()),
    }
}

fn cln(fake: &FakeCln, pin: Option<&TestCert>) -> Cln {
    Cln::new(&config(fake, pin), &fake.proxy()).unwrap().0
}

fn page(offset: u64, max: u32, reversed: bool) -> PageRequest {
    PageRequest {
        offset,
        max,
        reversed,
    }
}

/// The whole path: SOCKS5 by name → TLS (no pin, an onion) → the fixed POST read paths on ONE
/// connection, each carrying the rune; the answers decoded into the app's types with D62 §3's
/// mapping.
#[tokio::test]
async fn reads_the_fake_node_through_socks_and_tls() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    let info = node.info().await.unwrap();
    let pubkey = |tag: u8| format!("02{}", format!("{tag:02x}").repeat(32));
    let txid = |tag: u8| format!("{tag:02x}").repeat(32);
    assert_eq!(info.alias, "fake-node");
    assert_eq!(info.pubkey, pubkey(0x11));
    assert_eq!(info.version, "v25.09.3");
    assert_eq!(info.block_height, 140);
    assert!(info.synced_to_chain, "no warning fields");
    assert_eq!(
        info.synced_to_graph, None,
        "Core Lightning has no graph sync"
    );
    assert_eq!(
        (
            info.active_channels,
            info.inactive_channels,
            info.pending_channels
        ),
        (2, 1, 1)
    );
    assert_eq!(info.network, "mainnet");
    assert_eq!(
        info.announced,
        AddressCounts {
            onion: 1,
            ipv4: 1,
            ..AddressCounts::default()
        }
    );

    let channels = node.channels().await.unwrap();
    assert_eq!(channels.len(), 3);
    assert_eq!(
        channels[0],
        Channel {
            remote_pubkey: pubkey(0xa1),
            peer_alias: String::new(),
            channel_point: format!("{}:0", txid(0xa1)),
            capacity: 2_000_000,
            local: 1_250_000,
            remote: 730_000,
            active: true,
            private: false,
            taproot: None,
        }
    );
    assert!(channels[1].private && channels[1].active);
    assert_eq!((channels[1].local, channels[1].remote), (150_000, 830_000));
    assert!(
        !channels[2].active && channels[2].remote == 0,
        "a disconnected peer: inactive"
    );

    let pending = node.pending_channels().await.unwrap();
    assert_eq!(pending.channels.len(), 3);
    assert_eq!(pending.total_limbo, 240_000);
    let opening = &pending.channels[0];
    assert_eq!(opening.kind, "opening");
    assert_eq!(opening.remote_pubkey, pubkey(0xd4));
    assert_eq!(opening.channel_point, format!("{}:1", txid(0xd4)));
    assert_eq!(
        (opening.capacity, opening.local, opening.remote),
        (750_000, 740_000, 10_000)
    );
    assert_eq!(opening.limbo, 0);
    assert_eq!(opening.blocks_til_maturity, None);
    assert_eq!(opening.closing_txid, None);
    assert_eq!(opening.private, Some(false));
    assert_eq!(opening.taproot, None);
    assert!(!opening.approximate);
    let closing = &pending.channels[1];
    assert_eq!(closing.kind, "closing");
    assert_eq!(
        (closing.capacity, closing.local, closing.remote),
        (300_000, 120_000, 180_000)
    );
    assert_eq!(closing.limbo, 120_000);
    assert_eq!(closing.blocks_til_maturity, None);
    assert_eq!(closing.closing_txid, None);
    assert!(closing.approximate, "limbo is Core Lightning's to_us_msat");
    let forced = &pending.channels[2];
    assert_eq!(forced.kind, "force_closing");
    assert_eq!(forced.remote_pubkey, pubkey(0xe5));
    assert_eq!(forced.channel_point, format!("{}:0", txid(0xe5)));
    assert_eq!(
        (forced.capacity, forced.local, forced.remote),
        (300_000, 120_000, 180_000)
    );
    assert_eq!(forced.limbo, 120_000, "our force close's locked amount");
    assert_eq!(forced.blocks_til_maturity, Some(50), "130 + 60 - 140");
    assert_eq!(forced.closing_txid, Some(txid(0xe6)), "the actual close tx");
    assert_eq!(forced.private, Some(true));
    assert_eq!(forced.taproot, None);
    assert!(forced.approximate);

    let closed = node.closed_channels().await.unwrap();
    assert_eq!(
        closed.iter().map(|c| c.close_height).collect::<Vec<_>>(),
        [Some(120), Some(110), Some(100)],
        "newest first"
    );
    let a7 = &closed[0];
    assert_eq!(a7.remote_pubkey, pubkey(0xa7));
    assert_eq!(a7.channel_point, format!("{}:1", txid(0xa7)));
    assert_eq!((a7.capacity, a7.settled), (500_000, 400_000));
    assert_eq!(a7.time_locked, 0);
    assert_eq!(a7.close_type, "CLOSED_BY_YOU");
    assert_eq!(a7.closing_txid, Some(txid(0xa8)));
    assert!(a7.sweeps.is_empty());
    let d8 = &closed[1];
    assert_eq!(d8.close_type, "CLOSED");
    assert_eq!(d8.closing_txid, Some(txid(0xd9)));
    assert_eq!(
        d8.sweeps,
        vec![txid(0xda), txid(0xdc), txid(0xdd)],
        "a direct sweep, the HTLC transaction, and its one follow-up sweep"
    );
    let f6 = &closed[2];
    assert_eq!(f6.close_type, "CLOSED_BY_PEER");
    assert_eq!(f6.closing_txid, Some(txid(0xf7)));
    assert!(f6.sweeps.is_empty());

    let open_sides = pending
        .channels
        .iter()
        .filter(|c| c.kind == "opening")
        .fold((0u64, 0u64), |(local, remote), c| {
            (local + c.local, remote + c.remote)
        });
    assert_eq!(open_sides, (740_000, 10_000));
    let balance = node.balance().await.unwrap();
    assert_eq!(
        balance,
        ChannelBalance {
            local: 1_880_000,
            remote: 1_560_000,
            unsettled_local: 4_000,
            unsettled_remote: 2_000,
            pending_open_local: 740_000,
            pending_open_remote: 10_000,
        }
    );
    assert_eq!(
        (balance.pending_open_local, balance.pending_open_remote),
        open_sides,
        "the Opening totals equal the listed opening channels' sides"
    );

    let requests = fake.requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/v1/getinfo",
            "/v1/listpeerchannels",
            "/v1/listpeerchannels",
            "/v1/listchainmoves",
            "/v1/listclosedchannels",
            "/v1/listchainmoves",
            "/v1/listpeerchannels",
        ]
    );
    assert!(requests.iter().all(|r| r.method == "POST"), "POST only");
    assert!(
        requests.iter().all(|r| r.rune == fake.rune()),
        "the rune header"
    );
    assert!(
        requests
            .iter()
            .all(|r| r.body == "{}" || r.body.contains("\"index\":\"created\"")),
        "only the fixed read params"
    );
    assert_eq!(
        requests[3].body,
        r#"{"index":"created","start":1,"limit":500}"#
    );
    assert_eq!(
        requests[5].body, r#"{"index":"created","start":20,"limit":500}"#,
        "the cursor asks only for newer moves"
    );
    assert_eq!(
        fake.targets(),
        vec![format!("{FAKE_ONION}:{}", fake_cln::CLN_PORT)],
        "one connection, by name"
    );
}

#[test]
fn every_endpoint_is_one_of_the_seven_reads() {
    let mut seen: Vec<&str> = Vec::new();
    for endpoint in Endpoint::ALL {
        assert!(rune::METHODS.contains(&endpoint.method()));
        assert_eq!(endpoint.path(), format!("/v1/{}", endpoint.method()));
        assert!(!seen.contains(&endpoint.method()), "once each");
        seen.push(endpoint.method());
    }
    for endpoint in [
        Endpoint::GetInfo,
        Endpoint::ListPeerChannels,
        Endpoint::ListClosedChannels,
    ] {
        assert_eq!(endpoint.body(), "{}");
    }
    assert_eq!(
        Endpoint::ListChainMoves {
            offset: 0,
            limit: PAGE_MAX
        }
        .body(),
        r#"{"index":"created","start":1,"limit":500}"#
    );
    assert_eq!(
        Endpoint::ListChainMoves {
            offset: 7,
            limit: 25
        }
        .body(),
        r#"{"index":"created","start":8,"limit":25}"#,
        "clnrest's start is inclusive: offset + 1"
    );
}

#[tokio::test]
async fn refuses_non_mainnet_or_missing_networks() {
    let fake = FakeCln::start(Mode::Normal).await;
    for (name, network) in [
        ("testnet", Some(json!("testnet"))),
        ("signet", Some(json!("signet"))),
        ("regtest", Some(json!("regtest"))),
        ("unknown", Some(json!("unknown"))),
        ("empty", Some(json!(""))),
        ("missing", None),
    ] {
        let mut info = fake_cln::info_json();
        if let Some(network) = network {
            info["network"] = network;
        } else {
            info.as_object_mut().unwrap().remove("network");
        }
        fake.set_answer("/v1/getinfo", info);
        let err = cln(&fake, None).info().await.unwrap_err();
        assert!(
            matches!(&err, NodeError::Invalid(message) if message.contains("mainnet only")),
            "{name}: {err:?}"
        );
    }
    fake.set_answer("/v1/getinfo", fake_cln::info_json());
    let info = cln(&fake, None).info().await.unwrap();
    assert_eq!(info.network, "mainnet");
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|r| r.path == "/v1/getinfo")
            .count(),
        7,
        "no other call follows a wrong network"
    );
}

#[tokio::test]
async fn warning_fields_mark_the_node_unsynced() {
    let fake = FakeCln::start(Mode::Normal).await;
    for field in ["warning_bitcoind_sync", "warning_lightningd_sync"] {
        let mut info = fake_cln::info_json();
        info[field] = json!("not in sync");
        fake.set_answer("/v1/getinfo", info);
        assert!(!cln(&fake, None).info().await.unwrap().synced_to_chain);
    }
    fake.set_answer("/v1/getinfo", fake_cln::info_json());
    assert!(cln(&fake, None).info().await.unwrap().synced_to_chain);
}

#[tokio::test]
async fn announced_addresses_are_counted_by_kind_never_kept() {
    let fake = FakeCln::start(Mode::Normal).await;
    let mut info = fake_cln::info_json();
    info["address"] = json!([
        { "type": "torv3", "address": FAKE_ONION, "port": 9735 },
        { "type": "torv2", "address": "old.onion", "port": 9735 },
        { "type": "dns", "address": "node.example", "port": 9735 },
        { "type": "ipv4", "address": "203.0.113.7", "port": 9735 },
        { "type": "ipv6", "address": "2001:db8::1", "port": 9735 },
        { "type": "something", "address": "x", "port": 1 },
        { "type": "ipv4", "address": "203.0.113.8", "port": 9735 }
    ]);
    fake.set_answer("/v1/getinfo", info);
    let node = cln(&fake, None).info().await.unwrap();
    assert_eq!(
        node.announced,
        AddressCounts {
            onion: 1,
            ipv4: 2,
            ipv6: 1,
            other: 3,
        }
    );
    let shown = serde_json::to_string(&node).unwrap();
    assert!(
        !shown.contains("203.0.113.7")
            && !shown.contains("node.example")
            && !shown.contains(".onion"),
        "never the addresses themselves: {shown}"
    );
}

#[tokio::test]
async fn a_pinned_certificate_is_required_to_match() {
    let fake = FakeCln::start(Mode::Normal).await;
    assert!(
        cln(&fake, Some(fake.cert())).info().await.is_ok(),
        "the right pin"
    );
    let other = TestCert::new();
    let err = cln(&fake, Some(&other)).info().await.unwrap_err();
    assert_eq!(err, NodeError::Unreachable(PIN_MISMATCH.into()));
}

#[tokio::test]
async fn a_certificate_without_its_key_fails_the_handshake() {
    let fake = FakeCln::start(Mode::WrongKey).await;
    for pin in [Some(fake.cert()), None] {
        let err = cln(&fake, pin).info().await.unwrap_err();
        let NodeError::Unreachable(text) = &err else {
            panic!("{err:?}")
        };
        assert!(
            text.starts_with("TLS with your Lightning node failed"),
            "{text}"
        );
    }
    assert!(fake.requests().is_empty(), "no request was sent");
}

#[tokio::test]
async fn a_refused_rune_is_refused() {
    let fake = FakeCln::start(Mode::RefuseRune).await;
    let err = cln(&fake, None).info().await.unwrap_err();
    assert!(
        matches!(&err, NodeError::Refused(message) if message.contains("Rune is not valid")),
        "{err:?}"
    );
}

#[tokio::test]
async fn an_oversized_answer_is_refused() {
    let fake = FakeCln::start(Mode::Huge).await;
    let err = cln(&fake, None).channels().await.unwrap_err();
    assert!(
        matches!(&err, NodeError::TooLarge(message) if message.contains("larger than 2 MiB")),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_silent_node_times_out() {
    let fake = FakeCln::start(Mode::Silent).await;
    let node = cln(&fake, None).with_request_timeout(Duration::from_millis(300));
    let err = node.info().await.unwrap_err();
    assert!(
        matches!(&err, NodeError::Unreachable(message) if message.contains("didn't answer")),
        "{err:?}"
    );
}

#[test]
fn malformed_json_is_an_error_never_a_panic() {
    let err = decode::<RawInfo>(StatusCode::CREATED, b"{not json")
        .err()
        .unwrap();
    assert!(
        matches!(&err, NodeError::Invalid(message) if message.contains("couldn't be read")),
        "{err:?}"
    );
    assert!(matches!(
        decode::<RawInfo>(StatusCode::CREATED, b"[]"),
        Err(NodeError::Invalid(_))
    ));
    assert!(matches!(
        decode::<RawInfo>(StatusCode::CREATED, b""),
        Err(NodeError::Invalid(_))
    ));
    let err = decode::<RawInfo>(
        StatusCode::INTERNAL_SERVER_ERROR,
        br#"{"code":-32602,"message":"boom"}"#,
    )
    .err()
    .unwrap();
    assert_eq!(err, NodeError::Invalid("your node answered: boom".into()));
    let err = decode::<RawInfo>(
        StatusCode::UNAUTHORIZED,
        br#"{"code":1502,"message":"Rune is not valid"}"#,
    )
    .err()
    .unwrap();
    assert!(matches!(&err, NodeError::Refused(m) if m.contains("Rune is not valid")));
    let err = decode::<RawInfo>(StatusCode::FORBIDDEN, b"not json")
        .err()
        .unwrap();
    assert!(matches!(&err, NodeError::Refused(m) if m == "HTTP 403 Forbidden"));
    // Node error text is cut to MAX_NODE_MESSAGE characters.
    let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(500));
    let NodeError::Invalid(message) =
        decode::<RawInfo>(StatusCode::INTERNAL_SERVER_ERROR, long.as_bytes())
            .err()
            .unwrap()
    else {
        panic!("expected Invalid")
    };
    assert_eq!(
        message.chars().count(),
        "your node answered: ".len() + MAX_NODE_MESSAGE
    );
    // A JSON value of the wrong shape is a decode error, never a panic.
    let value: Value = serde_json::from_str(r#"{"network": 7}"#).unwrap();
    let raw = serde_json::to_vec(&value).unwrap();
    assert!(matches!(
        decode::<RawInfo>(StatusCode::CREATED, &raw),
        Err(NodeError::Invalid(_))
    ));
}

#[tokio::test]
async fn a_channel_with_a_value_out_of_range_is_refused() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    let base = fake.ledger().peer_channels[0].clone();
    let mut cases: Vec<(&str, Value)> = Vec::new();
    let mut with = |what: &'static str, change: &dyn Fn(&mut Value)| {
        let mut c = base.clone();
        change(&mut c);
        cases.push((what, c));
    };
    with("missing peer", &|c| {
        c.as_object_mut().unwrap().remove("peer_id");
    });
    with("bad peer", &|c| c["peer_id"] = json!("xx"));
    with("bad txid", &|c| c["funding_txid"] = json!("0".repeat(63)));
    with("huge total", &|c| {
        c["total_msat"] = json!(history::MAX_MSAT + 1);
    });
    with("negative spendable", &|c| c["spendable_msat"] = json!(-1));
    with("fractional receivable", &|c| {
        c["receivable_msat"] = json!(1.5);
    });
    with("missing private", &|c| {
        c.as_object_mut().unwrap().remove("private");
    });
    with("wrong state type", &|c| c["state"] = json!(42));
    for (what, hostile) in cases {
        {
            let mut ledger = fake.ledger();
            ledger.peer_channels[0] = hostile;
        }
        let err = node.channels().await.unwrap_err();
        assert!(matches!(err, NodeError::Invalid(_)), "{what}: {err:?}");
        {
            let mut ledger = fake.ledger();
            ledger.peer_channels[0] = base.clone();
        }
    }
    // A pending channel whose balance exceeds its capacity.
    let original = fake.ledger().peer_channels[3].clone();
    let mut opening = original.clone();
    assert_eq!(opening["state"], "DUALOPEND_AWAITING_LOCKIN");
    let total = opening["total_msat"].as_u64().unwrap();
    opening["to_us_msat"] = json!(total + 1);
    fake.ledger().peer_channels[3] = opening;
    assert!(matches!(
        node.pending_channels().await,
        Err(NodeError::Invalid(_))
    ));
    fake.ledger().peer_channels[3] = original;
    // A closed channel whose JSON is the wrong shape.
    fake.set_answer("/v1/listclosedchannels", json!({ "closedchannels": [{}] }));
    assert!(matches!(
        node.closed_channels().await,
        Err(NodeError::Invalid(_))
    ));
    fake.set_answer("/v1/listclosedchannels", json!({ "closedchannels": "x" }));
    assert!(matches!(
        node.closed_channels().await,
        Err(NodeError::Invalid(_))
    ));
}

#[tokio::test]
async fn chain_moves_that_do_not_page_forwards_are_refused() {
    let fake = FakeCln::start(Mode::Normal).await;
    let repeated = |index: u64| {
        json!({
            "created_index": index,
            "account_id": "x",
            "primary_tag": "channel_close",
            "utxo": format!("{}:0", "ab".repeat(32)),
            "blockheight": 100,
        })
    };
    fake.set_answer(
        "/v1/listchainmoves",
        json!({ "chainmoves": [repeated(2), repeated(2)] }),
    );
    let err = cln(&fake, None).pending_channels().await.unwrap_err();
    assert!(
        matches!(&err, NodeError::Invalid(m) if m.contains("chain-move list")),
        "{err:?}"
    );
    fake.set_answer(
        "/v1/listchainmoves",
        json!({ "chainmoves": [repeated(3), repeated(2)] }),
    );
    assert!(matches!(
        cln(&fake, None).pending_channels().await,
        Err(NodeError::Invalid(_))
    ));
}

/// Unrelated wallet moves in the chain-move stream are not kept, and a close's direct and
/// follow-up sweeps stay after the cursor catches up.
#[tokio::test]
async fn unrelated_wallet_moves_are_dropped_from_the_chain_cursor() {
    let fake = FakeCln::start(Mode::Normal).await;
    let spent = format!("{}:1", "77".repeat(32));
    let spending = "78".repeat(32);
    fake.ledger().chain_moves.push(fake_cln::chain_move_json(
        20,
        "wallet",
        "to_wallet",
        0,
        50_000,
        1_700_000_000,
        &spent,
        Some(&spending),
        50_000,
        140,
    ));
    let node = cln(&fake, None);
    let closed = node.closed_channels().await.unwrap();
    assert_eq!(closed.len(), 3);
    let chain = crate::util::locked(&node.chain);
    assert!(
        !chain.spends.contains_key(&"77".repeat(32)),
        "an unrelated wallet move is not kept"
    );
    assert!(
        chain.spends.contains_key(&"d9".repeat(32)) && chain.spends.contains_key(&"dc".repeat(32)),
        "a close's direct and follow-up sweeps are kept"
    );
}

/// The second step is followed only from an HTLC transaction (`htlc_timeout` /
/// `htlc_fulfill`): a `to_wallet` sweep's output spent again is not a sweep and its spend is
/// not kept.
#[tokio::test]
async fn a_second_step_is_followed_only_from_an_htlc_transaction() {
    let fake = FakeCln::start(Mode::Normal).await;
    let spent = format!("{}:0", "da".repeat(32));
    let spending = "fa".repeat(32);
    fake.ledger().chain_moves.push(fake_cln::chain_move_json(
        20,
        "wallet",
        "to_wallet",
        0,
        100_000,
        1_700_000_000,
        &spent,
        Some(&spending),
        100_000,
        140,
    ));
    let node = cln(&fake, None);
    let closed = node.closed_channels().await.unwrap();
    let d8 = closed
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "d8".repeat(32)))
        .expect("the local force close");
    assert_eq!(
        d8.sweeps,
        vec!["da".repeat(32), "dc".repeat(32), "dd".repeat(32)],
        "the to_wallet sweep da is not followed to fa"
    );
    let chain = crate::util::locked(&node.chain);
    assert!(
        !chain.spends.contains_key(&"da".repeat(32)),
        "a to_wallet sweep's output spend is not kept"
    );
    assert!(chain.spends.contains_key(&"dc".repeat(32)));
}

/// Both uncommitted/unsaved opening entries in the fake's ledger (OPENINGD with amounts and
/// no funding point, DUALOPEND_OPEN_INIT with nothing yet) leave the snapshot readable: the
/// known channels and pending list are unchanged, and neither adds anything to the balance
/// before its funding point exists.
#[tokio::test]
async fn opening_entries_without_a_funding_point_do_not_refuse_the_snapshot() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    assert_eq!(node.channels().await.unwrap().len(), 3);
    let pending = node.pending_channels().await.unwrap();
    assert_eq!(
        pending.channels.len(),
        3,
        "no funding point: not listed yet"
    );
    assert!(
        pending.channels.iter().all(|c| c.kind != "unknown"),
        "{pending:?}"
    );
    let balance = node.balance().await.unwrap();
    assert_eq!(
        (balance.pending_open_local, balance.pending_open_remote),
        (740_000, 10_000),
        "only the listed DUALOPEND_AWAITING_LOCKIN opening channel counts"
    );
}

/// A channel awaiting a splice is still an open channel: same fields as CHANNELD_NORMAL in
/// Channels, out of Opening and closing, and its balances stay in the totals (D62's amendment).
#[tokio::test]
async fn a_channel_awaiting_splice_is_an_open_channel() {
    let fake = FakeCln::start(Mode::Normal).await;
    fake.ledger().peer_channels[0]["state"] = json!("CHANNELD_AWAITING_SPLICE");
    let node = cln(&fake, None);
    let peer = format!("02{}", "a1".repeat(32));
    let channels = node.channels().await.unwrap();
    assert_eq!(channels.len(), 3, "the splice channel is still open");
    let spliced = channels
        .iter()
        .find(|c| c.remote_pubkey == peer)
        .expect("the channel awaiting splice is an open channel");
    assert_eq!(spliced.channel_point, format!("{}:0", "a1".repeat(32)));
    assert_eq!(
        (spliced.capacity, spliced.local, spliced.remote),
        (2_000_000, 1_250_000, 730_000)
    );
    assert!(spliced.active && !spliced.private);
    let pending = node.pending_channels().await.unwrap();
    assert!(
        pending.channels.iter().all(|c| c.remote_pubkey != peer),
        "not listed under Opening and closing"
    );
    assert_eq!(pending.total_limbo, 240_000);
    let balance = node.balance().await.unwrap();
    assert_eq!(
        balance,
        ChannelBalance {
            local: 1_880_000,
            remote: 1_560_000,
            unsettled_local: 4_000,
            unsettled_remote: 2_000,
            pending_open_local: 740_000,
            pending_open_remote: 10_000,
        },
        "its sendable/receivable stays in the open-channel totals"
    );
}

/// An unknown channel state is a pending channel of kind "unknown" with its state name,
/// stays out of the open channels and the balance sums, and never hides the rest.
#[tokio::test]
async fn an_unknown_state_is_a_pending_channel_outside_the_balance() {
    let fake = FakeCln::start(Mode::Normal).await;
    fake.ledger().peer_channels[0]["state"] = json!("FUTURE_STATE");
    let node = cln(&fake, None);
    let channels = node.channels().await.unwrap();
    assert_eq!(channels.len(), 2, "not an open channel");
    let pending = node.pending_channels().await.unwrap();
    let unknown = pending
        .channels
        .iter()
        .find(|c| c.kind == "unknown")
        .expect("the unknown state is pending");
    assert_eq!(unknown.state.as_deref(), Some("FUTURE_STATE"));
    assert_eq!(unknown.remote_pubkey, format!("02{}", "a1".repeat(32)));
    assert_eq!(unknown.channel_point, format!("{}:0", "a1".repeat(32)));
    assert_eq!(
        (unknown.capacity, unknown.local, unknown.remote),
        (2_000_000, 1_250_000, 750_000)
    );
    assert_eq!(unknown.limbo, 0);
    assert!(!unknown.approximate);
    let balance = node.balance().await.unwrap();
    assert_eq!(
        balance,
        ChannelBalance {
            local: 630_000,
            remote: 830_000,
            unsettled_local: 0,
            unsettled_remote: 2_000,
            pending_open_local: 740_000,
            pending_open_remote: 10_000,
        },
        "the unknown-state channel is out of every balance sum"
    );
    // An unknown state without any funding point or amounts is still shown, with empty/zero
    // facts, and doesn't refuse the list either.
    fake.ledger().peer_channels.push(json!({
        "peer_id": format!("02{}", "b9".repeat(32)),
        "peer_connected": false,
        "state": "FUTURE_OPENING",
        "opener": "remote",
        "features": [],
    }));
    let pending = node.pending_channels().await.unwrap();
    let bare = pending
        .channels
        .iter()
        .find(|c| c.state.as_deref() == Some("FUTURE_OPENING"))
        .expect("the bare unknown state is pending");
    assert_eq!(bare.channel_point, "");
    assert_eq!((bare.capacity, bare.local, bare.remote), (0, 0, 0));
}

/// Each Core Lightning close cause maps to a value stating only that cause — never a breach,
/// force or cooperative close — and anything unknown falls back to the plain "CLOSED".
#[test]
fn close_cause_is_a_reason_not_a_close_type() {
    assert_eq!(close_type("user"), "CLOSED_BY_YOU");
    assert_eq!(close_type("remote"), "CLOSED_BY_PEER");
    assert_eq!(close_type("protocol"), "CLOSED_AFTER_PROTOCOL_ERROR");
    assert_eq!(close_type("onchain"), "CLOSED_ONCHAIN");
    assert_eq!(close_type("local"), "CLOSED");
    assert_eq!(close_type("unknown"), "CLOSED");
    assert_eq!(close_type("something-new"), "CLOSED");
}

/// A closed channel with no `channel_close` move is still listed: its height and closing txid
/// are unknown, its sweeps are empty, and it sorts last.
#[tokio::test]
async fn a_closed_channel_without_a_close_move_is_listed_unknown() {
    let fake = FakeCln::start(Mode::Normal).await;
    let mut orphan = fake.ledger().closed_channels[0].clone();
    orphan["channel_id"] = json!("ee".repeat(32));
    orphan["peer_id"] = json!(format!("02{}", "ee".repeat(32)));
    orphan["funding_txid"] = json!("ef".repeat(32));
    fake.ledger().closed_channels.push(orphan);
    let closed = cln(&fake, None).closed_channels().await.unwrap();
    assert_eq!(closed.len(), 4);
    assert_eq!(
        closed.iter().map(|c| c.close_height).collect::<Vec<_>>(),
        [Some(120), Some(110), Some(100), None]
    );
    let last = &closed[3];
    assert_eq!(last.remote_pubkey, format!("02{}", "ee".repeat(32)));
    assert_eq!(last.closing_txid, None);
    assert!(last.sweeps.is_empty());
    assert_eq!(last.close_type, "CLOSED_BY_YOU");
}

/// One owned peer-channel edit on the fake's ledger.
fn edit_peer(fake: &FakeCln, state: &str, edit: impl FnOnce(&mut Value)) {
    let mut ledger = fake.ledger();
    let c = ledger
        .peer_channels
        .iter_mut()
        .find(|c| c["state"] == state)
        .expect("a peer channel in that state");
    edit(c);
}

/// The channel id and close move index of the demo's pending force close.
fn force_close_channel(fake: &FakeCln) -> String {
    let ledger = fake.ledger();
    ledger
        .peer_channels
        .iter()
        .find(|c| c["state"] == "ONCHAIN")
        .expect("the pending force close")["channel_id"]
        .as_str()
        .expect("channel_id")
        .to_string()
}

fn edit_close_move(fake: &FakeCln, channel_id: &str, edit: impl FnOnce(&mut Value)) {
    let mut ledger = fake.ledger();
    let m = ledger
        .chain_moves
        .iter_mut()
        .find(|m| {
            m["account_id"].as_str() == Some(channel_id) && m["primary_tag"] == "channel_close"
        })
        .expect("the channel_close move");
    edit(m);
}

/// After a force-close by us, the tab shows the locked amount (approximate) and when it unlocks;
/// a height already passed leaves 0 blocks.
#[tokio::test]
async fn our_force_close_shows_the_locked_amount_as_approximate_with_its_unlock() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    node.info().await.unwrap();
    let pending = node.pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .expect("the force-closing channel");
    assert_eq!(forced.limbo, 120_000);
    assert_eq!(forced.blocks_til_maturity, Some(50));
    assert!(forced.approximate);
    assert_eq!(forced.closing_txid, Some("e6".repeat(32)));

    // The unlock height (130 + 60 = 190) has passed at height 200: 0 blocks remain.
    let mut info = fake_cln::info_json();
    info["blockheight"] = json!(200);
    fake.set_answer("/v1/getinfo", info);
    assert_eq!(node.info().await.unwrap().block_height, 200);
    let pending = node.pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .unwrap();
    assert_eq!(forced.blocks_til_maturity, Some(0));
    assert_eq!(forced.limbo, 120_000);
    assert!(forced.approximate);
}

/// A force close by the peer: the channel_close spends another transaction, so nothing is
/// locked for us.
#[tokio::test]
async fn a_peer_force_close_shows_no_locked_money() {
    let fake = FakeCln::start(Mode::Normal).await;
    let id = force_close_channel(&fake);
    edit_close_move(&fake, &id, |m| {
        m["spending_txid"] = json!("fa".repeat(32));
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .unwrap();
    assert_eq!(forced.limbo, 0, "nothing time-locked for us");
    assert_eq!(forced.blocks_til_maturity, None);
    assert!(!forced.approximate);
    assert_eq!(forced.local, 120_000, "yours is still known");
    assert_eq!(forced.closing_txid, Some("fa".repeat(32)));
    assert_eq!(pending.total_limbo, 120_000, "only the closing channel");
}

/// No `channel_close` move: no locked money and no unlock guess.
#[tokio::test]
async fn a_missing_close_event_shows_no_locked_money() {
    let fake = FakeCln::start(Mode::Normal).await;
    let id = force_close_channel(&fake);
    fake.ledger().chain_moves.retain(|m| {
        !(m["account_id"].as_str() == Some(id.as_str()) && m["primary_tag"] == "channel_close")
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .unwrap();
    assert_eq!(forced.limbo, 0);
    assert_eq!(forced.blocks_til_maturity, None);
    assert!(!forced.approximate);
    assert_eq!(forced.closing_txid, None);
}

/// A cooperative close we started went through CLOSINGD_SIGEXCHANGE: even with our scratch txid
/// equal to the close, nothing is time-locked.
#[tokio::test]
async fn a_cooperative_close_we_started_shows_nothing_locked() {
    let fake = FakeCln::start(Mode::Normal).await;
    edit_peer(&fake, "ONCHAIN", |c| {
        let changes = c["state_changes"].as_array_mut().unwrap();
        changes.insert(
            0,
            json!({
                "timestamp": "2026-11-28T00:00:00.000Z",
                "old_state": "CHANNELD_SHUTTING_DOWN",
                "new_state": "CLOSINGD_SIGEXCHANGE",
                "cause": "user",
                "message": "Start closingd",
            }),
        );
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .unwrap();
    assert_eq!(forced.limbo, 0);
    assert_eq!(forced.blocks_til_maturity, None);
    assert!(!forced.approximate);
}

/// `closer` says who started the close, not whose transaction confirmed: with `closer: "remote"`
/// but our scratch txid matching the `channel_close`, the money is still locked for us.
#[tokio::test]
async fn closer_is_not_used_only_our_transaction_confirming_counts() {
    let fake = FakeCln::start(Mode::Normal).await;
    edit_peer(&fake, "ONCHAIN", |c| {
        c["closer"] = json!("remote");
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .unwrap();
    assert_eq!(forced.limbo, 120_000);
    assert_eq!(forced.blocks_til_maturity, Some(50));
    assert!(forced.approximate);
}

/// A missing `scratch_txid` (or `our_to_self_delay`, or `state_changes`) shows no locked money.
#[tokio::test]
async fn missing_force_close_fields_show_no_locked_money() {
    for field in ["scratch_txid", "our_to_self_delay", "state_changes"] {
        let fake = FakeCln::start(Mode::Normal).await;
        edit_peer(&fake, "ONCHAIN", |c| {
            c.as_object_mut().unwrap().remove(field);
        });
        let pending = cln(&fake, None).pending_channels().await.unwrap();
        let forced = pending
            .channels
            .iter()
            .find(|c| c.kind == "force_closing")
            .unwrap();
        assert_eq!(forced.limbo, 0, "{field}");
        assert_eq!(forced.blocks_til_maturity, None, "{field}");
        assert!(!forced.approximate, "{field}");
    }
}

#[test]
fn new_checks_the_rune_and_refuses_a_macaroon() {
    use crate::lightning::Call;
    let base = LightningConfig {
        kind: NodeKind::Cln,
        onion: FAKE_ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(rune::seven_method_rune())),
        cert: None,
    };
    let (_, allowed) = Cln::new(&base, "127.0.0.1:9050").unwrap();
    for call in [
        Call::Info,
        Call::Channels,
        Call::PendingChannels,
        Call::ClosedChannels,
        Call::Balance,
        Call::Payments,
        Call::Invoices,
    ] {
        assert!(allowed.grants(call), "{call:?}");
    }
    assert!(!allowed.grants(Call::Accounts), "no on-chain wallet import");
    let mut with_macaroon = base.clone();
    with_macaroon.macaroon = Zeroizing::new("ab".repeat(32));
    assert!(
        Cln::new(&with_macaroon, "127.0.0.1:9050")
            .err()
            .unwrap()
            .contains("rune, not a macaroon")
    );
    let mut missing = base.clone();
    missing.rune = None;
    assert!(
        Cln::new(&missing, "127.0.0.1:9050")
            .err()
            .unwrap()
            .contains("add the rune")
    );
    let mut broad = base.clone();
    broad.rune = Some(Zeroizing::new(rune::encode_test_rune("=0&method^list")));
    assert!(
        Cln::new(&broad, "127.0.0.1:9050")
            .err()
            .unwrap()
            .contains(rune::CREATE_COMMAND)
    );
}

/// The history lists are CLN's unavailable calls for now: no request is made, and the mode is
/// forward-only without absence-as-cancellation (D62 §4).
#[tokio::test]
async fn the_history_lists_are_unavailable_and_the_mode_is_forward_only() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    assert_eq!(
        node.history_mode(),
        HistoryMode {
            backwards: false,
            absence_is_canceled: false,
        }
    );
    let err = node.payments(page(0, PAGE_MAX, false)).await.unwrap_err();
    assert!(
        matches!(&err, NodeError::Denied(m) if m.contains("Core Lightning")),
        "{err:?}"
    );
    let err = node.invoices(page(0, PAGE_MAX, false)).await.unwrap_err();
    assert!(
        matches!(&err, NodeError::Denied(m) if m.contains("Core Lightning")),
        "{err:?}"
    );
    assert!(fake.requests().is_empty(), "no request was made");
}

fn test_db(
    tag: &str,
) -> (
    crate::util::TempPath,
    Arc<std::sync::Mutex<rusqlite::Connection>>,
) {
    let path = crate::util::TempPath::db(&format!("cln_{tag}"));
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    (path, Arc::new(std::sync::Mutex::new(conn)))
}

/// The poll loop over the real client: the snapshot lands in the view, the node's identity and
/// optional graph sync are not invented, and the history lists say why they are unavailable.
#[tokio::test]
async fn the_poll_loop_over_the_real_client() {
    let fake = FakeCln::start(Mode::Normal).await;
    let (node, allowed) = Cln::new(&config(&fake, None), &fake.proxy()).unwrap();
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
        if hub.view().state == State::Connected {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let view = hub.view();
    assert_eq!(view.state, State::Connected);
    assert_eq!(view.error, None);
    let info = view.node.expect("node info");
    assert_eq!(info.alias, "fake-node");
    assert_eq!(info.synced_to_graph, None);
    assert_eq!(view.balance.expect("balance").local, 1_880_000);
    assert_eq!(view.channels.expect("channels").len(), 3);
    assert_eq!(view.pending.expect("pending").total_limbo, 240_000);
    assert_eq!(view.closed.expect("closed").len(), 3);
    let unavailable: Vec<_> = view
        .unavailable
        .iter()
        .map(|u| (u.feature, u.reason.as_str()))
        .collect();
    assert!(
        unavailable
            .iter()
            .any(|(f, r)| *f == "payments" && r.contains("Core Lightning")),
        "{unavailable:?}"
    );
    assert!(
        unavailable
            .iter()
            .any(|(f, r)| *f == "invoices" && r.contains("Core Lightning")),
        "{unavailable:?}"
    );
    let history = view.history.expect("the empty summary is stored");
    assert_eq!((history.payments, history.invoices), (0, 0));
    task.abort();
}
