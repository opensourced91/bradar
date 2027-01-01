use super::*;
use crate::wallet::config::Wallet;
use bitcoin::absolute::LockTime;
use bitcoin::transaction::Version;
use bitcoin::{Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Witness};

fn spend(prev: OutPoint, out_sats: &[u64]) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: prev,
            script_sig: ScriptBuf::new(),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: out_sats
            .iter()
            .map(|s| TxOut {
                value: Amount::from_sat(*s),
                script_pubkey: ScriptBuf::new(),
            })
            .collect(),
    }
}

fn some_outpoint() -> OutPoint {
    let parent = spend(OutPoint::null(), &[1]);
    OutPoint::new(parent.compute_txid(), 0)
}

// A node answering txid A with transaction B is rejected.
#[test]
fn parse_verified_tx_rejects_a_substituted_tx() {
    let a = spend(some_outpoint(), &[1000]);
    let b = spend(some_outpoint(), &[2000]);
    let hex_b = bitcoin::consensus::encode::serialize_hex(&b);
    let id_a = a.compute_txid().to_string();
    assert!(parse_verified_tx(&id_a, &hex_b).is_err());
    let id_b = b.compute_txid().to_string();
    assert_eq!(parse_verified_tx(&id_b, &hex_b).unwrap(), b);
}

#[test]
fn apply_histories_rejects_outputs_above_inputs_without_committing() {
    use crate::testing::fake_electrum::{self as fake, FakeChain, FakeElectrum};

    let address = fake::address(&fake::segwit_descriptor(), 0, 0);
    let mut chain = FakeChain::new(200);
    let parent = chain.fund(&address, 5_000, 150);
    let invalid = chain.spend(&[parent], &[(&address, 6_000)], 151);
    let node = FakeElectrum::start(chain).unwrap();
    let mut client = ElectrumClient::connect(&node.proxy(), fake::FAKE_ONION, 50001).unwrap();
    client.identify().unwrap();
    let path = TempPath::db("sync_negative_fee");
    let mut conn = store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    store::record_addresses(
        &mut conn,
        &[store::OwnedAddress {
            address: address.to_string(),
            wallet_id: "W".into(),
            chain: 0,
            index: 0,
        }],
    )
    .unwrap();
    let db = Mutex::new(conn);
    let items = [AddressHistory {
        address: address.to_string(),
        history: vec![(parent.txid.to_string(), 150), (invalid.to_string(), 151)],
        status: Some("new status".into()),
    }];

    let err = apply_histories(
        &mut client,
        &db,
        &items,
        false,
        &mut ReplyBudget::catch_up(),
        &|| Ok(()),
        &|_, _| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("pays out more than it spends"));

    let conn = locked(&db);
    let stored: i64 = conn
        .query_row("SELECT COUNT(*) FROM txs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 0, "the invalid round stores no transaction");
    assert!(
        store::address_statuses(&conn)
            .unwrap()
            .values()
            .all(Option::is_none),
        "the invalid round stores no status"
    );
}

#[test]
fn build_record_refuses_outputs_above_inputs_but_not_a_coinbase() {
    let prev = some_outpoint();
    let tx = spend(prev, &[5_000]);
    let mut resolved = HashMap::new();
    resolved.insert(outpoint_key(&prev), (1_000i64, None));
    let err = build_record("t", 10, 1, &tx, &resolved)
        .err()
        .expect("outputs above inputs must be refused");
    assert!(err.to_string().contains("pays out more than it spends"));

    let coinbase = spend(OutPoint::null(), &[5_000]);
    let rec = build_record("coinbase", 10, 1, &coinbase, &HashMap::new()).unwrap();
    assert_eq!(rec.fee, None);
}

#[test]
fn build_record_computes_fee_from_resolved_inputs() {
    let prev = some_outpoint();
    let tx = spend(prev, &[3000, 1500]);
    let mut resolved = HashMap::new();
    resolved.insert(outpoint_key(&prev), (5000i64, None));
    let rec = build_record("t", 10, 1, &tx, &resolved).unwrap();
    assert_eq!(rec.fee, Some(500));
    assert_eq!((rec.outputs.len(), rec.inputs.len()), (2, 1));
    assert_eq!(rec.inputs[0].spent, Some((5000, None)));
}

// An unresolved input is an error, not the panic `resolved[&key]` used to be.
#[test]
fn build_record_errors_on_unresolved_input() {
    let tx = spend(some_outpoint(), &[1000]);
    assert!(build_record("t", 10, 1, &tx, &HashMap::new()).is_err());
}

// D21 backstop: two wallets claiming one address abort the sync, naming both wallets.
#[test]
fn discovery_overlap_is_an_error_naming_both_wallets() {
    let xpub = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
    let wallet = |name: &str, descriptor: String| Wallet {
        name: name.into(),
        descriptor,
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    };
    let config = Config {
        tor_proxy: String::new(),
        electrum_onion: String::new(),
        electrum_port: 1,
        ..Config::for_tests(vec![
            wallet("Spending", format!("wpkh({xpub}/<0;1>/*)")),
            wallet("Receive", format!("wpkh({xpub}/0/*)")),
        ])
    };
    let path = crate::util::TempPath::db("sync_overlap");
    let mut conn = store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    let used = |w: &Wallet| store::OwnedAddress {
        address: "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".into(),
        wallet_id: w.id().unwrap(),
        chain: 0,
        index: 0,
    };
    let found = [used(&config.wallets[0]), used(&config.wallets[1])];

    let err = store::record_addresses(&mut conn, &found)
        .map_err(|e| name_conflict(e, &config))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("'Spending'") && err.contains("'Receive'"),
        "{err}"
    );
    assert!(store::recorded_wallet_ids(&conn).unwrap().is_empty()); // all or nothing
}

