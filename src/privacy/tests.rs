//! Unit tests for the privacy module: every heuristic on hand-built views (positive and
//! negative), the replacement and ordering rules of `analyze`, the JSON shape, and the
//! `HistoryIndex` built from a real (temporary) store.

use super::heuristics::{
    self, COINJOIN_MAX_RATIO, COINJOIN_MIN_EQUAL, PAYOUT_MIN_OUTPUTS, ROUND_SATS,
    WABISABI_MIN_COINS, WHIRLPOOL_POOLS, detect_coinjoin,
};
use super::*;
use crate::wallet::transactions::{InputView, OutputView};
use bitcoin::hashes::Hash;
use bitcoin::{
    Address, Network, PubkeyHash, ScriptBuf, ScriptHash, WPubkeyHash, WScriptHash, WitnessProgram,
    WitnessVersion,
};
use serde_json::json;

// BIP84 test-vector account xpub (public test data, never a real wallet).
const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

/// Three wallet ids.
pub(super) const W: &str = "wallet1a";
pub(super) const W2: &str = "wallet2b";
pub(super) const W3: &str = "wallet3c";

/// A mainnet address of script type `kind` (`'w'` p2wpkh, `'t'` p2tr, `'s'` p2wsh, `'h'` p2sh,
/// `'l'` p2pkh), distinct per `tag`. Nobody's keys: just well-formed programs.
pub(super) fn addr(kind: char, tag: u8) -> String {
    let script = match kind {
        'w' => ScriptBuf::new_p2wpkh(&WPubkeyHash::from_byte_array([tag; 20])),
        't' => ScriptBuf::new_witness_program(
            &WitnessProgram::new(WitnessVersion::V1, &[tag; 32]).unwrap(),
        ),
        's' => ScriptBuf::new_p2wsh(&WScriptHash::from_byte_array([tag; 32])),
        'h' => ScriptBuf::new_p2sh(&ScriptHash::from_byte_array([tag; 20])),
        'l' => ScriptBuf::new_p2pkh(&PubkeyHash::from_byte_array([tag; 20])),
        _ => panic!("unknown kind {kind}"),
    };
    Address::from_script(&script, Network::Bitcoin)
        .unwrap()
        .to_string()
}

/// Who owns a row: `Some((wallet, chain))`, `None` = external.
pub(super) type Who = Option<(&'static str, u32)>;

/// A transaction's rows, as the detail endpoint loads them. Owns its strings; `view()` lends
/// them out — the `'_` in `TxView<'_>` is the borrow of `self`.
#[derive(Default)]
struct Tx {
    ins: Vec<InputView>,
    outs: Vec<OutputView>,
}

impl Tx {
    fn input(mut self, value: Option<i64>, address: Option<String>, who: Who) -> Self {
        let vin = u32::try_from(self.ins.len()).unwrap();
        self.ins.push(InputView {
            vin,
            prev_txid: format!("{:02x}", vin + 1).repeat(32),
            prev_vout: 0,
            value,
            address,
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            from_your_spend: false,
            path: who.map(|(_, chain)| (chain, 0)),
            chain: who.map_or(0, |(_, chain)| chain),
            sequence: None,
            low_r: None,
        });
        self
    }

    fn output(mut self, value: i64, address: Option<String>, who: Who) -> Self {
        let vout = u32::try_from(self.outs.len()).unwrap();
        self.outs.push(OutputView {
            vout,
            value,
            address,
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            path: who.map(|(_, chain)| (chain, 0)),
            chain: who.map_or(0, |(_, chain)| chain),
        });
        self
    }

    fn view(&self) -> TxView<'_> {
        TxView::new(&self.ins, &self.outs)
    }
}

pub(super) const MINE: Who = Some((W, 0));
pub(super) const MY_CHANGE: Who = Some((W, 1));
pub(super) const EXT: Who = None;

pub(super) fn settings() -> Settings {
    Settings {
        dust_threshold_sats: 1_000,
    }
}

fn no_index() -> HistoryIndex {
    HistoryIndex::default()
}

fn index_with(receives: &[(&str, u32)]) -> HistoryIndex {
    HistoryIndex::new(
        receives.iter().map(|(a, n)| (a.to_string(), *n)).collect(),
        HashMap::new(),
    )
}

fn kinds(findings: &[Finding]) -> Vec<&FindingKind> {
    findings.iter().map(|f| &f.kind).collect()
}

/// The common spend: one coin of yours (50,000) → 30,000 to a payee + 19,000 change, all
/// p2wpkh. Its fee is 1,000.
fn simple_spend() -> Tx {
    Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 0xaa)), EXT)
        .output(19_000, Some(addr('w', 2)), MY_CHANGE)
}

// ---------- the types ----------

#[test]
fn levels_are_ordered_and_max_is_the_most_serious() {
    assert!(Level::Note < Level::Caution && Level::Caution < Level::Exposed);
    let levels = [Level::Caution, Level::Note, Level::Exposed];
    assert_eq!(levels.iter().copied().max(), Some(Level::Exposed));
    assert_eq!(std::iter::empty::<Level>().max(), None); // no findings → no level
}

#[test]
fn a_finding_serializes_as_flat_tagged_json() {
    let f = Finding {
        kind: FindingKind::AddressReuse {
            address: "bc1qexample".into(),
            times: 3,
        },
        level: Level::Exposed,
        outputs: vec![1],
        inputs: vec![],
    };
    assert_eq!(
        serde_json::to_value(&f).unwrap(),
        json!({"kind": "address_reuse", "address": "bc1qexample", "times": 3,
               "level": "exposed", "outputs": [1], "inputs": []})
    );
    let change = Finding {
        kind: FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::RoundPayment, ChangeReason::UnnecessaryInput],
        },
        level: Level::Caution,
        outputs: vec![2],
        inputs: vec![],
    };
    assert_eq!(
        serde_json::to_value(&change).unwrap(),
        json!({"kind": "change_identifiable", "reasons": ["round_payment", "unnecessary_input"],
               "level": "caution", "outputs": [2], "inputs": []})
    );
    let mixed = FindingKind::CoinjoinMixed {
        coinjoin: CoinjoinKind::Wabisabi,
        equal_outputs: 7,
    };
    assert_eq!(
        serde_json::to_value(&mixed).unwrap(),
        json!({"kind": "coinjoin_mixed", "coinjoin": "wabisabi", "equal_outputs": 7})
    );
    let script = FindingKind::ScriptFingerprint {
        script: WalletScript::NestedSegwit,
    };
    assert_eq!(
        serde_json::to_value(&script).unwrap(),
        json!({"kind": "script_fingerprint", "script": "nested_segwit"})
    );
    let together = FindingKind::SourcesTogether {
        sources: vec!["exchange-a".into(), "exchange-b".into()],
    };
    assert_eq!(
        serde_json::to_value(&together).unwrap(),
        json!({"kind": "sources_together", "sources": ["exchange-a", "exchange-b"]})
    );
    let deposit = FindingKind::NonKycDeposit {
        sources: vec!["exchange-a".into()],
        non_kyc: 2,
    };
    assert_eq!(
        serde_json::to_value(&deposit).unwrap(),
        json!({"kind": "non_kyc_deposit", "sources": ["exchange-a"], "non_kyc": 2})
    );
    let named = FindingKind::KycMerge {
        kyc: 1,
        non_kyc: 2,
        sources: vec!["exchange-a".into()],
    };
    assert_eq!(
        serde_json::to_value(&named).unwrap(),
        json!({"kind": "kyc_merge", "kyc": 1, "non_kyc": 2, "sources": ["exchange-a"]})
    );
}

#[test]
fn script_type_comes_from_the_address() {
    for (kind, expected) in [
        ('w', ScriptType::P2wpkh),
        ('t', ScriptType::P2tr),
        ('s', ScriptType::P2wsh),
        ('h', ScriptType::P2sh),
        ('l', ScriptType::P2pkh),
    ] {
        assert_eq!(ScriptType::of(Some(&addr(kind, 7))), expected, "{kind}");
    }
    assert_eq!(ScriptType::of(None), ScriptType::Unknown);
    assert_eq!(ScriptType::of(Some("not an address")), ScriptType::Unknown);
}

// ---------- deposits to a KYC source (D67 §2) ----------

#[test]
fn is_deposit_needs_a_kyc_tag_a_spend_and_an_external_output() {
    use crate::labels::Origin;
    use std::collections::HashSet;
    let fundings = HashSet::new();
    let tx = simple_spend();
    let view = tx.view();
    assert!(is_deposit("tx", &view, Some(Origin::Kyc), &fundings));
    assert!(!is_deposit("tx", &view, None, &fundings), "no tag");
    assert!(
        !is_deposit("tx", &view, Some(Origin::NonKyc), &fundings),
        "non-KYC tag"
    );
    assert!(
        !is_deposit("tx", &view, Some(Origin::Unknown), &fundings),
        "KYC contradicted by #nokyc"
    );
    // A payment to yourself: every output is yours.
    let own = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(20_000, Some(addr('w', 2)), MY_CHANGE)
        .output(29_000, Some(addr('w', 3)), MINE);
    assert!(!is_deposit("tx", &own.view(), Some(Origin::Kyc), &fundings));
    // A withdrawal: none of your coins is spent.
    let received = Tx::default()
        .input(Some(50_000), Some(addr('w', 0xa0)), EXT)
        .output(49_000, Some(addr('w', 4)), MINE);
    assert!(!is_deposit(
        "tx",
        &received.view(),
        Some(Origin::Kyc),
        &fundings
    ));
    // A coinjoin is never a deposit.
    let mut pool = Tx::default();
    for n in 0..5u8 {
        pool = pool.input(
            Some(1_000_500),
            Some(addr('w', 0x40 + n)),
            if n == 0 { MINE } else { EXT },
        );
    }
    for n in 0..5u8 {
        pool = pool.output(
            1_000_000,
            Some(addr('w', 0x80 + n)),
            if n == 0 { MINE } else { EXT },
        );
    }
    assert!(detect_coinjoin(&pool.view()).is_some());
    assert!(!is_deposit(
        "tx",
        &pool.view(),
        Some(Origin::Kyc),
        &fundings
    ));
    // A channel opening of your own node is never a deposit.
    let funding = simple_spend();
    let view = funding.view();
    let fundings = HashSet::from(["channel-open".to_string()]);
    assert!(!is_deposit(
        "channel-open",
        &view,
        Some(Origin::Kyc),
        &fundings
    ));
}

