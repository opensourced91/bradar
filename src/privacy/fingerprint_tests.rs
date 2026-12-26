//! Unit tests for the wallet fingerprint (D43) on hand-built transactions: each trait, the BIP69
//! order against BIP69's own test vectors, low-R from real signatures (rust-bitcoin's public
//! test data), the per-wallet profile and its findings, the change-position reason, unknowns
//! and the JSON shapes.

use super::fingerprint::{
    self, ANTI_FEE_SNIPING_WINDOW, CHANGE_POSITION_MIN_SPENDS, ChangeSide, Locktime, Order,
    SAME_FEE_RATE_MIN_SPENDS, SequenceStyle, Style, Traits, TxMeta, TxVersion,
    WHOLE_FEE_RATE_TOLERANCE, whole_fee_rate,
};
use super::selection::{OLDEST_FIRST_MIN_INPUTS, oldest_first};
use super::tests::{EXT, MINE, MY_CHANGE, W, W2, Who, addr, settings};
use super::*;
use crate::wallet::transactions::{InputView, OutputView};
use bitcoin::consensus::encode::deserialize_hex;
use bitcoin::{Address, Network, ScriptBuf, Transaction, TxIn, Witness};
use serde_json::json;

/// One transaction's rows, owning their strings, with its raw facts.
#[derive(Clone, Default)]
struct Rows {
    txid: String,
    ins: Vec<InputView>,
    outs: Vec<OutputView>,
    meta: TxMeta,
}

/// A v2 spend at `height` (locktime 0, inputs final) — the facts a v9 row has.
fn rows(n: u32, height: u32) -> Rows {
    Rows {
        txid: format!("{n:064x}"),
        meta: TxMeta {
            version: Some(2),
            locktime: Some(0),
            height: Some(height),
            ..TxMeta::default()
        },
        ..Rows::default()
    }
}

impl Rows {
    /// An input spending `prev:vout` of `value`, owned by `who`, with `sequence`.
    fn input(mut self, prev: &str, vout: u32, value: i64, who: Who, sequence: u32) -> Self {
        self.ins.push(InputView {
            vin: u32::try_from(self.ins.len()).unwrap(),
            prev_txid: prev.to_string(),
            prev_vout: vout,
            value: Some(value),
            address: Some(addr('w', 0x30 + u8::try_from(self.ins.len()).unwrap())),
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            from_your_spend: false,
            path: who.map(|(_, c)| (c, 0)),
            chain: who.map_or(0, |(_, c)| c),
            sequence: Some(sequence),
            low_r: who.map(|_| true),
        });
        self
    }

    /// An input of yours, final, spending a coin named after the tx.
    fn mine(self) -> Self {
        let prev = format!("{:064x}", 0xa000 + self.ins.len());
        self.input(&prev, 0, 100_000, MINE, u32::MAX)
    }

    fn output(mut self, value: i64, address: String, who: Who) -> Self {
        self.outs.push(OutputView {
            vout: u32::try_from(self.outs.len()).unwrap(),
            value,
            address: Some(address),
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            path: who.map(|(_, c)| (c, 0)),
            chain: who.map_or(0, |(_, c)| c),
        });
        self
    }

    fn view(&self) -> TxView<'_> {
        TxView::new(&self.ins, &self.outs).with_meta(self.meta)
    }
}

/// The views of `rows` as a history (heights from their meta).
fn history(rows: &[Rows]) -> Vec<HistoryTx<'_>> {
    rows.iter()
        .map(|r| HistoryTx {
            txid: &r.txid,
            pending: false,
            height: r.meta.height,
            time: r.meta.height.map(|h| 1_700_000_000 + u64::from(h) * 600),
            fee: r.meta.fee,
            vsize: r.meta.vsize,
            view: r.view(),
        })
        .collect()
}

/// A spend of yours: one coin in, a payment and your change, the change last (or first).
fn spend(n: u32, change_last: bool) -> Rows {
    let r = rows(n, 100 + n).mine();
    let pay = |r: Rows| r.output(30_000, addr('w', 0xaa), EXT);
    let change = |r: Rows| {
        r.output(
            60_000,
            addr('w', 0x40 + u8::try_from(n).unwrap()),
            MY_CHANGE,
        )
    };
    if change_last {
        change(pay(r))
    } else {
        pay(change(r))
    }
}

// ---------- the traits ----------

#[test]
fn versions() {
    assert_eq!(
        [1, 2, 3, 4, 0, -1].map(TxVersion::of),
        [
            TxVersion::V1,
            TxVersion::V2,
            TxVersion::V3,
            TxVersion::Other,
            TxVersion::Other,
            TxVersion::Other
        ]
    );
}

#[test]
fn locktimes_zero_at_the_height_other_height_and_time() {
    let h = Some(800_000);
    assert_eq!(Locktime::of(0, h), Some(Locktime::Zero));
    assert_eq!(Locktime::of(0, None), Some(Locktime::Zero));
    assert_eq!(Locktime::of(799_999, h), Some(Locktime::AtHeight));
    assert_eq!(Locktime::of(800_000, h), Some(Locktime::AtHeight));
    assert_eq!(
        Locktime::of(800_000 - ANTI_FEE_SNIPING_WINDOW, h),
        Some(Locktime::AtHeight)
    );
    assert_eq!(
        Locktime::of(800_000 - ANTI_FEE_SNIPING_WINDOW - 1, h),
        Some(Locktime::OtherHeight)
    );
    assert_eq!(Locktime::of(800_001, h), Some(Locktime::OtherHeight));
    assert_eq!(Locktime::of(1, h), Some(Locktime::OtherHeight));
    assert_eq!(Locktime::of(499_999_999, h), Some(Locktime::OtherHeight));
    assert_eq!(Locktime::of(500_000_000, h), Some(Locktime::Time));
    assert_eq!(Locktime::of(u32::MAX, None), Some(Locktime::Time));
    // A height locktime with nothing to compare it to is unknown.
    assert_eq!(Locktime::of(800_000, None), None);
}

