use super::*;
use crate::lightning::history::{self, HistoryDb, Kind, PAGE_MAX, SyncState};
use crate::lightning::{Allowed, Hub, NodeKind, Poll, State, Timing, store};
use crate::testing::fake_cln::{self, FakeCln, Mode, hash_hex, invoice_json, payment_json};
use crate::testing::fake_electrum::FAKE_ONION;
use crate::testing::fake_lnd::TestCert;
use crate::util::TempPath;
use bitcoin::hex::DisplayHex;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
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
    assert_eq!(info.pubkey, pubkey(0x12));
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
            local: 1_220_800,
            remote: 730_000,
            active: true,
            private: false,
            taproot: None,
        }
    );
    assert!(channels[1].private && channels[1].active);
    assert_eq!((channels[1].local, channels[1].remote), (136_600, 830_000));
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
            owned: 1_876_000,
            local: 1_830_300,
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
            "/v1/listchainmoves",
            "/v1/listclosedchannels",
            "/v1/listchainmoves",
        ],
        "one listpeerchannels answer serves the whole round"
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
        requests[2].body,
        r#"{"index":"created","start":1,"limit":500}"#
    );
    assert_eq!(
        requests[4].body, r#"{"index":"created","start":20,"limit":500}"#,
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
        node.info().await.unwrap(); // a new round: the channel list is read again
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
    node.info().await.unwrap(); // a new round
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
        (2_000_000, 1_220_800, 730_000)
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
            owned: 1_876_000,
            local: 1_830_300,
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
            owned: 630_000,
            local: 609_500,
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
    node.info().await.unwrap(); // a new round
    let pending = node.pending_channels().await.unwrap();
    let bare = pending
        .channels
        .iter()
        .find(|c| c.state.as_deref() == Some("FUTURE_OPENING"))
        .expect("the bare unknown state is pending");
    assert_eq!(bare.channel_point, "");
    assert_eq!((bare.capacity, bare.local, bare.remote), (0, 0, 0));
}

/// Core Lightning's schema example (`listpeerchannels`, v26.06.10): 1,000,000 sats capacity,
/// `to_us_msat` 390,492,790 with one offered HTLC of 4,000,082 msat, and `spendable_msat`
/// 363,951,708 (reserve and the commitment fee left out). You hold 386,492 sats, while Can send
/// stays 363,951.
#[tokio::test]
async fn what_you_hold_includes_the_channel_reserve() {
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.peer_channels.truncate(1);
        let c = &mut ledger.peer_channels[0];
        c["total_msat"] = json!(1_000_000_000u64);
        c["to_us_msat"] = json!(390_492_790u64);
        c["spendable_msat"] = json!(363_951_708u64);
        c["receivable_msat"] = json!(599_507_210u64);
        c["htlcs"][0]["amount_msat"] = json!(4_000_082u64);
    }
    let b = cln(&fake, None).balance().await.unwrap();
    assert_eq!(
        (b.owned, b.local, b.unsettled_local),
        (386_492, 363_951, 4_000)
    );
}

/// Outgoing HTLCs are money leaving, and incoming HTLCs are not yours until they arrive:
/// neither is in `owned`. Can send stays the node's spendable amount.
#[tokio::test]
async fn what_you_hold_leaves_out_the_payments_in_flight() {
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.peer_channels.truncate(1);
        let c = &mut ledger.peer_channels[0];
        c["total_msat"] = json!(2_000_000_000u64);
        c["to_us_msat"] = json!(1_000_000_000u64);
        c["spendable_msat"] = json!(825_000_000u64);
        c["receivable_msat"] = json!(750_000_000u64);
        c["htlcs"] = json!([
            { "direction": "out", "amount_msat": 100_000_000u64 },
            { "direction": "out", "amount_msat": 50_000_000u64 },
            { "direction": "in", "amount_msat": 25_000_000u64 },
        ]);
    }
    let b = cln(&fake, None).balance().await.unwrap();
    assert_eq!(
        (
            b.owned,
            b.local,
            b.remote,
            b.unsettled_local,
            b.unsettled_remote
        ),
        (850_000, 825_000, 750_000, 150_000, 25_000)
    );
}

/// A channel whose side is under Core Lightning's reserve reports `spendable_msat` 0, but the
/// money you hold is still its `to_us_msat` less offered HTLCs.
#[tokio::test]
async fn what_you_hold_counts_a_channel_under_the_reserve() {
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.peer_channels.truncate(1);
        let c = &mut ledger.peer_channels[0];
        c["total_msat"] = json!(1_000_000_000u64);
        c["to_us_msat"] = json!(8_000_000u64);
        c["spendable_msat"] = json!(0u64);
        c["receivable_msat"] = json!(992_000_000u64);
        c["htlcs"] = json!([
            { "direction": "out", "amount_msat": 1_500_000u64 },
        ]);
    }
    let b = cln(&fake, None).balance().await.unwrap();
    assert_eq!((b.owned, b.local, b.unsettled_local), (6_500, 0, 1_500));
}

/// An open channel without `to_us_msat` falls back to `spendable_msat` rather than refusing the
/// balance; an offered HTLC is not subtracted a second time from it.
#[tokio::test]
async fn a_channel_without_to_us_falls_back_to_what_can_send() {
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.peer_channels.truncate(1);
        let c = ledger.peer_channels[0].as_object_mut().unwrap();
        c.remove("to_us_msat");
        c.insert("spendable_msat".into(), json!(300_000_000u64));
        c.insert("receivable_msat".into(), json!(200_000_000u64));
    }
    let b = cln(&fake, None).balance().await.unwrap();
    assert_eq!(
        (b.owned, b.local, b.unsettled_local),
        (300_000, 300_000, 4_000)
    );
}