#[test]
fn build_record_errors_on_value_overflow() {
    let prev = some_outpoint();
    let tx = spend(prev, &[1000]);
    let mut resolved = HashMap::new();
    resolved.insert(outpoint_key(&prev), (i64::MIN, None)); // in_total − out_total underflows
    assert!(build_record("t", 10, 1, &tx, &resolved).is_err());
}

// ---- vsize (D26) ----

/// A 1-in/1-out tx spending `prev` with the given unlocking data, paying `script`.
fn shaped(
    prev: OutPoint,
    script_sig: ScriptBuf,
    witness: &[Vec<u8>],
    pay: ScriptBuf,
) -> Transaction {
    Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: prev,
            script_sig,
            sequence: Sequence::MAX,
            witness: Witness::from_slice(witness),
        }],
        output: vec![TxOut {
            value: Amount::from_sat(9_000),
            script_pubkey: pay,
        }],
    }
}

/// Real-shaped spends of the three script types, with their hand-computed vsize:
/// - P2WPKH: 82 non-witness bytes ×4 + 110 witness bytes (marker, flag, a 72-byte signature,
///   a 33-byte key) = weight 438 → 109.5 → **110 vB** (rounded up);
/// - P2TR key path: 94 ×4 + 68 (one 64-byte Schnorr signature) = 444 → **111 vB**;
/// - P2PKH (legacy): 192 bytes, no witness → **192 vB** (vsize = size).
fn script_type_spends() -> Vec<(&'static str, Transaction, i64)> {
    use bitcoin::hashes::Hash;
    let prev = some_outpoint();
    let sig = vec![0x30; 72];
    let key = vec![0x02; 33];
    let p2wpkh = ScriptBuf::new_p2wpkh(&bitcoin::WPubkeyHash::from_byte_array([7; 20]));
    let mut p2tr = vec![0x51, 0x20]; // OP_1 <32-byte x-only key>
    p2tr.extend([9; 32]);
    let p2pkh = ScriptBuf::new_p2pkh(&bitcoin::PubkeyHash::from_byte_array([8; 20]));
    let legacy_sig = bitcoin::script::Builder::new()
        .push_slice(<&bitcoin::script::PushBytes>::try_from(&sig[..]).unwrap())
        .push_slice(<&bitcoin::script::PushBytes>::try_from(&key[..]).unwrap())
        .into_script();
    vec![
        (
            "p2wpkh",
            shaped(prev, ScriptBuf::new(), &[sig.clone(), key.clone()], p2wpkh),
            110,
        ),
        (
            "p2tr",
            shaped(
                prev,
                ScriptBuf::new(),
                &[vec![0x01; 64]],
                ScriptBuf::from_bytes(p2tr),
            ),
            111,
        ),
        ("p2pkh", shaped(prev, legacy_sig, &[], p2pkh), 192),
    ]
}