#[test]
fn sequence_styles_and_rbf() {
    use SequenceStyle::*;
    assert_eq!(SequenceStyle::of(&[0xffff_ffff, 0xffff_ffff]), Some(Final));
    assert_eq!(SequenceStyle::of(&[0xffff_fffe]), Some(NoRbf));
    assert_eq!(SequenceStyle::of(&[0xffff_fffd, 0xffff_fffd]), Some(Rbf));
    assert_eq!(SequenceStyle::of(&[144, 144]), Some(Other));
    assert_eq!(SequenceStyle::of(&[0xffff_ffff, 0xffff_fffd]), Some(Mixed));
    assert_eq!(SequenceStyle::of(&[]), None);
    // RBF: any input below 0xfffffffe.
    let rbf_of = |seqs: &[u32]| {
        let mut r = rows(1, 100);
        for (k, &s) in seqs.iter().enumerate() {
            r = r.input(&format!("{:064x}", k + 1), 0, 1_000, MINE, s);
        }
        let r = r.output(500, addr('w', 0xaa), EXT);
        fingerprint::traits(&r.view()).unwrap().rbf
    };
    assert_eq!(rbf_of(&[0xffff_ffff]), Some(false));
    assert_eq!(rbf_of(&[0xffff_fffe]), Some(false));
    assert_eq!(rbf_of(&[0xffff_fffd]), Some(true));
    assert_eq!(rbf_of(&[0xffff_ffff, 0]), Some(true));
}

// BIP69's test vectors (bitcoin/bips, bip-0069.mediawiki), as the BIP lists them sorted.
/// Transaction 0a6a357e…c4c3, its 17 inputs in BIP69 order (previous txid, vout).
const BIP69_INPUTS_1: [(&str, u32); 17] = [
    (
        "0e53ec5dfb2cb8a71fec32dc9a634a35b7e24799295ddd5278217822e0b31f57",
        0,
    ),
    (
        "26aa6e6d8b9e49bb0630aac301db6757c02e3619feb4ee0eea81eb1672947024",
        1,
    ),
    (
        "28e0fdd185542f2c6ea19030b0796051e7772b6026dd5ddccd7a2f93b73e6fc2",
        0,
    ),
    (
        "381de9b9ae1a94d9c17f6a08ef9d341a5ce29e2e60c36a52d333ff6203e58d5d",
        1,
    ),
    (
        "3b8b2f8efceb60ba78ca8bba206a137f14cb5ea4035e761ee204302d46b98de2",
        0,
    ),
    (
        "402b2c02411720bf409eff60d05adad684f135838962823f3614cc657dd7bc0a",
        1,
    ),
    (
        "54ffff182965ed0957dba1239c27164ace5a73c9b62a660c74b7b7f15ff61e7a",
        1,
    ),
    (
        "643e5f4e66373a57251fb173151e838ccd27d279aca882997e005016bb53d5aa",
        0,
    ),
    (
        "6c1d56f31b2de4bfc6aaea28396b333102b1f600da9c6d6149e96ca43f1102b1",
        1,
    ),
    (
        "7a1de137cbafb5c70405455c49c5104ca3057a1f1243e6563bb9245c9c88c191",
        0,
    ),
    (
        "7d037ceb2ee0dc03e82f17be7935d238b35d1deabf953a892a4507bfbeeb3ba4",
        1,
    ),
    (
        "a5e899dddb28776ea9ddac0a502316d53a4a3fca607c72f66c470e0412e34086",
        0,
    ),
    (
        "b4112b8f900a7ca0c8b0e7c4dfad35c6be5f6be46b3458974988e1cdb2fa61b8",
        0,
    ),
    (
        "bafd65e3c7f3f9fdfdc1ddb026131b278c3be1af90a4a6ffa78c4658f9ec0c85",
        0,
    ),
    (
        "de0411a1e97484a2804ff1dbde260ac19de841bebad1880c782941aca883b4e9",
        1,
    ),
    (
        "f0a130a84912d03c1d284974f563c5949ac13f8342b8112edff52971599e6a45",
        0,
    ),
    (
        "f320832a9d2e2452af63154bc687493484a0e7745ebd3aaf9ca19eb80834ad60",
        0,
    ),
];

/// Transaction 28204cad…9a5f: two inputs of one previous tx (vout 0, 1), and two outputs
/// (value, P2PKH script).
const BIP69_PREV_2: &str = "35288d269cee1941eaebb2ea85e32b42cdb2b04284a56d8b14dcc3f5c65d6055";
const BIP69_OUTPUTS_2: [(i64, &str); 2] = [
    (
        400_057_456,
        "76a9144a5fba237213a062f6f57978f796390bdcf8d01588ac",
    ),
    (
        40_000_000_000,
        "76a9145be32612930b8323add2212a4ec03c1562084f8488ac",
    ),
];

fn with_inputs(keys: &[(&str, u32)]) -> Rows {
    let mut r = rows(1, 100);
    for (prev, vout) in keys {
        r = r.input(prev, *vout, 1_000, MINE, u32::MAX);
    }
    r.output(500, addr('w', 0xaa), EXT)
}

fn address_of(script_hex: &str) -> String {
    let script = ScriptBuf::from_hex(script_hex).unwrap();
    Address::from_script(&script, Network::Bitcoin)
        .unwrap()
        .to_string()
}

fn with_outputs(outs: &[(i64, String)]) -> Rows {
    let mut r = rows(1, 100).mine();
    for (value, address) in outs {
        r = r.output(*value, address.clone(), EXT);
    }
    r
}

fn order_of(r: &Rows) -> (Option<Order>, Option<Order>) {
    let t = fingerprint::traits(&r.view()).unwrap();
    (t.inputs_order, t.outputs_order)
}

#[test]
fn bip69_inputs_against_the_bips_vectors() {
    assert_eq!(
        order_of(&with_inputs(&BIP69_INPUTS_1)).0,
        Some(Order::Sorted)
    );
    let mut shuffled = BIP69_INPUTS_1;
    shuffled.swap(3, 11);
    assert_eq!(order_of(&with_inputs(&shuffled)).0, Some(Order::Unsorted));
    // Same previous tx: by output index.
    assert_eq!(
        order_of(&with_inputs(&[(BIP69_PREV_2, 0), (BIP69_PREV_2, 1)])).0,
        Some(Order::Sorted)
    );
    assert_eq!(
        order_of(&with_inputs(&[(BIP69_PREV_2, 1), (BIP69_PREV_2, 0)])).0,
        Some(Order::Unsorted)
    );
    // One input: nothing to tell.
    assert_eq!(
        order_of(&with_inputs(&[(BIP69_PREV_2, 1)])).0,
        Some(Order::NotApplicable)
    );
}