/// Several open channels sum their `owned` amounts (each `to_us_msat` less outgoing HTLCs);
/// opening channels stay out, and the fake's realistic spendable amounts keep Can send below
/// what you hold.
#[tokio::test]
async fn what_you_hold_sums_every_open_channel() {
    let fake = FakeCln::start(Mode::Normal).await;
    let b = cln(&fake, None).balance().await.unwrap();
    assert_eq!(b.owned, 1_876_000);
    assert_eq!((b.local, b.unsettled_local), (1_830_300, 4_000));
    assert_eq!(b.pending_open_local, 740_000);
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

/// A rune that allows `getinfo` and `listpeerchannels` only still shows the balance, the open
/// channels and the closing channels, with and without a closing channel present. It never asks
/// for `listchainmoves`, which the node would refuse; the closing channels stay listed without
/// their closing transaction or locked amount.
#[tokio::test]
async fn a_rune_without_chain_moves_still_shows_channels_and_closing_channels() {
    // Without any closing channel the snapshot reads its two allowed methods and stops there.
    let quiet = FakeCln::start_with(Mode::Normal, &["getinfo", "listpeerchannels"]).await;
    quiet.ledger().peer_channels.retain(|c| {
        !matches!(
            c["state"].as_str(),
            Some(
                "CHANNELD_SHUTTING_DOWN"
                    | "CLOSINGD_SIGEXCHANGE"
                    | "CLOSINGD_COMPLETE"
                    | "AWAITING_UNILATERAL"
                    | "FUNDING_SPEND_SEEN"
                    | "ONCHAIN"
            )
        )
    });
    let (node, allowed) = Cln::new(&config(&quiet, None), &quiet.proxy()).unwrap();
    let fetched = crate::lightning::fetch_all(&node, allowed)
        .await
        .expect("the narrow rune without a closing channel must not fail the round");
    let pending = fetched.pending.expect("listpeerchannels is allowed");
    assert!(
        pending
            .channels
            .iter()
            .all(|c| !matches!(c.kind, "closing" | "force_closing"))
    );
    assert!(fetched.channels.is_some() && fetched.balance.is_some());
    assert!(
        !quiet
            .requests()
            .iter()
            .any(|r| r.path.ends_with("listchainmoves"))
    );

    // With a cooperative close and a force close, both remain listed, without the chain-move
    // facts and without asking for the refused method.
    let fake = FakeCln::start_with(Mode::Normal, &["getinfo", "listpeerchannels"]).await;
    let (node, allowed) = Cln::new(&config(&fake, None), &fake.proxy()).unwrap();
    let fetched = crate::lightning::fetch_all(&node, allowed)
        .await
        .expect("an accepted subset rune must not fail the round");
    let pending = fetched.pending.expect("listpeerchannels is allowed");
    assert!(fetched.channels.is_some() && fetched.balance.is_some());
    let closing = pending
        .channels
        .iter()
        .find(|c| c.kind == "closing")
        .expect("the cooperative close stays listed");
    assert_eq!(closing.closing_txid, None);
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .expect("the force close stays listed");
    assert_eq!(
        (forced.limbo, forced.blocks_til_maturity, forced.approximate),
        (0, None, false)
    );
    assert_eq!(forced.closing_txid, None);
    assert!(
        fetched.unavailable.iter().any(|u| {
            u.feature == "closed" && u.reason.contains("listclosedchannels + listchainmoves")
        }),
        "the missing method is named for the closed list: {:?}",
        fetched.unavailable
    );
    assert!(
        !fake
            .requests()
            .iter()
            .any(|r| r.path.ends_with("listchainmoves")),
        "a method the rune doesn't allow is never asked"
    );
}

/// The `state_changes` of Core Lightning's `listpeerchannels` schema example (a mutual close in
/// `ONCHAIN`, its status tracking the mutual close transaction), verbatim.
fn mutual_close_changes() -> Value {
    let step = |timestamp: &str, old: &str, new: &str, message: &str| {
        json!({
            "timestamp": timestamp,
            "old_state": old,
            "new_state": new,
            "cause": "user",
            "message": message,
        })
    };
    json!([
        step(
            "2024-10-10T00:01:00.000Z",
            "DUALOPEND_OPEN_COMMITTED",
            "DUALOPEND_AWAITING_LOCKIN",
            "Sigs exchanged, waiting for lock-in",
        ),
        step(
            "2024-10-10T00:02:00.000Z",
            "DUALOPEND_AWAITING_LOCKIN",
            "CHANNELD_SHUTTING_DOWN",
            "User or plugin invoked close command",
        ),
        step(
            "2024-10-10T00:03:00.000Z",
            "CHANNELD_SHUTTING_DOWN",
            "CLOSINGD_SIGEXCHANGE",
            "Start closingd",
        ),
        step(
            "2024-10-10T00:04:00.000Z",
            "CLOSINGD_SIGEXCHANGE",
            "CLOSINGD_COMPLETE",
            "Closing complete",
        ),
        step(
            "2024-10-10T00:05:00.000Z",
            "CLOSINGD_COMPLETE",
            "FUNDING_SPEND_SEEN",
            "Onchain funding spend",
        ),
        step(
            "2024-10-10T00:06:00.000Z",
            "FUNDING_SPEND_SEEN",
            "ONCHAIN",
            "Onchain init reply",
        ),
    ])
}

/// A cooperative close that confirmed reads "closing" with nothing waiting, not "force_closing"
/// for the 100 blocks Core Lightning keeps it before forgetting the channel.
#[tokio::test]
async fn a_confirmed_cooperative_close_is_a_closing_channel_with_nothing_waiting() {
    for (state, steps) in [("FUNDING_SPEND_SEEN", 5), ("ONCHAIN", 6)] {
        let fake = FakeCln::start(Mode::Normal).await;
        edit_peer(&fake, "ONCHAIN", |c| {
            let mut changes = mutual_close_changes();
            changes
                .as_array_mut()
                .expect("state_changes array")
                .truncate(steps);
            c["state"] = json!(state);
            c["state_changes"] = changes;
        });
        let pending = cln(&fake, None).pending_channels().await.unwrap();
        let c = pending
            .channels
            .iter()
            .find(|c| c.closing_txid == Some("e6".repeat(32)))
            .expect("the closed channel");
        assert_eq!(c.kind, "closing", "{state}");
        assert_eq!(
            (c.limbo, c.blocks_til_maturity, c.approximate),
            (0, None, false),
            "{state}"
        );
        assert_eq!(
            pending.total_limbo, 120_000,
            "{state}: only the unconfirmed close"
        );
    }
}

/// A close that failed during signing and was then forced never reached `CLOSINGD_COMPLETE`;
/// passing `CLOSINGD_SIGEXCHANGE` is not enough to call it a cooperative close (guard: this
/// passes before and after the fix).
#[tokio::test]
async fn a_cooperative_close_that_failed_and_was_forced_stays_a_force_close() {
    let fake = FakeCln::start(Mode::Normal).await;
    edit_peer(&fake, "ONCHAIN", |c| {
        c["state_changes"] = json!([
            {
                "timestamp": "2024-10-10T00:03:00.000Z",
                "old_state": "CHANNELD_SHUTTING_DOWN",
                "new_state": "CLOSINGD_SIGEXCHANGE",
                "cause": "user",
                "message": "Start closingd",
            },
            {
                "timestamp": "2024-10-10T00:04:00.000Z",
                "old_state": "CLOSINGD_SIGEXCHANGE",
                "new_state": "AWAITING_UNILATERAL",
                "cause": "user",
                "message": "Forcibly closed by `close` command timeout",
            },
            {
                "timestamp": "2024-10-10T00:05:00.000Z",
                "old_state": "AWAITING_UNILATERAL",
                "new_state": "FUNDING_SPEND_SEEN",
                "cause": "user",
                "message": "Onchain funding spend",
            },
            {
                "timestamp": "2024-10-10T00:06:00.000Z",
                "old_state": "FUNDING_SPEND_SEEN",
                "new_state": "ONCHAIN",
                "cause": "user",
                "message": "Onchain init reply",
            },
        ]);
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "e5".repeat(32)))
        .expect("the forced close");
    assert_eq!(forced.kind, "force_closing");
}

/// A peer's commitment can confirm after both sides reached `CLOSINGD_COMPLETE` (our last
/// signature never reached the peer, or the peer was restored): it is a force close, not closing.
#[tokio::test]
async fn the_peers_commitment_after_a_completed_close_is_a_force_close() {
    let fake = FakeCln::start(Mode::Normal).await;
    edit_peer(&fake, "ONCHAIN", |c| {
        c["state_changes"] = mutual_close_changes();
        // our last transaction is the agreed close; the peer's commitment confirmed instead
        c["scratch_txid"] = json!("cc".repeat(32));
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let c = pending
        .channels
        .iter()
        .find(|c| c.closing_txid == Some("e6".repeat(32)))
        .expect("the closed channel");
    assert_eq!(c.kind, "force_closing");
    assert_eq!(
        (c.limbo, c.blocks_til_maturity, c.approximate),
        (0, None, false)
    );
    assert_eq!(pending.total_limbo, 120_000, "only the unconfirmed close");
}

/// With no `channel_close` move known (no move yet, or a rune without `listchainmoves`),
/// `CLOSINGD_COMPLETE` alone still reads as a completed cooperative close (guard: this passes
/// before and after the fix).
#[tokio::test]
async fn a_completed_cooperative_close_without_a_known_spending_transaction_stays_closing() {
    let fake = FakeCln::start(Mode::Normal).await;
    let id = force_close_channel(&fake);
    fake.ledger().chain_moves.retain(|m| {
        !(m["account_id"].as_str() == Some(id.as_str()) && m["primary_tag"] == "channel_close")
    });
    edit_peer(&fake, "ONCHAIN", |c| {
        c["state_changes"] = mutual_close_changes();
    });
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let c = pending
        .channels
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "e5".repeat(32)))
        .expect("the closed channel");
    assert_eq!(c.kind, "closing");
    assert_eq!(c.closing_txid, None);
    assert_eq!(
        (c.limbo, c.blocks_til_maturity, c.approximate),
        (0, None, false)
    );
}

/// Once a non-HTLC chain move spends our force-close commitment, the main output is swept and
/// nothing is waiting to unlock.
#[tokio::test]
async fn a_swept_force_close_has_no_locked_money() {
    let fake = FakeCln::start(Mode::Normal).await;
    let id = force_close_channel(&fake);
    fake.ledger().chain_moves.push(fake_cln::chain_move_json(
        20,
        &id,
        "to_wallet",
        0,
        119_000_000,
        1_700_000_000,
        &format!("{}:0", "e6".repeat(32)),
        Some(&"ab".repeat(32)),
        119_000_000,
        191,
    ));
    let mut info = fake_cln::info_json();
    info["blockheight"] = json!(200);
    fake.set_answer("/v1/getinfo", info);
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .expect("the force close stays followed by the node");
    assert_eq!(
        (forced.limbo, forced.blocks_til_maturity, forced.approximate),
        (0, None, false)
    );
    assert_eq!(forced.closing_txid, Some("e6".repeat(32)));
    assert_eq!(pending.total_limbo, 120_000, "only the closing channel");
}

/// An HTLC spend of our commitment or an unknown tag does not prove the main output was swept, so
/// the locked money stays shown (guard: passes before and after the fix).
#[tokio::test]
async fn an_htlc_or_unknown_spend_does_not_clear_our_locked_money() {
    let fake = FakeCln::start(Mode::Normal).await;
    let id = force_close_channel(&fake);
    {
        let mut ledger = fake.ledger();
        ledger.chain_moves.push(fake_cln::chain_move_json(
            20,
            &id,
            "htlc_timeout",
            0,
            20_000_000,
            1_700_000_000,
            &format!("{}:1", "e6".repeat(32)),
            Some(&"ab".repeat(32)),
            20_000_000,
            191,
        ));
        ledger.chain_moves.push(fake_cln::chain_move_json(
            21,
            &id,
            "mystery_move",
            0,
            100_000_000,
            1_700_000_001,
            &format!("{}:0", "e6".repeat(32)),
            Some(&"ac".repeat(32)),
            100_000_000,
            192,
        ));
        // The sweep's spending transaction is unknown: not proof of a sweep.
        ledger.chain_moves.push(fake_cln::chain_move_json(
            22,
            &id,
            "to_wallet",
            0,
            100_000_000,
            1_700_000_002,
            &format!("{}:0", "e6".repeat(32)),
            None,
            100_000_000,
            193,
        ));
    }
    let pending = cln(&fake, None).pending_channels().await.unwrap();
    let forced = pending
        .channels
        .iter()
        .find(|c| c.kind == "force_closing")
        .expect("the force close");
    assert_eq!(forced.limbo, 120_000);
    assert_eq!(forced.blocks_til_maturity, Some(50));
    assert!(forced.approximate);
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

/// The history mode is forward-only, never treats absence as cancellation, marks a deleted
/// invoice unknown and groups payments from sendpay parts (D62).
#[tokio::test]
async fn the_history_lists_page_forward_and_group_parts() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    assert_eq!(
        node.history_mode(),
        HistoryMode {
            backwards: false,
            absence_is_canceled: false,
            absence_marks_deleted: true,
            grouped_payments: true,
            invoice_page_max: history::CLN_INVOICE_PAGE_MAX,
        }
    );
    // Reversed paging is refused by the client itself, with no request.
    let err = node.payments(page(0, PAGE_MAX, true)).await.unwrap_err();
    assert!(
        matches!(err, NodeError::Invalid(ref m) if m.contains("backwards")),
        "{err:?}"
    );
    let err = node.invoices(page(0, PAGE_MAX, true)).await.unwrap_err();
    assert!(
        matches!(err, NodeError::Invalid(ref m) if m.contains("backwards")),
        "{err:?}"
    );
    assert!(fake.requests().is_empty());
}

/// `listsendpays` and `listinvoices` map D62 §3/§5: every sendpay part carries its group id,
/// exact amount and fee, status, created/settled time and succeeded destination; invoices are
/// decoded in memory for their creation time and route-hint count, never retaining the text or
/// preimage, and statuses map paid → settled, unpaid → open, expired → canceled.
#[tokio::test]
async fn reads_payments_and_invoices_forward_with_inclusive_starts_and_gaps() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);

    let first = node.payments(page(0, 2, false)).await.unwrap();
    assert_eq!(first.iter().map(|p| p.index).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(
        first[0].groupid,
        Some(0),
        "legacy sendpay's small group id is kept"
    );
    assert_eq!(
        (first[0].status, first[0].amount_msat, first[0].fee_msat),
        (PaymentStatus::Succeeded, 25_000_000, 3_000)
    );
    let dest = format!("02{}", "a1".repeat(32));
    assert_eq!(first[0].destination.as_deref(), Some(dest.as_str()));
    assert_eq!(first[1].status, PaymentStatus::Failed);
    assert_eq!(
        first[1].destination, None,
        "failed parts carry no destination"
    );
    // Inclusive start = offset + 1: offset 2 asks start=3 and sees 3, 4, 6 (a gap at 5).
    let second = node.payments(page(2, 3, false)).await.unwrap();
    assert_eq!(
        second.iter().map(|p| p.index).collect::<Vec<_>>(),
        [3, 4, 6]
    );
    assert_eq!(
        (second[0].groupid, second[2].groupid),
        (Some(0x77), Some(0x77)),
        "the two MPP parts share (payment_hash, groupid)"
    );
    let after_gap = node.payments(page(6, 5, false)).await.unwrap();
    assert_eq!(
        after_gap.iter().map(|p| p.index).collect::<Vec<_>>(),
        [7, 9],
        "after 6 comes 7 and 9: the short page ends the list"
    );
    assert_eq!(after_gap[1].status, PaymentStatus::InFlight);
    assert_eq!(after_gap[1].amount_msat, 8_000_000);

    let invoices = node.invoices(page(0, 10, false)).await.unwrap();
    assert_eq!(
        invoices.iter().map(|i| i.index).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 7]
    );
    assert_eq!(
        invoices[0].status,
        InvoiceStatus::Canceled,
        "expired → canceled"
    );
    assert_eq!(invoices[1].status, InvoiceStatus::Settled);
    assert_eq!(invoices[1].amount_msat, 100_000_000);
    assert_eq!(invoices[1].memo.as_deref(), Some("Coffee beans — November"));
    assert_eq!(invoices[1].route_hints, 1);
    assert!(invoices[1].settled.is_some());
    assert!(!invoices[1].keysend);
    assert_eq!(invoices[2].hash, hash_hex(0x44));
    assert_eq!(
        invoices[3].route_hints, 2,
        "BOLT12 invoice_paths are counted"
    );
    assert_eq!(invoices[3].memo.as_deref(), Some("Podcast donation"));
    assert_eq!(invoices[4].status, InvoiceStatus::Open);
    assert_eq!(invoices[4].route_hints, 2);
    assert_eq!(invoices[4].amount_msat, 15_000_000);
    assert_eq!(
        invoices[5].amount_msat, 0,
        "an any-amount invoice has no amount"
    );
    assert_eq!(invoices[5].memo.as_deref(), Some("Any amount"));
    assert!(
        invoices[0].created > 0 && invoices[4].expires > invoices[4].created,
        "creation comes from decode and expires_at from the list"
    );

    let requests = fake.requests();
    let sendpay_bodies: Vec<&str> = requests
        .iter()
        .filter(|r| r.path == "/v1/listsendpays")
        .map(|r| r.body.as_str())
        .collect();
    assert!(
        sendpay_bodies.contains(&r#"{"index":"created","start":3,"limit":3}"#),
        "inclusive start=offset+1, created index only: {sendpay_bodies:?}"
    );
    assert!(
        sendpay_bodies
            .iter()
            .all(|b| !b.contains("reversed") && !b.contains("updated")),
        "never reversed or updated: {sendpay_bodies:?}"
    );
    let decoded = requests.iter().filter(|r| r.path == "/v1/decode").count();
    assert_eq!(
        decoded,
        invoices.len(),
        "each invoice decoded once in memory"
    );
}

/// A circular `sendpay` without an invoice: a completed payment whose destination is our own
/// node is "To yourself" in rows and filters; a pending or failed one keeps no destination and
/// stays "Sent". A payment whose destination is unknown also stays "Sent".
#[tokio::test]
async fn a_circular_payment_without_an_invoice_is_to_yourself() {
    let (_path, db, writer) = history_setup("circular_payment");
    let fake = FakeCln::start(Mode::Normal).await;
    let now = i64::try_from(crate::chain::provider::unix_now()).unwrap() as u64;
    let own = demo_pubkey();
    {
        let mut ledger = fake.ledger();
        ledger.payments.clear();
        ledger.invoices.clear();
        ledger.payments.push(payment_json(
            1,
            "complete",
            0x31,
            0,
            0,
            1_000_000_000,
            50_000,
            now - 3_600,
            &own,
        ));
        ledger.payments.push(payment_json(
            2,
            "pending",
            0x32,
            0,
            0,
            500_000_000,
            10_000,
            now - 1_800,
            &own,
        ));
        ledger.payments.push(payment_json(
            3,
            "failed",
            0x33,
            0,
            0,
            400_000_000,
            5_000,
            now - 1_200,
            &own,
        ));
    }
    let mut state = SyncState::default();
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    let conn = crate::util::locked(&db);
    let query = |filter| store::ListQuery {
        filter,
        cursor: None,
        limit: 10,
        failed: true,
    };
    let all = store::list(&conn, &own, &query(store::Filter::All)).unwrap();
    assert_eq!(all.rows.len(), 3, "{:?}", all.rows);
    let completed = all
        .rows
        .iter()
        .find(|r| r.cursor.ends_with(":p:1"))
        .unwrap();
    assert_eq!(
        (completed.kind, completed.destination.as_deref()),
        ("self", Some(own.as_str())),
        "completed circular payment is to yourself"
    );
    for index in [2, 3] {
        let row = all
            .rows
            .iter()
            .find(|r| r.cursor.ends_with(&format!(":p:{index}")))
            .unwrap();
        assert_eq!(
            (row.kind, row.destination.as_deref()),
            ("sent", None),
            "pending and failed circular payments stay Sent"
        );
    }
    assert_eq!(all.failed_count, 1);

    let sent = store::list(&conn, &own, &query(store::Filter::Sent)).unwrap();
    assert_eq!(
        sent.rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
        ["sent", "sent"],
        "Sent keeps the pending and failed ones only"
    );
    assert_eq!(sent.failed_count, 1);

    let me = store::list(&conn, &own, &query(store::Filter::ToYourself)).unwrap();
    assert_eq!(me.rows.len(), 1);
    assert_eq!(me.rows[0].cursor.rsplit(':').next(), Some("1"));
    assert_eq!(me.failed_count, 0);
}

