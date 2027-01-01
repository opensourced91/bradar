//! The Privacy routes over HTTP: a transaction's findings, the published rules, a coin's privacy.

use super::*;

// D37: every detail carries its privacy findings, stored or pending — computed from the
// same rows, the store's receive counts and the pending txs.
#[tokio::test]
async fn the_detail_carries_privacy_findings() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_tx_privacy");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let txid_paying = |chain, index| {
        data.outpoint_paying(&fake::address(&seg, chain, index))
            .unwrap()
            .txid
            .to_string()
    };
    // The spend at 130: 30,000 (round) to a payee, 19,000 change — the round payment gives
    // the change away. And its wallet fingerprint (D43), read from the tx the fake node
    // served and stored by the live engine (schema v9): version 2, locktime 0, every input
    // final (no RBF), one input, the outputs not in BIP69 order (the larger first); the
    // fake's empty witnesses carry no signature, so low-R is unknown and left out. A plain
    // received payment: nothing (but the key is there) — the sender's fingerprint isn't
    // yours.
    let spend = any_detail_json(&state, &jar, &txid_paying(1, 0)).await;
    assert_eq!(
        spend["privacy"],
        json!([{"kind": "change_identifiable", "reasons": ["round_payment"],
                "level": "caution", "outputs": [1], "inputs": []},
               {"kind": "wallet_fingerprint", "level": "note", "outputs": [], "inputs": [],
                "traits": {"version": "v2", "locktime": "zero", "rbf": false,
                           "sequence": "final", "inputs_order": "not_applicable",
                           "outputs_order": "unsorted", "whole_fee_rate": false}}])
    );
    assert!(spend.get("version").is_none() && spend["inputs"][0].get("sequence").is_none());
    let funding = txid_paying(0, 1);
    assert_eq!(
        any_detail_json(&state, &jar, &funding).await["privacy"],
        json!([])
    );

    // A tiny pending coin from someone else, and a second payment to receive 1.
    let reused = fake::address(&seg, 0, 1).to_string();
    let dust = node.pay(&fake::address(&seg, 0, 6), 500).to_string();
    let again = node.pay(&fake::address(&seg, 0, 1), 8_000).to_string();
    for _ in 0..1000 {
        let b = body(&state, &jar, params(None, None, None))
            .await
            .ok()
            .unwrap();
        if b.pending.as_ref().is_some_and(|p| p.len() == 3) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let d = any_detail_json(&state, &jar, &dust).await;
    assert_eq!(d["pending"], true);
    assert_eq!(
        d["privacy"],
        json!([{"kind": "dust", "value": 500, "level": "caution", "outputs": [0],
                "inputs": []}])
    );
    // Receive 1 has now received twice (stored + pending): both its txs say so.
    let reuse = json!([{"kind": "address_reuse", "address": reused, "times": 2,
                        "level": "exposed", "outputs": [0], "inputs": []}]);
    assert_eq!(
        any_detail_json(&state, &jar, &funding).await["privacy"],
        reuse
    );
    assert_eq!(
        any_detail_json(&state, &jar, &again).await["privacy"],
        reuse
    );

    // A spend merging receive 1's stored coin (20,000) with receive 3's (7,000): 20,000
    // (round) to a payee, 6,000 change — smaller than the smallest coin spent.
    use fake::{Payee, Source};
    let merged = node
        .send_from(
            &[
                Source::Coin(fake::address(&seg, 0, 1)),
                Source::Coin(fake::address(&seg, 0, 3)),
            ],
            &[
                (Payee::Foreign, 20_000),
                (Payee::To(fake::address(&seg, 1, 1)), 6_000),
            ],
        )
        .unwrap()
        .to_string();
    let mut found = Value::Null;
    for _ in 0..1000 {
        let detail =
            transaction_detail(State(Arc::clone(&state)), jar.clone(), Path(merged.clone())).await;
        if let Ok(Json(d)) = detail {
            found = serde_json::to_value(&d).unwrap()["privacy"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let kinds: Vec<&str> = found
        .as_array()
        .expect("the merged spend became pending")
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "address_reuse",
            "merged_coins",
            "change_identifiable",
            "wallet_fingerprint"
        ]
    );
    // A pending spend's fingerprint comes from the tx the engine holds in memory (D43):
    // the fake signals RBF on a mempool tx, every input 0xfffffffd.
    assert_eq!(
        (&found[3]["traits"]["rbf"], &found[3]["traits"]["sequence"]),
        (&json!(true), &json!("rbf"))
    );
    assert_eq!(found[3]["traits"]["locktime"], "zero");
    assert_eq!(found[1]["level"], "caution");
    assert_eq!(found[1]["count"], 2);
    assert_eq!(
        found[2]["reasons"],
        json!(["round_payment", "unnecessary_input"])
    );

    // A Whirlpool-shaped coinjoin: a coin of yours and four of others in, five outputs of
    // 1,000,000 out — one to receive 8.
    node.pay(&fake::address(&seg, 0, 7), 1_000_500);
    let mut ins = vec![Source::Coin(fake::address(&seg, 0, 7))];
    ins.extend((0..4).map(|_| Source::Foreign(1_000_500)));
    let mut outs = vec![(Payee::To(fake::address(&seg, 0, 8)), 1_000_000)];
    outs.extend((0..4).map(|_| (Payee::Foreign, 1_000_000)));
    let joined = node.send_from(&ins, &outs).unwrap().to_string();
    let mut found = Value::Null;
    for _ in 0..1000 {
        let detail =
            transaction_detail(State(Arc::clone(&state)), jar.clone(), Path(joined.clone())).await;
        if let Ok(Json(d)) = detail {
            found = serde_json::to_value(&d).unwrap()["privacy"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        found,
        json!([{"kind": "coinjoin_mixed", "coinjoin": "whirlpool", "equal_outputs": 5,
                "level": "note", "outputs": [0], "inputs": []}])
    );
    lock_session(&state).await;
}

/// The entry of coin `txid:vout` in a coins report, if listed.
fn coin_entry(report: &Value, txid: &str, vout: u32) -> Option<Value> {
    report["coins"]
        .as_array()?
        .iter()
        .find(|c| c["txid"] == txid && c["vout"] == vout)
        .cloned()
}

/// Poll the coins report until coin `txid:vout` is listed and `ready` holds (20 s at most).
async fn wait_coin(
    state: &Arc<AppState>,
    jar: &Creds,
    (txid, vout): (&str, u32),
    ready: impl Fn(&Value) -> bool,
) -> (Value, Value) {
    for _ in 0..1000 {
        let report = coins_privacy_json(state, jar).await;
        if let Some(c) = coin_entry(&report, txid, vout).filter(|c| ready(c)) {
            return (report, c);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for coin {txid}:{vout}");
}

// D52 end to end through the fake node, one finding of each kind, from what the live engine
// stored: a spend of the three oldest coins at 10 sat/vB (oldest first, a whole-number fee
// rate), two more payments through its change, built the same way and at 10 sat/vB (a peel
// chain of three, every rate whole), another group spent 3 blocks later (close in time), and
// an exchange's batch paying you — 22 outputs of two address types, 4 equal ones, from 4
// inputs: an exchange-type payout, and no longer a coinjoin.
#[tokio::test]
async fn the_published_rules_over_the_route() {
    use bitcoin::{ScriptBuf, WitnessProgram, WitnessVersion};
    let seg = fake::segwit_descriptor();
    let (recv, chg) = (|i| fake::address(&seg, 0, i), |i| fake::address(&seg, 1, i));
    let mut chain = fake::FakeChain::new(200);
    let coins: Vec<_> = (0..4)
        .map(|i| chain.fund(&recv(i), 100_000, 100 + i))
        .collect();
    // 3 inputs, 2 outputs, no witness: 10 + 3·41 + 2·31 = 195 vB → 1,950 sats = 10 sat/vB.
    let s1 = chain.spend(
        &coins[..3],
        &[(&fake::foreign_address(0xa1), 200_000), (&chg(0), 98_050)],
        110,
    );
    // 1 input, 2 outputs: 113 vB → 1,130 sats.
    let s2 = chain.spend(
        &[bitcoin::OutPoint::new(s1, 1)],
        &[(&fake::foreign_address(0xa2), 50_000), (&chg(1), 46_920)],
        111,
    );
    let s3 = chain.spend(
        &[bitcoin::OutPoint::new(s2, 1)],
        &[(&fake::foreign_address(0xa3), 20_000), (&chg(2), 25_790)],
        112,
    );
    let s4 = chain.spend(
        &coins[3..],
        &[(&fake::foreign_address(0xa4), 30_000), (&chg(3), 68_870)],
        115,
    );
    // The batch: 4 inputs of different values; 4 × 50,000 (one to you), 17 other payees, one
    // of them Taproot.
    let funds: Vec<_> = (0..4u8)
        .map(|k| {
            chain.fund(
                &fake::foreign_address(0x30 + k),
                2_000_000 + u64::from(k) * 7_777,
                119,
            )
        })
        .collect();
    let taproot = bitcoin::Address::from_script(
        &ScriptBuf::new_witness_program(
            &WitnessProgram::new(WitnessVersion::V1, &[7; 32]).unwrap(),
        ),
        bitcoin::Network::Bitcoin,
    )
    .unwrap();
    let others: Vec<bitcoin::Address> =
        (0..17u8).map(|k| fake::foreign_address(0x50 + k)).collect();
    // A named value: `&recv(4)` inside `vec![…]` would borrow a temporary that is dropped
    // at the end of the statement, while `outputs` still holds the reference.
    let mine = recv(4);
    let mut outputs: Vec<(&bitcoin::Address, u64)> = vec![(&mine, 50_000)];
    let equal: Vec<bitcoin::Address> = (0..3u8).map(|k| fake::foreign_address(0x70 + k)).collect();
    outputs.extend(equal.iter().map(|a| (a, 50_000)));
    outputs.extend(
        others
            .iter()
            .enumerate()
            .map(|(k, a)| (a, 60_000 + 1_000 * u64::try_from(k).unwrap())),
    );
    outputs.push((&taproot, 75_000));
    let batch = chain.spend(&funds, &outputs, 120);
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_published_rules");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let (s1, s3, s4, batch) = (
        s1.to_string(),
        s3.to_string(),
        s4.to_string(),
        batch.to_string(),
    );
    let (report, payout) = wait_coin(&state, &jar, (&batch, 0), |_| true).await;

    // Exchange-type payout: a Note on the coin and on the transaction; not a coinjoin.
    assert_eq!(
        payout["notes"],
        json!([{"kind": "exchange_payout", "payees": 22, "types": 2, "level": "note"}])
    );
    assert_eq!(
        payout["origin"], "unknown",
        "suggested, never set by itself"
    );
    let detail = any_detail_json(&state, &jar, &batch).await;
    assert_eq!(
        detail["privacy"],
        json!([{"kind": "exchange_payout", "payees": 22, "types": 2, "level": "note",
                "outputs": [0], "inputs": []}])
    );

    // The peel chain: three payments, every fee rate whole.
    let last = coin_entry(&report, &s3, 1).unwrap();
    assert!(
        last["notes"].as_array().unwrap().contains(
            &json!({"kind": "peel_chain", "length": 3, "whole_fee_rates": true, "level": "caution"})
        ),
        "{last}"
    );

    // Close in time: the chain's group and the other one, 3 blocks apart, three pairs.
    let groups = report["groups"].as_array().unwrap();
    let chain_card = groups
        .iter()
        .position(|g| {
            g["coins"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{s3}:1")))
        })
        .unwrap();
    let other_card = groups
        .iter()
        .position(|g| {
            g["coins"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{s4}:1")))
        })
        .unwrap();
    assert_ne!(chain_card, other_card);
    assert_eq!(
        groups[chain_card]["close_in_time"],
        json!([{"group": other_card, "txid": s3, "other_txid": s4, "blocks": 3, "times": 3,
                "level": "note"}])
    );
    assert!(
        report["advice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "close_in_time")
    );

    // The wallet's card: four spends, every rate 10 sat/vB; oldest first once in one.
    let card = report["wallets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["spends"] == 4)
        .unwrap();
    assert_eq!(
        (
            &card["whole_fee_rate"],
            &card["same_fee_rate"],
            &card["oldest_first"]
        ),
        (
            &json!({"yes": 4, "of": 4}),
            &json!(10),
            &json!({"yes": 1, "of": 1})
        )
    );
    // And the spend's own Note says its rate.
    let traits = &any_detail_json(&state, &jar, &s1).await["privacy"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "wallet_fingerprint")
        .unwrap()["traits"]
        .clone();
    assert_eq!(
        (&traits["whole_fee_rate"], &traits["fee_rate"]),
        (&json!(true), &json!(10))
    );
}

// D40 end to end through the fake node: the per-coin report is gated; the demo's change
// carries its change note; origin tags in labels (through the label route) link it to a KYC
// coin; a merge of a KYC and a non-KYC coin is Exposed in its detail; three payments in a
// row through identifiable change make a peel chain — pending txs included.
#[tokio::test]
async fn coin_privacy_over_the_route() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_coin_privacy");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    let gate = privacy_report(State(Arc::clone(&state)), Creds::default()).await;
    assert_eq!(status(gate), StatusCode::UNAUTHORIZED);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let paying = |chain, index| {
        data.outpoint_paying(&fake::address(&seg, chain, index))
            .unwrap()
    };
    let (fund0, change0, recv1) = (paying(0, 0), paying(1, 0), paying(0, 1));
    let (change_txid, recv1_txid) = (change0.txid.to_string(), recv1.txid.to_string());

    // Four stored coins and the demo's pending one; the change is identifiable.
    let pending4 = paying(0, 4).txid.to_string();
    let (report, change) = wait_coin(&state, &jar, (&pending4, 0), |_| true).await;
    assert_eq!(report["coins"].as_array().unwrap().len(), 5);
    let change = coin_entry(&report, &change_txid, change0.vout).unwrap_or(change);
    assert_eq!(
        change,
        json!({"txid": change_txid, "vout": change0.vout, "level": "caution",
               "notes": [{"kind": "change_identifiable", "reasons": ["round_payment"],
                          "level": "caution"}],
               "origin": "unknown", "origin_default": false,
               "kyc_linked": false, "sources": [], "key_visible": null})
    );
    let plain = coin_entry(&report, &recv1_txid, recv1.vout).unwrap();
    assert_eq!(
        (&plain["level"], &plain["notes"]),
        (&json!(null), &json!([]))
    );

    // The coin it came from was a KYC purchase: the change is linked to it (Caution);
    // tagged non-KYC itself, it is Exposed.
    let fund0_txid = fund0.txid.to_string();
    put_label(&state, &jar, "tx", &fund0_txid, "Exchange #kyc")
        .await
        .unwrap();
    let report = coins_privacy_json(&state, &jar).await;
    let change = coin_entry(&report, &change_txid, change0.vout).unwrap();
    assert_eq!(
        (&change["level"], &change["kyc_linked"]),
        (&json!("caution"), &json!(true))
    );
    assert_eq!(
        change["notes"][1],
        json!({"kind": "kyc_link", "kyc_coins": 1, "level": "caution"})
    );
    let change_ref = format!("{change_txid}:{}", change0.vout);
    put_label(&state, &jar, "output", &change_ref, "#NoKYC savings")
        .await
        .unwrap();
    let report = coins_privacy_json(&state, &jar).await;
    let change = coin_entry(&report, &change_txid, change0.vout).unwrap();
    assert_eq!(
        (&change["level"], &change["origin"]),
        (&json!("exposed"), &json!("non_kyc"))
    );

    // Receive 1's coin tagged KYC, then spent with the non-KYC change: 20,000 (round) to a
    // payee, 18,000 change. Then that change pays 10,000 (round), 7,000 change.
    use fake::{Payee, Source};
    let recv1_ref = format!("{recv1_txid}:{}", recv1.vout);
    put_label(&state, &jar, "output", &recv1_ref, "#kyc")
        .await
        .unwrap();
    let merge = node
        .send_from(
            &[
                Source::Coin(fake::address(&seg, 0, 1)),
                Source::Coin(fake::address(&seg, 1, 0)),
            ],
            &[
                (Payee::Foreign, 20_000),
                (Payee::To(fake::address(&seg, 1, 1)), 18_000),
            ],
        )
        .unwrap()
        .to_string();
    wait_coin(&state, &jar, (&merge, 1), |_| true).await;
    let merged = any_detail_json(&state, &jar, &merge).await;
    assert_eq!(
        merged["privacy"][0],
        json!({"kind": "kyc_merge", "kyc": 1, "non_kyc": 1, "level": "exposed",
               "outputs": [], "inputs": [0, 1]})
    );
    let third = node
        .send_from(
            &[Source::Coin(fake::address(&seg, 1, 1))],
            &[
                (Payee::Foreign, 10_000),
                (Payee::To(fake::address(&seg, 1, 2)), 7_000),
            ],
        )
        .unwrap()
        .to_string();
    let (report, last) = wait_coin(&state, &jar, (&third, 1), |_| true).await;
    assert_eq!(last["level"], "caution");
    let kinds: Vec<&str> = last["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["kind"].as_str().unwrap())
        .collect();
    // No peel chain (D52): the first payment was confirmed with final inputs, the two after
    // it are mempool txs that signal RBF — built differently, so the chain breaks there and
    // only two payments in a row remain (below `PEEL_CHAIN_MIN`).
    assert_eq!(kinds, ["change_identifiable", "kyc_link"]);
    assert_eq!(last["notes"][1]["kyc_coins"], 2);
    // The coin itself no longer repeats its group; its group holds the two stored coins still
    // shown (as spending) and the 18,000 change it was paid to, not a linked list.
    let third_ref = format!("{third}:1");
    assert!(last.get("linked").is_none(), "{last}");
    assert!(
        report["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["coins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == &third_ref)),
        "{report}"
    );
    assert!(
        coin_entry(&report, &merge, 1).is_none(),
        "spent by a pending tx"
    );

    // D41: the same report names the group, says why its coins are linked (each step a tx
    // of this history, a link to its Activity detail), and what to do.
    let named: Vec<&Value> = report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| !g["letter"].is_null())
        .collect();
    assert_eq!(named.len(), 1, "{report}");
    let a = named[0];
    assert_eq!(
        (&a["letter"], &a["kyc"], &a["non_kyc"]),
        (&json!("A"), &json!(true), &json!(true))
    );
    let mut members: Vec<&str> = a["coins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(members[0], recv1_ref, "the oldest coin first");
    members.sort_unstable();
    let mut want = [recv1_ref.as_str(), change_ref.as_str(), third_ref.as_str()];
    want.sort_unstable();
    assert_eq!(members, want);
    let steps: Vec<(&str, &str)> = a["links"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|l| l.as_array().unwrap())
        .map(|s| (s["kind"].as_str().unwrap(), s["txid"].as_str().unwrap()))
        .collect();
    assert!(!steps.is_empty());
    assert!(
        steps
            .iter()
            .all(|(_, txid)| [merge.as_str(), third.as_str()].contains(txid)),
        "{steps:?}"
    );
    let keep = report["advice"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["kind"] == "keep_apart")
        .unwrap();
    let at = usize::try_from(keep["group"].as_u64().unwrap()).unwrap();
    assert_eq!(report["groups"][at]["letter"], "A");
    assert_eq!(keep["level"], "caution");

    // D42, D58: the history of the last coin — the two pending payments, back through the
    // merge to the larger coin it spent (Receive 1's 20,000, tagged KYC) on the first branch;
    // the other coin spent there (the 19,000 change of the first payment) is a branch of its
    // own, followed back to the KYC purchase. Each leaf ends from outside.
    // Gated; a bad reference 400; someone else's coin or an unknown one 404.
    let h = coin_history_json(&state, &jar, &third_ref).await.unwrap();
    let line = main_line_of(&h);
    let kinds: Vec<&str> = line.iter().map(|s| s["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["payment_with_change", "spent_together", "received"],
        "{h}"
    );
    assert_eq!(line[2]["end"], "outside");
    assert!(h.get("end").is_none(), "{h}");
    assert_eq!(
        (&line[0]["txid"], &line[0]["pending"], &line[0]["time"]),
        (&json!(third), &json!(true), &json!(null))
    );
    assert_eq!(
        (&line[1]["txid"], &line[1]["pending"]),
        (&json!(merge), &json!(true))
    );
    assert!(
        line[1]["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "kyc_merge" && n["level"] == "exposed"),
        "{h}"
    );
    // No peel chain at the last step (D52: the chain breaks where the settings change).
    assert!(
        !line[0]["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "peel_chain")
    );
    assert_eq!(line[2]["txid"], json!(recv1_txid));
    assert_eq!(line[2]["outputs"][recv1.vout as usize]["origin"], "kyc");
    assert!(line[2]["time"].as_u64().is_some(), "a stored step is dated");
    let parents = line[1]["parents"].as_array().unwrap();
    assert_eq!(parents.len(), 2, "both coins the merge spent are followed");
    let branch = &h["steps"][usize::try_from(parents[1].as_u64().unwrap()).unwrap()];
    assert_eq!(
        (&branch["txid"], &branch["kind"], &branch["end"]),
        (
            &json!(change_txid),
            &json!("payment_with_change"),
            &json!(null)
        )
    );
    assert_eq!(branch["inputs"][0]["label"]["text"], "Exchange #kyc");
    let older = &h["steps"][usize::try_from(branch["parents"][0].as_u64().unwrap()).unwrap()];
    assert_eq!(
        (&older["txid"], &older["end"]),
        (&json!(fund0_txid), &json!("outside")),
        "the second branch is walked back to where it came from"
    );
    assert_eq!(h["steps"].as_array().unwrap().len(), 5, "{h}");
    assert_eq!(h["coin"]["spent"], false);
    // A spent coin has a history too: the KYC purchase the first payment spent. (A coin
    // only a pending tx spends is still held, as on Coins.)
    let fund0_ref = format!("{fund0_txid}:{}", fund0.vout);
    let spent = coin_history_json(&state, &jar, &fund0_ref).await.unwrap();
    assert_eq!(spent["coin"]["spent"], true);
    let held = coin_history_json(&state, &jar, &change_ref).await.unwrap();
    assert_eq!(held["coin"]["spent"], false);
    let gate = coin_history(
        State(Arc::clone(&state)),
        Creds::default(),
        Ok(Query(CoinHistoryParams {
            coin: Some(third_ref.clone()),
        })),
    )
    .await;
    assert_eq!(status(gate), StatusCode::UNAUTHORIZED);
    for bad in [
        None,
        Some("nope".to_string()),
        Some(format!("{third}:01")),
        Some(third.clone()),
    ] {
        let r = coin_history(
            State(Arc::clone(&state)),
            jar.clone(),
            Ok(Query(CoinHistoryParams { coin: bad.clone() })),
        )
        .await;
        assert_eq!(status(r), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    let payee = format!("{third}:0"); // the 10,000 payment: someone else's coin
    let unknown = format!("{}:0", "ab".repeat(32));
    for missing in [payee, unknown, format!("{third}:7")] {
        assert_eq!(
            coin_history_json(&state, &jar, &missing).await.unwrap_err(),
            StatusCode::NOT_FOUND,
            "{missing}"
        );
    }
    lock_session(&state).await;
}

// D67 §2 end to end: a tagged payment with three outputs does not pass its tag to the change;
// the spent coin is known to the source, so the change is linked to KYC (Caution) through the
// group. The report and the coin's history agree on its origin.
#[tokio::test]
async fn a_deposit_over_the_route_links_its_spent_coins_to_kyc() {
    let seg = fake::segwit_descriptor();
    let (recv, chg) = (|i| fake::address(&seg, 0, i), |i| fake::address(&seg, 1, i));
    let mut chain = fake::FakeChain::new(200);
    let coin = chain.fund(&recv(0), 100_000, 100);
    let deposit = chain.spend(
        &[coin],
        &[
            (&fake::foreign_address(0xa1), 30_000),
            (&fake::foreign_address(0xa2), 20_000),
            (&chg(0), 49_000),
        ],
        110,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_kyc_deposit_report");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let deposit_txid = deposit.to_string();
    put_label(&state, &jar, "tx", &deposit_txid, "Exchange #kyc")
        .await
        .unwrap();
    let (report, change) = wait_coin(&state, &jar, (&deposit_txid, 2), |_| true).await;
    assert_eq!(change["origin"], "unknown");
    assert_eq!(change["kyc_linked"], true);
    let notes = change["notes"].as_array().unwrap();
    assert!(
        notes.contains(&json!({"kind": "kyc_link", "kyc_coins": 1, "level": "caution"})),
        "{change}"
    );
    let history = coin_history_json(&state, &jar, &format!("{deposit_txid}:2"))
        .await
        .unwrap();
    assert_eq!(history["coin"]["origin"], "unknown");
    let g = report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| {
            g["coins"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{deposit_txid}:2")))
        })
        .unwrap();
    assert_eq!(
        (&g["kyc"], &g["non_kyc"], &g["kyc_spent_only"]),
        (&json!(true), &json!(false), &json!(true))
    );
    lock_session(&state).await;
}

// The same deposit, with the change spent together with a non-KYC coin: the detail must not
// report kyc_merge (the change's origin is unknown, only known to the source through the
// deposit). The coin's history agrees.
#[tokio::test]
async fn a_deposits_change_is_not_kyc_on_the_detail_route() {
    let seg = fake::segwit_descriptor();
    let (recv, chg) = (|i| fake::address(&seg, 0, i), |i| fake::address(&seg, 1, i));
    let mut chain = fake::FakeChain::new(200);
    let coin = chain.fund(&recv(0), 100_000, 100);
    let deposit = chain.spend(
        &[coin],
        &[
            (&fake::foreign_address(0xa1), 30_000),
            (&fake::foreign_address(0xa2), 20_000),
            (&chg(0), 49_000),
        ],
        110,
    );
    let non_kyc = chain.fund(&recv(1), 20_000, 101);
    let spend = chain.spend(
        &[bitcoin::OutPoint::new(deposit, 2), non_kyc],
        &[(&fake::foreign_address(0xa3), 60_000), (&chg(1), 8_000)],
        112,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_kyc_deposit_detail");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    put_label(&state, &jar, "tx", &deposit.to_string(), "#kyc")
        .await
        .unwrap();
    put_label(&state, &jar, "output", &format!("{non_kyc}"), "#nokyc")
        .await
        .unwrap();
    let detail = any_detail_json(&state, &jar, &spend.to_string()).await;
    let kinds: Vec<&str> = detail["privacy"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    assert!(
        !kinds.contains(&"kyc_merge"),
        "the deposit's change is not KYC: {detail}"
    );
    let history = coin_history_json(&state, &jar, &format!("{deposit}:2"))
        .await
        .unwrap();
    assert_eq!(history["coin"]["origin"], "unknown");
    lock_session(&state).await;
}

// D67 §3 end to end: `GET /api/privacy/sources?coin=…` is gated and strict, and explains
// each source with the nearest directly known coin, how it knows it, and the links to it.
#[tokio::test]
async fn coin_sources_route_is_gated_strict_and_explains_sources() {
    let seg = fake::segwit_descriptor();
    let (recv, chg) = (|i| fake::address(&seg, 0, i), |i| fake::address(&seg, 1, i));
    let mut chain = fake::FakeChain::new(200);
    let funding = chain.fund(&recv(0), 50_000, 100);
    let spend_txid = chain.spend(
        &[funding],
        &[(&fake::foreign_address(0xa1), 20_000), (&chg(0), 29_000)],
        110,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_coin_sources_route");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    let gate = coin_sources(
        State(Arc::clone(&state)),
        Creds::default(),
        Ok(Query(CoinSourcesParams {
            coin: Some("nope".into()),
        })),
    )
    .await;
    assert_eq!(status(gate), StatusCode::UNAUTHORIZED);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let funding_txid = funding.txid.to_string();
    put_label(
        &state,
        &jar,
        "tx",
        &funding_txid,
        "Exchange #kyc:exchange-a",
    )
    .await
    .unwrap();
    let spend_s = spend_txid.to_string();
    let change_ref = format!("{spend_s}:1");
    let (report, change) =
        wait_coin(&state, &jar, (&spend_s, 1), |c| c["sources"] == json!([0])).await;
    assert_eq!(
        report["sources"],
        json!([{"source": "exchange-a", "first_time": fake::block_time(100),
                "last_time": fake::block_time(100)}])
    );
    assert_eq!(report["spent_sources"], json!([]));
    assert_eq!(change["kyc_linked"], true);
    let sources = coin_sources_json(&state, &jar, &change_ref).await.unwrap();
    assert_eq!(
        sources,
        json!({"sources": [{
            "source": "exchange-a",
            "nearest": format!("{funding_txid}:0"),
            "how": "paid_you",
            "links": [{"kind": "change", "txid": spend_s}],
        }]})
    );
    for bad in [
        None,
        Some("nope".to_string()),
        Some(format!("{spend_s}:01")),
        Some(spend_s.clone()),
    ] {
        let r = coin_sources(
            State(Arc::clone(&state)),
            jar.clone(),
            Ok(Query(CoinSourcesParams { coin: bad.clone() })),
        )
        .await;
        assert_eq!(status(r), StatusCode::BAD_REQUEST, "{bad:?}");
    }
    let payee = format!("{spend_s}:0"); // the 20,000 payment: someone else's coin
    let unknown = format!("{}:0", "ab".repeat(32));
    for missing in [payee, unknown, format!("{spend_s}:7")] {
        assert_eq!(
            coin_sources_json(&state, &jar, &missing).await.unwrap_err(),
            StatusCode::NOT_FOUND,
            "{missing}"
        );
    }
    lock_session(&state).await;
}

// D67 §4 end to end: `GET /api/privacy` sends each source's first and last tagged withdrawal or
// deposit (a deposit is dated by its own transaction's block time), and the sources linked only
// to spent coins as `spent_sources`.
#[tokio::test]
async fn privacy_report_dates_sources_and_lists_spent_only_ones() {
    let seg = fake::segwit_descriptor();
    let mut chain = fake::FakeChain::new(200);
    let bought = chain.fund(&fake::address(&seg, 0, 0), 50_000, 100);
    let gone = chain.fund(&fake::address(&seg, 0, 1), 20_000, 110);
    let sold = chain.fund(&fake::address(&seg, 0, 2), 30_000, 130);
    let _gone_spend = chain.spend(&[gone], &[(&fake::foreign_address(0xb1), 19_000)], 120);
    let deposit = chain.spend(
        &[sold],
        &[
            (&fake::foreign_address(0xb2), 10_000),
            (&fake::address(&seg, 1, 0), 19_000),
        ],
        140,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_privacy_source_dates");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let bought_txid = bought.txid.to_string();
    put_label(&state, &jar, "tx", &bought_txid, "#kyc:exchange-a")
        .await
        .unwrap();
    let gone_ref = format!("{}:0", gone.txid);
    put_label(&state, &jar, "output", &gone_ref, "#kyc:old-exchange")
        .await
        .unwrap();
    put_label(&state, &jar, "tx", &deposit.to_string(), "#kyc:exchange-a")
        .await
        .unwrap();
    let report = coins_privacy_json(&state, &jar).await;
    assert_eq!(
        report["sources"],
        json!([{"source": "exchange-a",
                "first_time": fake::block_time(100),
                "last_time": fake::block_time(140)}]),
        "{report}"
    );
    assert_eq!(
        report["spent_sources"],
        json!([{"source": "old-exchange",
                "first_time": fake::block_time(110),
                "last_time": fake::block_time(110)}]),
        "{report}"
    );
    lock_session(&state).await;
}

/// A coin history's largest-coin line, newest first: step 0, then each first parent.
fn main_line_of(h: &Value) -> Vec<&Value> {
    let mut line = Vec::new();
    let mut at = Some(0);
    while let Some(n) = at {
        let step = &h["steps"][n];
        line.push(step);
        at = step["parents"][0]
            .as_u64()
            .map(|p| usize::try_from(p).unwrap());
    }
    line
}

// ---- D32: the Receive view, the type filter, coin times ----