// The byte-order detail: BIP69 sorts the previous hashes "in reversed byte-order" — the txid
// as shown. In the hash's own (internal) byte order these two would sort the other way round.
#[test]
fn bip69_compares_txids_as_shown_not_in_internal_byte_order() {
    let a = format!("00{}", "ff".repeat(31)); // shown first; internal bytes start with ff
    let b = format!("ff{}", "00".repeat(31)); // shown last; internal bytes start with 00
    let internal = |hex: &str| {
        use bitcoin::hex::FromHex;
        let mut bytes = Vec::<u8>::from_hex(hex).unwrap();
        bytes.reverse();
        bytes
    };
    assert!(internal(&a) > internal(&b));
    assert_eq!(
        order_of(&with_inputs(&[(&a, 0), (&b, 0)])).0,
        Some(Order::Sorted)
    );
    assert_eq!(
        order_of(&with_inputs(&[(&b, 0), (&a, 0)])).0,
        Some(Order::Unsorted)
    );
}

#[test]
fn bip69_outputs_against_the_bips_vector_and_a_tie() {
    let vector: Vec<(i64, String)> = BIP69_OUTPUTS_2
        .iter()
        .map(|(v, s)| (*v, address_of(s)))
        .collect();
    assert_eq!(order_of(&with_outputs(&vector)).1, Some(Order::Sorted));
    let swapped = [vector[1].clone(), vector[0].clone()];
    assert_eq!(order_of(&with_outputs(&swapped)).1, Some(Order::Unsorted));
    // Equal values: by scriptPubKey bytes (0x4a… before 0x5b…).
    let tie = |first: usize, second: usize| {
        with_outputs(&[
            (1_000, vector[first].1.clone()),
            (1_000, vector[second].1.clone()),
        ])
    };
    assert_eq!(order_of(&tie(0, 1)).1, Some(Order::Sorted));
    assert_eq!(order_of(&tie(1, 0)).1, Some(Order::Unsorted));
    assert_eq!(
        order_of(&with_outputs(&[(1_000, vector[0].1.clone())])).1,
        Some(Order::NotApplicable)
    );
}

// ---------- low-R, from real signatures ----------

/// rust-bitcoin's public test transaction (`blockdata/witness.rs`, a P2WPKH spend with two
/// inputs): the first input's signature has a high R (`3045022100 84…`, 72 bytes with its
/// sighash byte), the second a low R (`30440220 3e…`).
const RUST_BITCOIN_P2WPKH: &str = "02000000000102b44f26b275b8ad7b81146ba3dbecd081f9c1ea0dc05b97516f56045cfcd3df030100000000ffffffff1cb4749ae827c0b75f3d0a31e63efc8c71b47b5e3634a4c698cd53661cab09170100000000ffffffff020b3a0500000000001976a9143ea74de92762212c96f4dd66c4d72a4deb20b75788ac630500000000000016001493a8dfd1f0b6a600ab01df52b138cda0b82bb7080248304502210084622878c94f4c356ce49c8e33a063ec90f6ee9c0208540888cfab056cd1fca9022014e8dbfdfa46d318c6887afd92dcfa54510e057565e091d64d2ee3a66488f82c0121026e181ffb98ebfe5a64c983073398ea4bcd1548e7b971b4c175346a25a1c12e950247304402203ef00489a0d549114977df2820fab02df75bebb374f5eee9e615107121658cfa02204751f2d1784f8e841bff6d3bcf2396af2f1a5537c0e4397224873fbd3bfbe9cf012102ae6aa498ce2dd204e9180e71b4fb1260fe3d1a95c8025b34e56a9adf5f278af200000000";

/// The two signatures (high, low) and the first public key of that tx.
fn real_sigs() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let tx: Transaction = deserialize_hex(RUST_BITCOIN_P2WPKH).unwrap();
    let w0: Vec<&[u8]> = tx.input[0].witness.iter().collect();
    let w1: Vec<&[u8]> = tx.input[1].witness.iter().collect();
    (w0[0].to_vec(), w1[0].to_vec(), w0[1].to_vec())
}

fn input_with(witness: Vec<Vec<u8>>, script_sig: ScriptBuf) -> TxIn {
    TxIn {
        script_sig,
        witness: Witness::from_slice(&witness),
        ..TxIn::default()
    }
}

#[test]
fn low_r_of_p2wpkh_from_the_real_transaction() {
    let tx: Transaction = deserialize_hex(RUST_BITCOIN_P2WPKH).unwrap();
    let low: Vec<Option<bool>> = tx
        .input
        .iter()
        .map(|i| fingerprint::low_r(i, ScriptType::P2wpkh))
        .collect();
    assert_eq!(low, [Some(false), Some(true)]);
    let (high, low, _) = real_sigs();
    assert_eq!((high.len(), low.len()), (72, 71)); // DER + the sighash byte
}