/// A Core Lightning keysend receipt is the invoice its `keysend` plugin records: the plugin's
/// label marks it keysend, its description gives the sender's text (without the plugin's
/// `keysend: ` prefix, cleaned like any memo), and a bare `keysend` description has none. A
/// user label that only resembles the plugin's form stays an ordinary invoice.
#[tokio::test]
async fn a_core_lightning_keysend_receipt_is_a_keysend_with_the_senders_text() {
    let (_path, db, writer) = history_setup("keysend_receipt");
    let fake = FakeCln::start(Mode::Normal).await;
    let now = i64::try_from(crate::chain::provider::unix_now()).unwrap() as u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments.clear();
        ledger.invoices.clear();
        let invoice = |index: u64, description: &str, label: &str| {
            let mut entry = invoice_json(
                index,
                "paid",
                Some(1_000_000),
                description,
                now - 3_600 + index * 60,
                604_800,
                0x51 + index as u8,
                false,
                0,
            );
            entry["label"] = json!(label);
            entry
        };
        ledger.invoices.push(invoice(
            1,
            "keysend: Coffee for the show",
            &format!("keysend-{}.000000123", now - 3_540),
        ));
        ledger.invoices.push(invoice(
            2,
            "keysend",
            &format!("keysend-{}.000000456", now - 3_480),
        ));
        ledger.invoices.push(invoice(
            3,
            "keysend: \u{202E} hi there ",
            &format!("keysend-{}.000000789", now - 3_420),
        ));
        // Labels that only resemble the plugin's form are ordinary invoices, memo untouched.
        ledger.invoices.push(invoice(
            4,
            "keysend: short fraction",
            &format!("keysend-{}.00000000", now - 3_300),
        ));
        ledger.invoices.push(invoice(
            5,
            "keysend: no fraction",
            &format!("keysend-{}", now - 3_240),
        ));
        ledger
            .invoices
            .push(invoice(6, "keysend: letters", "keysend-abc.000000000"));
    }
    let mut state = SyncState::default();
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    let conn = crate::util::locked(&db);
    let own = demo_pubkey();
    let rows = |filter| {
        store::list(
            &conn,
            &own,
            &store::ListQuery {
                filter,
                cursor: None,
                limit: 20,
                failed: true,
            },
        )
        .unwrap()
    };
    let all = rows(store::Filter::All);
    let by_index = |index: u64| {
        all.rows
            .iter()
            .find(|r| r.cursor.ends_with(&format!(":i:{index}")))
            .unwrap()
    };
    assert_eq!(
        (all.rows.len(), all.failed_count),
        (6, 0),
        "every paid invoice is a received row"
    );
    for row in &all.rows {
        assert_eq!(row.kind, "received");
    }
    assert_eq!(
        (by_index(1).keysend, by_index(1).memo.as_deref()),
        (true, Some("Coffee for the show")),
        "the sender's text, without the plugin's prefix"
    );
    assert_eq!(
        (by_index(2).keysend, by_index(2).memo.as_deref()),
        (true, None),
        "a keysend without text has no memo"
    );
    assert_eq!(
        (by_index(3).keysend, by_index(3).memo.as_deref()),
        (true, Some("hi there")),
        "the sender's text is cleaned like any memo"
    );
    for (index, memo) in [
        (4, "keysend: short fraction"),
        (5, "keysend: no fraction"),
        (6, "keysend: letters"),
    ] {
        assert_eq!(
            (by_index(index).keysend, by_index(index).memo.as_deref()),
            (false, Some(memo)),
            "a user label that only resembles the form stays an ordinary invoice"
        );
    }
    assert!(rows(store::Filter::Sent).rows.is_empty());
    assert_eq!(rows(store::Filter::Received).rows.len(), 6);
    assert!(rows(store::Filter::ToYourself).rows.is_empty());
}

/// A leftover Core Lightning keysend invoice is never listed as waiting to be paid, and a
/// keysend receipt is never counted as an invoice you issued with route hints; an ordinary
/// open invoice is still waiting and its hints still counted.
#[tokio::test]
async fn a_leftover_keysend_invoice_is_never_waiting_and_keysend_hints_are_not_counted() {
    let (_path, db, writer) = history_setup("keysend_leftover");
    let fake = FakeCln::start(Mode::Normal).await;
    let now = i64::try_from(crate::chain::provider::unix_now()).unwrap() as u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments.clear();
        ledger.invoices.clear();
        let mut leftover = invoice_json(
            1,
            "unpaid",
            None,
            "keysend",
            now - 100,
            3_600,
            0x61,
            false,
            1,
        );
        leftover["label"] = json!(format!("keysend-{}.000000001", now - 100));
        ledger.invoices.push(leftover);
        let mut paid = invoice_json(
            2,
            "paid",
            Some(2_000_000),
            "keysend: tip",
            now - 200,
            3_600,
            0x62,
            false,
            2,
        );
        paid["label"] = json!(format!("keysend-{}.000000002", now - 200));
        ledger.invoices.push(paid);
        ledger.invoices.push(invoice_json(
            3,
            "unpaid",
            Some(5_000_000),
            "Podcast donation",
            now - 300,
            3_600,
            0x63,
            false,
            1,
        ));
    }
    let mut state = SyncState::default();
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    let conn = crate::util::locked(&db);
    let own = demo_pubkey();
    let waiting = store::waiting(&conn, &own, i64::try_from(now).unwrap()).unwrap();
    assert_eq!(
        waiting.len(),
        1,
        "only the ordinary invoice waits: {waiting:?}"
    );
    assert_eq!(waiting[0].memo.as_deref(), Some("Podcast donation"));
    let hints = store::invoice_hints(&conn, &own).unwrap();
    assert_eq!(
        (hints.with_hints, hints.unchecked),
        (1, 0),
        "keysend receipts' route hints are not counted"
    );
    let rows = store::list(
        &conn,
        &own,
        &store::ListQuery {
            filter: store::Filter::All,
            cursor: None,
            limit: 10,
            failed: true,
        },
    )
    .unwrap();
    assert_eq!(
        rows.rows.len(),
        1,
        "only the paid receipt is in the list: {:?}",
        rows.rows
    );
    assert_eq!(
        (rows.rows[0].keysend, rows.rows[0].memo.as_deref()),
        (true, Some("tip"))
    );
}

/// A raw sendonion entry without an exact amount or fee is skipped (never zero), the page
/// still reads past it and reports the raw page size and highest index; an unknown future
/// status stays conservative (in flight / open).
#[tokio::test]
async fn a_missing_exact_amount_is_skipped_and_unknown_statuses_stay_unfinished() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    {
        let mut ledger = fake.ledger();
        let mut raw = payment_json(
            31,
            "pending",
            0x61,
            0,
            0,
            5_000_000,
            10,
            1_700_000_000,
            &format!("02{}", "12".repeat(32)),
        );
        raw.as_object_mut().unwrap().remove("amount_msat");
        ledger.payments.push(raw);
    }
    let sent = node.payments_page(page(30, 5, false)).await.unwrap();
    assert!(sent.rows.is_empty(), "no zero amount is stored");
    assert_eq!((sent.raw_count, sent.seen), (1, 31));
    assert!(
        sent.raw_count as usize > sent.rows.len(),
        "the page shows a skipped entry"
    );

    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    {
        let mut ledger = fake.ledger();
        ledger.payments.push(payment_json(
            31,
            "future-status",
            0x61,
            0,
            0,
            5_000_000,
            10,
            1_700_000_000,
            &format!("02{}", "12".repeat(32)),
        ));
        let mut inv = invoice_json(
            31,
            "future-status",
            Some(1_000),
            "future",
            1_700_000_000,
            60,
            0x62,
            false,
            0,
        );
        inv["bolt11"] = json!("lnbc1fake62t1700000000e60h0");
        ledger.invoices.push(inv);
    }
    let payments = node.payments(page(30, 5, false)).await.unwrap();
    assert_eq!(payments[0].status, PaymentStatus::InFlight);
    let invoices = node.invoices(page(30, 5, false)).await.unwrap();
    assert_eq!(invoices[0].status, InvoiceStatus::Open);
}