#[test]
fn the_view_borrows_the_rows_and_marks_unknowns() {
    let tx = Tx::default()
        .input(None, None, EXT)
        .output(-5, Some(addr('w', 1)), MY_CHANGE);
    let view = tx.view();
    assert_eq!(view.inputs[0].value, None);
    assert_eq!(view.inputs[0].script, ScriptType::Unknown);
    assert_eq!(view.outputs[0].value, None); // a negative value is never trusted
    assert_eq!(
        view.outputs[0].owned,
        Some(Owned {
            wallet: W,
            chain: 1
        })
    );
    // The address in the view IS the row's string — borrowed, not copied.
    assert!(std::ptr::eq(
        view.outputs[0].address.unwrap(),
        tx.outs[0].address.as_deref().unwrap()
    ));
    assert!(!view.coinbase);
}

#[test]
fn wallet_script_reads_the_descriptor_structure() {
    let parse = |d: String| Descriptor::<DescriptorPublicKey>::from_str(&d).unwrap();
    let [a, b, c] = [0, 1, 2].map(|k| format!("{XPUB}/{k}/<0;1>/*"));
    let single = format!("{XPUB}/<0;1>/*");
    assert_eq!(wallet_script(&parse(format!("wpkh({single})"))), None);
    assert_eq!(wallet_script(&parse(format!("tr({single})"))), None);
    assert_eq!(wallet_script(&parse(format!("pkh({single})"))), None);
    assert_eq!(
        wallet_script(&parse(format!("sh(wpkh({single}))"))),
        Some(WalletScript::NestedSegwit)
    );
    for multi in [
        format!("wsh(sortedmulti(2,{a},{b},{c}))"),
        format!("sh(wsh(multi(2,{a},{b},{c})))"),
        format!("sh(sortedmulti(2,{a},{b}))"),
    ] {
        assert_eq!(
            wallet_script(&parse(multi.clone())),
            Some(WalletScript::Multisig),
            "{multi}"
        );
    }
    // Taproot multi_a: the D35 vector's descriptor.
    let v = crate::testing::multisig_vectors::core();
    let tr = &v.get("tr_multi_a").descriptor;
    assert_eq!(
        wallet_script(&parse(tr.clone())),
        Some(WalletScript::Multisig)
    );
}

// ---------- address reuse ----------

#[test]
fn address_reuse_flags_an_owned_address_that_received_more_than_once() {
    let reused = addr('w', 2);
    let tx = simple_spend();
    let ix = index_with(&[(&reused, 3), (&addr('w', 1), 1)]);
    let found = heuristics::address_reuse(&tx.view(), &ix, &settings());
    assert_eq!(
        found,
        vec![Finding {
            kind: FindingKind::AddressReuse {
                address: reused,
                times: 3
            },
            level: Level::Exposed,
            outputs: vec![1],
            inputs: vec![],
        }]
    );
}

#[test]
fn address_reuse_points_at_inputs_too_and_ignores_others() {
    let mine = addr('w', 1);
    let payee = addr('w', 0xaa);
    let tx = simple_spend();
    // The payee "received" 9 times — not ours: never counted, never reported. Ours: twice.
    let ix = index_with(&[(&mine, 2), (&payee, 9)]);
    let found = heuristics::address_reuse(&tx.view(), &ix, &settings());
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].inputs.clone(), found[0].outputs.clone()),
        (vec![0], vec![])
    );
    // Received once, or not counted at all → nothing.
    assert!(
        heuristics::address_reuse(&tx.view(), &index_with(&[(&mine, 1)]), &settings()).is_empty()
    );
    assert!(heuristics::address_reuse(&tx.view(), &no_index(), &settings()).is_empty());
}

// ---------- merged coins, consolidation ----------

#[test]
fn merged_coins_is_caution_for_one_wallet_and_exposed_across_wallets() {
    let one = Tx::default()
        .input(Some(10_000), Some(addr('w', 1)), MINE)
        .input(Some(20_000), Some(addr('w', 2)), MINE)
        .output(25_000, Some(addr('w', 0xaa)), EXT)
        .output(4_000, Some(addr('w', 3)), MY_CHANGE);
    let found = heuristics::merged_coins(&one.view(), &no_index(), &settings());
    assert_eq!(
        found,
        vec![Finding {
            kind: FindingKind::MergedCoins {
                count: 2,
                wallets: vec![W.into()]
            },
            level: Level::Caution,
            outputs: vec![],
            inputs: vec![0, 1],
        }]
    );
    let two = Tx::default()
        .input(Some(10_000), Some(addr('w', 1)), MINE)
        .input(Some(20_000), Some(addr('t', 2)), Some((W2, 0)))
        .input(Some(5_000), Some(addr('w', 9)), EXT)
        .output(34_000, Some(addr('w', 0xaa)), EXT);
    let found = heuristics::merged_coins(&two.view(), &no_index(), &settings());
    assert_eq!(found[0].level, Level::Exposed);
    assert_eq!(
        found[0].kind,
        FindingKind::MergedCoins {
            count: 2,
            wallets: vec![W.into(), W2.into()]
        }
    );
    assert_eq!(found[0].inputs, vec![0, 1]); // the external input isn't yours
    // One coin of yours: nothing merged.
    assert!(heuristics::merged_coins(&simple_spend().view(), &no_index(), &settings()).is_empty());
}

#[test]
fn consolidation_needs_three_coins_and_one_owned_output_and_supersedes_merged_coins() {
    let consolidate = |n: usize, out: Who| {
        let mut tx = Tx::default();
        for i in 0..n {
            tx = tx.input(
                Some(10_000),
                Some(addr('w', u8::try_from(i).unwrap() + 1)),
                MINE,
            );
        }
        tx.output(
            10_000 * i64::try_from(n).unwrap() - 500,
            Some(addr('w', 0x40)),
            out,
        )
    };
    let three = consolidate(3, MINE);
    assert_eq!(
        heuristics::consolidation(&three.view(), &no_index(), &settings()),
        vec![Finding {
            kind: FindingKind::Consolidation { count: 3 },
            level: Level::Caution,
            outputs: vec![0],
            inputs: vec![0, 1, 2],
        }]
    );
    // analyze: the consolidation replaces the merged-coins finding.
    let all = analyze(&three.view(), &no_index(), &settings());
    assert_eq!(kinds(&all), vec![&FindingKind::Consolidation { count: 3 }]);
    // Two coins: merged, not a consolidation. To someone else: a payment, not a consolidation.
    let two = consolidate(2, MINE);
    assert!(heuristics::consolidation(&two.view(), &no_index(), &settings()).is_empty());
    assert!(matches!(
        kinds(&analyze(&two.view(), &no_index(), &settings()))[..],
        [FindingKind::MergedCoins { count: 2, .. }]
    ));
    let paid_out = consolidate(3, EXT);
    assert!(heuristics::consolidation(&paid_out.view(), &no_index(), &settings()).is_empty());
    // Two outputs: not a consolidation.
    let split = consolidate(3, MINE).output(100, Some(addr('w', 0x41)), MINE);
    assert!(heuristics::consolidation(&split.view(), &no_index(), &settings()).is_empty());
}

// ---------- change identifiable ----------

