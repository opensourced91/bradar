//! Deterministic, honest histories at the sizes used by the performance measurements.
//!
//! Every value is synthetic: the chain pays addresses derived from the public BIP84 test xpub,
//! and the Lightning entries use made-up keys, hashes and channel points. A tier has independent
//! address-reusing groups. Each group is one funded coin followed by a confirmed peel chain whose
//! change returns to that group's address. All groups spend at the same heights, seven blocks
//! apart, so every spend round puts many independent groups in the same six-block privacy window
//! without merging their graph components.

use crate::testing::fake_electrum::{self, FakeChain};
use crate::testing::fake_lnd::{Ledger, invoice_json, payment_json};
use base64::Engine;
use bitcoin::{OutPoint, Txid};
use serde_json::{Value, json};

/// The three measured history sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// 1,000 wallet transactions and 2,000 Lightning entries per kind.
    S,
    /// 9,500 wallet transactions and 10,000 Lightning entries per kind.
    M,
    /// 95,000 wallet transactions and 40,000 Lightning entries per kind.
    L,
}

impl Tier {
    /// The uppercase command-line and report name.
    pub fn name(self) -> &'static str {
        match self {
            Tier::S => "S",
            Tier::M => "M",
            Tier::L => "L",
        }
    }

    /// Parse a case-insensitive tier name.
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_uppercase().as_str() {
            "S" => Some(Tier::S),
            "M" => Some(Tier::M),
            "L" => Some(Tier::L),
            _ => None,
        }
    }

    /// Independent privacy groups in this fixture.
    pub fn groups(self) -> u32 {
        match self {
            Tier::S => 10,
            Tier::M => 50,
            Tier::L => 250,
        }
    }

    /// Confirmed spends in each group, each seven blocks after the previous one.
    pub fn spends_per_group(self) -> u32 {
        match self {
            Tier::S => 99,
            Tier::M => 189,
            Tier::L => 379,
        }
    }

    /// Wallet transactions (not counting the synthetic foreign coinbase parents).
    pub fn wallet_transactions(self) -> usize {
        (self.spends_per_group() as usize + 1) * self.groups() as usize
    }

    /// Lightning payments, and separately invoices, served by the long-lived node.
    pub fn lightning_entries(self) -> u64 {
        match self {
            Tier::S => 2_000,
            Tier::M => 10_000,
            Tier::L => 40_000,
        }
    }
}

/// A complete synthetic node history and the references the HTTP measurements request.
pub struct HonestFixture {
    /// The Electrum chain. Its transaction ids are stable across runs.
    pub chain: FakeChain,
    /// Every wallet transaction id, in deterministic construction order.
    pub wallet_txids: Vec<Txid>,
    /// A confirmed transaction with an input, a foreign output and owned change.
    pub detail_txid: Txid,
    /// The last unspent change coin of group zero (`detail_txid:1`).
    pub history_coin: String,
    /// The long-lived node's payments and invoices.
    pub ledger: Ledger,
    /// Three hundred closed channels, as `GET /v1/channels/closed` returns them.
    pub closed_channels: Value,
}