/// A raw sendonion entry in the middle and at the end of pages is skipped, never zero, reading
/// continues past it, the raw page size still proves a full page, and the sync cursor advances
/// over skipped entries to the highest raw index (so the history is not stuck there).
#[tokio::test]
async fn a_raw_sendonion_entry_is_skipped_and_later_payments_are_read() {
    let fake = FakeCln::start(Mode::Normal).await;
    let t = 1_700_000_000u64;
    let dest = format!("02{}", "33".repeat(32));
    {
        let mut ledger = fake.ledger();
        let mut no_amount = payment_json(2, "pending", 0x62, 0, 0, 5_000_000, 10, t + 1, &dest);
        no_amount.as_object_mut().unwrap().remove("amount_msat");
        let mut no_fee = payment_json(3, "pending", 0x64, 0, 0, 7_000_000, 10, t + 2, &dest);
        no_fee.as_object_mut().unwrap().remove("amount_sent_msat");
        let mut last_missing = payment_json(6, "pending", 0x66, 0, 0, 9_000_000, 10, t + 5, &dest);
        last_missing.as_object_mut().unwrap().remove("amount_msat");
        ledger.payments = vec![
            payment_json(1, "complete", 0x61, 0, 0, 1_000, 10, t, &dest),
            no_amount,
            payment_json(4, "complete", 0x63, 0, 0, 3_000, 30, t + 3, &dest),
            payment_json(5, "complete", 0x65, 0, 0, 5_000, 50, t + 4, &dest),
            no_fee,
            last_missing,
        ];
    }
    let node = cln(&fake, None);
    // First full raw page [1,2]: one kept row, raw_count 2 (so it is a full page), seen 2.
    let first = node.payments_page(page(0, 2, false)).await.unwrap();
    assert_eq!(first.rows.iter().map(|p| p.index).collect::<Vec<_>>(), [1]);
    assert_eq!((first.raw_count, first.seen), (2, 2));
    // Middle page [3,4]: [4] kept, raw_count 2, seen 4.
    let second = node.payments_page(page(2, 2, false)).await.unwrap();
    assert_eq!(second.rows.iter().map(|p| p.index).collect::<Vec<_>>(), [4]);
    assert_eq!((second.raw_count, second.seen), (2, 4));
    // Last full raw page [5,6]: [5] kept, raw 2, seen 6; the page after is empty.
    let third = node.payments_page(page(4, 2, false)).await.unwrap();
    assert_eq!(third.rows.iter().map(|p| p.index).collect::<Vec<_>>(), [5]);
    assert_eq!((third.raw_count, third.seen), (2, 6));
    let empty = node.payments_page(page(6, 2, false)).await.unwrap();
    assert_eq!((empty.rows.len(), empty.raw_count, empty.seen), (0, 0, 0));

    let (_path, db, writer) = history_setup("sendonion_skip");
    let mut state = SyncState::small(2, 1_000);
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    assert_eq!(
        store::cln_payments_seen(&db.lock().unwrap(), &demo_pubkey()).unwrap(),
        6,
        "the cursor advanced over the skipped entries"
    );
    let heads: Vec<String> = db
        .lock()
        .unwrap()
        .prepare("SELECT payment_hash FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(heads, [hash_hex(0x61), hash_hex(0x63), hash_hex(0x65)]);
    let summary = synced.summary.unwrap();
    assert_eq!(summary.payments, 3);
    assert!(
        summary.payments_inexact,
        "the skipped entries are explained by the stored summary"
    );
}

/// The skipped-amount note is saved with the history: the page's meta key survives an app
/// restart (when the skipped entry is never read again) and a node change clears it with the
/// purged history. Regression test for the persisted `HistorySummary.payments_inexact`.
#[tokio::test]
async fn the_inexact_payments_note_survives_a_restart_and_clears_on_node_change() {
    let fake = FakeCln::start(Mode::Normal).await;
    let t = 1_700_000_000u64;
    let dest = format!("02{}", "33".repeat(32));
    {
        let mut ledger = fake.ledger();
        let mut no_amount = payment_json(2, "pending", 0x62, 0, 0, 5_000_000, 10, t + 1, &dest);
        no_amount.as_object_mut().unwrap().remove("amount_msat");
        ledger.payments = vec![
            payment_json(1, "complete", 0x61, 0, 0, 1_000, 10, t, &dest),
            no_amount,
            payment_json(3, "complete", 0x63, 0, 0, 3_000, 30, t + 3, &dest),
        ];
    }
    let (_path, _db, writer) = history_setup("inexact_restart");
    let mut state = SyncState::small(500, 1_000);
    let first = cln(&fake, None);
    let synced = history::sync(&first, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(synced.summary.unwrap().payments_inexact);
    let second = cln(&fake, None); // app restart
    let mut state = SyncState::small(500, 1_000);
    let synced = history::sync(&second, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(
        synced.summary.unwrap().payments_inexact,
        "the note survives a restart although the skipped entry is never read again"
    );

    // A node change behind the same address purges the history and its note; the new node's
    // ledger has no skipped entry, so the summary no longer reports one.
    {
        let mut ledger = fake.ledger();
        ledger.payments.retain(|p| p["created_index"] != json!(2));
    }
    let other = format!("02{}", "44".repeat(32));
    let mut state = SyncState::small(500, 1_000);
    let synced = history::sync(&second, Allowed::all(), &writer, &other, &mut state)
        .await
        .unwrap();
    let summary = synced.summary.unwrap();
    assert_eq!(summary.payments, 2);
    assert!(
        !summary.payments_inexact,
        "a node change clears the note with the purged history"
    );
}

/// A full reread page carrying entries created after the newer pass must not compact the fresh
/// MPP group on only some of its parts; it stays open until the next short newer page reads
/// the rest, and then its amount and fee are the full sums.
#[tokio::test]
async fn a_full_reread_page_does_not_compact_a_fresh_mpp_group() {
    struct StepPayments {
        parts: Mutex<Vec<Payment>>,
        added: Mutex<bool>,
    }
    impl LightningNode for StepPayments {
        fn history_mode(&self) -> HistoryMode {
            HistoryMode {
                backwards: false,
                absence_is_canceled: false,
                absence_marks_deleted: true,
                grouped_payments: true,
                invoice_page_max: history::CLN_INVOICE_PAGE_MAX,
            }
        }
        async fn info(&self) -> Result<NodeInfo, NodeError> {
            Err(NodeError::Unreachable("unused in this test".into()))
        }
        async fn channels(&self) -> Result<Vec<Channel>, NodeError> {
            Err(NodeError::Unreachable("unused in this test".into()))
        }
        async fn pending_channels(&self) -> Result<PendingChannels, NodeError> {
            Err(NodeError::Unreachable("unused in this test".into()))
        }
        async fn closed_channels(&self) -> Result<Vec<ClosedChannel>, NodeError> {
            Err(NodeError::Unreachable("unused in this test".into()))
        }
        async fn balance(&self) -> Result<ChannelBalance, NodeError> {
            Err(NodeError::Unreachable("unused in this test".into()))
        }
        async fn payments(&self, page: PageRequest) -> Result<Vec<Payment>, NodeError> {
            let mut parts = self.parts.lock().unwrap();
            let mut added = self.added.lock().unwrap();
            if page.offset == 100 && !*added {
                // Entries 101-130 appear right after the newer pass's short page at 100: all
                // created before part 101 completes (xpay).
                *added = true;
                let t = 1_790_000_000i64;
                let hash = hash_hex(0xAB);
                for i in 101..=130u64 {
                    let created = t + i as i64;
                    let settled = if i == 101 {
                        Some(t + 131)
                    } else {
                        Some(t + 131 + i as i64 - 101)
                    };
                    parts.push(Payment {
                        index: i,
                        hash: hash.clone(),
                        amount_msat: 1_000,
                        fee_msat: 1,
                        status: PaymentStatus::Succeeded,
                        created,
                        settled,
                        destination: None,
                        groupid: Some(7),
                    });
                }
                return Ok(Vec::new());
            }
            let mut sorted = parts.clone();
            sorted.sort_by_key(|p| p.index);
            Ok(sorted
                .into_iter()
                .filter(|p| p.index > page.offset)
                .take(page.max as usize)
                .collect())
        }
        async fn invoices(&self, _page: PageRequest) -> Result<Vec<Invoice>, NodeError> {
            Ok(Vec::new())
        }
    }

    let t = 1_790_000_000i64;
    let mut initial = Vec::new();
    for i in 1..=100u64 {
        let (status, settled) = if i == 100 {
            (PaymentStatus::InFlight, None)
        } else {
            (PaymentStatus::Succeeded, Some(t + i as i64))
        };
        initial.push(Payment {
            index: i,
            hash: format!("{:064x}", 10_000 + i),
            amount_msat: 1_000,
            fee_msat: 1,
            status,
            created: t + i as i64,
            settled,
            destination: None,
            groupid: Some(if i == 100 { 1 } else { 0 }),
        });
    }
    let node = StepPayments {
        parts: Mutex::new(initial),
        added: Mutex::new(false),
    };
    let (_path, db, writer) = history_setup("reread_full_mpp");
    let mut state = SyncState::small(25, 1_000);
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    let hash = hash_hex(0xAB);
    let mpp = |db: &Arc<Mutex<Connection>>| -> (String, i64, i64, i64, i64) {
        db.lock()
            .unwrap()
            .query_row(
                "SELECT status, amount_msat, fee_msat, compacted, \
                   (SELECT COUNT(*) FROM ln_payment_parts x WHERE x.node_pubkey = p.node_pubkey \
                      AND x.payment_hash = p.payment_hash AND x.groupid = p.groupid) \
                 FROM ln_payments p WHERE p.payment_hash = ?1",
                [&hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap()
    };
    assert_eq!(
        mpp(&db),
        ("succeeded".into(), 1_000, 1, 0, 1),
        "a full reread page kept the fresh MPP group open on the one part read so far"
    );
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(
        mpp(&db),
        ("succeeded".into(), 30_000, 30, 1, 0),
        "the next newer pages read the remaining 29 parts and compacted the full sums"
    );
}

/// Invoices already stored with a creation time are not decoded again: a new client task seeds
/// its metadata from history.db at its first sync, so rereading an open invoice costs no decode
/// request; a genuinely new invoice is decoded once, then remembered too.
#[tokio::test]
async fn stored_invoice_metadata_avoids_decoding_known_invoices_on_reread() {
    let fake = FakeCln::start(Mode::Normal).await;
    let (_path, _db, writer) = history_setup("decode_known");
    let mut state = SyncState::small(10, 1_000);
    let node = cln(&fake, None);
    history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    let decodes = || {
        fake.requests()
            .iter()
            .filter(|r| r.path == "/v1/decode")
            .count()
    };
    assert_eq!(decodes(), 6, "demo invoices decoded once");

    // A fresh Cln (new task, empty memory) seeds metadata from the stored rows: the reread of
    // the open invoices decodes none of them.
    let fresh = cln(&fake, None);
    let mut state = SyncState::small(10, 1_000);
    let synced = history::sync(&fresh, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(decodes(), 6, "stored invoices are not decoded again");

    // One new invoice: decoded once, then known.
    {
        let mut ledger = fake.ledger();
        ledger.invoices.push(invoice_json(
            8,
            "paid",
            Some(50_000),
            "New coffee",
            1_790_000_000,
            86_400,
            0x48,
            false,
            0,
        ));
    }
    let synced = history::sync(&fresh, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(decodes(), 7, "only the new invoice decoded");
    let fresh_again = cln(&fake, None);
    let mut state = SyncState::small(10, 1_000);
    history::sync(
        &fresh_again,
        Allowed::all(),
        &writer,
        &demo_pubkey(),
        &mut state,
    )
    .await
    .unwrap();
    assert_eq!(decodes(), 7, "no decode on the next round");
}

/// A full invoice cache drops its lowest created index first, matching the store's eviction of
/// the oldest invoices: past a small cap, a new open invoice is decoded once and every reread
/// of the stored open invoices (same task or a fresh task seeded from history.db) decodes none.
#[tokio::test]
async fn a_full_invoice_cache_keeps_new_open_invoices_remembered() {
    let fake = FakeCln::start(Mode::Normal).await;
    let t = 1_790_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.invoices = (1..=3)
            .map(|i| {
                invoice_json(
                    i,
                    "unpaid",
                    Some(1_000 * i),
                    &format!("Open {i}"),
                    t + i,
                    86_400,
                    0x40 + i as u8,
                    false,
                    0,
                )
            })
            .collect();
    }
    let (_path, db, writer) = history_setup("invoice_cache_cap");
    let decodes = || {
        fake.requests()
            .iter()
            .filter(|r| r.path == "/v1/decode")
            .count()
    };
    // Cache cap 2, store row cap 2: index 1 goes from both, the newest invoices stay remembered.
    let node = cln(&fake, None).with_invoice_cache_cap(2);
    let mut state = SyncState::small(10, 2);
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(
        decodes(),
        3,
        "all three invoices decoded once on first catch-up"
    );
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(
        decodes(),
        5,
        "the numbering check decoded the evicted oldest invoice on its one-entry page and its larger page; the stored open invoices (2, 3) are still remembered"
    );

    // A new open invoice past the cap is decoded once and stays remembered on the next reread.
    {
        let mut ledger = fake.ledger();
        ledger.invoices.push(invoice_json(
            4,
            "unpaid",
            Some(20_000),
            "Open 4",
            t + 4,
            86_400,
            0x44,
            false,
            0,
        ));
    }
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(decodes(), 6, "only the new invoice decoded");
    assert_eq!(
        pcount(&db, "ln_invoices"),
        2,
        "the store kept the newest two"
    );
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    assert_eq!(
        decodes(),
        6,
        "the new open invoice is remembered on the next reread"
    );

    // A fresh task seeds from history.db and still decodes none of the stored open invoices.
    let fresh = cln(&fake, None).with_invoice_cache_cap(2);
    let mut state = SyncState::small(10, 2);
    history::sync(&fresh, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert_eq!(
        decodes(),
        9,
        "a new task decodes only invoices not stored yet (the numbering check decodes the evicted oldest entries)"
    );
}

fn history_setup(tag: &str) -> (TempPath, Arc<Mutex<Connection>>, HistoryDb) {
    let path = TempPath::db(&format!("cln_history_{tag}"));
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    let db = Arc::new(Mutex::new(conn));
    let hub = Arc::new(Hub::new());
    let generation = hub.reset(State::Connecting);
    let writer = HistoryDb::new(Arc::clone(&db), Arc::clone(&hub), generation);
    (path, db, writer)
}

fn demo_pubkey() -> String {
    format!("02{}", "12".repeat(32))
}

async fn sync_cln(fake: &FakeCln, writer: &HistoryDb, state: &mut SyncState) -> history::Synced {
    let node = cln(fake, None);
    history::sync(&node, Allowed::all(), writer, &demo_pubkey(), state)
        .await
        .unwrap()
}

fn pstate(db: &Arc<Mutex<Connection>>, idx: u64) -> (String, i64, i64, Option<i64>) {
    db.lock()
        .unwrap()
        .query_row(
            "SELECT status, amount_msat, fee_msat, sealed_upto FROM ln_payments WHERE idx = ?1",
            [idx],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

fn pcount(db: &Arc<Mutex<Connection>>, table: &str) -> i64 {
    db.lock()
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn inv_status(db: &Arc<Mutex<Connection>>, idx: u64) -> String {
    db.lock()
        .unwrap()
        .query_row(
            "SELECT status FROM ln_invoices WHERE idx = ?1",
            [idx],
            |r| r.get(0),
        )
        .unwrap()
}

/// A CLN payment split into MPP parts or retried after a failed attempt is one head with the
/// complete status, summed amount and fee; a re-seen pending part is re-read until it resolves,
/// then the succeeded group compacts and later re-seen indexes change nothing.
#[tokio::test]
async fn a_split_and_retried_group_is_one_payment_and_resolves_its_pending_part() {
    let fake = FakeCln::start(Mode::Normal).await;
    let (path, db, writer) = history_setup("split_retry");
    let mut state = SyncState::small(2, 1_000);
    // The demo ledger: two MPP parts of one group at indexes 3 and 6 (separated by other
    // entries), a failed attempt at 4 followed by its success at 7, and a pending group at 9.
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    let hash33 = hash_hex(0x33);
    let (idx33, status33, amount33, fee33, compacted33): (u64, String, i64, i64, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT idx, status, amount_msat, fee_msat, compacted FROM ln_payments \
             WHERE payment_hash = ?1 AND groupid = '119'",
            [&hash33],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (idx33, status33.as_str(), amount33, fee33, compacted33),
        (3, "succeeded", 120_500_000, 15_400, 1),
        "one head: both parts summed, folded and compacted"
    );
    assert_eq!(
        pcount(&db, "ln_payments"),
        5,
        "5 payment groups, not 7 part rows"
    );
    assert_eq!(
        pcount(&db, "ln_payment_parts"),
        1,
        "only the pending group keeps a part"
    );
    let hash44 = hash_hex(0x44);
    let (status44, amount44, fee44): (String, i64, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT status, amount_msat, fee_msat FROM ln_payments \
             WHERE payment_hash = ?1 AND groupid = '0'",
            [&hash44],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (status44.as_str(), amount44, fee44),
        ("succeeded", 30_000_000, 12_000),
        "the failed attempt adds no amount or fee"
    );

    // Compaction is idempotent: re-serving the compacted group's parts on a reread page keeps
    // totals, status, row count and cursor unchanged.
    let seen_before = store::cln_payments_seen(&db.lock().unwrap(), &demo_pubkey()).unwrap();
    let reopened = cln(&fake, None);
    let stale = reopened.payments(page(2, 2, false)).await.unwrap();
    let mut conn = db.lock().unwrap();
    let stale_seen = stale.iter().map(|p| p.index).max().unwrap_or(0);
    let progress = store::store_cln_payments(
        &mut conn,
        &demo_pubkey(),
        &stale,
        stale.len() as u32,
        stale_seen,
        store::Mark::Reread,
        1_000,
        true,
    )
    .unwrap();
    drop(conn);
    assert_eq!(
        progress.seen, seen_before,
        "the cursor never moves backwards"
    );
    let totals: (i64, i64, String, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT amount_msat, fee_msat, status, compacted FROM ln_payments \
             WHERE payment_hash = ?1 AND groupid = '119'",
            [&hash33],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        totals,
        (120_500_000, 15_400, "succeeded".into(), 1),
        "re-seeing compacted indexes changes nothing"
    );
    assert_eq!(pcount(&db, "ln_payments"), 5);
    drop(path);
}

/// The pending part of a succeeded group keeps it uncompacted; every reread visits the part
/// until it becomes complete, then the group compacts with the new totals.
#[tokio::test]
async fn a_succeeded_group_with_a_pending_part_is_not_compacted_until_it_resolves() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            payment_json(
                1,
                "complete",
                0x51,
                0,
                0,
                10_000_000,
                100,
                now,
                &format!("02{}", "33".repeat(32)),
            ),
            payment_json(
                2,
                "pending",
                0x51,
                0,
                1,
                5_000_000,
                50,
                now + 1,
                &format!("02{}", "33".repeat(32)),
            ),
        ];
    }
    let (_path, db, writer) = history_setup("pending_until_resolved");
    let mut state = SyncState::small(5, 1_000);
    sync_cln(&fake, &writer, &mut state).await;
    let (status, amount, fee, compacted): (String, i64, i64, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT status, amount_msat, fee_msat, compacted FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), amount, fee, compacted),
        ("succeeded", 10_000_000, 100, 0),
        "final status is shown, but the pending part keeps the group open"
    );
    assert_eq!(pcount(&db, "ln_payment_parts"), 2);

    // Next round with nothing new: the newer page is empty (a short page), then the reread
    // visits the pending part from the group's first index.
    let before = fake.requests().len();
    sync_cln(&fake, &writer, &mut state).await;
    let reread = fake.requests()[before..]
        .iter()
        .filter(|r| r.path == "/v1/listsendpays")
        .map(|r| r.body.clone())
        .collect::<Vec<_>>();
    assert!(
        reread.iter().any(|b| b.contains(r#""start":1"#)),
        "the reread visited the group's pending part: {reread:?}"
    );
    assert_eq!(pcount(&db, "ln_payment_parts"), 2, "still visiting it");

    // Resolve the pending part to complete.
    {
        let mut ledger = fake.ledger();
        let pending = ledger
            .payments
            .iter_mut()
            .find(|p| p["created_index"] == 2)
            .unwrap();
        pending["status"] = json!("complete");
        pending["completed_at"] = json!(now + 5);
    }
    sync_cln(&fake, &writer, &mut state).await;
    let (status, amount, fee, compacted, settled): (String, i64, i64, i64, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT status, amount_msat, fee_msat, compacted, settled FROM ln_payments WHERE idx = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), amount, fee, compacted, settled),
        ("succeeded", 15_000_000, 150, 1, 1_790_000_004),
        "both complete parts summed, earliest completion kept, parts deleted"
    );
    assert_eq!(pcount(&db, "ln_payment_parts"), 0);
}

/// An all-failed group seals with `sealed_upto`; its folded indexes stay ignored even when a
/// reread page serves them again, and a retry part above the watermark reopens it, then a
/// later seal moves the watermark on without double counting.
#[tokio::test]
async fn a_failed_group_seals_and_a_retry_after_the_seal_moves_the_watermark() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let dest = format!("02{}", "55".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            // An unrelated open group at index 1 makes the reread pass cover indexes 1..5.
            payment_json(1, "pending", 0x72, 0, 0, 1_000, 0, now, &dest),
            payment_json(2, "failed", 0x71, 0, 0, 10_000_000, 0, now + 1, &dest),
            payment_json(3, "failed", 0x71, 0, 1, 20_000_000, 0, now + 2, &dest),
        ];
    }
    let (_path, db, writer) = history_setup("failed_seal_retry");
    let mut state = SyncState::small(5, 1_000);
    sync_cln(&fake, &writer, &mut state).await;
    assert_eq!(
        pstate(&db, 2),
        ("failed".into(), 0, 0, Some(3)),
        "all-failed group sealed at the cursor with no amount or fee"
    );
    assert_eq!(pcount(&db, "ln_payments"), 2);
    let hash71 = hash_hex(0x71);
    let parts71 = |db: &Arc<Mutex<Connection>>| -> i64 {
        db.lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM ln_payment_parts WHERE payment_hash = ?1",
                [&hash71],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(parts71(&db), 0);
    assert_eq!(
        store::cln_payments_seen(&db.lock().unwrap(), &demo_pubkey()).unwrap(),
        3
    );

    // A retry part above sealed_upto (3) reopens the failed group as in flight, keeping its
    // old earliest created time and watermark; on the reread page its old folded indexes 2 and
    // 3 are served again and stay ignored.
    {
        let mut ledger = fake.ledger();
        ledger.payments.push(payment_json(
            5,
            "pending",
            0x71,
            0,
            2,
            30_000_000,
            200,
            now + 10,
            &dest,
        ));
    }
    sync_cln(&fake, &writer, &mut state).await;
    let (status, compacted, sealed, created): (String, i64, Option<i64>, i64) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT status, compacted, sealed_upto, created FROM ln_payments WHERE idx = 2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), compacted, sealed, created),
        ("in_flight", 0, Some(3), now as i64 + 1),
        "reopened, old watermark kept until the next seal, earliest created kept"
    );
    assert_eq!(
        parts71(&db),
        1,
        "only the retry part is stored; next_unfinished visits it"
    );

    // Resolve the retry part: the group becomes succeeded and compacts with the retry's fee.
    {
        let mut ledger = fake.ledger();
        let retry = ledger
            .payments
            .iter_mut()
            .find(|p| p["created_index"] == 5)
            .unwrap();
        retry["status"] = json!("complete");
        retry["completed_at"] = json!(now + 14);
    }
    sync_cln(&fake, &writer, &mut state).await;
    let (status, amount, fee, compacted, sealed): (String, i64, i64, i64, Option<i64>) = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT status, amount_msat, fee_msat, compacted, sealed_upto \
             FROM ln_payments WHERE idx = 2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (status.as_str(), amount, fee, compacted, sealed),
        ("succeeded", 30_000_000, 200, 1, None),
        "only the retry's complete part counted, no double counting"
    );
    assert_eq!(parts71(&db), 0);
}