fn stored_vsize(conn: &Connection, txid: &str) -> Option<i64> {
    conn.query_row("SELECT vsize FROM txs WHERE txid = ?1", [txid], |r| {
        r.get(0)
    })
    .unwrap()
}

// The stored vsize is `bitcoin`'s `vsize()` — the witness discount included — for SegWit,
// Taproot and legacy spends, and it is written in the tx's own atomic insert.
#[test]
fn stored_vsize_is_bitcoins_vsize_for_each_script_type() {
    let path = TempPath::db("sync_vsize_types");
    let mut conn = store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    for (name, tx, expected) in script_type_spends() {
        let mut resolved = HashMap::new();
        resolved.insert(
            outpoint_key(&tx.input[0].previous_output),
            (10_000i64, None),
        );
        let txid = tx.compute_txid().to_string();
        let rec = build_record(&txid, 10, 1, &tx, &resolved).unwrap();
        assert_eq!(rec.vsize, i64::try_from(tx.vsize()).unwrap(), "{name}");
        assert_eq!(rec.vsize, expected, "{name}");
        store::insert_tx_atomic(&mut conn, &rec).unwrap();
        assert_eq!(stored_vsize(&conn, &txid), Some(expected), "{name}");
    }
    // The witness discount is real: the segwit spends weigh less than their raw size.
    let [segwit, taproot, legacy] = &script_type_spends()[..] else {
        unreachable!()
    };
    assert!(segwit.1.vsize() < segwit.1.total_size());
    assert!(taproot.1.vsize() < taproot.1.total_size());
    assert_eq!(legacy.1.vsize(), legacy.1.total_size());
}

use crate::util::TempPath;

// ---- the correction rules (D27), pure ----

fn map(pairs: &[(&str, i64)]) -> HashMap<String, i64> {
    pairs.iter().map(|(t, h)| (t.to_string(), *h)).collect()
}

fn hist(pairs: &[(&str, i64)]) -> Vec<(String, i64)> {
    pairs.iter().map(|(t, h)| (t.to_string(), *h)).collect()
}

// Confirmed and not stored → insert; stored at the same height → nothing.
#[test]
fn plan_inserts_only_new_confirmed_txs() {
    let p = plan(
        &hist(&[("a", 100), ("b", 101)]),
        &map(&[("a", 100)]),
        &map(&[("a", 100)]),
    );
    assert_eq!(
        p,
        Plan {
            inserts: vec![("b".into(), 101)],
            ..Plan::default()
        }
    );
}

// A reorg re-mined a stored tx elsewhere → move it (stored anywhere counts, not only via
// this address: it may have been stored through another one).
#[test]
fn plan_moves_a_tx_whose_height_changed() {
    let p = plan(&hist(&[("a", 105)]), &map(&[("a", 100)]), &map(&[]));
    assert_eq!(p.moves, vec![("a".into(), 105)]);
    assert!(p.inserts.is_empty() && p.deletes.is_empty());
}

// Stored and touching, but gone from the history, or back in the mempool → delete.
#[test]
fn plan_deletes_txs_no_longer_confirmed() {
    let p = plan(
        &hist(&[("keep", 100), ("back", 0), ("child", -1)]),
        &map(&[("keep", 100), ("back", 101)]),
        &map(&[("keep", 100), ("back", 101), ("gone", 102)]),
    );
    assert_eq!(p.deletes, vec!["back".to_string(), "gone".to_string()]);
    assert!(p.pending); // the mempool entries feed the overlay
    assert!(p.inserts.is_empty() && p.moves.is_empty());
}