#[test]
fn low_r_of_the_other_script_types() {
    let (high, low, key) = real_sigs();
    let push = |items: &[&[u8]]| {
        let mut b = bitcoin::script::Builder::new();
        for item in items {
            b = b.push_slice(<&bitcoin::script::PushBytes>::try_from(*item).unwrap());
        }
        b.into_script()
    };
    // P2PKH: [sig, key] in the scriptSig.
    let p2pkh = |sig: &[u8]| input_with(vec![], push(&[sig, &key]));
    assert_eq!(
        fingerprint::low_r(&p2pkh(&low), ScriptType::P2pkh),
        Some(true)
    );
    assert_eq!(
        fingerprint::low_r(&p2pkh(&high), ScriptType::P2pkh),
        Some(false)
    );
    // P2SH-P2WPKH: the redeem script pushed, the signature in the witness.
    let nested = input_with(vec![low.clone(), key.clone()], push(&[&[0u8; 22]]));
    assert_eq!(fingerprint::low_r(&nested, ScriptType::P2sh), Some(true));
    // P2WSH multisig: [dummy, sig, sig, script] — every signature must be low.
    let script = vec![0x52, 0xae]; // stands in for the witness script (not parsed)
    let wsh = |a: &[u8], b: &[u8]| {
        input_with(
            vec![vec![], a.to_vec(), b.to_vec(), script.clone()],
            ScriptBuf::new(),
        )
    };
    assert_eq!(
        fingerprint::low_r(&wsh(&low, &low), ScriptType::P2wsh),
        Some(true)
    );
    assert_eq!(
        fingerprint::low_r(&wsh(&low, &high), ScriptType::P2wsh),
        Some(false)
    );
    // P2SH-P2WSH multisig, and legacy P2SH multisig in the scriptSig.
    assert_eq!(
        fingerprint::low_r(&wsh(&low, &low), ScriptType::P2sh),
        Some(true)
    );
    let legacy = input_with(vec![], push(&[&[], &low, &high, &script]));
    assert_eq!(fingerprint::low_r(&legacy, ScriptType::P2sh), Some(false));
    // Taproot (Schnorr), an unknown type, a missing or unparseable signature: unknown.
    let schnorr = input_with(vec![vec![7; 64]], ScriptBuf::new());
    assert_eq!(fingerprint::low_r(&schnorr, ScriptType::P2tr), None);
    assert_eq!(fingerprint::low_r(&nested, ScriptType::Unknown), None);
    let garbage = input_with(vec![vec![0x30, 1, 2], key.clone()], ScriptBuf::new());
    assert_eq!(fingerprint::low_r(&garbage, ScriptType::P2wpkh), None);
    assert_eq!(
        fingerprint::low_r(&input_with(vec![], ScriptBuf::new()), ScriptType::P2wpkh),
        None
    );
    let no_sigs = input_with(vec![vec![], script.clone()], ScriptBuf::new());
    assert_eq!(fingerprint::low_r(&no_sigs, ScriptType::P2wsh), None);
}

#[test]
fn an_unknown_potentially_ecdsa_input_makes_the_low_r_aggregate_unknown() {
    let mut r = spend(1, true).mine();
    // Both inputs are owned P2WPKH; the second signature's low-R answer is unknown.
    r.ins[1].low_r = None;
    assert_eq!(
        fingerprint::traits(&r.view()).unwrap().low_r,
        None,
        "one unreadable potentially-ECDSA input makes the whole aggregate unknown"
    );
}

#[test]
fn taproot_is_not_applicable_and_all_known_inputs_keep_their_low_r_answer() {
    let mut taproot_and_known = spend(1, true).mine();
    taproot_and_known.ins[0].address = Some(addr('t', 0x50));
    taproot_and_known.ins[0].low_r = None;
    assert_eq!(
        fingerprint::traits(&taproot_and_known.view())
            .unwrap()
            .low_r,
        Some(true),
        "owned Taproot is skipped; the known-low P2WPKH input still answers"
    );

    let all_known = spend(2, true).mine();
    assert_eq!(
        fingerprint::traits(&all_known.view()).unwrap().low_r,
        Some(true)
    );
}

// ---------- the per-spend note ----------

#[test]
fn a_spend_gets_its_traits_as_a_note() {
    let mut r = spend(1, true);
    r.meta.locktime = Some(100); // its block is 101: at the height
    r.ins[0].sequence = Some(0xffff_fffd);
    let f = fingerprint::wallet_fingerprint(&r.view(), &HistoryIndex::default(), &settings());
    assert_eq!(
        serde_json::to_value(&f).unwrap(),
        json!([{"kind": "wallet_fingerprint", "level": "note", "outputs": [], "inputs": [],
                "traits": {"version": "v2", "locktime": "at_height", "rbf": true,
                           "sequence": "rbf", "inputs_order": "not_applicable",
                           "outputs_order": "sorted", "low_r": true}}])
    );
    // It appears among the detail's findings, as a Note.
    let all = analyze(&r.view(), &HistoryIndex::default(), &settings());
    assert!(
        all.iter()
            .any(|f| matches!(f.kind, FindingKind::WalletFingerprint { .. })
                && f.level == Level::Note)
    );
}

#[test]
fn received_payments_coinbases_coinjoins_and_unknown_details_give_no_fingerprint() {
    let none = |r: &Rows| {
        fingerprint::traits(&r.view()).is_none()
            && fingerprint::wallet_fingerprint(&r.view(), &HistoryIndex::default(), &settings())
                .is_empty()
    };
    // Received: the inputs are someone else's.
    let received = rows(1, 100)
        .input(&"11".repeat(32), 0, 50_000, EXT, 0xffff_fffd)
        .output(40_000, addr('w', 1), MINE);
    assert!(none(&received));
    // A row stored before v9: no version (and no sequences).
    let mut old = spend(2, true);
    old.meta = TxMeta {
        height: Some(102),
        ..TxMeta::default()
    };
    old.ins[0].sequence = None;
    assert!(none(&old));
    // A coinjoin: its builder is the coordinator.
    let mut cj = rows(3, 100).input(&"22".repeat(32), 0, 1_000_500, MINE, u32::MAX);
    for k in 0..4 {
        cj = cj.input(&format!("{:064x}", 0x50 + k), 0, 1_000_500, EXT, u32::MAX);
    }
    cj = cj.output(1_000_000, addr('w', 9), MINE);
    for k in 0..4 {
        cj = cj.output(1_000_000, addr('w', 0xb0 + k), EXT);
    }
    assert!(none(&cj));
    // Every trait unknown: no note (a view without meta and sequences, one input, one output).
    let unknown = Traits::default();
    assert!(unknown.is_empty());
}

#[test]
fn a_five_party_join_gives_no_fingerprint() {
    // A join with distinct input values and one coin of yours: the coordinator built it.
    let mut join = rows(10, 100);
    join = join.input(&format!("{:064x}", 0xa001), 0, 1_200_000, MINE, u32::MAX);
    for (k, value) in [830_000, 2_410_000, 655_000, 910_000].iter().enumerate() {
        join = join.input(
            &format!("{:064x}", 0xb000 + k as u32),
            0,
            *value,
            EXT,
            u32::MAX,
        );
    }
    join = join.output(500_000, addr('w', 0x80), MINE);
    for k in 0..4 {
        join = join.output(500_000, addr('w', 0x81 + k), EXT);
    }
    join = join.output(699_000, addr('w', 0x90), MY_CHANGE);
    for (k, value) in [330_500, 1_910_700, 155_300].iter().enumerate() {
        join = join.output(*value, addr('w', 0x91 + k as u8), EXT);
    }
    assert!(
        fingerprint::traits(&join.view()).is_none(),
        "a coinjoin has no wallet fingerprint"
    );
}