/// Two payments with the same small `groupid` (legacy sendpay uses 0) but different hashes stay
/// two separate heads and never merge; many failed attempts keep at most one failed part.
#[tokio::test]
async fn the_same_groupid_with_different_hashes_never_merges_and_failed_attempts_collapse() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let dest = format!("02{}", "77".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            payment_json(1, "complete", 0x81, 0, 0, 10_000_000, 100, now, &dest),
            payment_json(2, "complete", 0x82, 0, 0, 20_000_000, 200, now + 1, &dest),
            payment_json(3, "failed", 0x83, 9, 0, 1_000, 0, now + 2, &dest),
            payment_json(4, "failed", 0x83, 9, 1, 2_000, 0, now + 3, &dest),
            payment_json(5, "failed", 0x83, 9, 2, 3_000, 0, now + 4, &dest),
            payment_json(6, "complete", 0x83, 9, 3, 3_000_000, 300, now + 5, &dest),
        ];
    }
    let (_path, db, writer) = history_setup("same_groupid");
    let mut state = SyncState::small(2, 1_000);
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    assert_eq!(pcount(&db, "ln_payments"), 3, "three hashes, three heads");
    let heads: Vec<(u64, String, String, i64, i64, i64)> = db
        .lock()
        .unwrap()
        .prepare(
            "SELECT idx, payment_hash, status, amount_msat, fee_msat, compacted \
             FROM ln_payments ORDER BY idx",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        heads,
        [
            (1, hash_hex(0x81), "succeeded".into(), 10_000_000, 100, 1),
            (2, hash_hex(0x82), "succeeded".into(), 20_000_000, 200, 1),
            (3, hash_hex(0x83), "succeeded".into(), 3_000_000, 300, 1),
        ]
    );
    assert_eq!(pcount(&db, "ln_payment_parts"), 0);
}

/// An open invoice a checked CLN reread proves absent becomes `deleted_unknown` (never
/// canceled), leaves `waiting` and `next_unfinished`, while an expired invoice maps to canceled
/// and a settled invoice deleted from the node stays settled; an any-amount invoice stores 0.
#[tokio::test]
async fn deleted_invoices_become_deleted_unknown_and_leave_the_reread_set() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let day = 86_400u64;
    {
        let mut ledger = fake.ledger();
        ledger.invoices = vec![
            invoice_json(
                1,
                "unpaid",
                Some(5_000_000),
                "unpaid deleted",
                now,
                3600,
                0x91,
                false,
                0,
            ),
            invoice_json(
                2,
                "unpaid",
                Some(6_000_000),
                "paid then deleted",
                now,
                3600,
                0x92,
                false,
                0,
            ),
            invoice_json(
                3,
                "paid",
                Some(7_000_000),
                "settled stays",
                now - day,
                day,
                0x93,
                false,
                0,
            ),
            invoice_json(
                4,
                "expired",
                Some(8_000_000),
                "expired canceled",
                now - day,
                60,
                0x94,
                false,
                0,
            ),
            invoice_json(
                5,
                "unpaid",
                None,
                "any amount",
                now,
                10 * day,
                0x95,
                false,
                0,
            ),
        ];
    }
    let (_path, db, writer) = history_setup("deleted_invoices");
    let mut state = SyncState::small(10, 1_000);
    let mut synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    assert_eq!(inv_status(&db, 1), "open");
    assert_eq!(inv_status(&db, 5), "open");

    // The node deletes 1 (unpaid), 2 (unpaid then paid before we saw it) and 3 (settled), and
    // settles 5 (any amount) to 500 msat.
    {
        let mut ledger = fake.ledger();
        ledger.invoices.retain(|i| {
            i["created_index"] != 1 && i["created_index"] != 2 && i["created_index"] != 3
        });
        let five = ledger
            .invoices
            .iter_mut()
            .find(|i| i["created_index"] == 5)
            .unwrap();
        five["status"] = json!("paid");
        five["amount_received_msat"] = json!(500);
        five["paid_at"] = json!(now + 50);
    }
    synced = sync_cln(&fake, &writer, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer, &mut state).await;
    }
    assert_eq!(
        inv_status(&db, 1),
        "deleted_unknown",
        "absence is never proof of cancellation"
    );
    assert_eq!(inv_status(&db, 2), "deleted_unknown");
    assert_eq!(inv_status(&db, 3), "settled", "settled history stays");
    assert_eq!(inv_status(&db, 4), "canceled", "expired maps to canceled");
    assert_eq!(inv_status(&db, 5), "settled");
    let amount5: i64 = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT amount_msat FROM ln_invoices WHERE idx = 5",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        amount5, 500,
        "paid amount_received replaces the any-amount 0"
    );

    // waiting excludes deleted_unknown at once; next_unfinished no longer visits 1 or 2.
    let waiting = store::waiting(
        &db.lock().unwrap(),
        &demo_pubkey(),
        i64::try_from(now).unwrap(),
    )
    .unwrap();
    assert!(
        waiting.is_empty(),
        "deleted and expired invoices are not waiting; any-amount was settled"
    );
    assert_eq!(
        store::next_unfinished(&db.lock().unwrap(), &demo_pubkey(), Kind::Invoices, 0).unwrap(),
        None
    );
    let before = fake.requests().len();
    sync_cln(&fake, &writer, &mut state).await;
    let rereads: Vec<String> = fake.requests()[before..]
        .iter()
        .filter(|r| r.path == "/v1/listinvoices")
        .map(|r| r.body.clone())
        .collect();
    assert!(
        !rereads
            .iter()
            .any(|b| b == r#"{"index":"created","start":1,"limit":10}"#),
        "no reread from the deleted open invoice: {rereads:?}"
    );
}