fn change_reasons(tx: &Tx, ix: &HistoryIndex) -> Option<(Vec<ChangeReason>, Vec<u32>)> {
    let found = heuristics::change_identifiable(&tx.view(), ix, &settings());
    match &found[..] {
        [] => None,
        [
            Finding {
                kind: FindingKind::ChangeIdentifiable { reasons },
                level: Level::Caution,
                outputs,
                ..
            },
        ] => Some((reasons.clone(), outputs.clone())),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn change_by_round_payment() {
    // 30,000 is round, 19,000 isn't; all p2wpkh, so the script type says nothing.
    assert_eq!(
        change_reasons(&simple_spend(), &no_index()),
        Some((vec![ChangeReason::RoundPayment], vec![1]))
    );
}

#[test]
fn change_by_script_type() {
    // Taproot coins, a p2wpkh payee, the change back to Taproot; neither amount is round.
    let tx = Tx::default()
        .input(Some(200_000), Some(addr('t', 1)), MINE)
        .output(123_456, Some(addr('w', 0xaa)), EXT)
        .output(75_544, Some(addr('t', 2)), MY_CHANGE);
    assert_eq!(
        change_reasons(&tx, &no_index()),
        Some((vec![ChangeReason::ScriptType], vec![1]))
    );
    // The change first, the payment second: the pick follows the output, not the position.
    let swapped = Tx::default()
        .input(Some(200_000), Some(addr('t', 1)), MINE)
        .output(75_544, Some(addr('t', 2)), MY_CHANGE)
        .output(123_456, Some(addr('w', 0xaa)), EXT);
    assert_eq!(
        change_reasons(&swapped, &no_index()),
        Some((vec![ChangeReason::ScriptType], vec![0]))
    );
}

#[test]
fn change_by_unnecessary_input() {
    // Inputs 60,000 + 50,000; outputs 101,234 (payment) and 7,766 (change), neither round. The
    // change is below the smallest input; the payment isn't.
    let tx = Tx::default()
        .input(Some(60_000), Some(addr('w', 1)), MINE)
        .input(Some(50_000), Some(addr('w', 2)), MINE)
        .output(101_234, Some(addr('w', 0xaa)), EXT)
        .output(7_766, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(
        change_reasons(&tx, &no_index()),
        Some((vec![ChangeReason::UnnecessaryInput], vec![1]))
    );
}

#[test]
fn change_by_reused_address_and_several_reasons_at_once() {
    // The change goes back to the input's own address: reused. 40,000 is round, too.
    let back = addr('w', 1);
    let tx = Tx::default()
        .input(Some(50_000), Some(back.clone()), MINE)
        .output(40_000, Some(addr('w', 0xaa)), EXT)
        .output(9_000, Some(back.clone()), MINE);
    assert_eq!(
        change_reasons(&tx, &no_index()),
        Some((
            vec![ChangeReason::RoundPayment, ChangeReason::ReusedAddress],
            vec![1]
        ))
    );
    // A fresh change address that received in another tx too (the index says 2).
    let other = addr('w', 4);
    let tx = Tx::default()
        .input(Some(70_000), Some(addr('w', 1)), MINE)
        .input(Some(30_000), Some(addr('w', 2)), MINE)
        .output(80_000, Some(addr('w', 0xaa)), EXT)
        .output(19_000, Some(other.clone()), MY_CHANGE);
    assert_eq!(
        change_reasons(&tx, &index_with(&[(&other, 2)])),
        Some((
            vec![
                ChangeReason::RoundPayment,
                ChangeReason::UnnecessaryInput,
                ChangeReason::ReusedAddress
            ],
            vec![1]
        ))
    );
}

#[test]
fn change_heuristics_pointing_at_the_wrong_output_stay_silent() {
    // The change is the round one (20,000) and the payment isn't: "round payment" would pick
    // the payment. The observer would be wrong about you → nothing.
    let wrong = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(29_000, Some(addr('w', 0xaa)), EXT)
        .output(20_000, Some(addr('w', 2)), MY_CHANGE);
    assert_eq!(change_reasons(&wrong, &no_index()), None);
    // Disagreement: the script type picks the change (Taproot), the round amount the payment.
    let split = Tx::default()
        .input(Some(200_000), Some(addr('t', 1)), MINE)
        .output(123_456, Some(addr('w', 0xaa)), EXT)
        .output(70_000, Some(addr('t', 2)), MY_CHANGE);
    assert_eq!(change_reasons(&split, &no_index()), None);
    // Nothing picks: both round, same script type, one input.
    let none = Tx::default()
        .input(Some(50_100), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 0xaa)), EXT)
        .output(20_000, Some(addr('w', 2)), MY_CHANGE);
    assert_eq!(change_reasons(&none, &no_index()), None);
}

#[test]
fn change_needs_a_spend_with_one_change() {
    // Received: no input of yours.
    let received = Tx::default()
        .input(Some(50_000), Some(addr('w', 9)), EXT)
        .output(30_000, Some(addr('w', 1)), MINE)
        .output(19_000, Some(addr('w', 0xaa)), EXT);
    assert_eq!(change_reasons(&received, &no_index()), None);
    // To yourself: no external output; the single change-chain output is the change.
    let internal = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 2)), MINE)
        .output(19_000, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(
        change_reasons(&internal, &no_index()),
        Some((vec![ChangeReason::RoundPayment], vec![1]))
    );
    // Two owned outputs + an external one: the change chain decides which is the change.
    let both = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 0xaa)), EXT)
        .output(50_000, Some(addr('w', 2)), MINE)
        .output(19_000, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(
        change_reasons(&both, &no_index()),
        Some((vec![ChangeReason::RoundPayment], vec![2]))
    );
    // Two owned outputs, neither on the change chain: no single change → nothing.
    let unclear = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 0xaa)), EXT)
        .output(50_000, Some(addr('w', 2)), MINE)
        .output(19_000, Some(addr('w', 3)), MINE);
    assert_eq!(change_reasons(&unclear, &no_index()), None);
}

#[test]
fn a_move_between_your_own_wallets_needs_one_change_output() {
    // One change-chain output among your outputs: the move's change is identifiable.
    let one_change = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 2)), Some((W2, 0)))
        .output(19_000, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(
        change_reasons(&one_change, &no_index()),
        Some((vec![ChangeReason::RoundPayment], vec![1]))
    );
    // Two change-chain outputs: the app can't tell which one is the change.
    let two_change = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(60_000, Some(addr('w', 2)), MY_CHANGE)
        .output(39_000, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(change_reasons(&two_change, &no_index()), None);
    // No output on the change chain: no change is known.
    let no_change = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(60_000, Some(addr('w', 2)), MINE)
        .output(39_000, Some(addr('w', 3)), Some((W2, 0)));
    assert_eq!(change_reasons(&no_change, &no_index()), None);
    // Three of your wallets: input from one, the payment in the second, the change in the third.
    let three = Tx::default()
        .input(Some(100_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 2)), Some((W2, 0)))
        .output(19_000, Some(addr('w', 3)), Some((W3, 1)));
    assert_eq!(
        change_reasons(&three, &no_index()),
        Some((vec![ChangeReason::RoundPayment], vec![1]))
    );
    // A consolidation (three inputs, one owned output): a consolidation, not a change.
    let consolidation = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .input(Some(40_000), Some(addr('w', 2)), MINE)
        .input(Some(30_000), Some(addr('w', 3)), MINE)
        .output(118_000, Some(addr('w', 4)), MINE);
    assert_eq!(change_reasons(&consolidation, &no_index()), None);
    assert_eq!(
        kinds(&analyze(&consolidation.view(), &no_index(), &settings())),
        vec![&FindingKind::Consolidation { count: 3 }]
    );
}

#[test]
fn unknown_values_and_addresses_never_produce_a_change_finding() {
    // An external input of unknown value: "unnecessary input" can't run (it would otherwise
    // pick the 7,766 output); nothing else picks.
    let tx = Tx::default()
        .input(Some(60_000), Some(addr('w', 1)), MINE)
        .input(None, None, EXT)
        .output(101_234, Some(addr('w', 0xaa)), EXT)
        .output(7_766, Some(addr('w', 3)), MY_CHANGE);
    assert_eq!(change_reasons(&tx, &no_index()), None);
    // An output without an address: the script type can't run (it would pick the Taproot one).
    let tx = Tx::default()
        .input(Some(200_000), Some(addr('t', 1)), MINE)
        .output(123_456, None, EXT)
        .output(75_544, Some(addr('t', 2)), MY_CHANGE);
    assert_eq!(change_reasons(&tx, &no_index()), None);
    // And the whole analysis of an all-unknown received tx is empty.
    let blank = Tx::default()
        .input(None, None, EXT)
        .output(5_000, Some(addr('w', 1)), MINE);
    assert!(analyze(&blank.view(), &no_index(), &settings()).is_empty());
}

#[test]
fn round_means_a_multiple_of_ten_thousand_sats() {
    assert_eq!(ROUND_SATS, 10_000);
    // 0.0003 BTC is round; 0.00031 isn't.
    let tx = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(31_000, Some(addr('w', 0xaa)), EXT)
        .output(18_000, Some(addr('w', 2)), MY_CHANGE);
    assert_eq!(change_reasons(&tx, &no_index()), None); // neither is round
}

// ---------- dust ----------

#[test]
fn dust_is_a_tiny_coin_from_someone_else() {
    let tx = Tx::default()
        .input(Some(10_000), Some(addr('w', 9)), EXT)
        .output(546, Some(addr('w', 1)), MINE)
        .output(9_000, Some(addr('w', 0xaa)), EXT);
    assert_eq!(
        heuristics::dust(&tx.view(), &no_index(), &settings()),
        vec![Finding {
            kind: FindingKind::Dust { value: 546 },
            level: Level::Caution,
            outputs: vec![0],
            inputs: vec![],
        }]
    );
    // At the threshold: not below it.
    let at = Tx::default()
        .input(Some(10_000), Some(addr('w', 9)), EXT)
        .output(1_000, Some(addr('w', 1)), MINE);
    assert!(heuristics::dust(&at.view(), &no_index(), &settings()).is_empty());
    // The setting decides.
    let higher = Settings {
        dust_threshold_sats: 2_000,
    };
    assert_eq!(heuristics::dust(&at.view(), &no_index(), &higher).len(), 1);
}

#[test]
fn no_dust_from_your_own_coins_or_a_coinbase() {
    // A tiny output of yours in a spend of yours is your change, not dust.
    let own = Tx::default()
        .input(Some(10_000), Some(addr('w', 1)), MINE)
        .output(9_000, Some(addr('w', 0xaa)), EXT)
        .output(500, Some(addr('w', 2)), MY_CHANGE);
    assert!(heuristics::dust(&own.view(), &no_index(), &settings()).is_empty());
    let mut mined = Tx::default()
        .input(None, None, EXT)
        .output(500, Some(addr('w', 1)), MINE);
    mined.ins[0].prev_txid = "0".repeat(64);
    assert!(mined.view().coinbase);
    assert!(heuristics::dust(&mined.view(), &no_index(), &settings()).is_empty());
}

// ---------- coinjoin ----------

/// A tx with `ins` external inputs (plus `owned_ins` of yours) and the given outputs
/// `(value, who)`; addresses don't matter here.
fn join(ins: usize, owned_ins: usize, outs: &[(i64, Who)]) -> Tx {
    let mut tx = Tx::default();
    for _ in 0..owned_ins {
        tx = tx.input(Some(1_000_100), None, MINE);
    }
    for _ in 0..ins {
        tx = tx.input(Some(1_000_100), None, EXT);
    }
    for (value, who) in outs {
        tx = tx.output(*value, None, *who);
    }
    tx
}

