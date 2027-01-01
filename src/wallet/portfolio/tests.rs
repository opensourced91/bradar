use super::*;
use crate::chain::live::{Pending, PendingUtxo};
use crate::wallet::config::Wallet;

const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

fn config(wallets: &[(&str, String)]) -> Config {
    Config::for_tests(
        wallets
            .iter()
            .map(|(name, descriptor)| Wallet {
                name: (*name).into(),
                descriptor: descriptor.clone(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            })
            .collect(),
    )
}

fn utxo(wallet_id: &str, value: i64) -> StoredUtxo {
    StoredUtxo {
        txid: "t".into(),
        vout: 0,
        value,
        address: Some("bc1qx".into()),
        wallet_id: wallet_id.into(),
        chain: 0,
        addr_index: 1,
        height: 100,
        time: Some(1_600_060_000),
        made_by_your_spend: false,
    }
}

#[test]
fn confirmations_count_from_the_tip() {
    assert_eq!(confirmations(800_000, 0), 0); // mempool
    assert_eq!(confirmations(800_000, 800_000), 1); // in the tip block
    assert_eq!(confirmations(800_000, 799_990), 11);
    assert_eq!(confirmations(800_000, 900_000), 1); // above the tip: no underflow
}

// D44: a coin is Change by the one rule — on the change chain AND made by a spend of
// yours; a coin a stranger paid to a change address, or a receive-chain coin, is not.
#[test]
fn a_coin_is_change_only_when_your_spend_made_it() {
    let wpkh = format!("wpkh({XPUB}/<0;1>/*)");
    let id = crate::wallet::config::wallet_id(&wpkh).unwrap();
    let shape = |chain, made_by_your_spend| StoredUtxo {
        chain,
        made_by_your_spend,
        ..utxo(&id, 1_000)
    };
    let utxos = [shape(1, true), shape(1, false), shape(0, true)];
    let p = portfolio_from_stored(&config(&[("Segwit", wpkh)]), &utxos, None).unwrap();
    let change: Vec<bool> = p.utxos.iter().map(|u| u.change).collect();
    assert_eq!(change, [true, false, false]);
}

// D21: a coin follows its wallet's id, whatever the wallet's position in the config.
#[test]
fn stored_utxos_follow_wallet_id_not_position() {
    let wpkh = format!("wpkh({XPUB}/<0;1>/*)");
    let tr = format!("tr({XPUB}/<0;1>/*)");
    let id_wpkh = crate::wallet::config::wallet_id(&wpkh).unwrap();
    let utxos = [utxo(&id_wpkh, 700), utxo("unknownid", 5)];

    let reordered = config(&[("Taproot", tr), ("Segwit", wpkh)]);
    let p = portfolio_from_stored(&reordered, &utxos, None).unwrap();
    assert_eq!(p.wallets[0].confirmed, 0);
    assert_eq!(p.wallets[1].confirmed, 700); // the wpkh wallet, now in 2nd place
    assert_eq!(p.total_confirmed, 700); // an id outside the config is never counted
    assert_eq!(p.utxos.len(), 1);
    assert_eq!(p.utxos[0].wallet, 1);
    assert_eq!(p.utxos[0].confirmations, None); // no live engine: depth unknown
    assert_eq!(p.utxos[0].time, Some(1_600_060_000)); // the block's time: the coin's age
    // The type label comes from the server's parse of the descriptor.
    assert_eq!(
        (p.wallets[0].kind.as_str(), p.wallets[1].kind.as_str()),
        ("Taproot", "Native SegWit")
    );
    assert!(!p.wallets[0].multisig);
    assert!(!p.utxos[0].spending);
}

// D27 + D30: while Live, the overlay gives each stored UTXO its real depth (height 100,
// tip 109 → 10) and its spending mark, each wallet its pending sats, and adds the pending
// coins as rows (not counted as confirmed); the totals follow (checked).
#[test]
fn the_live_overlay_adds_depth_pending_rows_and_spending_marks() {
    let wpkh = format!("wpkh({XPUB}/<0;1>/*)");
    let tr = format!("tr({XPUB}/<0;1>/*)");
    let id_wpkh = crate::wallet::config::wallet_id(&wpkh).unwrap();
    let id_tr = crate::wallet::config::wallet_id(&tr).unwrap();
    let cfg = config(&[("Segwit", wpkh), ("Taproot", tr)]);
    let mut kept = utxo(&id_wpkh, 700);
    kept.txid = "a".repeat(64);
    let mut spent = utxo(&id_wpkh, 300);
    (spent.txid, spent.vout) = ("a".repeat(64), 1);
    let overlay = Overlay {
        tip: 109,
        pending: Pending {
            amounts: [(id_wpkh.clone(), 3_000), (id_tr.clone(), -500)]
                .into_iter()
                .collect(),
            utxos: vec![PendingUtxo {
                wallet_id: id_wpkh.clone(),
                chain: 0,
                index: 4,
                address: "bc1qnew".into(),
                txid: "c".repeat(64),
                vout: 1,
                value: 3_000,
                change: false,
            }],
            // bc1qx: the node still lists only output 0 of 'a' — so its output 1 is being spent.
            unspent: [("bc1qx".to_string(), [("a".repeat(64), 0)].into())]
                .into_iter()
                .collect(),
        },
    };
    let p = portfolio_from_stored(&cfg, &[kept, spent], Some(&overlay)).unwrap();
    let marks: Vec<(Option<u32>, bool, u64)> = p
        .utxos
        .iter()
        .map(|u| (u.confirmations, u.spending, u.value))
        .collect();
    assert_eq!(
        marks,
        vec![
            (Some(10), false, 700),
            (Some(10), true, 300),   // spending: still confirmed sats
            (Some(0), false, 3_000)  // the pending row, last
        ]
    );
    assert_eq!((p.utxos[2].index, p.utxos[2].vout), (4, 1));
    // A pending coin has no block, so no time: the page says "pending" for its age.
    assert_eq!(
        p.utxos.iter().map(|u| u.time.is_some()).collect::<Vec<_>>(),
        vec![true, true, false]
    );
    assert_eq!(
        (p.wallets[0].confirmed, p.wallets[0].unconfirmed),
        (1_000, 3_000)
    );
    assert_eq!(p.wallets[1].unconfirmed, -500);
    assert_eq!((p.total_confirmed, p.total_unconfirmed), (1_000, 2_500));

    // Not Live: no overlay, no pending rows or marks.
    let plain = portfolio_from_stored(&cfg, &[utxo(&id_wpkh, 1)], None).unwrap();
    assert_eq!(plain.utxos.len(), 1);
    assert_eq!(plain.total_unconfirmed, 0);

    // A pending row for a wallet no longer in the config is skipped, not misattributed.
    let mut stray = overlay;
    stray.pending.utxos[0].wallet_id = "gone1234".into();
    let p = portfolio_from_stored(&cfg, &[], Some(&stray)).unwrap();
    assert!(p.utxos.is_empty());
    let flood = Overlay {
        tip: 109,
        pending: Pending {
            amounts: [(id_wpkh, i64::MAX)].into_iter().collect(),
            ..Pending::default()
        },
    };
    assert!(portfolio_from_stored(&cfg, &[], Some(&flood)).is_ok());
    let both = Overlay {
        tip: 109,
        pending: Pending {
            amounts: [
                (
                    crate::wallet::config::wallet_id(&cfg.wallets[0].descriptor).unwrap(),
                    i64::MAX,
                ),
                (id_tr, 1),
            ]
            .into_iter()
            .collect(),
            ..Pending::default()
        },
    };
    assert!(portfolio_from_stored(&cfg, &[], Some(&both)).is_err()); // checked total
}