#[test]
fn an_own_split_gives_a_wallet_fingerprint() {
    // Every input is yours: your wallet built the split, so its traits are read.
    let mut own = rows(11, 101);
    for _ in 0..3 {
        own = own.mine();
    }
    own = own
        .output(90_000, addr('w', 0xa1), MINE)
        .output(90_000, addr('w', 0xa2), MINE)
        .output(90_000, addr('w', 0xa3), MINE)
        .output(29_000, addr('w', 0xa4), MY_CHANGE);
    assert!(
        fingerprint::traits(&own.view()).is_some(),
        "a split of your own coins is your spend"
    );
}

// ---------- per wallet ----------

// D44: the sequence style is counted per wallet like every other trait.
#[test]
fn the_profile_counts_the_sequence_style() {
    let mut spends: Vec<Rows> = (1..=3).map(|n| spend(n, true)).collect(); // every input final
    spends.push(rows(4, 104).input(&"ab".repeat(32), 0, 100_000, MINE, 0xffff_fffd));
    let p = fingerprint::profiles(&history(&spends));
    assert_eq!(
        p[0].sequence,
        std::collections::BTreeMap::from([(SequenceStyle::Final, 3), (SequenceStyle::Rbf, 1)])
    );
    let json = serde_json::to_value(&p[0]).unwrap();
    assert_eq!(json["sequence"], serde_json::json!({"final": 3, "rbf": 1}));
}

#[test]
fn the_change_position_caution_needs_five_spends_all_in_one_place() {
    let caution = |spends: &[Rows]| -> Option<(ChangeSide, u32)> {
        let p = fingerprint::profiles(&history(spends));
        p.iter().flat_map(|p| &p.notes).find_map(|n| match n.kind {
            FindingKind::ChangePosition { position, spends } => {
                assert_eq!(n.level, Level::Caution);
                Some((position, spends))
            }
            _ => None,
        })
    };
    let last: Vec<Rows> = (1..=CHANGE_POSITION_MIN_SPENDS)
        .map(|n| spend(n, true))
        .collect();
    assert_eq!(caution(&last), Some((ChangeSide::Last, 5)));
    assert_eq!(
        fingerprint::change_sides(&history(&last)),
        HashMap::from([(W.to_string(), ChangeSide::Last)])
    );
    assert_eq!(caution(&last[..4]), None, "four could be chance");
    let first: Vec<Rows> = (1..=5).map(|n| spend(n, false)).collect();
    assert_eq!(caution(&first), Some((ChangeSide::First, 5)));
    let mut varied = last.clone();
    varied.push(spend(9, false));
    assert_eq!(caution(&varied), None, "the change moved once");
    assert!(fingerprint::change_sides(&history(&varied)).is_empty());
}

#[test]
fn the_change_position_reason_fires_only_on_the_real_change() {
    let habit = HistoryIndex::default()
        .with_change_sides(HashMap::from([(W.to_string(), ChangeSide::Last)]));
    // Change last, no other heuristic picks (30,000 and 60,000 both round): position alone.
    let r = spend(7, true);
    let found = heuristics_change(&r, &HistoryIndex::default());
    assert!(found.is_empty(), "without the habit nothing tells");
    assert_eq!(
        heuristics_change(&r, &habit),
        vec![FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::Position]
        }]
    );
    // The habit points at the last output, but this spend's change is first: the observer would
    // be wrong — nothing is said.
    assert!(heuristics_change(&spend(8, false), &habit).is_empty());
    // A wallet without a habit spending too: abstain.
    let mut two = spend(9, true);
    two = two.input(&"44".repeat(32), 0, 100_000, Some((W2, 0)), u32::MAX);
    assert!(heuristics_change(&two, &habit).is_empty());
    // Through the whole pipeline: five spends with change last → each one's change is
    // identifiable, by position.
    let last: Vec<Rows> = (1..=5).map(|n| spend(n, true)).collect();
    let txs = history(&last);
    let index = HistoryIndex::default().with_change_sides(fingerprint::change_sides(&txs));
    assert!(txs.iter().all(|t| heuristics_change_view(&t.view, &index)
        == vec![FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::Position]
        }]));
}

// D44: a change always in the middle is picked when the middle is one output — a spend
// with exactly three outputs — and nowhere else.
#[test]
fn a_middle_habit_picks_the_middle_of_three_outputs_only() {
    let habit = HistoryIndex::default()
        .with_change_sides(HashMap::from([(W.to_string(), ChangeSide::Middle)]));
    let three = |n: u32| {
        rows(n, 100 + n)
            .mine()
            .output(30_000, addr('w', 0xaa), EXT)
            .output(
                60_000,
                addr('w', 0x40 + u8::try_from(n).unwrap()),
                MY_CHANGE,
            )
            .output(20_000, addr('w', 0xab), EXT)
    };
    assert_eq!(
        heuristics_change(&three(11), &habit),
        vec![FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::Position]
        }]
    );
    let four = three(12).output(10_000, addr('w', 0xac), EXT);
    assert!(
        heuristics_change(&four, &habit).is_empty(),
        "two middles: no single pick"
    );
    // Five spends with change in the middle of three: the habit, then each one's reason.
    let middle: Vec<Rows> = (1..=5).map(three).collect();
    let txs = history(&middle);
    let sides = fingerprint::change_sides(&txs);
    assert_eq!(sides.get(W), Some(&ChangeSide::Middle));
    let index = HistoryIndex::default().with_change_sides(sides);
    assert!(txs.iter().all(|t| heuristics_change_view(&t.view, &index)
        == vec![FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::Position]
        }]));
}

fn heuristics_change(r: &Rows, index: &HistoryIndex) -> Vec<FindingKind> {
    heuristics_change_view(&r.view(), index)
}

fn heuristics_change_view(view: &TxView<'_>, index: &HistoryIndex) -> Vec<FindingKind> {
    analyze(view, index, &settings())
        .into_iter()
        .filter(|f| matches!(f.kind, FindingKind::ChangeIdentifiable { .. }))
        .map(|f| f.kind)
        .collect()
}

