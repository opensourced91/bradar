use super::*;
use crate::wallet::config::Wallet;

/// The BIP84 test vector's account key (public test data), as `xpub`.
pub const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
/// The same key as the BIP84 spec publishes it: `zpub`.
pub const ZPUB: &str = "zpub6rFR7y4Q2AijBEqTUquhVz398htDFrtymD9xYYfG1m4wAcvPhXNfE3EfH1r1ADqtfSdVCToUG868RvUUkgDKf31mGDtKsAYz2oz2AGutZYs";

/// `key` re-encoded with another version (what LND writes for other accounts).
pub fn with_version(key: &str, version: [u8; 4]) -> String {
    let mut bytes = base58::decode_check(key).unwrap();
    bytes[..4].copy_from_slice(&version);
    base58::encode_check(&bytes)
}

pub fn account(address_type: &str, key: &str, external: u32, internal: u32) -> NodeAccount {
    NodeAccount {
        name: "default".into(),
        address_type: address_type.into(),
        key: key.into(),
        fingerprint: Some([0x73, 0xc5, 0xda, 0x0a]),
        path: "m/84'/0'/0'".into(),
        external,
        internal,
        watch_only: false,
    }
}

fn config(wallets: &[(&str, String)], gap_limit: u32) -> Config {
    Config {
        electrum_onion: "x.onion".into(),
        gap_limit,
        ..Config::for_tests(
            wallets
                .iter()
                .map(|(name, descriptor)| Wallet {
                    name: name.to_string(),
                    descriptor: descriptor.clone(),
                    origin: None,
                    origin_source: None,
                    source: None,
                    chain: None,
                })
                .collect(),
        )
    }
}

fn none(_: &str, _: u32) -> Result<Option<u32>, Box<dyn Error>> {
    Ok(None)
}

/// The BIP84 spec's zpub is the xpub of the test vector: the conversion is a version swap,
/// checked by the bitcoin crate — and the ypub spelling reads the same key.
#[test]
fn slip132_keys_become_the_same_mainnet_xpub() {
    assert_eq!(
        with_version(XPUB, MAINNET[2]),
        ZPUB,
        "the BIP84 spec's zpub"
    );
    assert_eq!(mainnet_xpub(ZPUB).unwrap().to_string(), XPUB);
    assert_eq!(mainnet_xpub(XPUB).unwrap().to_string(), XPUB);
    let ypub = with_version(XPUB, MAINNET[1]);
    assert!(ypub.starts_with("ypub"));
    assert_eq!(mainnet_xpub(&ypub).unwrap().to_string(), XPUB);
}

#[test]
fn test_network_keys_are_refused_and_garbage_is_unreadable() {
    for version in TESTNET {
        let key = with_version(XPUB, version);
        assert_eq!(mainnet_xpub(&key), Err(KeyRefusal::NotMainnet), "{key}");
    }
    assert!(with_version(XPUB, TESTNET[0]).starts_with("tpub"));
    let mut typo = ZPUB.to_string();
    typo.replace_range(20..21, if &ZPUB[20..21] == "a" { "b" } else { "a" });
    for bad in [
        "",
        "zpub",
        typo.as_str(),
        &with_version(XPUB, [1, 2, 3, 4]),
        &"x".repeat(500),
        &base58::encode_check(&[0x04, 0x88, 0xb2, 0x1e, 0]),
    ] {
        assert_eq!(mainnet_xpub(bad), Err(KeyRefusal::Unreadable), "{bad}");
    }
}