/// Build one tier. No clock, random number generator, filesystem or network is consulted.
pub fn fixture(tier: Tier) -> HonestFixture {
    let descriptor = fake_electrum::segwit_descriptor();
    let groups = tier.groups();
    let spends = tier.spends_per_group();
    let final_height = 200 + (spends - 1) * 7;
    let mut chain = FakeChain::new(final_height + 10);
    let mut wallet_txids = Vec::with_capacity(tier.wallet_transactions());
    let mut detail_txid = None;
    let mut history_coin = None;

    for group in 0..groups {
        let address = fake_electrum::address(&descriptor, 0, group);
        // Leave exactly 1,000,000 sats after the deterministic sequence of payments and fees.
        let initial = 1_000_000 + u64::from(spends) * (10_000 + fake_electrum::FEE);
        let mut coin = chain.fund(&address, initial, 100);
        wallet_txids.push(coin.txid);
        for spend in 0..spends {
            let height = 200 + spend * 7;
            let payee = fake_electrum::foreign_address((spend % 250) as u8);
            let remaining = initial - (spend + 1) as u64 * (10_000 + fake_electrum::FEE);
            let txid = chain.spend(&[coin], &[(&payee, 10_000), (&address, remaining)], height);
            coin = OutPoint::new(txid, 1);
            wallet_txids.push(txid);
            if group == 0 && spend + 1 == spends {
                detail_txid = Some(txid);
                history_coin = Some(format!("{txid}:1"));
            }
        }
    }

    HonestFixture {
        chain,
        wallet_txids,
        detail_txid: detail_txid.expect("every tier has at least one spend"),
        history_coin: history_coin.expect("every tier has a last change coin"),
        ledger: lightning_ledger(tier.lightning_entries()),
        closed_channels: closed_channels_json(300),
    }
}

/// A deterministic ledger with unique hashes and indexes. Most entries are finished, as expected
/// for a long-lived node; one old in-flight payment exercises the reread path on later rounds.
pub fn lightning_ledger(entries: u64) -> Ledger {
    let mut payments = Vec::with_capacity(entries as usize);
    let mut invoices = Vec::with_capacity(entries as usize);
    for index in 1..=entries {
        let created = 1_600_000_000 + index * 60;
        let status = if index == entries {
            "IN_FLIGHT"
        } else if index % 997 == 0 {
            "FAILED"
        } else {
            "SUCCEEDED"
        };
        payments.push(payment_json(
            index,
            status,
            20_000_000 + (index % 100) * 1_000,
            if status == "SUCCEEDED" { 1_000 } else { 0 },
            created,
            &format!("{index:064x}"),
            &format!("02{:064x}", (index % 250) + 1),
        ));

        let state = if index % 997 == 0 {
            "CANCELED"
        } else {
            "SETTLED"
        };
        let mut invoice = invoice_json(
            index,
            state,
            15_000_000 + (index % 100) * 1_000,
            &format!("Synthetic invoice {index}"),
            created,
            3_600,
            (index % 250) as u8,
            index % 11 == 0,
        );
        let hash = (10_000_000 + index).to_be_bytes();
        let mut payment_hash = [0_u8; 32];
        payment_hash[24..].copy_from_slice(&hash);
        invoice["r_hash"] =
            Value::String(base64::engine::general_purpose::STANDARD.encode(payment_hash));
        invoices.push(invoice);
    }
    Ledger {
        payments,
        invoices,
        unsettled_incoming_sat: 0,
        unsettled_outgoing_sat: 0,
    }
}

/// `count` closed channels with unique channel points and close transactions.
pub fn closed_channels_json(count: u32) -> Value {
    let channels: Vec<Value> = (0..count)
        .map(|index| {
            let number = u64::from(index) + 1;
            let mut channel = json!({
                "channel_point": format!("{:064x}:0", 0x50_000 + number),
                "remote_pubkey": format!("02{:064x}", number),
                "capacity": (1_000_000 + number).to_string(),
                "close_height": 150 + index % 100,
                "settled_balance": (400_000 + number).to_string(),
                "time_locked_balance": "0",
                "close_type": "COOPERATIVE_CLOSE",
                "closing_tx_hash": format!("{:064x}", 0x60_000 + number),
            });
            if index % 10 == 0 {
                channel["resolutions"] = json!([{
                    "resolution_type": "COMMIT",
                    "outcome": "CLAIMED",
                    "outpoint": {
                        "txid_str": format!("{:064x}", 0x60_000 + number),
                        "output_index": 1,
                    },
                    "amount_sat": (400_000 + number).to_string(),
                    "sweep_txid": format!("{:064x}", 0x70_000 + number),
                }]);
            }
            channel
        })
        .collect();
    json!({ "channels": channels })
}

#[cfg(test)]
mod tests;