// Mempool entries never enter the store; an empty history deletes everything touching.
#[test]
fn plan_keeps_mempool_out_of_the_store() {
    let p = plan(&hist(&[("m", 0)]), &map(&[]), &map(&[]));
    assert_eq!(
        p,
        Plan {
            pending: true,
            ..Plan::default()
        }
    );
    let p = plan(&[], &map(&[]), &map(&[("x", 5)]));
    assert_eq!(p.deletes, vec!["x".to_string()]);
    assert!(!p.pending);
}

#[test]
fn fetch_txs_charges_every_pipelined_chunk_to_the_same_budget() {
    use crate::testing::fake_electrum::{self as fake, FakeChain, FakeElectrum};

    let mut chain = FakeChain::new(200);
    let mut ids = Vec::new();
    for i in 0..=BATCH_CHUNK {
        let coin = chain.fund(&fake::foreign_address(i as u8), 5_000, 100);
        ids.push(coin.txid.to_string());
    }
    let node = FakeElectrum::start(chain).unwrap();
    let mut client = ElectrumClient::connect(&node.proxy(), fake::FAKE_ONION, 50001).unwrap();
    client.identify().unwrap();
    let err = fetch_txs(
        &mut client,
        &ids,
        &mut ReplyBudget::new("sync test", 1024 * 1024, BATCH_CHUNK),
    )
    .unwrap_err();
    assert!(err.to_string().contains("item budget"), "{err}");
    assert_eq!(
        node.requests_of("blockchain.transaction.get"),
        BATCH_CHUNK + 1,
        "the excess was charged on the first reply of the second chunk"
    );
}

// D59: 10,000 distinct inputs and 10,000 inputs of one parent resolve from the
// store in chunks, with no node request.
#[test]
fn ten_thousand_distinct_and_shared_parent_inputs_resolve_in_batches() {
    use crate::chain::provider::{ElectrumClient, ReplyBudget};
    use crate::storage::db_key::DbKey;
    use crate::testing::fake_electrum::{self as fake, FakeElectrum};
    use crate::util::TempPath;
    use std::collections::HashMap;
    use std::str::FromStr;

    const ONION: &str = fake::FAKE_ONION;
    const TX_GET: &str = "blockchain.transaction.get";
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("sync_resolve_batch");
    let mut conn = crate::storage::store::open(&path, &DbKey::test()).unwrap();
    {
        let batch = conn.transaction().unwrap();
        for i in 0..10_000i64 {
            // Distinct parents, one output each.
            batch
                .execute(
                    "INSERT INTO outputs (txid, vout, value) VALUES (?1, 0, ?2)",
                    rusqlite::params![format!("{i:064x}"), 1_000 + i],
                )
                .unwrap();
            // One shared parent with 10,000 outputs.
            batch
                .execute(
                    "INSERT INTO outputs (txid, vout, value) VALUES (?1, ?2, ?3)",
                    rusqlite::params![format!("{:064x}", 20_000), i, 2_000 + i,],
                )
                .unwrap();
        }
        batch.commit().unwrap();
    }
    let db = Mutex::new(conn);
    let distinct = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: (0..10_000u32)
            .map(|i| TxIn {
                previous_output: OutPoint::new(
                    bitcoin::Txid::from_str(&format!("{i:064x}")).unwrap(),
                    0,
                ),
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::from_sat(1),
            script_pubkey: ScriptBuf::new(),
        }],
    };
    let shared = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: (0..10_000u32)
            .map(|vout| TxIn {
                previous_output: OutPoint::new(
                    bitcoin::Txid::from_str(&format!("{:064x}", 20_000)).unwrap(),
                    vout,
                ),
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::from_sat(1),
            script_pubkey: ScriptBuf::new(),
        }],
    };
    let mut client = ElectrumClient::connect(&node.proxy(), ONION, 50001).unwrap();
    client.identify().unwrap();
    let mut budget = ReplyBudget::batch();
    let todo: Vec<&Transaction> = vec![&distinct, &shared];
    let resolved =
        resolve_spent_outputs(&mut client, &db, &todo, &HashMap::new(), &mut budget).unwrap();
    assert_eq!(resolved.len(), 20_000);
    let key = |txid: &str, vout: i64| (txid.to_string(), vout);
    assert_eq!(
        resolved[&key(&format!("{:064x}", 9_999), 0)],
        (10_999, None)
    );
    assert_eq!(
        resolved[&key(&format!("{:064x}", 20_000), 9_999)],
        (11_999, None)
    );
    assert_eq!(
        node.requests_of(TX_GET),
        0,
        "every output came from the store"
    );

    // A parent already in this batch fills what the empty store cannot, without a request.
    let path = TempPath::db("sync_resolve_batch_shared");
    let empty = Mutex::new(crate::storage::store::open(&path, &DbKey::test()).unwrap());
    let parent = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: vec![TxIn {
            previous_output: OutPoint::null(),
            script_sig: ScriptBuf::new(),
            sequence: Sequence::MAX,
            witness: Witness::new(),
        }],
        output: (0..10_000u32)
            .map(|vout| TxOut {
                value: Amount::from_sat(3_000 + u64::from(vout)),
                script_pubkey: ScriptBuf::new(),
            })
            .collect(),
    };
    let parent_id = parent.compute_txid().to_string();
    let spends = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: (0..10_000u32)
            .map(|vout| TxIn {
                previous_output: OutPoint::new(parent.compute_txid(), vout),
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::from_sat(1),
            script_pubkey: ScriptBuf::new(),
        }],
    };
    let txs = HashMap::from([(parent_id.clone(), parent)]);
    let todo: Vec<&Transaction> = vec![&spends];
    let resolved = resolve_spent_outputs(&mut client, &empty, &todo, &txs, &mut budget).unwrap();
    assert_eq!(resolved.len(), 10_000);
    assert_eq!(resolved[&key(&parent_id, 9_999)], (12_999, None));
    assert_eq!(
        node.requests_of(TX_GET),
        0,
        "the batch parent needed no request"
    );
}