#[test]
fn whirlpool_five_by_five_at_a_pool_denomination() {
    assert_eq!(WHIRLPOOL_POOLS, [100_000, 1_000_000, 5_000_000, 50_000_000]);
    let mut outs = vec![(1_000_000, EXT); 5];
    outs[2].1 = MINE;
    let tx = join(4, 1, &outs);
    assert_eq!(
        detect_coinjoin(&tx.view()).map(|c| c.kind),
        Some(CoinjoinKind::Whirlpool)
    );
    assert_eq!(
        analyze(&tx.view(), &no_index(), &settings()),
        vec![Finding {
            kind: FindingKind::CoinjoinMixed {
                coinjoin: CoinjoinKind::Whirlpool,
                equal_outputs: 5
            },
            level: Level::Note,
            outputs: vec![2],
            inputs: vec![],
        }]
    );
    // Five equal outputs of another value: not Whirlpool — the generic rule still sees it.
    let mut odd = vec![(1_234_567, EXT); 5];
    odd[0].1 = MINE;
    assert_eq!(
        detect_coinjoin(&join(4, 1, &odd).view()).map(|c| c.kind),
        Some(CoinjoinKind::Generic)
    );
    // Six inputs: not Whirlpool's shape either.
    assert_ne!(
        detect_coinjoin(&join(5, 1, &outs).view()).map(|c| c.kind),
        Some(CoinjoinKind::Whirlpool)
    );
}

/// A WabiSabi-like round: `WABISABI_MIN_COINS` + 10 inputs; outputs `repeated` standard values
/// × 10 each, then 10 unique leftovers. One of yours among the 2nd value's, one leftover yours.
fn wabisabi_like(repeated: u64) -> Tx {
    let mut outs = Vec::new();
    for d in 0..repeated {
        for _ in 0..10 {
            outs.push((i64::try_from(100_000 * (d + 1)).unwrap(), EXT));
        }
    }
    for u in 0..10 {
        outs.push((7_777 + u, EXT));
    }
    outs[10].1 = MINE; // value 200,000, repeated 10 times
    let last = outs.len() - 1;
    outs[last].1 = MINE; // a unique leftover: toxic change
    join(WABISABI_MIN_COINS + 9, 1, &outs)
}

#[test]
fn wabisabi_rounds_mix_repeated_values_and_leave_unique_change_toxic() {
    let tx = wabisabi_like(5);
    let found = analyze(&tx.view(), &no_index(), &settings());
    assert_eq!(
        found,
        vec![
            Finding {
                kind: FindingKind::ToxicChange {
                    coinjoin: CoinjoinKind::Wabisabi
                },
                level: Level::Caution,
                outputs: vec![59],
                inputs: vec![],
            },
            Finding {
                kind: FindingKind::CoinjoinMixed {
                    coinjoin: CoinjoinKind::Wabisabi,
                    equal_outputs: 10
                },
                level: Level::Note,
                outputs: vec![10],
                inputs: vec![],
            },
        ]
    );
    // Four repeated values only: not WabiSabi's many denominations (the generic rule applies).
    assert_eq!(
        detect_coinjoin(&wabisabi_like(4).view()).map(|c| c.kind),
        Some(CoinjoinKind::Generic)
    );
}

#[test]
fn joinmarket_like_generic_coinjoin_suppresses_merged_coins_and_change() {
    assert_eq!(COINJOIN_MIN_EQUAL, 3);
    // Three makers + you (two coins of yours): 4 equal outputs of 500,000, one yours, and
    // change outputs — yours is 123,456.
    let tx = join(
        3,
        2,
        &[
            (500_000, EXT),
            (500_000, MINE),
            (500_000, EXT),
            (500_000, EXT),
            (320_000, EXT),
            (123_456, MY_CHANGE),
        ],
    );
    let found = analyze(&tx.view(), &no_index(), &settings());
    assert_eq!(
        kinds(&found),
        vec![
            &FindingKind::ToxicChange {
                coinjoin: CoinjoinKind::Generic
            },
            &FindingKind::CoinjoinMixed {
                coinjoin: CoinjoinKind::Generic,
                equal_outputs: 4
            },
        ]
    );
    assert_eq!(found[0].outputs, vec![5]);
    // Without the coinjoin rule, the same coins would read as merged.
    assert!(heuristics::merged_coins(&tx.view(), &no_index(), &settings()).is_empty());
    assert!(heuristics::change_identifiable(&tx.view(), &no_index(), &settings()).is_empty());
}

#[test]
fn three_equal_outputs_with_fewer_inputs_is_a_batch_not_a_coinjoin() {
    // An exchange's batched withdrawal: 2 inputs, 3 equal payouts (one to you).
    let tx = join(
        2,
        0,
        &[(50_000, MINE), (50_000, EXT), (50_000, EXT), (900_000, EXT)],
    );
    assert_eq!(detect_coinjoin(&tx.view()), None);
    assert!(heuristics::coinjoin(&tx.view(), &no_index(), &settings()).is_empty());
    // Enough inputs, but none of the equal outputs is yours: not flagged as your coinjoin.
    let theirs = join(
        3,
        0,
        &[(50_000, EXT), (50_000, EXT), (50_000, EXT), (7_000, MINE)],
    );
    assert_eq!(detect_coinjoin(&theirs.view()), None);
    // Two equal outputs only.
    let pair = join(3, 0, &[(50_000, MINE), (50_000, EXT), (7_000, EXT)]);
    assert_eq!(detect_coinjoin(&pair.view()), None);
}

// ---------- the stricter generic coinjoin rule (D52) ----------

/// A generic join: `ins` inputs of 1,000,100 (one of yours), `equal` outputs of 500,000 (one
/// yours) and `rest` other outputs — of distinct values, or all of one (`rest_same`) — every
/// address distinct.
fn join_of(ins: usize, equal: usize, rest: usize, rest_same: bool) -> Tx {
    let tag = |k: usize| u8::try_from(k).unwrap();
    let mut tx = Tx::default().input(Some(1_000_100), Some(addr('w', 1)), MINE);
    for k in 1..ins {
        tx = tx.input(Some(1_000_100), Some(addr('s', tag(k))), EXT);
    }
    tx = tx.output(500_000, Some(addr('w', 2)), MINE);
    for k in 1..equal {
        tx = tx.output(500_000, Some(addr('t', tag(k))), EXT);
    }
    for k in 0..rest {
        let value = if rest_same {
            123_000
        } else {
            123_000 + i64::try_from(k).unwrap()
        };
        tx = tx.output(value, Some(addr('h', tag(k))), EXT);
    }
    tx
}

/// [`join_of`] with distinct leftovers.
fn generic_join(ins: usize, equal: usize, rest: usize) -> Tx {
    join_of(ins, equal, rest, false)
}

fn is_generic(tx: &Tx) -> bool {
    detect_coinjoin(&tx.view()).map(|c| c.kind) == Some(CoinjoinKind::Generic)
}

#[test]
fn a_payout_with_many_equal_outputs_is_no_longer_a_coinjoin() {
    // An exchange's batch: 4 inputs of different values, 4 equal payouts (one to you) and 16
    // other payments. The old rule (≥ 3 equal outputs, as many inputs, one yours) called it a
    // coinjoin — hiding the payout and suppressing the merged-coins finding of the inputs.
    let mut tx = Tx::default();
    for k in 0..4u8 {
        tx = tx.input(
            Some(2_000_000 + i64::from(k) * 7_777),
            Some(addr('w', 0x10 + k)),
            EXT,
        );
    }
    tx = tx.output(50_000, Some(addr('w', 2)), MINE);
    for k in 1..4u8 {
        tx = tx.output(50_000, Some(addr('w', 0x40 + k)), EXT);
    }
    for k in 0..16u8 {
        tx = tx.output(
            70_000 + i64::from(k) * 1_000,
            Some(addr('w', 0x80 + k)),
            EXT,
        );
    }
    // Ratio 4:20 = 1:5 is still allowed; the values aren't: 4 + 17 distinct > 24 / 2.
    assert!(!is_generic(&tx));
    assert!(heuristics::coinjoin(&tx.view(), &no_index(), &settings()).is_empty());
}

#[test]
fn the_generic_rule_needs_distinct_addresses_and_no_data_output() {
    let join = generic_join(4, 4, 1);
    assert!(is_generic(&join), "the join itself");
    // An output address twice.
    let mut twice = generic_join(4, 4, 1);
    twice.outs[4].address = twice.outs[1].address.clone();
    assert!(!is_generic(&twice));
    // An output to an input's address.
    let mut back = generic_join(4, 4, 1);
    back.outs[4].address = back.ins[2].address.clone();
    assert!(!is_generic(&back));
    // An OP_RETURN (no address, no value) — the store keeps no scripts.
    let data = generic_join(4, 4, 1).output(0, None, EXT);
    assert!(!is_generic(&data));
    // An output without an address but with a value is not taken for one; unknown addresses
    // never count as a repeat.
    let mut unknown = generic_join(4, 4, 1);
    unknown.outs[4].address = None;
    unknown.outs[3].address = None;
    assert!(is_generic(&unknown));
}

#[test]
fn the_generic_rule_keeps_inputs_to_outputs_between_one_to_five_and_five_to_one() {
    assert_eq!(COINJOIN_MAX_RATIO, 5);
    assert!(is_generic(&generic_join(15, 3, 0)), "15:3 = 5:1 is allowed");
    assert!(!is_generic(&generic_join(18, 3, 0)), "18:3 = 6:1 is not");
    // Few inputs, many outputs: 4 equal outputs and the rest of one other value.
    assert!(
        is_generic(&join_of(4, 4, 16, true)),
        "4:20 = 1:5 is allowed"
    );
    assert!(!is_generic(&join_of(4, 4, 20, true)), "4:24 = 1:6 is not");
}

#[test]
fn the_generic_rule_counts_distinct_values_against_half_of_all_coins() {
    // 4 inputs (one value), 4 equal + 3 distinct outputs: 1 + 4 = 5 distinct ≤ 11 / 2.
    assert!(is_generic(&generic_join(4, 4, 3)));
    // 4 equal + 4 distinct: 1 + 5 = 6 distinct, exactly half of 12: still a join.
    assert!(is_generic(&generic_join(4, 4, 4)));
    // 4 equal + 5 distinct: 1 + 6 = 7 > 13 / 2.
    assert!(!is_generic(&generic_join(4, 4, 5)));
    // The distinct-values rule fails (1 + 1 + 5 = 7 > 6), but inputs of yours and of someone
    // else with equal outputs that are half of all outputs still make it a join.
    let mut unknown = generic_join(4, 4, 4);
    unknown.ins[3].value = None;
    assert!(is_generic(&unknown));
}

