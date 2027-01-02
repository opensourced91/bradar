use super::*;
use bitcoin::absolute::LockTime;
use bitcoin::transaction::Version;
use bitcoin::{Amount, OutPoint, ScriptBuf, Sequence, TxIn, TxOut, Witness};

const A: &str = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu"; // BIP84 vector, 0/0
const C: &str = "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el"; // BIP84 vector, 1/0
const X: &str = "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g"; // BIP84 vector 0/1: not owned here

fn script(address: &str) -> ScriptBuf {
    address
        .parse::<bitcoin::Address<_>>()
        .unwrap()
        .assume_checked()
        .script_pubkey()
}

fn tx(inputs: &[OutPoint], outputs: &[(&str, u64)], sequence: Sequence) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: inputs
            .iter()
            .map(|p| TxIn {
                previous_output: *p,
                script_sig: ScriptBuf::new(),
                sequence,
                witness: Witness::new(),
            })
            .collect(),
        output: outputs
            .iter()
            .map(|(a, v)| TxOut {
                value: Amount::from_sat(*v),
                script_pubkey: script(a),
            })
            .collect(),
    }
}

fn owner(address: &str) -> Option<OwnerTag> {
    match address {
        A => Some(("W".into(), 0, 0)),
        C => Some(("W".into(), 1, 0)),
        _ => None,
    }
}

fn foreign() -> OutPoint {
    let funding = tx(&[OutPoint::null()], &[(A, 1)], Sequence::MAX);
    OutPoint::new(funding.compute_txid(), 7)
}