#[test]
fn a_switch_of_style_is_a_note_with_its_date() {
    let v = |n: u32, version: i32| {
        let mut r = spend(n, n.is_multiple_of(2));
        r.meta.version = Some(version);
        r
    };
    let switched = [v(1, 1), v(2, 1), v(3, 2), v(4, 2), v(5, 2)];
    let p = fingerprint::profiles(&history(&switched));
    let style = |version| Style {
        version,
        locktime: Locktime::Zero,
        sequence: SequenceStyle::Final,
    };
    assert_eq!(
        p[0].notes,
        [fingerprint::WalletNote {
            kind: FindingKind::FingerprintChanged {
                from: style(TxVersion::V1),
                to: style(TxVersion::V2),
                txid: switched[2].txid.clone(),
                height: Some(103),
                time: Some(1_700_000_000 + 103 * 600),
            },
            level: Level::Note,
        }]
    );
    assert_eq!(
        serde_json::to_value(&p[0].notes[0]).unwrap(),
        json!({"kind": "fingerprint_changed", "level": "note",
               "from": {"version": "v1", "locktime": "zero", "sequence": "final"},
               "to": {"version": "v2", "locktime": "zero", "sequence": "final"},
               "txid": switched[2].txid, "height": 103, "time": 1_700_061_800})
    );
    // One odd spend first, or styles back and forth: no switch.
    let one_odd = [v(1, 1), v(2, 2), v(3, 2)];
    assert!(
        fingerprint::profiles(&history(&one_odd))[0]
            .notes
            .is_empty()
    );
    let back_and_forth = [v(1, 1), v(2, 1), v(3, 2), v(4, 2), v(5, 1), v(6, 1)];
    assert!(
        fingerprint::profiles(&history(&back_and_forth))[0]
            .notes
            .is_empty()
    );
    // Spends without details don't count for (or against) a switch.
    let mut with_old = switched.to_vec();
    let mut old = spend(6, true);
    old.meta.version = None;
    with_old.push(old);
    assert_eq!(fingerprint::profiles(&history(&with_old))[0].notes.len(), 1);
}

// The card heads with the months the wallet's spends span.
#[test]
fn the_profile_spans_its_first_and_last_confirmed_spend() {
    let spends: Vec<Rows> = (1..=3).map(|n| spend(n, true)).collect();
    let json = serde_json::to_value(&fingerprint::profiles(&history(&spends))[0]).unwrap();
    // `history` dates block `h` at 1_700_000_000 + 600 × h; these spends are at 101–103.
    assert_eq!(json["first_time"], 1_700_060_600u64);
    assert_eq!(json["last_time"], 1_700_061_800u64);
}

#[test]
fn a_pending_spend_does_not_move_the_span() {
    let pending = spend(9, true); // height 109: later than every confirmed spend
    let confirmed: Vec<Rows> = (1..=3).map(|n| spend(n, true)).collect();
    let mut txs = history(&confirmed);
    txs.push(HistoryTx {
        txid: &pending.txid,
        pending: true,
        height: None,
        time: None,
        fee: None,
        vsize: None,
        view: pending.view(),
    });
    let json = serde_json::to_value(&fingerprint::profiles(&txs)[0]).unwrap();
    assert_eq!(json["spends"], 4u64, "the pending spend is counted");
    assert_eq!(
        json["last_time"], 1_700_061_800u64,
        "…but it has no block time, so the span stays"
    );
}

#[test]
fn a_spend_without_details_still_counts_towards_the_span() {
    let mut spends: Vec<Rows> = (1..=3).map(|n| spend(n, true)).collect();
    let mut old = spend(9, true);
    old.meta.version = None; // no traits: counted in `missing`
    spends.push(old);
    let json = serde_json::to_value(&fingerprint::profiles(&history(&spends))[0]).unwrap();
    assert_eq!(json["missing"], 1u64);
    assert_eq!(json["last_time"], 1_700_065_400u64);
}

#[test]
fn no_confirmed_spend_leaves_both_times_out_of_the_json() {
    let pending = spend(1, true);
    let txs = vec![HistoryTx {
        txid: &pending.txid,
        pending: true,
        height: None,
        time: None,
        fee: None,
        vsize: None,
        view: pending.view(),
    }];
    let json = serde_json::to_value(&fingerprint::profiles(&txs)[0]).unwrap();
    assert!(
        json.get("first_time").is_none() && json.get("last_time").is_none(),
        "{json}"
    );
}

#[test]
fn a_wallets_profile_counts_each_trait_and_serializes_flat() {
    let mut spends: Vec<Rows> = (1..=5).map(|n| spend(n, true)).collect();
    spends[0].ins[0].sequence = Some(0xffff_fffd);
    let mut old = spend(6, false);
    old.meta.version = None;
    spends.push(old);
    // Someone paying you: not your spend.
    spends.push(
        rows(7, 107)
            .input(&"55".repeat(32), 0, 9_000, EXT, u32::MAX)
            .output(8_000, addr('w', 0x77), MINE),
    );
    let p = fingerprint::profiles(&history(&spends));
    assert_eq!(p.len(), 1);
    assert_eq!(
        serde_json::to_value(&p[0]).unwrap(),
        json!({"wallet": W, "spends": 6, "missing": 1,
               "first_time": 1_700_060_600u64, "last_time": 1_700_063_600u64,
               "version": {"v2": 5}, "locktime": {"zero": 5}, "sequence": {"final": 4, "rbf": 1},
               "rbf": {"yes": 1, "of": 5}, "sorted": {"yes": 5, "of": 5},
               "low_r": {"yes": 5, "of": 5},
               "whole_fee_rate": {"yes": 0, "of": 0}, "oldest_first": {"yes": 0, "of": 0},
               "change": {"first": 1, "last": 5},
               "notes": []})
    );
}