#[test]
fn an_input_of_unknown_value_counts_as_one_more_distinct_value() {
    // No input of yours, so only the distinct-values shape can accept it.
    let mut join = generic_join(4, 4, 4);
    join.ins[0].owner = None;
    join.ins[0].path = None;
    assert!(is_generic(&join), "1 + 5 = 6, half of 12");
    join.ins[3].value = None;
    assert!(!is_generic(&join), "1 + 1 + 5 = 7 > 6");
}

// ---------- exchange-type payout (D52) ----------

/// A payment to you (no input of yours) with `outputs` outputs: yours first, the others to
/// p2wpkh addresses, the last of them to a p2tr one when `two_types`.
fn payout(outputs: usize, two_types: bool) -> Tx {
    let mut tx = Tx::default().input(Some(50_000_000), Some(addr('w', 0xe0)), EXT);
    tx = tx.output(120_000, Some(addr('w', 1)), MINE);
    for k in 1..outputs {
        let kind = if two_types && k == outputs - 1 {
            't'
        } else {
            'w'
        };
        let value = 100_000 + i64::try_from(k).unwrap();
        tx = tx.output(
            value,
            Some(addr(kind, 0x10 + u8::try_from(k).unwrap())),
            EXT,
        );
    }
    tx
}

#[test]
fn an_exchange_type_payout_is_a_note_on_your_output() {
    assert_eq!(PAYOUT_MIN_OUTPUTS, 20);
    let found = heuristics::exchange_payout(&payout(21, true).view(), &no_index(), &settings());
    assert_eq!(
        found,
        vec![Finding {
            kind: FindingKind::ExchangePayout {
                payees: 21,
                types: 2
            },
            level: Level::Note,
            outputs: vec![0],
            inputs: vec![],
        }]
    );
    assert_eq!(
        serde_json::to_value(&found[0]).unwrap(),
        json!({"kind": "exchange_payout", "payees": 21, "types": 2, "level": "note",
               "outputs": [0], "inputs": []})
    );
    // 20 outputs: not more than 20.
    assert!(
        heuristics::exchange_payout(&payout(20, true).view(), &no_index(), &settings()).is_empty()
    );
    // One address type only.
    assert!(
        heuristics::exchange_payout(&payout(21, false).view(), &no_index(), &settings()).is_empty()
    );
    // Your own spend with many outputs (a batch you sent): not a payout to you.
    let mut mine = payout(21, true);
    mine.ins[0].owner = Some(W.to_string());
    mine.ins[0].path = Some((0, 0));
    assert!(heuristics::exchange_payout(&mine.view(), &no_index(), &settings()).is_empty());
    // A payout with nothing for you: nothing to say.
    let mut theirs = payout(21, true);
    theirs.outs[0].owner = None;
    theirs.outs[0].path = None;
    assert!(heuristics::exchange_payout(&theirs.view(), &no_index(), &settings()).is_empty());
    // In `analyze`, among the other findings.
    assert!(
        kinds(&analyze(&payout(22, true).view(), &no_index(), &settings())).contains(
            &&FindingKind::ExchangePayout {
                payees: 22,
                types: 2
            }
        )
    );
}

// ---------- script fingerprint ----------

#[test]
fn script_fingerprint_notes_spends_from_a_multisig_or_nested_wallet() {
    let ix = HistoryIndex::new(
        HashMap::new(),
        HashMap::from([(W.to_string(), WalletScript::Multisig)]),
    );
    let tx = Tx::default()
        .input(Some(50_000), Some(addr('s', 1)), MINE)
        .input(Some(20_000), Some(addr('t', 2)), Some((W2, 0)))
        .output(60_000, Some(addr('w', 0xaa)), EXT);
    assert_eq!(
        heuristics::script_fingerprint(&tx.view(), &ix, &settings()),
        vec![Finding {
            kind: FindingKind::ScriptFingerprint {
                script: WalletScript::Multisig
            },
            level: Level::Note,
            outputs: vec![],
            inputs: vec![0],
        }]
    );
    // Receiving into it is not a spend from it.
    let received = Tx::default()
        .input(Some(50_000), Some(addr('w', 9)), EXT)
        .output(40_000, Some(addr('s', 1)), MINE);
    assert!(heuristics::script_fingerprint(&received.view(), &ix, &settings()).is_empty());
    assert!(heuristics::script_fingerprint(&tx.view(), &no_index(), &settings()).is_empty());
}

// ---------- analyze ----------

#[test]
fn analyze_sorts_by_level_most_serious_first() {
    // Two coins of yours from two wallets (Exposed), one at a reused address (Exposed), the
    // payment round (change identifiable: Caution), one from a multisig wallet (Note).
    let reused = addr('w', 1);
    let tx = Tx::default()
        .input(Some(60_000), Some(reused.clone()), MINE)
        .input(Some(50_000), Some(addr('s', 2)), Some((W2, 0)))
        .output(100_000, Some(addr('w', 0xaa)), EXT)
        .output(9_000, Some(addr('w', 3)), MY_CHANGE);
    let ix = HistoryIndex::new(
        HashMap::from([(reused.clone(), 2)]),
        HashMap::from([(W2.to_string(), WalletScript::Multisig)]),
    );
    let found = analyze(&tx.view(), &ix, &settings());
    let levels: Vec<Level> = found.iter().map(|f| f.level).collect();
    assert_eq!(
        levels,
        vec![Level::Exposed, Level::Exposed, Level::Caution, Level::Note]
    );
    // Within a level, the order of HEURISTICS: address reuse before merged coins.
    assert!(matches!(found[0].kind, FindingKind::AddressReuse { .. }));
    assert!(matches!(found[1].kind, FindingKind::MergedCoins { .. }));
    assert_eq!(
        found[2].kind,
        FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::RoundPayment, ChangeReason::UnnecessaryInput]
        }
    );
    assert_eq!(found.iter().map(|f| f.level).max(), Some(Level::Exposed));
    // A plain received payment: nothing.
    let received = Tx::default()
        .input(Some(50_000), Some(addr('w', 9)), EXT)
        .output(40_000, Some(addr('w', 1)), MINE);
    assert!(analyze(&received.view(), &no_index(), &settings()).is_empty());
}

// ---------- the history index, from a real store ----------