// A payment from an unknown coin: received, fee unknown (and hidden anyway), the unresolved
// input external with no value — and no error.
#[test]
fn an_unresolved_external_input_never_breaks_the_tx() {
    let t = tx(
        &[foreign()],
        &[(A, 5_000)],
        Sequence::ENABLE_RBF_NO_LOCKTIME,
    );
    let p = assemble(&t, 0, 42, 140, &HashMap::new(), &owner).unwrap();
    assert_eq!((p.fee, p.replaceable, p.first_seen), (None, true, 42));
    assert_eq!(
        (p.inputs[0].value, p.inputs[0].owner.as_ref()),
        (None, None)
    );
    assert_eq!(p.vsize, i64::try_from(t.vsize()).unwrap());
    let rows = summaries(
        std::slice::from_ref(&p),
        &["W".into()],
        None,
        None,
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(
        (rows[0].tx_type, rows[0].net, rows[0].fee),
        (TxType::Received, 5_000, None)
    );
    let d = detail(&p, &["W".into()]).unwrap();
    assert!(d.pending && d.tx_fee.is_none());
}

// Spending an owned coin: sent, the fee known and shown, change flagged, not replaceable.
#[test]
fn spending_an_owned_coin_is_sent_with_its_fee() {
    let coin = foreign();
    let t = tx(&[coin], &[(C, 3_000), (X, 6_000)], Sequence::MAX);
    let resolved: HashMap<Outpoint, SpentOutput> =
        [(sync::outpoint_key(&coin), (10_000, Some(A.to_string())))].into();
    let p = assemble(&t, -1, 1, 140, &resolved, &owner).unwrap();
    assert_eq!((p.fee, p.replaceable, p.height), (Some(1_000), false, -1));
    let d = detail(&p, &["W".into()]).unwrap();
    assert_eq!(
        (d.tx_type, d.net, d.fee),
        (TxType::Sent, -7_000, Some(1_000))
    );
    assert!(d.outputs[0].change && !d.outputs[1].change);
    // Each owned row carries its derivation path (D32); someone else's carries none.
    assert_eq!(d.inputs[0].path, Some((0, 0)));
    assert_eq!(
        d.outputs.iter().map(|o| o.path).collect::<Vec<_>>(),
        vec![Some((1, 0)), None]
    );
}

// The wallet filter keeps only involved txs, with that wallet's net; newest first.
#[test]
fn summaries_filter_by_wallet_and_sort_newest_first() {
    let p1 = assemble(
        &tx(&[foreign()], &[(A, 1)], Sequence::MAX),
        0,
        10,
        140,
        &HashMap::new(),
        &owner,
    )
    .unwrap();
    let p2 = assemble(
        &tx(&[foreign()], &[(A, 2)], Sequence::MAX),
        0,
        20,
        140,
        &HashMap::new(),
        &owner,
    )
    .unwrap();
    let order = ["W".to_string(), "X".to_string()];
    let rows = summaries(
        &[p1.clone(), p2.clone()],
        &order,
        None,
        None,
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(rows.iter().map(|r| r.net).collect::<Vec<_>>(), [2, 1]);
    assert!(
        summaries(
            &[p1.clone(), p2.clone()],
            &order,
            Some("X"),
            None,
            &HashMap::new()
        )
        .unwrap()
        .is_empty()
    );
    // The type filter (D32) applies to pending rows as to confirmed ones.
    let both = [p1, p2];
    let received = summaries(
        &both,
        &order,
        None,
        Some(TypeFilter::Received),
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(received.len(), 2);
    for f in [TypeFilter::Sent, TypeFilter::Internal] {
        assert!(
            summaries(&both, &order, None, Some(f), &HashMap::new())
                .unwrap()
                .is_empty()
        );
    }
}

/// Pending payments follow the same ownership rule as stored ones: a pending payment spending
/// the coin a cooperative close paid you is an ordinary payment (no tag, listed under Sent),
/// while a pending sweep of a force close's output that isn't yours is still a sweep (tagged,
/// listed under Received).
#[test]
fn pending_payments_spend_a_close_coin_by_ownership() {
    use crate::lightning::channels::{self, ChannelTx, Role};
    use crate::storage::db_key::DbKey;
    use crate::storage::store;
    use crate::util::TempPath;
    use crate::wallet::transactions::channel_of;

    let path = TempPath::db("pending_close_coin");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let peer = format!("02{}", "a1".repeat(32));
    let close_row = |txid: &str, point: &str| ChannelTx {
        txid: txid.into(),
        role: Role::Close,
        channel_point: point.into(),
        peer: peer.clone(),
        capacity: 400_000,
        public: None,
        taproot: None,
    };
    // Two closes recorded from the node: one paid your wallet (a cooperative close), one paid
    // a script that isn't yours (a force close).
    let coop_source = tx(&[OutPoint::null()], &[(A, 400_000)], Sequence::MAX);
    let coop_close = coop_source.compute_txid();
    let force_out = foreign();
    channels::store(
        &mut conn,
        &format!("02{}", "33".repeat(32)),
        &[
            close_row(&coop_close.to_string(), &format!("{}:0", "44".repeat(32))),
            close_row(
                &force_out.txid.to_string(),
                &format!("{}:0", "55".repeat(32)),
            ),
        ],
    )
    .unwrap();

    // The pending payment spends the cooperative close's coin (owned: address A).
    let coop_out = OutPoint::new(coop_close, 0);
    let pay = tx(&[coop_out], &[(X, 150_000), (C, 249_000)], Sequence::MAX);
    let resolved: HashMap<Outpoint, SpentOutput> = [(
        sync::outpoint_key(&coop_out),
        (400_000, Some(A.to_string())),
    )]
    .into();
    let pay = assemble(&pay, 0, 10, 140, &resolved, &owner).unwrap();
    assert_eq!(channel_of(&conn, &pay.txid, &pay.inputs).unwrap(), None);
    let tags = |p: &PendingTx| -> HashMap<String, ChannelTag> {
        let mut m = HashMap::new();
        if let Some(tag) = channel_of(&conn, &p.txid, &p.inputs).unwrap() {
            m.insert(p.txid.clone(), tag);
        }
        m
    };
    let order = ["W".to_string(), "X".to_string()];
    let sent = summaries(
        std::slice::from_ref(&pay),
        &order,
        None,
        Some(TypeFilter::Sent),
        &tags(&pay),
    )
    .unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].tx_type, sent[0].channel.is_none()),
        (TxType::Sent, true)
    );
    assert!(
        summaries(
            std::slice::from_ref(&pay),
            &order,
            None,
            Some(TypeFilter::Received),
            &tags(&pay)
        )
        .unwrap()
        .is_empty()
    );

    // The pending sweep spends the force close's output, which isn't yours.
    let sweep_tx = tx(&[force_out], &[(A, 299_000)], Sequence::MAX);
    let resolved: HashMap<Outpoint, SpentOutput> = [(
        sync::outpoint_key(&force_out),
        (300_000, Some(X.to_string())),
    )]
    .into();
    let sweep = assemble(&sweep_tx, 0, 20, 140, &resolved, &owner).unwrap();
    let tag = channel_of(&conn, &sweep.txid, &sweep.inputs)
        .unwrap()
        .unwrap();
    assert_eq!(tag.role, Role::Sweep);
    let received = summaries(
        std::slice::from_ref(&sweep),
        &order,
        None,
        Some(TypeFilter::Received),
        &tags(&sweep),
    )
    .unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(
        received[0].channel.as_ref().map(|c| c.role),
        Some(Role::Sweep)
    );
    assert!(
        summaries(
            std::slice::from_ref(&sweep),
            &order,
            None,
            Some(TypeFilter::Sent),
            &tags(&sweep)
        )
        .unwrap()
        .is_empty()
    );
}