/// At the head cap, an old in-flight head keeps its reread page while an evicted group's
/// indexes the node still serves on that page are ignored: they are at or below the cursor
/// with no stored head, so nothing is resurrected, the cursor never moves backwards and
/// nothing else is evicted. A forward catch-up at the cap ends with the newest groups.
#[tokio::test]
async fn reread_cannot_resurrect_an_evicted_group_and_forward_catch_up_keeps_newest() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let dest = format!("02{}", "66".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![
            payment_json(1, "pending", 0x61, 0, 0, 5_000_000, 0, now + 10, &dest),
            payment_json(2, "complete", 0x62, 0, 0, 10_000_000, 100, now + 1, &dest),
            payment_json(3, "complete", 0x63, 0, 0, 20_000_000, 200, now + 20, &dest),
        ];
    }
    let (_path, db, writer) = history_setup("evict_resurrect");
    let mut state = SyncState::small(2, 2);
    sync_cln(&fake, &writer, &mut state).await;
    assert_eq!(
        store::cln_payments_seen(&db.lock().unwrap(), &demo_pubkey()).unwrap(),
        3
    );
    let heads = |db: &Arc<Mutex<Connection>>| -> Vec<(u64, String)> {
        db.lock()
            .unwrap()
            .prepare("SELECT idx, status FROM ln_payments ORDER BY idx")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        heads(&db),
        [(1, "in_flight".into()), (3, "succeeded".into())],
        "old succeeded group 2 was evicted; open group 1 and newer group 3 stayed"
    );

    // The node still serves group 2's index 2; the reread of in-flight head 1 covers it.
    let before = fake.requests().len();
    sync_cln(&fake, &writer, &mut state).await;
    let reread_bodies: Vec<String> = fake.requests()[before..]
        .iter()
        .filter(|r| r.path == "/v1/listsendpays")
        .map(|r| r.body.clone())
        .collect();
    assert!(
        reread_bodies
            .iter()
            .any(|b| b == r#"{"index":"created","start":1,"limit":2}"#),
        "a reread page served index 2 again: {reread_bodies:?}"
    );
    assert_eq!(
        heads(&db),
        [(1, "in_flight".into()), (3, "succeeded".into())],
        "the evicted group is not stored again, and group 3 is not evicted"
    );
    assert_eq!(
        store::cln_payments_seen(&db.lock().unwrap(), &demo_pubkey()).unwrap(),
        3,
        "the cursor never moved backwards (the page's highest index was 2)"
    );
    assert_eq!(pcount(&db, "ln_payment_parts"), 1);

    // Forward catch-up at the cap: 6 entries with a cap of 4 keeps the newest four (3..6),
    // not the oldest prefix.
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        ledger.payments = (1..=6)
            .map(|i| {
                payment_json(
                    i,
                    "complete",
                    0x60 + i as u8,
                    0,
                    0,
                    1_000 * i,
                    10,
                    now + i,
                    &dest,
                )
            })
            .collect();
    }
    let (_path, db2, writer2) = history_setup("forward_cap");
    let mut state = SyncState::small(2, 4);
    let mut synced = sync_cln(&fake, &writer2, &mut state).await;
    while synced.more {
        synced = sync_cln(&fake, &writer2, &mut state).await;
    }
    let kept: Vec<u64> = db2
        .lock()
        .unwrap()
        .prepare("SELECT idx FROM ln_payments ORDER BY idx")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(kept, [3, 4, 5, 6], "the newest four, not the oldest prefix");
    assert!(
        store::summary(&db2.lock().unwrap(), &demo_pubkey())
            .unwrap()
            .capped
    );
    assert_eq!(
        store::cln_payments_seen(&db2.lock().unwrap(), &demo_pubkey()).unwrap(),
        6
    );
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

/// Put `count` paid invoices (and no payments) in the fake's ledger, so the invoice list
/// dominates the first sync.
fn ledger_invoices(fake: &FakeCln, count: u64) {
    fake.ledger().invoices = (1..=count)
        .map(|i| {
            invoice_json(
                i,
                "paid",
                Some(1_000 * i),
                "Order",
                1_790_000_000 + i,
                3_600,
                (i % 250) as u8,
                false,
                1,
            )
        })
        .collect();
    fake.ledger().payments.clear();
}

/// How many requests to `path` the fake has logged.
fn path_requests(fake: &FakeCln, path: &str) -> usize {
    fake.requests().iter().filter(|r| r.path == path).count()
}

/// How many invoice rows the encrypted history holds.
fn stored_invoices(db: &Arc<Mutex<Connection>>) -> i64 {
    db.lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM ln_invoices", [], |r| r.get(0))
        .unwrap()
}

/// Spawn a poll task over the real Core Lightning client and `fake`, with a chosen
/// per-request timeout and retry backoff.
fn poll_fake(
    fake: &FakeCln,
    db: &Arc<Mutex<Connection>>,
    hub: &Arc<Hub>,
    request_timeout: std::time::Duration,
    backoff: std::time::Duration,
) -> tokio::task::JoinHandle<()> {
    let (node, allowed) = Cln::new(&config(fake, None), &fake.proxy()).unwrap();
    let node = node.with_request_timeout(request_timeout);
    let generation = hub.reset(State::Connecting);
    let timing = Timing {
        refresh: std::time::Duration::from_millis(30),
        backoff_min: backoff,
        backoff_max: backoff,
        refused_retry: std::time::Duration::from_millis(50),
        catch_up: std::time::Duration::from_millis(5),
    };
    tokio::spawn(
        Poll {
            node,
            allowed,
            hub: Arc::clone(hub),
            generation,
            timing,
            db: HistoryDb::new(Arc::clone(db), Arc::clone(hub), generation),
            fresh: false,
        }
        .run(),
    )
}

/// The node, its channels and its balance show while the first invoice decode is still
/// unanswered, before the first history summary exists.
#[tokio::test]
async fn channels_and_balance_are_visible_before_the_first_invoice_is_decoded() {
    let fake = FakeCln::start(Mode::Normal).await;
    ledger_invoices(&fake, 100);
    fake.hold_decode(1);
    let (_path, db) = test_db("visible_before_decode");
    let hub = Arc::new(Hub::new());
    let task = poll_fake(
        &fake,
        &db,
        &hub,
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(30),
    );
    let mut seen = None;
    let started = tokio::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(2) {
        let v = hub.view();
        if path_requests(&fake, "/v1/decode") >= 1 && v.channels.is_some() && v.balance.is_some() {
            seen = Some((v, path_requests(&fake, "/v1/decode")));
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    task.abort();
    let Some((view, decodes)) = seen else {
        panic!(
            "channels and balance never showed before the first invoice was decoded: {:?}",
            hub.view()
        );
    };
    assert_eq!(view.state, State::Connected);
    assert!(view.node.is_some());
    assert!(view.balance.is_some() && view.channels.is_some());
    assert!(
        view.history.is_none() && view.latest.is_empty(),
        "the first sync has not produced a history summary yet"
    );
    assert_eq!(
        decodes, 1,
        "the view showed while the first invoice's decode was still unanswered"
    );
}

/// One decode that fails ends the round offline, but the node, channels and balance that
/// were already shown stay visible, and no history is reported as synced.
#[tokio::test]
async fn channels_and_balance_stay_visible_when_the_history_sync_fails() {
    let fake = FakeCln::start(Mode::Normal).await;
    ledger_invoices(&fake, 3);
    fake.hold_decode(1);
    let (_path, db) = test_db("failing_decode_keeps_snapshot");
    let hub = Arc::new(Hub::new());
    let task = poll_fake(
        &fake,
        &db,
        &hub,
        std::time::Duration::from_secs(1),
        std::time::Duration::from_secs(30),
    );
    let mut offline = None;
    for _ in 0..2000 {
        let v = hub.view();
        if v.state == State::Offline {
            offline = Some(v);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    task.abort();
    let view = offline.expect("the failing decode never showed the node offline");
    assert!(
        view.error
            .as_deref()
            .is_some_and(|e| e.contains("didn't answer")),
        "{:?}",
        view.error
    );
    assert!(view.node.is_some());
    assert_eq!(view.channels.as_ref().map(Vec::len), Some(3));
    assert_eq!(
        view.balance.as_ref().map(|b| b.local),
        Some(1_830_300),
        "the balance stays shown"
    );
    assert!(
        view.history.is_none() && view.latest.is_empty(),
        "the failed sync is never reported as a synced history"
    );
}

/// Core Lightning reads invoices in pages of 50 even with the default sync state, and one
/// round still stops after 5 pages (250 invoices): every invoice is decoded once and the
/// catch-up bound is unchanged.
#[tokio::test]
async fn core_lightning_invoice_pages_start_at_fifty_and_keep_five_pages_a_round() {
    let fake = FakeCln::start(Mode::Normal).await;
    ledger_invoices(&fake, 300);
    let (_path, db, writer) = history_setup("small_invoice_pages");
    let node = cln(&fake, None);
    let mut state = SyncState::default();
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    let bodies: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|r| r.path == "/v1/listinvoices")
        .map(|r| r.body)
        .collect();
    assert_eq!(
        bodies.len(),
        history::CATCH_UP_PAGES,
        "5 pages a round: {bodies:?}"
    );
    assert!(
        bodies
            .iter()
            .all(|b| b.contains("\"limit\":50") && b.contains("\"index\":\"created\"")),
        "Core Lightning's invoice pages ask for 50: {bodies:?}"
    );
    assert_eq!(path_requests(&fake, "/v1/decode"), 250);
    let summary = synced.summary.expect("a summary");
    assert!(summary.loading && synced.more, "more invoices remain");
    assert_eq!((summary.payments, summary.invoices), (0, 250));
    assert_eq!(stored_invoices(&db), 250);
}

/// A Lock during Core Lightning's first sync keeps the complete 50-invoice pages already
/// stored; the next session continues from them and decodes only the invoices not stored yet
/// (the Lock loses at most the current page's 50 decodes).
#[tokio::test]
async fn a_lock_in_the_middle_of_the_first_sync_keeps_the_pages_already_read() {
    let fake = FakeCln::start(Mode::Normal).await;
    ledger_invoices(&fake, 120);
    fake.hold_decode(61);
    let (_path, db) = test_db("lock_keeps_invoice_pages");
    let hub = Arc::new(Hub::new());
    let task = poll_fake(
        &fake,
        &db,
        &hub,
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(30),
    );
    let started = tokio::time::Instant::now();
    while path_requests(&fake, "/v1/decode") < 61 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "timed out waiting for 61 decodes: {:?}",
            hub.view()
        );
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let before = path_requests(&fake, "/v1/decode");
    assert_eq!(before, 61, "60 decodes were answered and the 61st is held");
    hub.regenerate(); // Lock: the write gate closes, then the task is aborted
    task.abort();
    let _ = task.await;
    assert_eq!(
        stored_invoices(&db),
        50,
        "the first complete page of 50 survives the Lock"
    );

    let hub2 = Arc::new(Hub::new());
    let task2 = poll_fake(
        &fake,
        &db,
        &hub2,
        std::time::Duration::from_secs(30),
        std::time::Duration::from_millis(30),
    );
    let started = tokio::time::Instant::now();
    loop {
        let view = hub2.view();
        if view
            .history
            .as_ref()
            .is_some_and(|h| h.invoices == 120 && !h.loading)
        {
            break;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "timed out waiting for the restarted sync: {view:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    task2.abort();
    let _ = task2.await;
    let after = path_requests(&fake, "/v1/decode");
    assert_eq!(
        after - before,
        70,
        "the restart decodes only the 70 invoices not already stored"
    );
    assert_eq!(stored_invoices(&db), 120);
}

/// The poll loop over the real client: the snapshot lands in the view, the node's identity and
/// optional graph sync are not invented, and the Core Lightning history is read, grouped and
/// decoded (D62): 5 payment groups and 6 invoices, with no unavailable payments or invoices.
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
            let v = hub.view();
            if v.history
                .as_ref()
                .is_some_and(|h| h.payments == 5 && h.invoices == 6)
            {
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let view = hub.view();
    assert_eq!(view.state, State::Connected);
    assert_eq!(view.error, None);
    let info = view.node.expect("node info");
    assert_eq!(info.alias, "fake-node");
    assert_eq!(info.synced_to_graph, None);
    assert_eq!(view.balance.expect("balance").local, 1_830_300);
    assert_eq!(view.channels.expect("channels").len(), 3);
    assert_eq!(view.pending.expect("pending").total_limbo, 240_000);
    assert_eq!(view.closed.expect("closed").len(), 3);
    let unavailable: Vec<_> = view
        .unavailable
        .iter()
        .map(|u| (u.feature, u.reason.as_str()))
        .collect();
    assert!(
        !unavailable
            .iter()
            .any(|(f, _)| *f == "payments" || *f == "invoices"),
        "the CLN history is available: {unavailable:?}"
    );
    let history = view.history.expect("the synced summary");
    assert_eq!((history.payments, history.invoices), (5, 6));
    let payments: i64 = hub_payments(&db);
    assert_eq!(payments, 5);
    // The poll stored the snapshot's channel transactions too (D48): Activity's tags; and the
    // CLN invoice route-hint counts (D50/D62 §6) in the encrypted history, never invoice text.
    {
        use crate::lightning::channels::{Role, tag_of};
        let conn = crate::util::locked(&db);
        let tag = |txid: &str| tag_of(&conn, txid, []).unwrap().map(|t| t.role);
        assert_eq!(tag(&"a1".repeat(32)), Some(Role::Open));
        assert_eq!(tag(&"a8".repeat(32)), Some(Role::Close));
        assert_eq!(tag(&"e6".repeat(32)), Some(Role::Close));
        assert_eq!(tag(&"dc".repeat(32)), Some(Role::Sweep));
        assert_eq!(tag(&"dd".repeat(32)), Some(Role::Sweep));
        let hints = crate::lightning::store::invoice_hints(&conn, &info.pubkey).unwrap();
        assert_eq!((hints.with_hints, hints.unchecked), (3, 0));
        let with_hints: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM ln_invoices WHERE route_hints > 0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(with_hints, 3);
    }
    task.abort();
}

/// The poll loop carries the stored summary's `payments_inexact` to the view when a page skipped
/// a raw sendonion entry without an exact amount (D62 choice 4), so the page can show its line.
#[tokio::test]
async fn the_poll_loop_reports_inexact_payments() {
    let fake = FakeCln::start(Mode::Normal).await;
    {
        let mut ledger = fake.ledger();
        let mut raw = payment_json(
            31,
            "pending",
            0x61,
            0,
            0,
            5_000_000,
            10,
            1_700_000_000,
            &format!("02{}", "12".repeat(32)),
        );
        raw.as_object_mut().unwrap().remove("amount_msat");
        ledger.payments.push(raw);
    }
    let (node, allowed) = Cln::new(&config(&fake, None), &fake.proxy()).unwrap();
    let (_path, db) = test_db("poll_inexact");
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
        if v.state == State::Connected
            && v.history
                .as_ref()
                .is_some_and(|h| h.invoices == 6 && h.payments_inexact)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let view = hub.view();
    let history = view.history.expect("the synced summary");
    assert!(history.payments_inexact);
    assert_eq!(history.payments, 5);
    task.abort();
}

fn hub_payments(db: &Arc<Mutex<Connection>>) -> i64 {
    db.lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM ln_payments", [], |r| r.get(0))
        .unwrap()
}

/// D48/D50/D62 §6: the snapshot's channel lists and chain moves put every open, close and sweep
/// on the right transaction — including the HTLC transaction's one follow-up sweep — and the
/// closed-channel list's `private` records publicity on a channel never seen open.
#[tokio::test]
async fn channel_lists_tag_every_open_close_and_sweep() {
    use crate::lightning::channels::{self, Role};
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    let channels = node.channels().await.unwrap();
    let pending = node.pending_channels().await.unwrap();
    let closed = node.closed_channels().await.unwrap();
    let a7 = closed
        .iter()
        .find(|c| c.channel_point == format!("{}:1", "a7".repeat(32)))
        .expect("the cooperative close");
    assert_eq!(a7.private, Some(false), "CLN's closed list says private");
    let d8 = closed
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "d8".repeat(32)))
        .expect("the local force close");
    assert_eq!(d8.private, Some(true));

    let rows = channels::from_node(Some(&channels), Some(&pending), Some(&closed));
    let roles = |txid: &str| {
        rows.iter()
            .filter(|r| r.txid == txid)
            .map(|r| r.role)
            .collect::<Vec<_>>()
    };
    assert_eq!(roles(&"a1".repeat(32)), [Role::Open]);
    assert_eq!(roles(&"d4".repeat(32)), [Role::Open]);
    assert_eq!(roles(&"e6".repeat(32)), [Role::Close]);
    assert_eq!(roles(&"a8".repeat(32)), [Role::Close]);
    assert_eq!(roles(&"da".repeat(32)), [Role::Sweep]);
    assert_eq!(roles(&"dc".repeat(32)), [Role::Sweep]);
    assert_eq!(roles(&"dd".repeat(32)), [Role::Sweep]);

    let (_p, db) = test_db("cln_tags");
    let node_key = format!("02{}", "12".repeat(32));
    let mut conn = crate::util::locked(&db);
    crate::lightning::store::bind_node(&mut conn, &node_key).unwrap();
    channels::store(&mut conn, &node_key, &rows).unwrap();
    let tag = |txid: &str| channels::tag_of(&conn, txid, []).unwrap().map(|t| t.role);
    assert_eq!(tag(&"a1".repeat(32)), Some(Role::Open));
    assert_eq!(tag(&"a8".repeat(32)), Some(Role::Close));
    assert_eq!(tag(&"da".repeat(32)), Some(Role::Sweep));
    assert_eq!(tag(&"dc".repeat(32)), Some(Role::Sweep));
    assert_eq!(tag(&"dd".repeat(32)), Some(Role::Sweep));
    assert_eq!(tag(&"ff".repeat(32)), None, "an ordinary tx isn't tagged");
    let ix = channels::index(&conn).unwrap();
    let a7_point = format!("{}:1", "a7".repeat(32));
    let d8_point = format!("{}:0", "d8".repeat(32));
    assert_eq!(
        (ix.public(&a7_point), ix.taproot(&a7_point)),
        (Some(true), None)
    );
    assert_eq!(
        (ix.public(&d8_point), ix.taproot(&d8_point)),
        (Some(false), None)
    );
}

/// Unknown chain-move tags aren't guessed, and unrelated `wallet` / `external` events are dropped
/// at once — even a wallet `to_wallet` spending a close's output is not a channel sweep.
#[tokio::test]
async fn unknown_and_unrelated_chain_moves_are_not_guessed_or_stored() {
    let fake = FakeCln::start(Mode::Normal).await;
    let channel_id = fake.ledger().closed_channels[2]["channel_id"]
        .as_str()
        .expect("d8's channel id")
        .to_string();
    let spent = format!("{}:0", "d9".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.chain_moves.push(fake_cln::chain_move_json(
            30,
            &channel_id,
            "mystery_move",
            0,
            1_000,
            1_700_000_000,
            &spent,
            Some(&"fe".repeat(32)),
            1_000,
            200,
        ));
        ledger.chain_moves.push(fake_cln::chain_move_json(
            31,
            "wallet",
            "to_wallet",
            0,
            1_000,
            1_700_000_000,
            &spent,
            Some(&"fb".repeat(32)),
            1_000,
            200,
        ));
        ledger.chain_moves.push(fake_cln::chain_move_json(
            32,
            "external",
            "penalty",
            0,
            1_000,
            1_700_000_000,
            &spent,
            Some(&"fc".repeat(32)),
            1_000,
            200,
        ));
    }
    let node = cln(&fake, None);
    let closed = node.closed_channels().await.unwrap();
    let d8 = closed
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "d8".repeat(32)))
        .unwrap();
    assert_eq!(
        d8.sweeps,
        vec!["da".repeat(32), "dc".repeat(32), "dd".repeat(32)],
        "unknown and unrelated events never become sweeps"
    );
    let chain = crate::util::locked(&node.chain);
    assert_eq!(chain.seen, 32, "the cursor crossed the gaps");
    assert!(
        !chain.spends.values().flatten().any(|s| {
            ["fe", "fb", "fc"]
                .iter()
                .any(|tag| s.txid == tag.repeat(32))
        }),
        "unknown and unrelated events are not stored"
    );
    assert!(!chain.closes.contains_key("wallet"));
}