#[test]
fn the_report_carries_the_wallets_and_the_change_position_advice() {
    let spends: Vec<Rows> = (1..=5).map(|n| spend(n, true)).collect();
    let txs = history(&spends);
    let index = HistoryIndex::default().with_change_sides(fingerprint::change_sides(&txs));
    let r = report(&txs, &index, &settings());
    assert_eq!(r.wallets.len(), 1);
    assert_eq!(r.wallets[0].notes.len(), 1);
    let json = serde_json::to_value(&r).unwrap();
    assert!(json["advice"].as_array().unwrap().contains(
        &json!({"kind": "change_position", "wallet": W, "position": "last",
                              "level": "caution"})
    ));
    assert_eq!(
        json["wallets"][0]["notes"],
        json!([{"kind": "change_position", "position": "last", "spends": 5,
                "level": "caution"}])
    );
    // Four spends: no Caution, no advice.
    let txs = history(&spends[..4]);
    let r = report(&txs, &HistoryIndex::default(), &settings());
    assert!(r.wallets[0].notes.is_empty());
    assert!(
        !r.advice
            .iter()
            .any(|a| matches!(a.kind, advice::AdviceKind::ChangePosition { .. }))
    );
}

#[test]
fn no_wallet_software_is_named_in_the_json() {
    let spends: Vec<Rows> = (1..=5).map(|n| spend(n, true)).collect();
    let txs = history(&spends);
    let text = serde_json::to_string(&report(&txs, &HistoryIndex::default(), &settings())).unwrap()
        + &serde_json::to_string(&analyze(
            &spends[0].view(),
            &HistoryIndex::default(),
            &settings(),
        ))
        .unwrap();
    for name in [
        "sparrow", "electrum", "core", "wasabi", "ledger", "trezor", "bitbox", "samourai",
    ] {
        assert!(!text.to_lowercase().contains(name), "{name}");
    }
}

// ---------- whole-number fee rate (D52) ----------

#[test]
fn a_fee_rate_within_five_hundredths_of_a_whole_number_is_whole() {
    assert_eq!(WHOLE_FEE_RATE_TOLERANCE, 20, "1/20 = 0.05");
    // 100 vB: 5.05 and 4.95 are whole, 5.06 and 4.94 aren't — exact, no float.
    assert_eq!(whole_fee_rate(505, 100), Some(5));
    assert_eq!(whole_fee_rate(495, 100), Some(5));
    assert_eq!(whole_fee_rate(506, 100), None);
    assert_eq!(whole_fee_rate(494, 100), None);
    assert_eq!(whole_fee_rate(1_130, 113), Some(10));
    // 141 vB at 1,000 sats: 7.09 sat/vB.
    assert_eq!(whole_fee_rate(1_000, 141), None);
    // Below 1 sat/vB is not a whole number someone picked; exactly 1 is.
    assert_eq!(whole_fee_rate(3, 100), None);
    assert_eq!(whole_fee_rate(100, 100), Some(1));
    // Huge values don't overflow.
    assert_eq!(whole_fee_rate(u64::MAX, 1), None);
}

/// [`spend`] with a stored fee and size.
fn spend_at_rate(n: u32, fee: u64, vsize: u64) -> Rows {
    let mut r = spend(n, true);
    r.meta.fee = Some(fee);
    r.meta.vsize = Some(vsize);
    r
}

#[test]
fn the_whole_fee_rate_is_a_trait_unknown_without_fee_or_size() {
    let traits = |r: &Rows| fingerprint::traits(&r.view()).unwrap();
    let whole = traits(&spend_at_rate(1, 1_130, 113));
    assert_eq!(
        (whole.whole_fee_rate, whole.fee_rate),
        (Some(true), Some(10))
    );
    let odd = traits(&spend_at_rate(1, 1_000, 113));
    assert_eq!((odd.whole_fee_rate, odd.fee_rate), (Some(false), None));
    // No fee (an input value unknown) or no size: unknown, not "not whole".
    let mut no_fee = spend_at_rate(1, 1_130, 113);
    no_fee.meta.fee = None;
    assert_eq!(traits(&no_fee).whole_fee_rate, None);
    let zero = traits(&spend_at_rate(1, 1_130, 0));
    assert_eq!(zero.whole_fee_rate, None);
    // In the spend's Note, as data.
    let json = serde_json::to_value(analyze(
        &spend_at_rate(1, 1_130, 113).view(),
        &HistoryIndex::default(),
        &settings(),
    ))
    .unwrap();
    assert_eq!(json[0]["traits"]["whole_fee_rate"], true);
    assert_eq!(json[0]["traits"]["fee_rate"], 10);
}

#[test]
fn the_profile_counts_whole_fee_rates_and_names_one_used_every_time() {
    assert_eq!(SAME_FEE_RATE_MIN_SPENDS, 3);
    let same: Vec<Rows> = (1..=3).map(|n| spend_at_rate(n, 1_130, 113)).collect();
    let p = &fingerprint::profiles(&history(&same))[0];
    assert_eq!((p.whole_fee_rate.yes, p.whole_fee_rate.of), (3, 3));
    assert_eq!(p.same_fee_rate, Some(10));
    // Two spends only: the same rate could be chance.
    let p = &fingerprint::profiles(&history(&same[..2]))[0];
    assert_eq!(p.same_fee_rate, None);
    // Two different whole numbers, or one spend not whole: not "the same each time".
    let mut mixed = same.clone();
    mixed.push(spend_at_rate(4, 1_243, 113)); // 11 sat/vB
    let p = &fingerprint::profiles(&history(&mixed))[0];
    assert_eq!(
        ((p.whole_fee_rate.yes, p.whole_fee_rate.of), p.same_fee_rate),
        ((4, 4), None)
    );
    let mut one_odd = same.clone();
    one_odd.push(spend_at_rate(4, 1_000, 113));
    let p = &fingerprint::profiles(&history(&one_odd))[0];
    assert_eq!(
        ((p.whole_fee_rate.yes, p.whole_fee_rate.of), p.same_fee_rate),
        ((3, 4), None)
    );
    // A spend with no fee stored doesn't count either way.
    let mut unknown = same;
    unknown.push(spend(4, true));
    let p = &fingerprint::profiles(&history(&unknown))[0];
    assert_eq!(
        ((p.whole_fee_rate.yes, p.whole_fee_rate.of), p.same_fee_rate),
        ((3, 3), Some(10))
    );
}

// ---------- oldest coins first (D52) ----------