// Depth: 1 with confirmed parents, +1 per pending parent, 2 for an untracked unconfirmed
// parent, saturating just past the limit (Bitcoin Core's default cluster limit, 64).
#[test]
fn depths_follow_unconfirmed_chains_and_saturate() {
    let mut chain = vec![tx(&[foreign()], &[(A, 100)], Sequence::MAX)];
    for _ in 0..69 {
        let parent = OutPoint::new(chain.last().unwrap().compute_txid(), 0);
        chain.push(tx(&[parent], &[(A, 100)], Sequence::MAX));
    }
    let orphan = tx(
        &[OutPoint::new(foreign().txid, 3)],
        &[(A, 1)],
        Sequence::MAX,
    );
    let mut map: BTreeMap<String, (&Transaction, i64)> = chain
        .iter()
        .enumerate()
        .map(|(i, t)| {
            (
                t.compute_txid().to_string(),
                (t, if i == 0 { 0 } else { -1 }),
            )
        })
        .collect();
    map.insert(orphan.compute_txid().to_string(), (&orphan, -1));
    let d = depths(&map);
    let of = |t: &Transaction| d[&t.compute_txid().to_string()];
    assert_eq!(
        (of(&chain[0]), of(&chain[1]), of(&chain[24]), of(&chain[25])),
        (1, 2, 25, 26)
    );
    assert_eq!(
        (of(&chain[63]), of(&chain[64]), of(&chain[69])),
        (64, 65, 65) // saturated past 64
    );
    assert_eq!(of(&orphan), 2);
}

// Under a wallet filter a pending row shows that wallet's amount, not the net of all wallets.
#[test]
fn a_filtered_pending_row_shows_that_wallets_net() {
    let two = |address: &str| match address {
        A => Some(("W".to_string(), 0, 0)),
        X => Some(("V".to_string(), 0, 1)),
        _ => None,
    };
    let t = tx(&[foreign()], &[(A, 5_000), (X, 900)], Sequence::MAX);
    let p = assemble(&t, 0, 1, 140, &HashMap::new(), &two).unwrap();
    let order = ["W".to_string(), "V".to_string()];
    let net = |wallet| {
        summaries(
            std::slice::from_ref(&p),
            &order,
            wallet,
            None,
            &HashMap::new(),
        )
        .unwrap()[0]
            .net
    };
    assert_eq!(
        (net(None), net(Some("W")), net(Some("V"))),
        (5_900, 5_000, 900)
    );
}

// The fee is known only when every input is: a partly known sum is not a fee. Zero is a fee.
#[test]
fn a_partly_known_input_sum_is_no_fee_and_zero_is_one() {
    let coin = foreign();
    let other = OutPoint::new(coin.txid, 8);
    let known: HashMap<Outpoint, SpentOutput> =
        [(sync::outpoint_key(&coin), (10_000, Some(A.to_string())))].into();
    let t = tx(&[coin, other], &[(X, 6_000)], Sequence::MAX);
    assert_eq!(assemble(&t, 0, 1, 140, &known, &owner).unwrap().fee, None);
    let free = tx(&[coin], &[(X, 10_000)], Sequence::MAX);
    assert_eq!(
        assemble(&free, 0, 1, 140, &known, &owner).unwrap().fee,
        Some(0)
    );
}