/// D62's amendment: the follow-up sweep may arrive on a later page (or after the refresh's page
/// budget) than the HTLC transaction, with a lower block height; the link uses only the utxo
/// txid, survives the split, and a wallet spend after the sweep stays untagged.
#[tokio::test]
async fn a_follow_up_sweep_across_pages_and_backwards_heights_is_tagged() {
    let fake = FakeCln::start(Mode::Normal).await;
    let channel_id = fake.ledger().closed_channels[2]["channel_id"]
        .as_str()
        .expect("d8's channel id")
        .to_string();
    let (d9, dc, dd, fa) = (
        "d9".repeat(32),
        "dc".repeat(32),
        "dd".repeat(32),
        "fa".repeat(32),
    );
    let mut moves = Vec::new();
    moves.push(fake_cln::chain_move_json(
        1,
        &channel_id,
        "channel_close",
        0,
        120_000,
        1_000,
        &format!("{d9}:0"),
        Some(&d9),
        300_000,
        115,
    ));
    // The follow-up sweep is early in the stream; its HTLC transaction is much later.
    moves.push(fake_cln::chain_move_json(
        2,
        &channel_id,
        "to_wallet",
        0,
        100_000,
        1_000,
        &format!("{dc}:0"),
        Some(&dd),
        100_000,
        120,
    ));
    for i in 3..=2502u64 {
        moves.push(fake_cln::chain_move_json(
            i,
            "wallet",
            "deposit",
            0,
            1,
            1_000,
            &format!("{}:0", "77".repeat(32)),
            None,
            1,
            100,
        ));
    }
    // The HTLC transaction arrives after five full pages, with a lower block height.
    moves.push(fake_cln::chain_move_json(
        2503,
        &channel_id,
        "htlc_timeout",
        0,
        20_000_000,
        1_000,
        &format!("{d9}:1"),
        Some(&dc),
        20_000_000,
        110,
    ));
    // A wallet spend of the follow-up sweep's output is not a sweep.
    moves.push(fake_cln::chain_move_json(
        2504,
        &channel_id,
        "to_wallet",
        0,
        20_000_000,
        1_000,
        &format!("{dd}:0"),
        Some(&fa),
        20_000_000,
        130,
    ));
    fake.ledger().chain_moves = moves;
    let node = cln(&fake, None);
    let first = node.closed_channels().await.unwrap();
    let d8 = first
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "d8".repeat(32)))
        .unwrap();
    assert!(
        d8.sweeps.is_empty(),
        "the follow-up is kept across the page budget until its HTLC transaction arrives"
    );
    let second = node.closed_channels().await.unwrap();
    let d8 = second
        .iter()
        .find(|c| c.channel_point == format!("{}:0", "d8".repeat(32)))
        .unwrap();
    assert_eq!(d8.sweeps, vec![dc.clone(), dd.clone()]);
    let chain = crate::util::locked(&node.chain);
    assert!(
        !chain.spends.contains_key(&dd),
        "the wallet spend after the sweep is dropped"
    );
    assert!(
        !chain.spends.values().flatten().any(|s| s.txid == fa),
        "the wallet spend after the sweep is not a sweep"
    );
}

/// D50/D62 §6: the node findings use the Core Lightning snapshot's announced addresses, private
/// channels and the stored invoices' route hints; a finding whose source is missing is reported
/// unavailable with the reason, never dropped as "nothing found" and never also listed while the
/// stored data still emits it.
#[tokio::test]
async fn cln_findings_and_unavailable_sources() {
    use crate::lightning::history::{Batch, InvoiceStatus};
    use crate::lightning::store::{Mark, store as store_invoices};
    use crate::lightning::{LightningView, State, Unavailable};
    use crate::privacy::lightning::NodeFindingKind;
    use crate::privacy::lightning::node_findings;
    let fake = FakeCln::start(Mode::Normal).await;
    for c in fake
        .ledger()
        .peer_channels
        .iter_mut()
        .filter(|c| c["state"] == "CHANNELD_NORMAL")
    {
        c["private"] = json!(true);
    }
    let node = cln(&fake, None);
    let info = node.info().await.unwrap();
    let pubkey = info.pubkey.clone();
    let channels = node.channels().await.unwrap();
    assert!(channels.iter().all(|c| c.private && c.taproot.is_none()));
    let mut cfg = crate::wallet::config::Config::for_tests(Vec::new());
    cfg.lightning = Some(config(&fake, None));
    let path = crate::util::TempPath::db("cln_privacy_findings");
    let mut conn =
        crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    let labels = crate::labels::LabelIndex::default();
    let channel_ix = crate::lightning::channels::ChannelIndex::default();
    let mut view = LightningView {
        node: Some(info),
        channels: Some(channels),
        pending: Some(Default::default()),
        closed: Some(Vec::new()),
        ..LightningView::new(State::Connected)
    };
    view.unavailable.push(Unavailable {
        feature: "invoices",
        reason: "Invoices aren't available from a Core Lightning node.".into(),
    });
    let facts =
        crate::privacy::history::lightning_facts(&conn, &view, &cfg, &labels, &channel_ix).unwrap();
    let found = node_findings(&facts);
    let kinds: Vec<&NodeFindingKind> = found.iter().map(|f| &f.kind).collect();
    assert!(
        kinds
            .iter()
            .any(|k| matches!(k, NodeFindingKind::ClearnetAddress { .. }))
    );
    assert!(
        kinds
            .iter()
            .any(|k| matches!(k, NodeFindingKind::Hybrid { .. }))
    );
    assert!(matches!(
        kinds
            .iter()
            .find(|k| matches!(k, NodeFindingKind::LeafNode { .. })),
        Some(NodeFindingKind::LeafNode {
            channels: 3,
            private: 3
        })
    ));
    assert_eq!(
        facts
            .unavailable
            .iter()
            .map(|u| (u.kind, u.reason.as_str()))
            .collect::<Vec<_>>(),
        [(
            "ln_invoice_hints",
            "Invoices aren't available from a Core Lightning node."
        )]
    );
    let report = crate::privacy::lightning::report(&facts, &[]);
    assert_eq!(report.channels.as_ref().unwrap().taproot, None);
    assert_eq!(report.unavailable.len(), 1);

    // A stored invoice with route hints emits the finding: live invoices unavailable is no
    // longer listed as Not checked for it (a finding is never both shown and unavailable).
    crate::lightning::store::bind_node(&mut conn, &pubkey).unwrap();
    let invoice = crate::lightning::history::Invoice {
        index: 1,
        hash: format!("{:064x}", 1),
        amount_msat: 1_000,
        status: InvoiceStatus::Settled,
        created: 1_700_000_000,
        settled: Some(1_700_000_100),
        expires: 1_700_086_400,
        memo: None,
        keysend: false,
        route_hints: 2,
    };
    store_invoices(
        &mut conn,
        &pubkey,
        &Batch::Invoices(vec![invoice]),
        Mark::Newer,
        1_000,
    )
    .unwrap();
    let facts =
        crate::privacy::history::lightning_facts(&conn, &view, &cfg, &labels, &channel_ix).unwrap();
    assert!(matches!(
        node_findings(&facts)
            .iter()
            .find(|f| matches!(f.kind, NodeFindingKind::InvoiceHints { .. }))
            .map(|f| &f.kind),
        Some(NodeFindingKind::InvoiceHints {
            invoices: 1,
            latest: 1_700_000_000
        })
    ));
    assert!(facts.unavailable.is_empty(), "{:?}", facts.unavailable);

    // Before the node's first answer: stored invoice hints are shown, never also Not checked;
    // the node-only findings are still reported as unavailable.
    let early = LightningView::new(State::Connecting);
    let facts = crate::privacy::history::lightning_facts(&conn, &early, &cfg, &labels, &channel_ix)
        .unwrap();
    assert!(
        node_findings(&facts)
            .iter()
            .any(|f| matches!(f.kind, NodeFindingKind::InvoiceHints { .. }))
    );
    let missing: Vec<&str> = facts.unavailable.iter().map(|u| u.kind).collect();
    assert!(!missing.contains(&"ln_invoice_hints"), "{missing:?}");
    assert!(
        missing.contains(&"ln_clearnet_address")
            && missing.contains(&"ln_hybrid")
            && missing.contains(&"ln_leaf_node")
            && missing.contains(&"ln_kyc_link"),
        "{missing:?}"
    );

    let mut no_channels = view.clone();
    no_channels.channels = None;
    no_channels.unavailable.push(Unavailable {
        feature: "channels",
        reason: "Your rune doesn't allow listpeerchannels, so this isn't shown.".into(),
    });
    let facts =
        crate::privacy::history::lightning_facts(&conn, &no_channels, &cfg, &labels, &channel_ix)
            .unwrap();
    let missing: Vec<&str> = facts.unavailable.iter().map(|u| u.kind).collect();
    assert!(
        missing.contains(&"ln_leaf_node") && missing.contains(&"ln_kyc_link"),
        "{missing:?}"
    );
}