// One tx pays two addresses; in one round the node lists it as confirmed for the first and not
// yet for the second. It stays stored.
#[test]
fn a_tx_one_address_still_sees_confirmed_is_not_deleted() {
    use crate::testing::fake_electrum::{self as fake, FakeChain, FakeElectrum};

    let seg = fake::segwit_descriptor();
    let addresses = [0, 1].map(|i| fake::address(&seg, 0, i));
    let mut chain = FakeChain::new(200);
    let coin = chain.fund(&fake::foreign_address(1), 9_000, 150);
    let txid = chain.spend(
        &[coin],
        &[(&addresses[0], 3_000), (&addresses[1], 5_000)],
        151,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let mut client = ElectrumClient::connect(&node.proxy(), fake::FAKE_ONION, 50001).unwrap();
    client.identify().unwrap();
    let path = TempPath::db("sync_lagging_address");
    let mut conn = store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    let owned = |i: usize| store::OwnedAddress {
        address: addresses[i].to_string(),
        wallet_id: "W".into(),
        chain: 0,
        index: i as u32,
    };
    store::record_addresses(&mut conn, &[owned(0), owned(1)]).unwrap();
    let db = Mutex::new(conn);
    let seen = vec![(txid.to_string(), 151)];
    for second in [seen.clone(), Vec::new()] {
        let items = [(0, seen.clone()), (1, second)].map(|(i, history)| AddressHistory {
            address: addresses[i].to_string(),
            history,
            status: Some("a status".into()),
        });
        let mut budget = ReplyBudget::catch_up();
        let gate = &|| Ok(());
        apply_histories(
            &mut client,
            &db,
            &items,
            false,
            &mut budget,
            gate,
            &|_, _| {},
        )
        .unwrap();
        let kept = store::stored_heights(&locked(&db), &[txid.to_string()]).unwrap();
        assert_eq!(kept.get(&txid.to_string()), Some(&151));
    }
}