/// A tx at `height` paying `values` to coins of yours (wallet `W`).
fn funding_at(n: u32, height: u32, values: &[i64]) -> Rows {
    let mut r = rows(n, height).input(&format!("{:064x}", 0xf000 + n), 0, 9_000_000, EXT, u32::MAX);
    for (k, &v) in values.iter().enumerate() {
        r = r.output(
            v,
            addr(
                'w',
                0x50 + u8::try_from(n * 4).unwrap() + u8::try_from(k).unwrap(),
            ),
            MINE,
        );
    }
    r
}

/// A spend at `height` of `coins` (`(funding, vout)`), to a payee.
fn spending(n: u32, height: u32, coins: &[(&Rows, u32)]) -> Rows {
    let mut r = rows(n, height);
    for (fund, vout) in coins {
        r = r.input(&fund.txid, *vout, 10_000, MINE, u32::MAX);
    }
    r.output(25_000, addr('w', 0xaa), EXT)
}

/// The oldest-first verdict of the last tx of `rows`, for wallet `W`.
fn verdict(rows: &[Rows]) -> Option<bool> {
    let txs = history(rows);
    let last = rows.last().unwrap().txid.as_str();
    oldest_first(&txs).get(&(last, W)).copied()
}

#[test]
fn oldest_first_needs_every_chosen_coin_older_than_every_coin_left_out() {
    assert_eq!(OLDEST_FIRST_MIN_INPUTS, 3);
    let f: Vec<Rows> = (1..=4).map(|n| funding_at(n, 100 + n, &[10_000])).collect();
    let pick = |coins: &[usize]| {
        let chosen: Vec<(&Rows, u32)> = coins.iter().map(|&k| (&f[k], 0)).collect();
        let mut all = f.clone();
        all.push(spending(9, 120, &chosen));
        verdict(&all)
    };
    assert_eq!(
        pick(&[0, 1, 2]),
        Some(true),
        "the three oldest, the newest left"
    );
    assert_eq!(pick(&[1, 2, 3]), Some(false), "the oldest left out");
    assert_eq!(
        pick(&[0, 1, 3]),
        Some(false),
        "a newer one chosen over an older one"
    );
    // Two inputs: any choice looks like it by chance — no answer.
    let mut two = f.clone();
    two.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0)]));
    assert_eq!(verdict(&two), None);
}

#[test]
fn oldest_first_ties_in_one_block_never_count_against_it() {
    // Two coins of the same block, in two transactions: no order between them.
    let mut f: Vec<Rows> = (1..=2).map(|n| funding_at(n, 100 + n, &[10_000])).collect();
    f.push(funding_at(3, 110, &[10_000]));
    f.push(funding_at(4, 110, &[10_000]));
    let mut a = f.clone();
    a.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&f[3], 0)]));
    assert_eq!(
        verdict(&a),
        Some(true),
        "f4 chosen, f3 of the same block left: a tie"
    );
    // Two outputs of one transaction: ordered by their index.
    let g = funding_at(5, 110, &[10_000, 10_000]);
    let mut b = f[..2].to_vec();
    b.push(g.clone());
    b.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&g, 1)]));
    assert_eq!(verdict(&b), Some(false), "output 1 chosen, output 0 left");
    let mut c = f[..2].to_vec();
    c.push(g.clone());
    c.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&g, 0)]));
    assert_eq!(verdict(&c), Some(true), "output 0 chosen, output 1 left");
}

#[test]
fn oldest_first_is_unknown_without_evidence() {
    let f: Vec<Rows> = (1..=3).map(|n| funding_at(n, 100 + n, &[10_000])).collect();
    let all3 = |extra: Option<Rows>| {
        let mut rows = f.clone();
        rows.extend(extra);
        rows.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&f[2], 0)]));
        verdict(&rows)
    };
    assert_eq!(all3(None), None, "every coin chosen: nothing left out");
    // An unconfirmed coin is never available.
    let mut pending = funding_at(4, 0, &[10_000]);
    pending.meta.height = None;
    assert_eq!(all3(Some(pending)), None);
    // A coin confirmed in the spend's own block wasn't there yet.
    assert_eq!(all3(Some(funding_at(4, 120, &[10_000]))), None);
    // A coin a later tx spends was available; one spent in the same block by another tx wasn't.
    let late = funding_at(4, 104, &[10_000]);
    let mut rows = f.clone();
    rows.push(late.clone());
    rows.push(spending(8, 120, &[(&late, 0)]));
    rows.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&f[2], 0)]));
    assert_eq!(
        verdict(&rows),
        None,
        "the coin left was spent in the same block"
    );
    let mut rows = f.clone();
    rows.push(late.clone());
    rows.push(spending(9, 120, &[(&f[0], 0), (&f[1], 0), (&f[2], 0)]));
    rows.push(spending(8, 130, &[(&late, 0)]));
    let txs = history(&rows);
    assert_eq!(
        oldest_first(&txs).get(&(rows[4].txid.as_str(), W)),
        Some(&true)
    );
    // A chosen coin not in the history: unknown.
    let mut rows = f.clone();
    rows.push(funding_at(4, 104, &[10_000]));
    let mut s = spending(9, 120, &[(&f[0], 0), (&f[1], 0)]);
    s = s.input(&"77".repeat(32), 0, 10_000, MINE, u32::MAX);
    rows.push(s);
    assert_eq!(verdict(&rows), None);
    // A pending spend has no block yet.
    let mut rows = f.clone();
    rows.push(funding_at(4, 104, &[10_000]));
    let mut s = spending(9, 0, &[(&f[0], 0), (&f[1], 0), (&f[2], 0)]);
    s.meta.height = None;
    rows.push(s);
    assert_eq!(verdict(&rows), None);
}

#[test]
fn oldest_first_is_counted_on_the_wallet_card() {
    let f: Vec<Rows> = (1..=8).map(|n| funding_at(n, 100 + n, &[10_000])).collect();
    let mut rows = f.clone();
    rows.push(spending(20, 120, &[(&f[0], 0), (&f[1], 0), (&f[2], 0)])); // oldest first
    rows.push(spending(21, 121, &[(&f[3], 0), (&f[4], 0), (&f[6], 0)])); // f6 left: no
    rows.push(spending(22, 122, &[(&f[5], 0), (&f[7], 0)])); // two inputs: not counted
    let p = &fingerprint::profiles(&history(&rows))[0];
    assert_eq!((p.oldest_first.yes, p.oldest_first.of), (1, 2));
}