/// One old open invoice with 600 newer entries costs a two-entry reread, not a full page; one
/// steady round reads `listpeerchannels` once and `listinvoices` twice.
#[tokio::test]
async fn a_steady_round_rereads_one_old_open_invoice_in_two_entries() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    {
        let mut ledger = fake.ledger();
        ledger.payments.clear();
        ledger.invoices = (1..=601)
            .map(|i| {
                if i == 1 {
                    invoice_json(
                        1,
                        "unpaid",
                        Some(1_000),
                        "old open",
                        now,
                        86_400 * 365,
                        1,
                        false,
                        0,
                    )
                } else {
                    invoice_json(
                        i,
                        "paid",
                        Some(1_000 * i),
                        "Order",
                        now + i,
                        3_600,
                        (i % 250) as u8,
                        false,
                        0,
                    )
                }
            })
            .collect();
    }
    let node = cln(&fake, None);
    let (_path, _db, writer) = history_setup("steady_round");
    let mut state = SyncState::default();
    let mut synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    while synced.more {
        synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
            .await
            .unwrap();
    }
    let before = fake.requests().len();
    crate::lightning::fetch_all(&node, Allowed::all())
        .await
        .unwrap();
    history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    let requests = &fake.requests()[before..];
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths
            .iter()
            .filter(|p| **p == "/v1/listpeerchannels")
            .count(),
        1,
        "{paths:?}"
    );
    assert_eq!(
        paths.iter().filter(|p| **p == "/v1/getinfo").count(),
        1,
        "{paths:?}"
    );
    assert_eq!(
        paths.iter().filter(|p| **p == "/v1/listsendpays").count(),
        1,
        "{paths:?}"
    );
    let invoice_bodies: Vec<&str> = requests
        .iter()
        .filter(|r| r.path == "/v1/listinvoices")
        .map(|r| r.body.as_str())
        .collect();
    assert_eq!(
        invoice_bodies,
        [
            r#"{"index":"created","start":602,"limit":50}"#,
            r#"{"index":"created","start":1,"limit":2}"#,
        ],
        "one newer page and a two-entry reread of the old open invoice"
    );
}

/// One `listpeerchannels` answer serves a round (channels, pending and balance), cleared by
/// `info` at the start of the next round; a mapping error in one feature does not hide the
/// others from the same answer.
#[tokio::test]
async fn one_listpeerchannels_answer_serves_the_round() {
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    node.info().await.unwrap();
    let channels = node.channels().await.unwrap();
    assert_eq!(channels.len(), 3);
    fake.ledger().peer_channels.clear();
    let balance = node.balance().await.unwrap();
    assert_eq!(balance.local, 1_830_300, "the same round's cached answer");
    assert_eq!(path_requests(&fake, "/v1/listpeerchannels"), 1);
    // A new round (info) clears the cached answer, so the changed list is read.
    node.info().await.unwrap();
    let balance = node.balance().await.unwrap();
    assert_eq!(balance.local, 0, "a new round reads the new list");
    assert_eq!(path_requests(&fake, "/v1/listpeerchannels"), 2);

    // A mapping error in channels does not hide pending channels or balance from the same
    // answer, and costs no extra request.
    let fake = FakeCln::start(Mode::Normal).await;
    let node = cln(&fake, None);
    fake.ledger().peer_channels[0]["peer_id"] = json!("not-a-key");
    node.info().await.unwrap();
    assert!(matches!(node.channels().await, Err(NodeError::Invalid(_))));
    assert!(node.pending_channels().await.is_ok());
    let balance = node.balance().await.unwrap();
    assert_eq!(balance.local, 1_830_300);
    assert_eq!(path_requests(&fake, "/v1/listpeerchannels"), 1);
}

/// While Core Lightning's payments are still catching up, the round does not fetch the pages
/// its newer pass just read again; the reread runs once the newer pass reached the end.
#[tokio::test]
async fn cln_payment_catch_up_does_not_reread_until_the_newer_pass_reaches_the_end() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let dest = format!("02{}", "33".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.payments = (1..=12u64)
            .map(|i| {
                let status = if i == 1 { "pending" } else { "complete" };
                payment_json(
                    i,
                    status,
                    0x10 + i as u8,
                    0,
                    0,
                    1_000 * i,
                    10,
                    now + i,
                    &dest,
                )
            })
            .collect();
    }
    let node = cln(&fake, None);
    let (_path, _db, writer) = history_setup("cln_catch_up_no_reread");
    let mut state = SyncState::small(2, 1_000);
    let bodies = |fake: &FakeCln, before: usize| -> Vec<String> {
        fake.requests()[before..]
            .iter()
            .filter(|r| r.path == "/v1/listsendpays")
            .map(|r| r.body.clone())
            .collect()
    };
    let before = fake.requests().len();
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(synced.more, "still catching up after five pages");
    assert_eq!(
        bodies(&fake, before),
        [
            r#"{"index":"created","start":1,"limit":2}"#,
            r#"{"index":"created","start":3,"limit":2}"#,
            r#"{"index":"created","start":5,"limit":2}"#,
            r#"{"index":"created","start":7,"limit":2}"#,
            r#"{"index":"created","start":9,"limit":2}"#,
        ],
        "no reread pages while the newer pass has not reached the end"
    );
    let before = fake.requests().len();
    let synced = history::sync(&node, Allowed::all(), &writer, &demo_pubkey(), &mut state)
        .await
        .unwrap();
    assert!(!synced.more);
    let bodies = bodies(&fake, before);
    assert_eq!(
        bodies.last().map(String::as_str),
        Some(r#"{"index":"created","start":1,"limit":2}"#),
        "the reread runs once the newer pass reached the end: {bodies:?}"
    );
}

/// A Core Lightning node rebuilt from its seed starts its indexes at 1 under the same public
/// key: both lists stop and say why before any reread can delete an open invoice, and nothing
/// stored is changed. A rescan fetches the new numbering.
#[tokio::test]
async fn a_rebuilt_cln_node_stops_both_lists_and_says_so() {
    let fake = FakeCln::start(Mode::Normal).await;
    let now = 1_790_000_000u64;
    let dest = format!("02{}", "33".repeat(32));
    {
        let mut ledger = fake.ledger();
        ledger.payments = (1..=5u64)
            .map(|i| {
                payment_json(
                    i,
                    "complete",
                    0x10 + i as u8,
                    0,
                    0,
                    1_000_000,
                    100,
                    now + i,
                    &dest,
                )
            })
            .collect();
        ledger.invoices = (1..=6u64)
            .map(|i| {
                invoice_json(
                    i,
                    if i == 6 { "unpaid" } else { "paid" },
                    Some(5_000_000),
                    &format!("old invoice {i}"),
                    now + i,
                    86_400,
                    0x20 + i as u8,
                    false,
                    0,
                )
            })
            .collect();
    }
    let (_path, db, writer) = history_setup("rebuilt_cln");
    let mut state = SyncState::default();
    let first = sync_cln(&fake, &writer, &mut state).await;
    assert!(first.unavailable.is_empty(), "{:?}", first.unavailable);
    let before = (
        pcount(&db, "ln_payments"),
        pcount(&db, "ln_invoices"),
        inv_status(&db, 6),
    );
    assert_eq!(before, (5, 6, "open".into()));

    {
        let mut ledger = fake.ledger();
        ledger.payments = vec![payment_json(
            1,
            "complete",
            0xf1,
            1,
            0,
            5_000_000,
            10,
            now + 50,
            &dest,
        )];
        ledger.invoices = vec![invoice_json(
            1,
            "paid",
            Some(6_000_000),
            "after the rebuild",
            now + 40,
            3_600,
            0xf2,
            false,
            0,
        )];
    }
    let second = sync_cln(&fake, &writer, &mut state).await;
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
        (
            pcount(&db, "ln_payments"),
            pcount(&db, "ln_invoices"),
            inv_status(&db, 6),
        ),
        before,
        "nothing stored is deleted or marked deleted_unknown"
    );
    let new_hashes = db
        .lock()
        .unwrap()
        .query_row(
            "SELECT \
               (SELECT COUNT(*) FROM ln_payments WHERE payment_hash LIKE 'f1f1%') + \
               (SELECT COUNT(*) FROM ln_invoices WHERE payment_hash LIKE 'f2f2%')",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(
        new_hashes, 0,
        "the new entries are not stored while stopped"
    );

    // A rescan starts a fresh task and fetches the new numbering.
    store::forget(&mut db.lock().unwrap()).unwrap();
    let mut fresh = SyncState::default();
    let rescued = sync_cln(&fake, &writer, &mut fresh).await;
    assert!(rescued.unavailable.is_empty(), "{:?}", rescued.unavailable);
    assert_eq!(
        (pcount(&db, "ln_payments"), pcount(&db, "ln_invoices")),
        (1, 1)
    );
    assert_eq!(inv_status(&db, 1), "settled");
}

/// Deleting entries from the front of Core Lightning's lists (autoclean, `delinvoice`) is
/// honest: the numbering check runs, accepts each list, and the sync carries on.
#[tokio::test]
async fn an_honest_cln_node_with_deleted_entries_is_never_reported() {
    let fake = FakeCln::start(Mode::Normal).await;
    let (_path, _db, writer) = history_setup("cln_honest_deletions");
    let mut state = SyncState::default();
    sync_cln(&fake, &writer, &mut state).await;
    for drop in [0usize, 1, 1, 2, 99] {
        {
            let mut ledger = fake.ledger();
            let (p, i) = (
                drop.min(ledger.payments.len()),
                drop.min(ledger.invoices.len()),
            );
            ledger.payments.drain(..p);
            ledger.invoices.drain(..i);
        }
        let before = fake.requests().len();
        let mut round = SyncState::default();
        let synced = sync_cln(&fake, &writer, &mut round).await;
        assert!(
            synced.unavailable.is_empty(),
            "{drop}: {:?}",
            synced.unavailable
        );
        let requests = &fake.requests()[before..];
        let payment_body = requests.iter().any(|r| {
            r.path == "/v1/listsendpays" && r.body == r#"{"index":"created","start":1,"limit":1}"#
        });
        let invoice_body = requests.iter().any(|r| {
            r.path == "/v1/listinvoices" && r.body == r#"{"index":"created","start":1,"limit":1}"#
        });
        assert!(
            payment_body && invoice_body,
            "{drop}: both numbering checks ran: {:?}",
            requests
                .iter()
                .map(|r| (&r.path, &r.body))
                .collect::<Vec<_>>()
        );
    }
}
