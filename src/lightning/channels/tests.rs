use super::*;
use crate::lightning::PendingChannel;
use crate::util::TempPath;

fn id(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn peer(n: u8) -> String {
    format!("02{}", id(n))
}

fn channel(point: &str, peer_n: u8, capacity: u64) -> Channel {
    Channel {
        remote_pubkey: peer(peer_n),
        channel_point: point.into(),
        capacity,
        ..Channel::default()
    }
}

/// Every list names its txs: open channels their funding, closing ones their close too,
/// closed ones funding, close and LND's sweeps; hostile values aren't tagged; no repeats.
#[test]
fn the_node_lists_name_opens_closes_and_sweeps() {
    let channels = vec![
        channel(&format!("{}:0", id(1)), 0xa1, 2_000_000),
        channel(&format!("{}:1", id(1)), 0xa2, 1_000_000), // a batch open: same tx
        channel("not-a-point", 0xa3, 1),
        channel(&format!("{}:0", id(9)), 0xa4, MAX_SATS + 1),
    ];
    let pending = PendingChannels {
        channels: vec![PendingChannel {
            kind: "force_closing",
            remote_pubkey: peer(0xb1),
            channel_point: format!("{}:0", id(2)),
            capacity: 300_000,
            closing_txid: Some(id(3)),
            ..PendingChannel::default()
        }],
        total_limbo: 0,
    };
    let closed = vec![ClosedChannel {
        remote_pubkey: peer(0xc1),
        channel_point: format!("{}:1", id(4)),
        capacity: 500_000,
        closing_txid: Some(id(5)),
        sweeps: vec![id(6)],
        ..ClosedChannel::default()
    }];
    let rows = from_node(Some(&channels), Some(&pending), Some(&closed));
    let got: Vec<_> = rows.iter().map(|r| (r.txid.clone(), r.role)).collect();
    assert_eq!(
        got,
        [
            (id(1), Role::Open),
            (id(1), Role::Open),
            (id(2), Role::Open),
            (id(3), Role::Close),
            (id(4), Role::Open),
            (id(5), Role::Close),
            (id(6), Role::Sweep),
        ]
    );
    assert_eq!(from_node(None, None, None), []);
}

/// Duplicate open rows keep every known channel fact whichever duplicate sorts first.
#[test]
fn duplicate_rows_coalesce_known_facts_in_either_sort_order() {
    let unknown_first = format!("{}:0", id(7));
    let known_first = format!("{}:0", id(8));
    let mut channels = vec![
        channel(&unknown_first, 0xa1, 2_000),
        channel(&known_first, 0xa2, 1_000),
    ];
    for open in &mut channels {
        open.private = true;
        open.taproot = Some(false);
    }
    let closed = vec![
        ClosedChannel {
            remote_pubkey: peer(0xa1),
            channel_point: unknown_first.clone(),
            capacity: 1_000,
            ..ClosedChannel::default()
        },
        ClosedChannel {
            remote_pubkey: peer(0xa2),
            channel_point: known_first.clone(),
            capacity: 2_000,
            ..ClosedChannel::default()
        },
    ];

    let rows = from_node(Some(&channels), None, Some(&closed));
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(
            (row.public, row.taproot),
            (Some(false), Some(false)),
            "facts must survive for {}",
            row.channel_point
        );
    }
}

/// D50: what the node says while a channel is open is kept on its rows — a later list
/// that doesn't say (the channel closed) never clears it, and the close and sweep rows
/// learn it from the open one. A channel never seen open stays unknown.
#[test]
fn publicity_and_taproot_are_learnt_while_open_and_kept_after_the_close() {
    let (_p, mut conn) = open_db("facts");
    let node = peer(0x11);
    let point = format!("{}:0", id(1));
    let mut open = channel(&point, 0xa1, 1_000);
    open.private = false;
    open.taproot = Some(false);
    let pending_private = PendingChannels {
        channels: vec![PendingChannel {
            kind: "opening",
            remote_pubkey: peer(0xb1),
            channel_point: format!("{}:0", id(2)),
            capacity: 500,
            private: Some(true),
            taproot: Some(true),
            ..PendingChannel::default()
        }],
        total_limbo: 0,
    };
    let rows = from_node(Some(&[open]), Some(&pending_private), None);
    assert_eq!(
        rows.iter()
            .map(|r| (r.public, r.taproot))
            .collect::<Vec<_>>(),
        [(Some(true), Some(false)), (Some(false), Some(true))]
    );
    store(&mut conn, &node, &rows).unwrap();
    // Later: the first channel closed (ClosedChannels says neither), a third never seen open.
    let closed = vec![
        ClosedChannel {
            remote_pubkey: peer(0xa1),
            channel_point: point.clone(),
            capacity: 1_000,
            closing_txid: Some(id(3)),
            sweeps: vec![id(4)],
            ..ClosedChannel::default()
        },
        ClosedChannel {
            remote_pubkey: peer(0xc1),
            channel_point: format!("{}:1", id(5)),
            capacity: 700,
            closing_txid: Some(id(6)),
            ..ClosedChannel::default()
        },
    ];
    store(&mut conn, &node, &from_node(None, None, Some(&closed))).unwrap();
    let ix = index(&conn).unwrap();
    assert_eq!(
        (ix.public(&point), ix.taproot(&point)),
        (Some(true), Some(false))
    );
    let facts: Vec<(String, Option<bool>)> = conn
        .prepare("SELECT role, public FROM ln_channel_txs WHERE channel_point = ?1 ORDER BY role")
        .unwrap()
        .query_map([&point], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        facts,
        [
            ("close".to_string(), Some(true)),
            ("open".to_string(), Some(true)),
            ("sweep".to_string(), Some(true))
        ],
        "every row of the channel knows"
    );
    let private = format!("{}:0", id(2));
    assert_eq!(
        (ix.public(&private), ix.taproot(&private)),
        (Some(false), Some(true))
    );
    let never = format!("{}:1", id(5));
    assert_eq!((ix.public(&never), ix.taproot(&never)), (None, None));
    assert_eq!(
        ix.fundings().collect::<Vec<_>>(),
        [
            (id(1).as_str(), point.as_str()),
            (id(2).as_str(), private.as_str()),
            (id(5).as_str(), never.as_str())
        ]
    );
}

