//! Checks for the deterministic large-history generators. The L fixture is built only by the
//! opt-in measurement runner, not by the ordinary test suite.

use super::*;
use std::collections::HashSet;

#[test]
fn tiers_have_the_documented_wallet_and_lightning_sizes() {
    for (tier, wallet, lightning, groups) in [
        (Tier::S, 1_000, 2_000, 10),
        (Tier::M, 9_500, 10_000, 50),
        (Tier::L, 95_000, 40_000, 250),
    ] {
        assert_eq!(tier.wallet_transactions(), wallet);
        assert_eq!(tier.lightning_entries(), lightning);
        assert_eq!(tier.groups(), groups);
        assert_eq!(Tier::parse(tier.name()), Some(tier));
        assert_eq!(Tier::parse(&tier.name().to_ascii_lowercase()), Some(tier));
    }
    assert_eq!(Tier::parse("extra-large"), None);
}

#[test]
fn the_small_fixture_is_reproducible_and_internally_consistent() {
    let a = fixture(Tier::S);
    let b = fixture(Tier::S);

    assert_eq!(a.wallet_txids, b.wallet_txids);
    assert_eq!(a.wallet_txids.len(), Tier::S.wallet_transactions());
    assert_eq!(a.detail_txid, b.detail_txid);
    assert_eq!(a.history_coin, b.history_coin);
    assert_eq!(a.history_coin, format!("{}:1", a.detail_txid));
    assert_eq!(a.ledger.payments, b.ledger.payments);
    assert_eq!(a.ledger.invoices, b.ledger.invoices);
    assert_eq!(a.closed_channels, b.closed_channels);

    let unique: HashSet<_> = a.wallet_txids.iter().collect();
    assert_eq!(unique.len(), a.wallet_txids.len());
    for txid in &a.wallet_txids {
        let tx = a.chain.transaction(*txid).expect("served wallet tx");
        assert_eq!(tx.compute_txid(), *txid);
    }
    let per_group = (Tier::S.spends_per_group() + 1) as usize;
    for group in a.wallet_txids.chunks(per_group) {
        for (position, txid) in group.iter().enumerate() {
            let tx = a.chain.transaction(*txid).expect("served group tx");
            for input in &tx.input {
                if position == 0 {
                    assert!(!a.wallet_txids.contains(&input.previous_output.txid));
                } else {
                    assert_eq!(input.previous_output.txid, group[position - 1]);
                }
            }
        }
    }
    assert_eq!(
        a.ledger.payments.len(),
        Tier::S.lightning_entries() as usize
    );
    assert_eq!(a.ledger.invoices.len(), a.ledger.payments.len());
    assert_eq!(
        a.closed_channels["channels"].as_array().map(Vec::len),
        Some(300)
    );
}

#[test]
fn lightning_hashes_indexes_and_channel_points_are_unique() {
    let entries = 1_100; // includes entries whose status changes at the 997 boundary
    let ledger = lightning_ledger(entries);
    let payment_indexes: HashSet<_> = ledger
        .payments
        .iter()
        .map(|p| p["payment_index"].as_str().expect("string index"))
        .collect();
    let payment_hashes: HashSet<_> = ledger
        .payments
        .iter()
        .map(|p| p["payment_hash"].as_str().expect("string hash"))
        .collect();
    let invoice_hashes: HashSet<_> = ledger
        .invoices
        .iter()
        .map(|i| i["r_hash"].as_str().expect("string hash"))
        .collect();
    assert_eq!(payment_indexes.len(), entries as usize);
    assert_eq!(payment_hashes.len(), entries as usize);
    assert_eq!(invoice_hashes.len(), entries as usize);
    assert_eq!(ledger.payments[996]["status"], "FAILED");
    assert_eq!(ledger.invoices[996]["state"], "CANCELED");
    assert_eq!(
        ledger.payments[(entries - 1) as usize]["status"],
        "IN_FLIGHT"
    );

    let closed = closed_channels_json(300);
    let channels = closed["channels"].as_array().expect("channel list");
    let points: HashSet<_> = channels
        .iter()
        .map(|c| c["channel_point"].as_str().expect("channel point"))
        .collect();
    let closes: HashSet<_> = channels
        .iter()
        .map(|c| c["closing_tx_hash"].as_str().expect("close txid"))
        .collect();
    assert_eq!(points.len(), 300);
    assert_eq!(closes.len(), 300);
    assert_eq!(
        channels
            .iter()
            .filter(|c| c.get("resolutions").is_some())
            .count(),
        30
    );
}
