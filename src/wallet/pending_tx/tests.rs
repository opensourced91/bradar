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

// Depth: 1 with confirmed parents, +1 per pending parent, 2 for an untracked unconfirmed
// parent, saturating just past the limit.
#[test]
fn depths_follow_unconfirmed_chains_and_saturate() {
    let mut chain = vec![tx(&[foreign()], &[(A, 100)], Sequence::MAX)];
    for _ in 0..30 {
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
    assert_eq!((of(&chain[0]), of(&chain[1]), of(&chain[24])), (1, 2, 25));
    assert_eq!((of(&chain[25]), of(&chain[30])), (26, 26)); // saturated
    assert_eq!(of(&orphan), 2);
}