#[test]
fn history_index_counts_stored_and_pending_receives_and_reads_wallet_scripts() {
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;
    use crate::wallet::config::{Config, Wallet};
    use crate::wallet::pending_tx::PendingTx;

    let path = TempPath::db("privacy_index");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let (reused, fresh, theirs) = (addr('w', 1), addr('w', 2), addr('w', 0xaa));
    store::record_addresses(
        &mut conn,
        &[&reused, &fresh].map(|a| OwnedAddress {
            address: a.to_string(),
            wallet_id: W.into(),
            chain: 0,
            index: 0,
        }),
    )
    .unwrap();
    // Two stored txs pay `reused`, one of them also pays someone else.
    for (n, outs) in [
        (1u8, vec![reused.clone()]),
        (2, vec![reused.clone(), theirs.clone()]),
    ] {
        store::insert_tx_atomic(
            &mut conn,
            &TxRecord {
                txid: format!("{n:02x}").repeat(32),
                height: 100 + i64::from(n),
                block_time: 1_600_000_000,
                fee: None,
                vsize: 141,
                version: 2,
                locktime: 0,
                outputs: outs
                    .into_iter()
                    .enumerate()
                    .map(|(vout, a)| OutputRow {
                        vout: i64::try_from(vout).unwrap(),
                        value: 10_000,
                        address: Some(a),
                    })
                    .collect(),
                inputs: vec![],
            },
        )
        .unwrap();
    }
    // A pending tx pays `reused` once more, and `fresh` once.
    let pending = vec![PendingTx {
        txid: "33".repeat(32),
        height: 0,
        first_seen: 0,
        replaceable: true,
        vsize: 141,
        fee: None,
        inputs: vec![],
        outputs: Tx::default()
            .output(5_000, Some(reused.clone()), MINE)
            .output(5_000, Some(fresh.clone()), MINE)
            .outs,
        version: 2,
        locktime: 0,
        tip: 140,
    }];
    // The detail being analysed: a spend from `reused` to `theirs` + change at `fresh`.
    let tx = Tx::default()
        .input(Some(10_000), Some(reused.clone()), MINE)
        .output(4_000, Some(theirs.clone()), EXT)
        .output(5_000, Some(fresh.clone()), MINE);
    let multi = format!("wsh(sortedmulti(2,{XPUB}/0/<0;1>/*,{XPUB}/1/<0;1>/*,{XPUB}/2/<0;1>/*))");
    let mut config = Config::for_tests(
        [format!("wpkh({XPUB}/<0;1>/*)"), multi.clone()]
            .map(|descriptor| Wallet {
                name: "w".into(),
                descriptor,
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            })
            .to_vec(),
    );
    // The single-key wallet's coins are KYC by default (Settings → Wallets, D40).
    config.wallets[0].origin = Some(crate::labels::Origin::Kyc);
    let ix = history::index(
        &conn,
        &tx.view(),
        &pending,
        &config,
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(ix.receives(&reused), Some(3)); // 2 stored + 1 pending
    assert_eq!(ix.receives(&fresh), Some(1)); // pending only
    assert_eq!(ix.receives(&theirs), None); // not ours: never counted
    let multi_id = crate::wallet::config::wallet_id(&multi).unwrap();
    let single_id = crate::wallet::config::wallet_id(&config.wallets[0].descriptor).unwrap();
    assert_eq!(ix.wallet_script(&multi_id), Some(WalletScript::Multisig));
    assert_eq!(ix.wallet_script(&single_id), None);
    // The wallets' default origins travel in the index, by wallet id.
    let spent = ("ee".repeat(32), 0);
    assert_eq!(
        ix.coin_origin(&spent.0, spent.1, Some(&single_id)),
        CoinOrigin {
            origin: crate::labels::Origin::Kyc,
            wallet_default: true,
            tag_from: None,
        }
    );
    assert_eq!(
        ix.origin(&spent.0, spent.1, Some(&multi_id)),
        crate::labels::Origin::Unknown
    );
    // And so the analysis finds the reuse.
    let found = analyze(&tx.view(), &ix, &settings());
    assert!(found.iter().any(|f| f.kind
        == FindingKind::AddressReuse {
            address: reused.clone(),
            times: 3
        }));
}

// D59: `load` derives each input's `from_your_spend` from the ownership it already
// read (the tx that made the coin spends coins of yours) — the same answer as the indexed
// single-detail EXISTS, over shared txs, a co-spend, a missing parent and nonstandard scripts.
#[test]
fn load_derives_from_your_spend_from_the_rows_it_already_read() {
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;

    let path = TempPath::db("privacy_from_your_spend");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let a = addr('w', 0xa1);
    let b = addr('w', 0xb2);
    let c = addr('w', 0xc3); // external: not in `addresses`
    let own = |address: &str, chain, index| OwnedAddress {
        address: address.into(),
        wallet_id: W.into(),
        chain,
        index,
    };
    store::record_addresses(&mut conn, &[own(&a, 0, 0), own(&b, 1, 0)]).unwrap();
    let rec = |txid: &str, height: i64, inputs: Vec<InputRow>, outputs: Vec<OutputRow>| TxRecord {
        txid: txid.into(),
        height,
        block_time: 1_600_000_000 + u32::try_from(height).unwrap(),
        fee: Some(1_000),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs,
        inputs,
    };
    let out = |vout, value, address: &str| OutputRow {
        vout,
        value,
        address: Some(address.into()),
    };
    let spend = |vin, prev: &str, vout, value, address: &str| InputRow {
        vin,
        prev_txid: prev.into(),
        prev_vout: vout,
        spent: Some((value, Some(address.into()))),
        sequence: u32::MAX,
        low_r: None,
    };
    let f1 = "11".repeat(32);
    let f2 = "22".repeat(32);
    let s1 = "33".repeat(32);
    let s2 = "44".repeat(32);
    let missing = "55".repeat(32);
    // A receive, a receive paid by someone else, a spend of yours, a co-spend, a spend whose
    // parent isn't stored, and a nonstandard output.
    store::insert_tx_atomic(
        &mut conn,
        &rec(&f1, 100, Vec::new(), vec![out(0, 10_000, &a)]),
    )
    .unwrap();
    store::insert_tx_atomic(
        &mut conn,
        &rec(
            &f2,
            101,
            vec![InputRow {
                vin: 0,
                prev_txid: "99".repeat(32),
                prev_vout: 0,
                spent: Some((11_000, None)),
                sequence: u32::MAX,
                low_r: None,
            }],
            vec![out(0, 10_000, &b)],
        ),
    )
    .unwrap();
    store::insert_tx_atomic(
        &mut conn,
        &rec(
            &s1,
            102,
            vec![spend(0, &f1, 0, 10_000, &a)],
            vec![out(0, 4_000, &c), out(1, 5_000, &a)],
        ),
    )
    .unwrap();
    store::insert_tx_atomic(
        &mut conn,
        &rec(
            &s2,
            103,
            vec![spend(0, &s1, 1, 5_000, &a), spend(1, &f2, 0, 10_000, &b)],
            vec![
                out(0, 14_000, &c),
                OutputRow {
                    vout: 1,
                    value: 500,
                    address: None,
                },
            ],
        ),
    )
    .unwrap();
    store::insert_tx_atomic(
        &mut conn,
        &rec(
            &missing,
            104,
            vec![spend(0, &"77".repeat(32), 0, 3_000, &a)],
            vec![out(0, 2_000, &c)],
        ),
    )
    .unwrap();

    let rows = history::load(&conn).unwrap();
    let sql = format!(
        "SELECT {}",
        crate::storage::store::with_spends_yours!("", "?1", "")
    );
    let mut stmt = conn.prepare(&sql).unwrap();
    let mut checked = 0;
    for tx in &rows {
        for input in &tx.inputs {
            let expected: bool = stmt.query_row([&input.prev_txid], |r| r.get(0)).unwrap();
            assert_eq!(
                input.from_your_spend, expected,
                "{} vin {}",
                tx.txid, input.vin
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 5, "every fixture input was compared");
    // The fixture exercises both answers: s2 spends s1 (which spends a coin of yours: yes)
    // and f2 (whose only input is someone else's: no).
    let s2 = rows.iter().find(|t| t.txid == s2).unwrap();
    assert!(s2.inputs[0].from_your_spend);
    assert!(!s2.inputs[1].from_your_spend);
    assert_eq!(
        rows.iter()
            .flat_map(|t| &t.inputs)
            .filter(|i| i.from_your_spend)
            .count(),
        1
    );
}

// ---------- KYC sources in the findings (D67 §5) ----------

/// The direct sources of one input coin of `tx`: one `KnownSource` per name (`None` = unnamed).
fn known_sources(names: &[Option<&str>]) -> Vec<super::sources::KnownSource> {
    names
        .iter()
        .map(|name| super::sources::KnownSource {
            source: name.map(str::to_string),
            how: super::sources::Knows::PaidYou,
        })
        .collect()
}

/// The outpoint (`txid:vout`) of input `vin` of `tx`.
fn input_outpoint(tx: &Tx, vin: usize) -> String {
    let input = &tx.ins[vin];
    crate::labels::outpoint_ref(&input.prev_txid, input.prev_vout)
}

/// The direct sources of `tx`'s inputs: `(vin, names)`.
fn with_direct(tx: &Tx, lists: &[(usize, &[Option<&str>])]) -> HistoryIndex {
    let direct: HashMap<String, Vec<super::sources::KnownSource>> = lists
        .iter()
        .map(|(vin, names)| (input_outpoint(tx, *vin), known_sources(names)))
        .collect();
    HistoryIndex::default().with_direct_sources(direct)
}

/// A two-input spend of yours (two coins in, one owned output).
fn two_input_spend() -> Tx {
    Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .input(Some(40_000), Some(addr('w', 2)), MINE)
        .output(89_000, Some(addr('w', 3)), MY_CHANGE)
}

#[test]
fn sources_together_needs_two_named_sources_and_one_that_misses_an_input() {
    let tx = two_input_spend();
    let found = |ix: &HistoryIndex| -> Vec<Finding> {
        analyze(&tx.view(), ix, &settings())
            .into_iter()
            .filter(|f| matches!(f.kind, FindingKind::SourcesTogether { .. }))
            .collect()
    };
    // Two sources, one on each input: Caution, naming both, pointing at both inputs.
    assert_eq!(
        found(&with_direct(
            &tx,
            &[(0, &[Some("alpha")]), (1, &[Some("beta")])]
        )),
        [Finding {
            kind: FindingKind::SourcesTogether {
                sources: vec!["alpha".into(), "beta".into()],
            },
            level: Level::Caution,
            outputs: vec![],
            inputs: vec![0, 1],
        }]
    );
    // Same source twice: one named source only, nothing to say.
    assert!(
        found(&with_direct(
            &tx,
            &[(0, &[Some("alpha")]), (1, &[Some("alpha")])]
        ))
        .is_empty()
    );
    // One coin known to both: both sources already know every named input.
    let one = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(49_000, Some(addr('w', 2)), MY_CHANGE);
    assert!(
        analyze(
            &one.view(),
            &with_direct(&one, &[(0, &[Some("alpha"), Some("beta")])]),
            &settings()
        )
        .iter()
        .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. }))
    );
    // One input known to a named source, one only to an unnamed source: unnamed doesn't count.
    assert!(found(&with_direct(&tx, &[(0, &[Some("alpha")]), (1, &[None])])).is_empty());
    // Also when all inputs are known to both sources: nothing new.
    assert!(
        found(&with_direct(
            &tx,
            &[
                (0, &[Some("alpha"), Some("beta")]),
                (1, &[Some("alpha"), Some("beta")])
            ]
        ))
        .is_empty()
    );
    // A source that also knows one other input, while one only alpha knows: still fires.
    assert_eq!(
        found(&with_direct(
            &tx,
            &[(0, &[Some("alpha"), Some("beta")]), (1, &[Some("alpha")])]
        ))[0]
            .kind,
        FindingKind::SourcesTogether {
            sources: vec!["alpha".into(), "beta".into()],
        }
    );
    // A coinjoin's inputs aren't linked: nothing.
    let pool = join(
        3,
        2,
        &[
            (1_000_000, EXT),
            (1_000_000, MINE),
            (1_000_000, EXT),
            (1_000_000, EXT),
            (1_000_000, EXT),
        ],
    );
    assert!(detect_coinjoin(&pool.view()).is_some());
    let ix = with_direct(&pool, &[(0, &[Some("alpha")]), (1, &[Some("beta")])]);
    assert!(
        analyze(&pool.view(), &ix, &settings())
            .iter()
            .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. }))
    );
}

