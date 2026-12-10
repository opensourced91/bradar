use super::*;

fn a(chain: u32) -> Option<Owner<'static>> {
    Some(Owner {
        wallet_id: "A",
        chain,
    })
}
fn b(chain: u32) -> Option<Owner<'static>> {
    Some(Owner {
        wallet_id: "B",
        chain,
    })
}
fn input(value: i64, owner: Option<Owner<'static>>) -> Input<'static> {
    Input {
        value: Some(value),
        owner,
        from_your_spend: true,
    }
}
fn output(value: i64, owner: Option<Owner<'static>>) -> Output<'static> {
    Output { value, owner }
}
fn nets(pairs: &[(&'static str, i64)]) -> BTreeMap<&'static str, i64> {
    pairs.iter().copied().collect()
}

#[test]
fn a_payment_to_you_is_received_without_a_fee() {
    let c = classify(
        &[input(10_000, None)],
        &[output(9_000, a(0)), output(800, None)],
        Some(200),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::Received);
    assert_eq!((c.net, c.nets.clone()), (9_000, nets(&[("A", 9_000)])));
    assert_eq!((c.fee, c.fee_shared), (None, false)); // the sender paid it
    assert_eq!(c.output_change, [false, false]);
}

// A coinbase input has no value and no owner: still Received.
#[test]
fn a_coinbase_to_you_is_received() {
    let coinbase = Input {
        value: None,
        owner: None,
        from_your_spend: false,
    };
    let c = classify(&[coinbase], &[output(625_000_000, a(0))], None).unwrap();
    assert_eq!(
        (c.tx_type, c.net, c.fee),
        (TxType::Received, 625_000_000, None)
    );
}

// Spending from A, paying someone, change back to A: Sent; the change is flagged; the whole
// fee is yours.
#[test]
fn a_payment_with_change_is_sent() {
    let c = classify(
        &[input(50_000, a(0))],
        &[output(30_000, None), output(19_000, a(1))],
        Some(1_000),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::Sent);
    assert_eq!(c.net, -31_000); // payment + fee
    assert_eq!((c.fee, c.fee_shared), (Some(1_000), false));
    assert_eq!(c.output_change, [false, true]);
    assert_eq!(c.input_change, [false]);
}

// Inputs from A, a payment out, change to B: Sent overall; each wallet keeps its own net, and
// the all-wallets net is their sum.
#[test]
fn inputs_from_one_wallet_with_change_to_another_is_sent() {
    let c = classify(
        &[input(50_000, a(1))],
        &[output(30_000, None), output(19_000, b(1))],
        Some(1_000),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::Sent);
    assert_eq!(c.nets, nets(&[("A", -50_000), ("B", 19_000)]));
    assert_eq!(c.net, -31_000);
    assert_eq!(c.net_for(Some("A")), -50_000);
    assert_eq!(c.net_for(Some("B")), 19_000);
    assert_eq!(c.net_for(None), -31_000);
    assert_eq!(c.net_for(Some("C")), 0); // not involved
    assert_eq!(c.input_change, [true]); // it spent a change coin of A
    assert_eq!(c.output_change, [false, true]);
}

// Payjoin: you and the sender both contribute inputs; you end up with more than you put in.
// Owned inputs + an external output, but net ≥ 0 → Received; the fee is shown and shared.
#[test]
fn a_payjoin_with_a_positive_net_is_received_and_the_fee_shared() {
    let c = classify(
        &[input(20_000, a(0)), input(100_000, None)],
        &[output(30_000, a(0)), output(89_000, None)],
        Some(1_000),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::Received);
    assert_eq!(c.net, 10_000);
    assert_eq!((c.fee, c.fee_shared), (Some(1_000), true));
}

// A net of exactly 0 with an external output is not "Sent" either.
#[test]
fn a_zero_net_with_an_external_output_is_received() {
    let c = classify(
        &[input(5_000, a(0)), input(1_000, None)],
        &[output(5_000, a(0)), output(800, None)],
        Some(200),
    )
    .unwrap();
    assert_eq!((c.tx_type, c.net), (TxType::Received, 0));
}

#[test]
fn a_consolidation_within_one_wallet_is_to_yourself() {
    let c = classify(
        &[input(10_000, a(0)), input(5_000, a(1))],
        &[output(14_000, a(0))],
        Some(1_000),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::ToYourself);
    assert_eq!((c.net, c.fee, c.fee_shared), (-1_000, Some(1_000), false));
    assert_eq!(c.input_change, [false, true]);
}

#[test]
fn a_move_from_one_wallet_to_another_is_between_wallets() {
    let c = classify(
        &[input(10_000, a(0))],
        &[output(7_000, b(0)), output(2_000, a(1))],
        Some(1_000),
    )
    .unwrap();
    assert_eq!(c.tx_type, TxType::BetweenWallets);
    assert_eq!(c.nets, nets(&[("A", -8_000), ("B", 7_000)]));
    assert_eq!(c.net, -1_000); // only the fee left your wallets
    assert_eq!(c.output_change, [false, true]);
}

// The type is decided on the whole tx: filtering to the receiving wallet changes the amount,
// never the type (a caller only reads `net_for`; `tx_type` has no wallet input at all).
#[test]
fn the_amount_follows_the_filter_but_the_type_does_not() {
    let c = classify(&[input(10_000, a(0))], &[output(9_000, b(0))], Some(1_000)).unwrap();
    assert_eq!(c.tx_type, TxType::BetweenWallets);
    assert_eq!(
        (c.net_for(Some("B")), c.net_for(Some("A")), c.net_for(None)),
        (9_000, -10_000, -1_000)
    );
}

// Change needs a spend of yours: a stranger paying your change address isn't "change".
#[test]
fn an_output_to_your_change_chain_is_change_only_when_you_spent() {
    let c = classify(&[input(10_000, None)], &[output(9_000, a(1))], Some(1_000)).unwrap();
    assert_eq!(c.output_change, [false]);
}

// D44: the same rule for the coin when it is spent — a coin a stranger paid to your
// change chain is not change as an input either; one your own spend made is.
#[test]
fn an_input_is_change_only_when_its_coin_was_made_by_your_spend() {
    let from_stranger = Input {
        from_your_spend: false,
        ..input(9_000, a(1))
    };
    let c = classify(
        &[from_stranger, input(5_000, a(1))],
        &[output(13_000, None)],
        None,
    )
    .unwrap();
    assert_eq!(c.input_change, [false, true]);
    assert!(is_change(Some(CHANGE_CHAIN), true));
    assert!(!is_change(Some(0), true) && !is_change(None, true));
    assert!(!is_change(Some(CHANGE_CHAIN), false));
}

#[test]
fn an_owned_input_without_a_value_or_an_overflow_is_an_error() {
    let unknown = Input {
        value: None,
        owner: a(0),
        from_your_spend: false,
    };
    assert!(classify(&[unknown], &[], None).is_err());
    let huge = [output(i64::MAX, a(0)), output(1, a(0))];
    assert!(classify(&[], &huge, None).is_err());
    let split = [output(i64::MAX, a(0)), output(1, b(0))]; // each wallet fine, the sum isn't
    assert!(classify(&[], &split, None).is_err());
}