/// Only rows that can learn a fact are written; a channel whose facts all stay unknown is not
/// rewritten on every round, and a later round with nothing new writes nothing.
#[test]
fn fact_spread_updates_only_rows_that_learn() {
    let (_p, mut conn) = open_db("targeted_facts");
    let node = peer(0x11);
    let known_point = format!("{}:0", id(1));
    let unknown_point = format!("{}:0", id(2));
    let rows = vec![
        row(
            &id(1),
            Role::Open,
            &known_point,
            &peer(0xa1),
            1_000,
            Facts {
                public: Some(true),
                taproot: Some(false),
            },
        )
        .unwrap(),
        row(
            &id(3),
            Role::Close,
            &known_point,
            &peer(0xa1),
            1_000,
            Facts::default(),
        )
        .unwrap(),
        row(
            &id(2),
            Role::Open,
            &unknown_point,
            &peer(0xa2),
            2_000,
            Facts::default(),
        )
        .unwrap(),
        row(
            &id(4),
            Role::Close,
            &unknown_point,
            &peer(0xa2),
            2_000,
            Facts::default(),
        )
        .unwrap(),
    ];
    store(&mut conn, &node, &rows).unwrap();
    assert_eq!(conn.changes(), 1, "only the known channel's close learns");
    store(&mut conn, &node, &rows).unwrap();
    assert_eq!(conn.changes(), 0, "the same round has nothing new to learn");
    let unknown: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ln_channel_txs WHERE channel_point = ?1 \
             AND public IS NULL AND taproot IS NULL",
            [&unknown_point],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        unknown, 2,
        "unknown facts stay unknown, without being rewritten"
    );
}