#[test]
fn kyc_merge_names_the_kyc_inputs_sources_when_they_have_names() {
    use crate::labels::{Origin, OriginFrom};
    let tx = two_input_spend();
    let origins: HashMap<String, (Origin, OriginFrom)> = [
        (input_outpoint(&tx, 0), (Origin::Kyc, OriginFrom::Coin)),
        (input_outpoint(&tx, 1), (Origin::NonKyc, OriginFrom::Coin)),
    ]
    .into_iter()
    .collect();
    let named = HistoryIndex::default()
        .with_origins(origins.clone())
        .with_direct_sources(HashMap::from([(
            input_outpoint(&tx, 0),
            known_sources(&[Some("alpha"), Some("beta")]),
        )]));
    let merge = |ix: &HistoryIndex| -> Finding {
        analyze(&tx.view(), ix, &settings())
            .into_iter()
            .find(|f| matches!(f.kind, FindingKind::KycMerge { .. }))
            .unwrap()
    };
    assert_eq!(
        merge(&named).kind,
        FindingKind::KycMerge {
            kyc: 1,
            non_kyc: 1,
            sources: vec!["alpha".into(), "beta".into()],
        }
    );
    // Without named direct sources (the fallback origin only), the message carries no name.
    assert_eq!(
        merge(&HistoryIndex::default().with_origins(origins)).kind,
        FindingKind::KycMerge {
            kyc: 1,
            non_kyc: 1,
            sources: vec![],
        }
    );
    assert_eq!(
        merge(&named).level,
        Level::Exposed,
        "the level does not change"
    );
}

#[test]
fn non_kyc_deposit_needs_a_named_deposit_tag_and_a_non_kyc_input() {
    use crate::labels::{Origin, OriginFrom};
    let tx = Tx::default()
        .input(Some(50_000), Some(addr('w', 1)), MINE)
        .output(30_000, Some(addr('w', 0xaa)), EXT)
        .output(19_000, Some(addr('w', 2)), MY_CHANGE);
    let view = tx.view().with_txid("deposit");
    let key = input_outpoint(&tx, 0);
    let deposit = |sources: &[Option<&str>]| -> HashMap<String, Vec<Option<String>>> {
        HashMap::from([(
            "deposit".to_string(),
            sources
                .iter()
                .map(|s| s.map(str::to_string))
                .collect::<Vec<_>>(),
        )])
    };
    let found = |ix: &HistoryIndex| -> Vec<Finding> {
        analyze(&view, ix, &settings())
            .into_iter()
            .filter(|f| matches!(f.kind, FindingKind::NonKycDeposit { .. }))
            .collect()
    };
    let origin = |o: Origin| -> HashMap<String, (Origin, OriginFrom)> {
        HashMap::from([(key.clone(), (o, OriginFrom::Coin))])
    };
    // A named deposit tag spends a coin marked non-KYC: Exposed, naming the source.
    let non = HistoryIndex::default()
        .with_origins(origin(Origin::NonKyc))
        .with_deposit_label_sources(deposit(&[Some("exchange-a")]));
    assert_eq!(
        found(&non),
        [Finding {
            kind: FindingKind::NonKycDeposit {
                sources: vec!["exchange-a".into()],
                non_kyc: 1,
            },
            level: Level::Exposed,
            outputs: vec![],
            inputs: vec![0],
        }]
    );
    // A wallet's default non-KYC origin counts too.
    let defaulted = HistoryIndex::default()
        .with_wallet_origins(HashMap::from([(
            W.to_string(),
            WalletDefault {
                origin: Origin::NonKyc,
                source: None,
            },
        )]))
        .with_deposit_label_sources(deposit(&[Some("exchange-a")]));
    assert_eq!(found(&defaulted).len(), 1);
    // KYC coins deposited to another named source: no warning.
    let kyc = HistoryIndex::default()
        .with_origins(origin(Origin::Kyc))
        .with_deposit_label_sources(deposit(&[Some("exchange-b")]));
    assert!(
        found(&kyc).is_empty(),
        "coins of a source aren't a non-KYC deposit"
    );
    // An unnamed deposit and an unknown-origin coin: nothing.
    let unnamed = HistoryIndex::default()
        .with_origins(origin(Origin::NonKyc))
        .with_deposit_label_sources(deposit(&[None]));
    assert!(found(&unnamed).is_empty());
    let unknown = HistoryIndex::default()
        .with_origins(origin(Origin::Unknown))
        .with_deposit_label_sources(deposit(&[Some("exchange-a")]));
    assert!(found(&unknown).is_empty());
    // Without a txid (or without deposit facts) the rule stays silent.
    assert!(
        analyze(&tx.view(), &non, &settings())
            .iter()
            .all(|f| !matches!(f.kind, FindingKind::NonKycDeposit { .. }))
    );
    assert!(found(&HistoryIndex::default().with_origins(origin(Origin::NonKyc))).is_empty());
    // Together with kyc_merge: neither replaces the other.
    let mixed = two_input_spend();
    let mview = mixed.view().with_txid("deposit");
    let mix_key = input_outpoint(&mixed, 0);
    let mixed_ix = HistoryIndex::default()
        .with_origins(HashMap::from([
            (mix_key.clone(), (Origin::Kyc, OriginFrom::Coin)),
            (
                input_outpoint(&mixed, 1),
                (Origin::NonKyc, OriginFrom::Coin),
            ),
        ]))
        .with_direct_sources(HashMap::from([(
            mix_key,
            known_sources(&[Some("exchange-a")]),
        )]))
        .with_deposit_label_sources(deposit(&[Some("exchange-b")]));
    let all = analyze(&mview, &mixed_ix, &settings());
    assert!(all.iter().any(|f| f.kind
        == FindingKind::KycMerge {
            kyc: 1,
            non_kyc: 1,
            sources: vec!["exchange-a".into()],
        }));
    assert!(all.iter().any(|f| f.kind
        == FindingKind::NonKycDeposit {
            sources: vec!["exchange-b".into()],
            non_kyc: 1,
        }));
}

#[test]
fn the_current_deposit_source_does_not_count_as_knowing_an_input() {
    use super::sources::{KnownSource, Knows};
    use crate::labels::{Origin, OriginFrom};
    let tx = two_input_spend();
    let paid = |name: &str| KnownSource {
        source: Some(name.to_string()),
        how: Knows::PaidYou,
    };
    let deposit = |name: &str| KnownSource {
        source: Some(name.to_string()),
        how: Knows::Deposit,
    };
    let direct = |first: Vec<KnownSource>, second: Vec<KnownSource>| {
        HistoryIndex::default()
            .with_origins(HashMap::from([
                (input_outpoint(&tx, 0), (Origin::Kyc, OriginFrom::Coin)),
                (input_outpoint(&tx, 1), (Origin::NonKyc, OriginFrom::Coin)),
            ]))
            .with_direct_sources(HashMap::from([
                (input_outpoint(&tx, 0), first),
                (input_outpoint(&tx, 1), second),
            ]))
    };
    // alpha (paid) + beta (this deposit) and beta (this deposit): only alpha knew before.
    let found = analyze(
        &tx.view(),
        &direct(vec![paid("alpha"), deposit("beta")], vec![deposit("beta")]),
        &settings(),
    );
    assert!(
        found
            .iter()
            .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. })),
        "{found:?}"
    );
    assert!(
        found.iter().any(|f| f.kind
            == FindingKind::KycMerge {
                kyc: 1,
                non_kyc: 1,
                sources: vec!["alpha".into()],
            }),
        "{found:?}"
    );
    // alpha + gamma paid, both also in this deposit to beta: still names only alpha and gamma.
    let found = analyze(
        &tx.view(),
        &direct(
            vec![paid("alpha"), deposit("beta")],
            vec![paid("gamma"), deposit("beta")],
        ),
        &settings(),
    );
    assert!(
        found.iter().any(|f| f.kind
            == FindingKind::SourcesTogether {
                sources: vec!["alpha".into(), "gamma".into()],
            }),
        "{found:?}"
    );
}

// ---------- coinjoin shapes and look-alikes (D39, D52) ----------

/// Inputs `(value, mine)`, outputs `(value, mine)`; every address distinct.
fn shape(ins: &[(i64, bool)], outs: &[(i64, bool)]) -> Tx {
    let mut tx = Tx::default();
    for (k, (v, mine)) in ins.iter().enumerate() {
        tx = tx.input(
            Some(*v),
            Some(format!("in{k}")),
            if *mine { MINE } else { EXT },
        );
    }
    for (k, (v, mine)) in outs.iter().enumerate() {
        tx = tx.output(*v, Some(format!("out{k}")), if *mine { MINE } else { EXT });
    }
    tx
}