/// The four documented account types → descriptors; the origin only with a fingerprint and
/// a path that matches the key; an unknown type or the imported single keys skipped.
#[test]
fn each_account_type_becomes_its_descriptor() {
    let cfg = config(&[], 20);
    let ypub = with_version(XPUB, MAINNET[1]);
    let mut nested = account("NESTED_WITNESS_PUBKEY_HASH", &ypub, 1, 0);
    nested.fingerprint = None;
    let mut imported = account("WITNESS_PUBKEY_HASH", "", 0, 0);
    imported.name = "imported".into();
    let accounts = [
        account("WITNESS_PUBKEY_HASH", ZPUB, 3, 1),
        nested,
        account("TAPROOT_PUBKEY", XPUB, 0, 0),
        account("SOMETHING_NEW", ZPUB, 1, 1),
        imported,
    ];
    let p = propose(&accounts, &cfg, &none).unwrap();
    let d = |i: usize| p.accounts[i].wallets[0].descriptor.clone();
    assert_eq!(d(0), format!("wpkh([73c5da0a/84h/0h/0h]{XPUB}/<0;1>/*)"));
    assert_eq!(p.accounts[0].wallets[0].name, "Node · Native SegWit");
    assert_eq!(
        d(1),
        format!("sh(wpkh({XPUB}/<0;1>/*))"),
        "no fingerprint, no origin"
    );
    assert_eq!(d(2), format!("tr([73c5da0a/84h/0h/0h]{XPUB}/<0;1>/*)"));
    assert_eq!(p.accounts[2].kind, "Taproot");
    assert!(
        p.accounts[3]
            .skipped
            .as_deref()
            .unwrap()
            .contains("address type")
    );
    assert!(
        p.accounts[4]
            .skipped
            .as_deref()
            .unwrap()
            .contains("Single imported keys")
    );
    assert!(p.accounts[3].wallets.is_empty() && p.accounts[4].wallets.is_empty());
    for a in &p.accounts {
        for w in &a.wallets {
            assert_eq!(w.id, wallet_id(&w.descriptor).unwrap());
            assert!(w.watched_by.is_none());
        }
    }
}

#[test]
fn an_origin_needs_a_path_that_matches_the_key() {
    let xpub = mainnet_xpub(XPUB).unwrap();
    let mut a = account("WITNESS_PUBKEY_HASH", XPUB, 0, 0);
    assert_eq!(origin(&a, &xpub), "[73c5da0a/84h/0h/0h]");
    for path in ["m/84'/0'", "m/84'/0'/1'", "nonsense", ""] {
        a.path = path.into();
        assert_eq!(origin(&a, &xpub), "", "{path}");
    }
}