/// The set-based fact spread has no correlated per-row subqueries and uses the v15 index.
#[test]
fn fact_spread_is_set_based_and_uses_the_channel_point_index() {
    let (_p, conn) = open_db("fact_plan");
    let plan: Vec<String> = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {SPREAD_FACTS_SQL}"))
        .unwrap()
        .query_map([peer(0x11)], |r| r.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let plan = plan.join("\n");
    assert!(!plan.contains("CORRELATED"), "{plan}");
    assert!(plan.contains("idx_ln_channel_txs_node_point"), "{plan}");
}

/// D50/D62 §6: Core Lightning's closed-channel list says `private`, so a channel never seen
/// open still records its publicity on its funding, close and sweep rows; `None` (LND) stays
/// unknown and never clears a value learnt while open.
#[test]
fn a_closed_channel_that_says_private_records_its_publicity() {
    let (_p, mut conn) = open_db("closed_publicity");
    let node = peer(0x11);
    let closed = vec![
        ClosedChannel {
            remote_pubkey: peer(0xa1),
            channel_point: format!("{}:0", id(1)),
            capacity: 1_000,
            closing_txid: Some(id(2)),
            sweeps: vec![id(3)],
            private: Some(true),
            ..ClosedChannel::default()
        },
        ClosedChannel {
            remote_pubkey: peer(0xa2),
            channel_point: format!("{}:0", id(4)),
            capacity: 2_000,
            closing_txid: Some(id(5)),
            private: Some(false),
            ..ClosedChannel::default()
        },
        ClosedChannel {
            remote_pubkey: peer(0xa3),
            channel_point: format!("{}:0", id(6)),
            capacity: 3_000,
            closing_txid: Some(id(7)),
            private: None,
            ..ClosedChannel::default()
        },
    ];
    let rows = from_node(None, None, Some(&closed));
    let got: Vec<_> = rows
        .iter()
        .map(|r| (r.txid.clone(), r.role, r.public))
        .collect();
    assert_eq!(
        got,
        [
            (id(1), Role::Open, Some(false)),
            (id(2), Role::Close, Some(false)),
            (id(3), Role::Sweep, Some(false)),
            (id(4), Role::Open, Some(true)),
            (id(5), Role::Close, Some(true)),
            (id(6), Role::Open, None),
            (id(7), Role::Close, None),
        ]
    );
    store(&mut conn, &node, &rows).unwrap();
    let ix = index(&conn).unwrap();
    assert_eq!(
        (
            ix.public(&format!("{}:0", id(1))),
            ix.public(&format!("{}:0", id(4)))
        ),
        (Some(false), Some(true))
    );
    assert_eq!(ix.public(&format!("{}:0", id(6))), None);
}

#[test]
fn outpoints_are_checked() {
    assert_eq!(
        check_outpoint(&format!("{}:7", id(0xab).to_uppercase())),
        Some((id(0xab), 7))
    );
    for bad in [
        "",
        "x:1",
        &format!("{}:", id(1)),
        &format!("{}:01", id(1)),
        &format!("{}:-1", id(1)),
        &format!("{}:99999999999", id(1)),
    ] {
        assert_eq!(check_outpoint(bad), None, "{bad}");
    }
}

fn open_db(tag: &str) -> (TempPath, Connection) {
    let path = TempPath::db(&format!("ln_channels_{tag}"));
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    (path, conn)
}

/// Upserts: stored twice, one row; a peer or capacity change updates it in place. Then the
/// tags: a tx's own row first (open before close), a spend of a close's output a sweep.
#[test]
fn stored_rows_tag_their_txs_and_sweeps_are_found_by_spend() {
    let (_p, mut conn) = open_db("tags");
    let node = peer(0x11);
    let mut rows = vec![
        row(
            &id(1),
            Role::Open,
            &format!("{}:0", id(1)),
            &peer(0xa1),
            1_000,
            Facts::default(),
        )
        .unwrap(),
        row(
            &id(2),
            Role::Close,
            &format!("{}:0", id(1)),
            &peer(0xa1),
            1_000,
            Facts::default(),
        )
        .unwrap(),
    ];
    store(&mut conn, &node, &rows).unwrap();
    rows[0].capacity = 2_000;
    store(&mut conn, &node, &rows).unwrap();
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM ln_channel_txs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2);
    let open = tag_of(&conn, &id(1), []).unwrap().unwrap();
    assert_eq!((open.role, open.capacity), (Role::Open, 2_000));
    let close = tag_of(&conn, &id(2), [(id(1).as_str(), 0)])
        .unwrap()
        .unwrap();
    assert_eq!(
        close.role,
        Role::Close,
        "its own row, though it spends a funding output"
    );
    let sweep = tag_of(&conn, &id(7), [(id(9).as_str(), 0), (id(2).as_str(), 1)])
        .unwrap()
        .unwrap();
    assert_eq!(
        (sweep.role, sweep.channel_point.as_str()),
        (Role::Sweep, format!("{}:0", id(1)).as_str())
    );
    assert_eq!(tag_of(&conn, &id(8), [(id(9).as_str(), 0)]).unwrap(), None);
    // The index answers the same, in memory.
    let ix = index(&conn).unwrap();
    assert_eq!(ix.channel_at(&id(1), 0).unwrap().peer, peer(0xa1));
    assert_eq!(ix.channel_at(&id(1), 1), None);
    assert!(ix.close(&id(2)).is_some() && ix.open(&id(2)).is_none());
    let close_tag = ix.close(&id(2)).unwrap();
    assert_eq!(
        (
            close_tag.role,
            close_tag.channel_point.as_str(),
            close_tag.capacity
        ),
        (Role::Close, format!("{}:0", id(1)).as_str(), 1_000)
    );
    assert_eq!(
        (sweep.role, sweep.channel_point, sweep.capacity),
        (Role::Sweep, close_tag.channel_point, close_tag.capacity),
        "the lookup and the in-memory index agree on the channel a sweep spends"
    );
    // The lookups use the txid index, not a table scan: the tx's own row and the close of a
    // sweep (Activity asks both per listed row).
    for sql in [
        "SELECT role FROM ln_channel_txs WHERE txid = ?1",
        "SELECT channel_point, peer_pubkey, capacity FROM ln_channel_txs \
          WHERE txid = ?1 AND role = 'close' ORDER BY channel_point LIMIT 1",
    ] {
        let plan: String = conn
            .query_row(&format!("EXPLAIN QUERY PLAN {sql}"), [id(1)], |r| r.get(3))
            .unwrap();
        assert!(plan.contains("idx_ln_channel_txs_txid"), "{sql}: {plan}");
    }
}