#[test]
fn coinjoin_shapes_and_lookalikes() {
    // `n` participants, `per` inputs each, equal outputs + `changes` changes + `fee` outputs.
    let round = |n: usize, per: usize, d: i64, changes: usize, fee: usize| {
        let ins: Vec<_> = (0..n * per)
            .map(|k| (d + 13_331 + 7_919 * k as i64, k < per))
            .collect();
        let mut outs: Vec<_> = (0..n).map(|k| (d, k == 0)).collect();
        outs.extend((0..changes).map(|k| (101_003 + 5_407 * k as i64, k == 0)));
        outs.extend((0..fee).map(|k| (33_333 + k as i64, false)));
        shape(&ins, &outs)
    };
    let mut wasabi11 = round(40, 1, 10_000_000, 39, 1);
    for k in 0..15 {
        wasabi11 = wasabi11.output(20_000_000, Some(format!("l2-{k}")), EXT);
    }
    for k in 0..6 {
        wasabi11 = wasabi11.output(40_000_000, Some(format!("l3-{k}")), EXT);
    }
    let whirl = |n: usize, premix: usize| {
        let ins: Vec<_> = (0..n)
            .map(|k| {
                (
                    1_000_000 + if k < premix { 1_000 + k as i64 } else { 0 },
                    k == 0,
                )
            })
            .collect();
        let outs: Vec<_> = (0..n).map(|k| (1_000_000, k == 1)).collect();
        shape(&ins, &outs)
    };
    let wasabi2 = |n: usize| {
        let ins: Vec<_> = (0..n).map(|k| (200_000 + 977 * k as i64, k < 3)).collect();
        let mut outs: Vec<_> = (0..n)
            .map(|k| {
                (
                    [5_000, 10_000, 20_000, 50_000, 65_536, 100_000, 131_072][k % 7],
                    k == 4,
                )
            })
            .collect();
        outs.extend((0..5).map(|k| (7_001 + k, k == 0)));
        shape(&ins, &outs)
    };
    let mut not_input_owner = round(5, 1, 1_000_000, 4, 0);
    not_input_owner.ins[0].owner = None;
    not_input_owner.ins[0].path = None;
    let generic = Some(CoinjoinKind::Generic);
    let joins: Vec<(&str, Tx, Option<CoinjoinKind>)> = vec![
        (
            "JoinMarket 3 parties, 1 input each, taker sweep",
            round(3, 1, 1_000_000, 2, 0),
            generic,
        ),
        (
            "JoinMarket 5 parties, 1 input each",
            round(5, 1, 1_000_000, 5, 0),
            generic,
        ),
        (
            "JoinMarket 5 parties, 2 inputs each, sweep",
            round(5, 2, 1_000_000, 4, 0),
            generic,
        ),
        (
            "JoinMarket 10 parties, 2 inputs each",
            round(10, 2, 1_000_000, 10, 0),
            generic,
        ),
        (
            "JoinMarket, only the receiving account watched",
            not_input_owner,
            None,
        ),
        (
            "Wasabi 1.0, 60 parties",
            round(60, 1, 10_000_000, 59, 1),
            generic,
        ),
        ("Wasabi 1.1, 40 parties, 3 levels", wasabi11, None),
        (
            "Wasabi 2, 150 inputs",
            wasabi2(150),
            Some(CoinjoinKind::Wabisabi),
        ),
        ("Wasabi 2 small coordinator, 30 inputs", wasabi2(30), None),
        ("Whirlpool 5x5", whirl(5, 2), Some(CoinjoinKind::Whirlpool)),
        ("Whirlpool 8x8", whirl(8, 4), generic),
    ];
    let batch = |ins: usize, eq: usize, rest: usize, ins_mine: bool| {
        let i: Vec<_> = (0..ins)
            .map(|k| (3_000_000 + 7_717 * k as i64, ins_mine))
            .collect();
        let mut o: Vec<_> = (0..eq).map(|k| (500_000, k == 0)).collect();
        o.extend((0..rest).map(|k| (210_011 + 3_301 * k as i64, ins_mine && k == 0)));
        shape(&i, &o)
    };
    let looks: Vec<(&str, Tx, Option<CoinjoinKind>)> = vec![
        (
            "exchange batch 1 in, 10 equal of 30",
            batch(1, 10, 20, false),
            None,
        ),
        (
            "exchange batch 4 in, 4 equal of 20",
            batch(4, 4, 16, false),
            None,
        ),
        (
            "exchange batch 5 in, 4 equal of 7",
            batch(5, 4, 3, false),
            None,
        ),
        (
            "exchange batch 12 in, 10 equal of 11",
            batch(12, 10, 1, false),
            None,
        ),
        (
            // An exchange payout from several inputs of one value is still accepted.
            "exchange batch 6 equal in, 4 equal of 5",
            shape(
                &[(1_000_000, false); 6],
                &[
                    (500_000, true),
                    (500_000, false),
                    (500_000, false),
                    (500_000, false),
                    (3_990_000, false),
                ],
            ),
            generic,
        ),
        (
            "own split 3 in (one value) -> 3 equal + change",
            shape(
                &[(1_000_000, true); 3],
                &[
                    (900_000, true),
                    (900_000, true),
                    (900_000, true),
                    (299_000, true),
                ],
            ),
            None,
        ),
        (
            "own split 4 in (different) -> 4 equal + change",
            batch(4, 4, 1, true),
            None,
        ),
        (
            "own 5 in -> 5 x 1,000,000",
            shape(&[(1_000_200, true); 5], &[(1_000_000, true); 5]),
            None,
        ),
        (
            "pay 2 friends, same amount to own cold wallet, 3 in",
            batch(3, 3, 1, true),
            None,
        ),
        (
            "own consolidation 6 in -> 1",
            shape(&[(100_000, true); 6], &[(599_000, true)]),
            None,
        ),
        (
            "PayJoin 2 in 2 out, you pay",
            shape(
                &[(900_000, true), (400_000, false)],
                &[(700_000, false), (599_000, true)],
            ),
            None,
        ),
        (
            "split, one input from an unwatched own wallet",
            shape(
                &[(1_000_000, true), (1_100_000, true), (1_200_000, false)],
                &[
                    (900_000, true),
                    (900_000, true),
                    (900_000, true),
                    (599_000, true),
                ],
            ),
            None,
        ),
        (
            // A PayJoin that pays three equal amounts (one to yourself) fits the rule.
            "PayJoin batch: 3 in, 3 equal, 1 yours",
            shape(
                &[(1_000_000, true), (1_100_000, true), (1_200_000, false)],
                &[
                    (900_000, true),
                    (900_000, false),
                    (900_000, false),
                    (599_000, true),
                ],
            ),
            generic,
        ),
    ];
    assert_eq!((joins.len(), looks.len()), (11, 13));
    let actual = |tx: &Tx| detect_coinjoin(&tx.view()).map(|c| c.kind);
    let missed = joins
        .iter()
        .filter(|(_, tx, _)| actual(tx).is_none())
        .count();
    let false_joins = looks
        .iter()
        .filter(|(_, tx, _)| actual(tx).is_some())
        .count();
    let want_joins: Vec<_> = joins.iter().map(|(_, _, kind)| *kind).collect();
    let got_joins: Vec<_> = joins.iter().map(|(_, tx, _)| actual(tx)).collect();
    let want_looks: Vec<_> = looks.iter().map(|(_, _, kind)| *kind).collect();
    let got_looks: Vec<_> = looks.iter().map(|(_, tx, _)| actual(tx)).collect();
    assert!(
        missed == 3 && false_joins == 2,
        "joins: {missed} of 11 unrecognised {got_joins:?} (known limits: only the receiving account watched, Wasabi 1.1 with several levels, small WabiSabi rounds); look-alikes: {false_joins} of 13 accepted {got_looks:?} (known limits: an exchange payout from several inputs of one value, and a PayJoin that pays three equal amounts)"
    );
    assert_eq!(got_joins, want_joins, "joins");
    assert_eq!(got_looks, want_looks, "look-alikes");
}

#[test]
fn two_equal_outputs_of_yours_and_one_other_are_not_a_join() {
    let tx = shape(
        &[(1_000_000, true), (1_100_000, true), (1_200_000, false)],
        &[
            (900_000, true),
            (900_000, true),
            (900_000, false),
            (599_000, true),
        ],
    );
    assert_eq!(detect_coinjoin(&tx.view()), None);
}

#[test]
fn an_own_split_shows_the_kyc_merge_not_a_coinjoin() {
    use crate::labels::{Origin, OriginFrom};
    let tx = shape(
        &[(1_000_000, true); 3],
        &[
            (900_000, true),
            (900_000, true),
            (900_000, true),
            (299_000, true),
        ],
    );
    let origins = HashMap::from([
        (input_outpoint(&tx, 0), (Origin::Kyc, OriginFrom::Coin)),
        (input_outpoint(&tx, 1), (Origin::NonKyc, OriginFrom::Coin)),
    ]);
    let found = analyze(&tx.view(), &no_index().with_origins(origins), &settings());
    assert!(detect_coinjoin(&tx.view()).is_none());
    assert!(
        found
            .iter()
            .any(|f| matches!(f.kind, FindingKind::KycMerge { .. }) && f.level == Level::Exposed),
        "the KYC merge is shown: {found:?}"
    );
    assert!(
        found
            .iter()
            .any(|f| matches!(f.kind, FindingKind::MergedCoins { .. })),
        "the merged coins are shown: {found:?}"
    );
    assert!(
        found.iter().all(|f| !matches!(
            f.kind,
            FindingKind::CoinjoinMixed { .. } | FindingKind::ToxicChange { .. }
        )),
        "no coinjoin findings: {found:?}"
    );
}

#[test]
fn an_own_split_to_a_kyc_source_is_a_deposit_not_a_coinjoin() {
    use crate::labels::Origin;
    use std::collections::HashSet;
    let tx = Tx::default()
        .input(Some(1_000_000), Some(addr('w', 1)), MINE)
        .input(Some(1_000_000), Some(addr('w', 2)), MINE)
        .input(Some(1_000_000), Some(addr('w', 3)), MINE)
        .output(500_000, Some(addr('w', 0xaa)), EXT)
        .output(500_000, Some(addr('w', 4)), MY_CHANGE)
        .output(500_000, Some(addr('w', 5)), MINE)
        .output(299_000, Some(addr('w', 6)), MY_CHANGE);
    let view = tx.view();
    assert!(detect_coinjoin(&view).is_none());
    assert!(is_deposit("tx", &view, Some(Origin::Kyc), &HashSet::new()));
}

#[test]
fn a_five_party_join_shows_the_mixed_coin_and_its_toxic_change() {
    let tx = shape(
        &[
            (1_200_000, true),
            (830_000, false),
            (2_410_000, false),
            (655_000, false),
            (910_000, false),
        ],
        &[
            (500_000, true),
            (500_000, false),
            (500_000, false),
            (500_000, false),
            (500_000, false),
            (699_000, true),
            (330_500, false),
            (1_910_700, false),
            (155_300, false),
        ],
    );
    let found = analyze(&tx.view(), &no_index(), &settings());
    assert!(
        found.iter().any(|f| f.kind
            == FindingKind::CoinjoinMixed {
                coinjoin: CoinjoinKind::Generic,
                equal_outputs: 5,
            }
            && f.outputs == [0]
            && f.level == Level::Note),
        "{found:?}"
    );
    assert!(
        found.iter().any(|f| f.kind
            == FindingKind::ToxicChange {
                coinjoin: CoinjoinKind::Generic,
            }
            && f.outputs == [5]
            && f.level == Level::Caution),
        "{found:?}"
    );
}