/// LND's hybrid account: two single-chain wallets — Nested SegWit receive, Native SegWit
/// change — and only when the node derived an address in it.
#[test]
fn the_hybrid_account_is_two_wallets_only_when_used() {
    let ypub = with_version(XPUB, MAINNET[1]);
    let mut hybrid = account("HYBRID_NESTED_WITNESS_PUBKEY_HASH", &ypub, 0, 0);
    hybrid.path = "m/49'/0'/0'".into();
    let cfg = config(&[], 20);
    let p = propose(std::slice::from_ref(&hybrid), &cfg, &none).unwrap();
    assert!(p.accounts[0].wallets.is_empty());
    assert!(
        p.accounts[0]
            .skipped
            .as_deref()
            .unwrap()
            .contains("hasn't used")
    );
    hybrid.external = 2;
    let p = propose(&[hybrid], &cfg, &none).unwrap();
    let w = &p.accounts[0].wallets;
    assert_eq!(w.len(), 2);
    // The origin is the path LND names (the key only proves its depth and last step).
    assert_eq!(
        (w[0].descriptor.as_str(), w[0].chains),
        (
            format!("sh(wpkh([73c5da0a/49h/0h/0h]{XPUB}/0/*))").as_str(),
            "receive"
        )
    );
    assert_eq!(
        (w[1].descriptor.as_str(), w[1].chains),
        (
            format!("wpkh([73c5da0a/49h/0h/0h]{XPUB}/1/*)").as_str(),
            "change"
        )
    );
    assert_eq!(w[1].name, "Node · Native SegWit · change");
    assert_eq!(p.accounts[0].kind, "Nested SegWit + Native SegWit change");
    // Both together pass the config check: different script types, no shared address.
    let mut cfg = config(&[], 20);
    for x in w {
        cfg.wallets.push(Wallet {
            name: x.name.clone(),
            descriptor: x.descriptor.clone(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        });
    }
    cfg.electrum_onion = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion".into();
    cfg.validate()
        .expect("the two hybrid wallets are a valid config");
}

/// Already watched: the same key and script type as a wallet you have — with or without
/// an origin (which changes the checksum, not the addresses). Another script type of the
/// same key is not the same wallet.
#[test]
fn already_watched_is_the_same_key_and_script_type() {
    let cfg = config(&[("Savings", format!("wpkh({XPUB}/<0;1>/*)"))], 20);
    let accounts = [
        account("WITNESS_PUBKEY_HASH", ZPUB, 0, 0),
        account("TAPROOT_PUBKEY", XPUB, 0, 0),
    ];
    let p = propose(&accounts, &cfg, &none).unwrap();
    let ours = &p.accounts[0].wallets[0];
    assert_eq!(ours.watched_by.as_deref(), Some("Savings"));
    assert_ne!(
        ours.id,
        cfg.wallets[0].id().unwrap(),
        "the origin changes the checksum"
    );
    assert_eq!(p.accounts[1].wallets[0].watched_by, None);
    // Only the change chain watched (a single-chain wallet): the account counts as watched.
    let cfg = config(&[("Change", format!("wpkh({XPUB}/1/*)"))], 20);
    let p = propose(&accounts[..1], &cfg, &none).unwrap();
    assert_eq!(
        p.accounts[0].wallets[0].watched_by.as_deref(),
        Some("Change")
    );
}

/// D49: every proposed wallet says it is the node's; the hybrid change wallet also says it
/// is a change chain — and saved so, it passes the config check.
#[test]
fn proposed_wallets_carry_the_node_markers() {
    let ypub = with_version(XPUB, MAINNET[1]);
    let accounts = [
        account("HYBRID_NESTED_WITNESS_PUBKEY_HASH", &ypub, 1, 1),
        account("TAPROOT_PUBKEY", XPUB, 0, 0),
    ];
    let p = propose(&accounts, &config(&[], 20), &none).unwrap();
    let w: Vec<&ProposedWallet> = p.accounts.iter().flat_map(|a| &a.wallets).collect();
    assert!(
        w.iter()
            .all(|w| w.source == WalletSource::Node && w.mark.is_empty())
    );
    assert_eq!(
        w.iter().map(|w| w.chain).collect::<Vec<_>>(),
        [None, Some(ChainRole::Change), None]
    );
    let json = serde_json::to_value(w[1]).unwrap();
    assert_eq!(
        (&json["source"], &json["chain"]),
        (&"node".into(), &"change".into())
    );
    let mut cfg = config(&[], 20);
    cfg.electrum_onion = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion".into();
    cfg.wallets = w
        .iter()
        .map(|w| Wallet {
            source: Some(w.source),
            chain: w.chain,
            ..Wallet::new(w.name.clone(), w.descriptor.clone())
        })
        .collect();
    cfg.validate()
        .expect("the marked wallets are a valid config");
    assert_eq!(
        cfg.wallets[1].chains().unwrap()[0].0,
        1,
        "the change wallet is chain 1"
    );
}

/// D49: a wallet you already watch without the marker → a mark for it (by its id, the
/// change marker only on a single-path change wallet); once marked → nothing to mark.
#[test]
fn an_unmarked_watched_wallet_gets_a_mark() {
    let ypub = with_version(XPUB, MAINNET[1]);
    let hybrid = [account("HYBRID_NESTED_WITNESS_PUBKEY_HASH", &ypub, 1, 1)];
    let change = format!("wpkh({XPUB}/1/*)");
    let mut cfg = config(
        &[
            ("Node in", format!("sh(wpkh({XPUB}/0/*))")),
            ("Node change", change.clone()),
        ],
        20,
    );
    let ids = cfg.wallet_ids().unwrap();
    // The store's chain for the unmarked change wallet is 0 (as it was recorded).
    let asked = std::cell::RefCell::new(Vec::new());
    let used = |id: &str, chain: u32| -> Result<Option<u32>, Box<dyn Error>> {
        asked.borrow_mut().push((id.to_string(), chain));
        Ok(None)
    };
    let p = propose(&hybrid, &cfg, &used).unwrap();
    let w = &p.accounts[0].wallets;
    assert_eq!(
        asked.borrow().as_slice(),
        [(ids[0].clone(), 0), (ids[1].clone(), 0)]
    );
    assert_eq!(
        w[0].mark,
        [Mark {
            id: ids[0].clone(),
            source: WalletSource::Node,
            chain: None
        }]
    );
    assert_eq!(
        w[1].mark,
        [Mark {
            id: ids[1].clone(),
            source: WalletSource::Node,
            chain: Some(ChainRole::Change)
        }]
    );
    assert_eq!(w[1].watched_by.as_deref(), Some("Node change"));
    // Marked as the save would: nothing left to mark, and the change chain is asked as 1.
    for (wallet, m) in cfg.wallets.iter_mut().zip([&w[0].mark[0], &w[1].mark[0]]) {
        wallet.source = Some(m.source);
        wallet.chain = m.chain;
    }
    asked.borrow_mut().clear();
    let p = propose(&hybrid, &cfg, &used).unwrap();
    assert!(p.accounts[0].wallets.iter().all(|w| w.mark.is_empty()));
    assert_eq!(asked.borrow()[1], (ids[1].clone(), 1));
    // Node-marked but not as change: still a mark (for the chain).
    cfg.wallets[1].chain = None;
    let p = propose(&hybrid, &cfg, &none).unwrap();
    assert_eq!(
        p.accounts[0].wallets[1].mark[0].chain,
        Some(ChainRole::Change)
    );
    // A `<0;1>` wallet of yours covering the node's account: source only, no chain marker,
    // one mark even though both chains match.
    let cfg = config(&[("Savings", format!("wpkh({XPUB}/<0;1>/*)"))], 20);
    let p = propose(&[account("WITNESS_PUBKEY_HASH", ZPUB, 1, 1)], &cfg, &none).unwrap();
    assert_eq!(
        p.accounts[0].wallets[0].mark,
        [Mark {
            id: cfg.wallets[0].id().unwrap(),
            source: WalletSource::Node,
            chain: None
        }]
    );
}

/// The gap warning: the node derived more addresses than a walk with the gap limit reaches
/// — from index 0 for a wallet not watched yet, from the last used one the store knows for
/// a watched one.
#[test]
fn the_gap_warning_names_the_limit_to_set() {
    let accounts = [account("WITNESS_PUBKEY_HASH", ZPUB, 35, 20)];
    let p = propose(&accounts, &config(&[], 20), &none).unwrap();
    assert_eq!(
        p.accounts[0].gap,
        [GapWarning {
            chain: "receive",
            derived: 35,
            needed: 35
        }],
        "20 change addresses: a walk of 20 reaches index 19"
    );
    assert_eq!((p.gap_limit, p.gap_needed), (20, Some(35)));
    assert_eq!(
        propose(&accounts, &config(&[], 35), &none)
            .unwrap()
            .gap_needed,
        None
    );
    // Watched, and the store knows receive index 9 is used: from there 25 more are needed.
    let cfg = config(&[("Node", format!("wpkh({XPUB}/<0;1>/*)"))], 20);
    let id = cfg.wallets[0].id().unwrap();
    let used = move |w: &str, chain: u32| -> Result<Option<u32>, Box<dyn Error>> {
        assert_eq!(w, id);
        Ok((chain == 0).then_some(9))
    };
    let p = propose(&accounts, &cfg, &used).unwrap();
    assert_eq!(p.accounts[0].gap[0].needed, 25);
    let used_far = |_: &str, chain: u32| -> Result<Option<u32>, Box<dyn Error>> {
        Ok((chain == 0).then_some(20))
    };
    let p = propose(&accounts, &cfg, &used_far).unwrap();
    assert!(p.accounts[0].gap.is_empty(), "{:?}", p.accounts[0].gap);
}

#[test]
fn a_name_from_the_node_is_cleaned_and_cut() {
    assert_eq!(clean_name("  savings\n\u{202E}x "), "savings  x");
    assert_eq!(clean_name(&"é".repeat(100)).chars().count(), MAX_NAME_CHARS);
    let mut a = account("WITNESS_PUBKEY_HASH", ZPUB, 0, 0);
    a.name = "cold".into();
    let p = propose(&[a], &config(&[], 20), &none).unwrap();
    assert_eq!(p.accounts[0].wallets[0].name, "Node · cold · Native SegWit");
}
