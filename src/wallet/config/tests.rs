use super::*;

// A syntactically valid v3 onion (56 base32 characters) — not a real service.
const ONION: &str = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion";

// BIP84 test-vector account xpub (public test data, not a real wallet).
const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

fn config(descriptors: &[String], gap_limit: u32) -> Config {
    Config {
        gap_limit,
        ..Config::for_tests(
            descriptors
                .iter()
                .map(|d| Wallet {
                    name: "w".into(),
                    descriptor: d.clone(),
                    origin: None,
                    origin_source: None,
                    source: None,
                    chain: None,
                })
                .collect(),
        )
    }
}

// D44: at most MAX_WALLETS wallets and MAX_DESCRIPTOR_LEN bytes per descriptor,
// refused before any descriptor is parsed; the longest multisig test vector fits easily.
#[test]
fn caps_the_wallet_count_and_the_descriptor_length() {
    let many: Vec<String> = (0..=MAX_WALLETS)
        .map(|i| format!("wpkh({XPUB}/{i}/*)"))
        .collect();
    let err = config(&many, 20).validate().unwrap_err().to_string();
    assert!(err.contains("at most 50 wallets"), "{err}");
    let long = format!("wpkh({XPUB}/0/*)#{}", "x".repeat(MAX_DESCRIPTOR_LEN));
    let err = config(&[long], 20).validate().unwrap_err().to_string();
    assert!(err.contains("longer than 4096"), "{err}");
    let v = crate::testing::multisig_vectors::core();
    let longest = v
        .descriptors
        .iter()
        .map(|d| d.multipath().len())
        .max()
        .unwrap();
    assert!(longest * 8 <= MAX_DESCRIPTOR_LEN, "{longest}");
}

#[test]
fn accepts_a_wildcard_descriptor() {
    assert!(
        config(&[format!("wpkh({XPUB}/<0;1>/*)")], 20)
            .validate()
            .is_ok()
    );
}

fn tpub() -> String {
    let mut key = bitcoin::bip32::Xpub::from_str(XPUB).unwrap();
    key.network = bitcoin::NetworkKind::Test;
    key.to_string()
}

#[test]
fn refuses_non_mainnet_extended_keys() {
    let tpub = tpub();
    let [a, b, c] = keys();
    let testnet_b = b.replacen(XPUB, &tpub, 1);
    for descriptor in [
        format!("wpkh({tpub}/<0;1>/*)"),
        format!("wpkh({tpub}/0/*)"),
        format!("wsh(multi(2,{a},{testnet_b},{c}))"),
    ] {
        let err = config(&[descriptor], 20)
            .validate()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("mainnet only") && err.contains("testnet key") && err.contains(&tpub),
            "{err}"
        );
    }
}

#[test]
fn raw_public_keys_stay_accepted_with_their_address() {
    let key = bitcoin::bip32::Xpub::from_str(XPUB).unwrap();
    let descriptor = format!("wsh(multi(1,{},{XPUB}/<0;1>/*))", key.public_key);
    let mut cfg = config(std::slice::from_ref(&descriptor), 20);
    cfg.validate().unwrap();
    cfg.check_connection().unwrap();
    assert_eq!(
        cfg.wallets[0].first_address().unwrap().1,
        "bc1q7lfc8k79m5ehxg9d92pmvhnyncrk7469qh8zxlkl50x6dpzrx2zqyapym3"
    );
}

#[test]
fn rejects_no_wallets_garbage_and_fixed_paths() {
    assert!(config(&[], 20).validate().is_err());
    assert!(config(&["not a descriptor".into()], 20).validate().is_err());
    assert!(
        config(&[format!("wpkh({XPUB}/0/0)")], 20)
            .validate()
            .is_err()
    );
}

// D21: one wallet, one id — however the descriptor is spelled.
#[test]
fn wallet_id_is_canonical() {
    let apostrophe = format!("wpkh([73c5da0a/84'/0'/0']{XPUB}/<0;1>/*)");
    let h_marker = format!("wpkh([73c5da0a/84h/0h/0h]{XPUB}/<0;1>/*)");
    let upper_fp = format!("wpkh([73C5DA0A/84h/0h/0h]{XPUB}/<0;1>/*)");
    let id = wallet_id(&apostrophe).unwrap();
    assert_eq!(id.len(), 8);
    assert_eq!(wallet_id(&h_marker).unwrap(), id);
    assert_eq!(wallet_id(&upper_fp).unwrap(), id);
    // Pasted with its own checksum (whichever spelling it was computed over) → same id.
    let printed = Descriptor::<DescriptorPublicKey>::from_str(&h_marker)
        .unwrap()
        .to_string();
    assert_eq!(wallet_id(&printed).unwrap(), id);
    let mut engine = miniscript::descriptor::checksum::Engine::new();
    engine.input(&h_marker).unwrap();
    let h_with_own_checksum = format!("{h_marker}#{}", engine.checksum());
    assert_eq!(wallet_id(&h_with_own_checksum).unwrap(), id);
    // A different descriptor (other script type) → a different id.
    assert_ne!(wallet_id(&format!("tr({XPUB}/<0;1>/*)")).unwrap(), id);
    // A wrong pasted checksum is an error, not a new identity.
    assert!(wallet_id(&format!("{apostrophe}#00000000")).is_err());
}

/// Three distinct public keys from the one test xpub (child paths `/0`, `/1`, `/2`), each
/// with the receive/change multipath — enough to build multisig descriptors from public data.
fn keys() -> [String; 3] {
    [0, 1, 2].map(|k| format!("{XPUB}/{k}/<0;1>/*"))
}

fn kind_of(descriptor: &str) -> WalletKind {
    wallet_kind(&Descriptor::<DescriptorPublicKey>::from_str(descriptor).unwrap())
}

// The label comes from the parsed structure, for every script type — multisig included.
#[test]
fn wallet_kind_labels_every_descriptor_shape() {
    let [a, b, c] = keys();
    let single_key = format!("{XPUB}/<0;1>/*");
    let cases = [
        (format!("wpkh({single_key})"), "Native SegWit", false),
        (format!("tr({single_key})"), "Taproot", false),
        (format!("sh(wpkh({single_key}))"), "Nested SegWit", false),
        (format!("pkh({single_key})"), "Legacy", false),
        (
            format!("wsh(sortedmulti(2,{a},{b},{c}))"),
            "Multisig 2-of-3 · SegWit",
            true,
        ),
        (
            format!("wsh(multi(1,{a},{b}))"),
            "Multisig 1-of-2 · SegWit",
            true,
        ),
        (
            format!("sh(wsh(sortedmulti(2,{a},{b},{c})))"),
            "Multisig 2-of-3 · Nested SegWit",
            true,
        ),
        (
            format!("sh(wsh(multi(3,{a},{b},{c})))"),
            "Multisig 3-of-3 · Nested SegWit",
            true,
        ),
        (
            format!("sh(sortedmulti(2,{a},{b}))"),
            "Multisig 2-of-2 · Legacy",
            true,
        ),
        (
            format!("tr({c},multi_a(2,{a},{b}))"),
            "Multisig 2-of-2 · Taproot",
            true,
        ),
        (format!("wsh(pk({a}))"), "Script · SegWit", false),
        (format!("sh(wsh(pk({a})))"), "Script · Nested SegWit", false),
        (
            format!("tr({c},{{pk({a}),pk({b})}})"),
            "Script · Taproot",
            false,
        ),
        (
            format!("tr({c},{{multi_a(1,{a}),pk({b})}})"),
            "Script · Taproot",
            false,
        ),
    ];
    for (descriptor, label, multisig) in cases {
        assert_eq!(
            kind_of(&descriptor),
            WalletKind {
                label: label.into(),
                multisig
            },
            "{descriptor}"
        );
    }
    // Validation accepts the multisig shapes (and `Wallet::kind` agrees with `wallet_kind`).
    let ms = format!("wsh(sortedmulti(2,{a},{b},{c}))");
    let mut cfg = config(&[ms.clone(), format!("tr({c},multi_a(2,{a},{b}))")], 20);
    cfg.validate().unwrap();
    assert_eq!(cfg.wallets[0].kind().unwrap(), kind_of(&ms));
}

// The first address is index 0 of the first chain — the BIP84 vector's receive 0 for the
// test xpub; a change wallet's is on chain 1.
#[test]
fn first_address_is_index_zero_of_the_first_chain() {
    for d in [format!("wpkh({XPUB}/<0;1>/*)"), format!("wpkh({XPUB}/0/*)")] {
        assert_eq!(
            Wallet::new("w", d).first_address().unwrap(),
            (0, "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu".to_string())
        );
    }
    let mut change = Wallet::new("c", format!("wpkh({XPUB}/1/*)"));
    change.chain = Some(ChainRole::Change);
    // BIP84 vector: the first change address of the test account.
    assert_eq!(
        change.first_address().unwrap(),
        (1, "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el".to_string())
    );
}

// D35: the Bitcoin Core multisig vectors through the app's own paths — validation (with or
// without the checksum Core printed; a wrong one refused), the type label, and the first
// receive address of the single-path and the multipath (`<0;1>`) forms.
#[test]
fn core_multisig_vectors_through_validation_labels_and_first_address() {
    let v = crate::testing::multisig_vectors::core();
    let labels = [
        ("wsh_sortedmulti", "Multisig 2-of-3 · SegWit"),
        ("wsh_multi", "Multisig 2-of-3 · SegWit"),
        ("wsh_multi_reordered", "Multisig 2-of-3 · SegWit"),
        ("sh_wsh_sortedmulti", "Multisig 2-of-3 · Nested SegWit"),
        ("tr_multi_a", "Multisig 2-of-3 · Taproot"),
    ];
    assert_eq!(labels.len(), v.descriptors.len());
    for (name, label) in labels {
        let d = v.get(name);
        for text in [d.descriptor.clone(), d.with_checksum(), d.multipath()] {
            let mut cfg = config(std::slice::from_ref(&text), 20);
            cfg.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            let wallet = &cfg.wallets[0];
            let kind = wallet.kind().unwrap();
            assert_eq!(
                (kind.label.as_str(), kind.multisig),
                (label, true),
                "{text}"
            );
            assert_eq!(wallet.first_address().unwrap().1, d.addresses[0], "{text}");
        }
        // The checksum Core printed is checked, not just stripped: one changed character
        // (a BCH checksum always catches that) is refused.
        let last = d.checksum.chars().last().unwrap();
        let other = if last == 'q' { 'p' } else { 'q' };
        let wrong = format!(
            "{}#{}{other}",
            d.descriptor,
            &d.checksum[..d.checksum.len() - 1]
        );
        let err = config(&[wrong], 20).validate().unwrap_err().to_string();
        assert!(
            err.contains("not a valid public descriptor"),
            "{name}: {err}"
        );
    }
}

// The multipath form splits into exactly two branches: receive (chain 0) = Core's
// addresses at 0..4, change (chain 1) = other addresses.
#[test]
fn core_multisig_multipath_splits_into_receive_and_change() {
    let v = crate::testing::multisig_vectors::core();
    let secp = Secp256k1::new();
    for d in &v.descriptors {
        let parsed = Descriptor::<DescriptorPublicKey>::from_str(&d.multipath()).unwrap();
        let branches = parsed.into_single_descriptors().unwrap();
        assert_eq!(branches.len(), 2, "{}", d.name);
        let derive = |chain: usize| -> Vec<String> {
            (0..5)
                .map(|i| {
                    descriptor_address(&branches[chain], &secp, i)
                        .unwrap()
                        .to_string()
                })
                .collect()
        };
        assert_eq!(derive(0), d.addresses, "{}", d.name);
        let change = derive(1);
        assert!(
            change.iter().all(|a| !d.addresses.contains(a)),
            "{}",
            d.name
        );
    }
}

// `multi` and `sortedmulti` over the same keys share addresses at some indexes (D35), so the
// overlap check refuses both in one config — they are not two wallets.
#[test]
fn core_multi_and_sortedmulti_together_share_addresses() {
    let v = crate::testing::multisig_vectors::core();
    let both = [
        v.get("wsh_sortedmulti").multipath(),
        v.get("wsh_multi").multipath(),
    ];
    let err = config(&both, 20).validate().unwrap_err().to_string();
    assert!(err.contains("share addresses"), "{err}");
}

#[test]
fn rejects_duplicate_wallets() {
    let a = format!("wpkh([73c5da0a/84'/0'/0']{XPUB}/<0;1>/*)");
    let b = format!("wpkh([73c5da0a/84h/0h/0h]{XPUB}/<0;1>/*)"); // same wallet, other spelling
    let err = config(&[a, b], 20).validate().unwrap_err().to_string();
    assert!(
        err.contains("wallet 1") && err.contains("wallet 2"),
        "{err}"
    );
    assert!(err.contains("same wallet"), "{err}");
}

#[test]
fn rejects_wallets_sharing_addresses() {
    // Different descriptors (different ids), same receive chain → overlap.
    let both = format!("wpkh({XPUB}/<0;1>/*)");
    let receive_only = format!("wpkh({XPUB}/0/*)");
    let err = config(&[both.clone(), receive_only], 20)
        .validate()
        .unwrap_err()
        .to_string();
    assert!(err.contains("share addresses"), "{err}");
    // Same key, different script type → different addresses → fine.
    assert!(
        config(&[both, format!("tr({XPUB}/<0;1>/*)")], 20)
            .validate()
            .is_ok()
    );
}

#[test]
fn rejects_gap_limit_out_of_range() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    assert!(config(&d, 0).validate().is_err());
    assert!(config(&d, MAX_GAP_LIMIT + 1).validate().is_err());
    assert!(config(&d, MAX_GAP_LIMIT).validate().is_ok());
}

// D28: 1..=720 minutes; no "never" (0), no absurd values.
#[test]
fn rejects_auto_lock_out_of_range() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    for (minutes, ok) in [(0, false), (1, true), (15, true), (720, true), (721, false)] {
        let mut c = config(&d, 20);
        c.auto_lock_minutes = minutes;
        assert_eq!(c.validate().is_ok(), ok, "{minutes}");
    }
}

// A stored config without these settings decrypts to their defaults (kept: a vault may
// still lack them, and a missing field would otherwise make it unreadable).
#[test]
fn missing_settings_take_their_defaults() {
    let old = format!(
        "tor_proxy = \"127.0.0.1:9050\"\nelectrum_onion = \"{ONION}\"\nelectrum_port = 1\n\
         [[wallets]]\nname = \"w\"\ndescriptor = \"wpkh({XPUB}/<0;1>/*)\"\n"
    );
    let c: Config = toml::from_str(&old).unwrap();
    assert_eq!((c.auto_lock_minutes, c.gap_limit), (15, 20));
    assert_eq!(c.dust_threshold_sats, DUST_THRESHOLD_SATS);
    assert_eq!(DUST_THRESHOLD_SATS, 1_000);
    // And it round-trips once saved.
    let again: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
    assert_eq!(again.dust_threshold_sats, 1_000);
}

// D40: a wallet's default origin. A vault saved without it reads as no default; a config
// without one is written exactly as before (no `origin` key); one with it round-trips; an
// "unknown" default is stored as none; a word that isn't an origin is refused.
#[test]
fn a_wallet_default_origin_is_optional_and_round_trips() {
    let old = format!(
        "tor_proxy = \"127.0.0.1:9050\"\nelectrum_onion = \"{ONION}\"\nelectrum_port = 1\n\
         [[wallets]]\nname = \"w\"\ndescriptor = \"wpkh({XPUB}/<0;1>/*)\"\n"
    );
    let mut c: Config = toml::from_str(&old).unwrap();
    assert_eq!(c.wallets[0].origin, None);
    assert!(!toml::to_string(&c).unwrap().contains("origin"));
    c.wallets[0].origin = Some(Origin::Kyc);
    let text = toml::to_string(&c).unwrap();
    assert!(text.contains("origin = \"kyc\""), "{text}");
    let again: Config = toml::from_str(&text).unwrap();
    assert_eq!(again.wallets[0].origin, Some(Origin::Kyc));

    let mut c = config(&[format!("wpkh({XPUB}/<0;1>/*)")], 20);
    c.wallets[0].origin = Some(Origin::Unknown);
    c.validate().unwrap();
    assert_eq!(c.wallets[0].origin, None);
    c.wallets[0].origin = Some(Origin::NonKyc);
    c.validate().unwrap();
    assert_eq!(c.wallets[0].origin, Some(Origin::NonKyc));
    let bad = old.replace("[[wallets]]\n", "[[wallets]]\norigin = \"exchange\"\n");
    assert!(toml::from_str::<Config>(&bad).is_err());
}

// D40, D67 §1/§6: a wallet's default origin and its optional KYC source name. A vault saved
// without the source reads as no name; a config without one is written exactly as before (no
// `origin_source` key); one with it round-trips; validation normalizes a valid name, refuses an
// invalid one from the page, drops it on a non-KYC origin, and a bad stored name reads as not
// named (D38: never locks the user out); the previous version's struct reads the new field
// without it.
#[test]
fn a_wallet_default_source_is_optional_and_round_trips() {
    let old = format!(
        "tor_proxy = \"127.0.0.1:9050\"\nelectrum_onion = \"{ONION}\"\nelectrum_port = 1\n\
         [[wallets]]\nname = \"w\"\ndescriptor = \"wpkh({XPUB}/<0;1>/*)\"\norigin = \"kyc\"\n"
    );
    let c: Config = toml::from_str(&old).unwrap();
    assert_eq!(c.wallets[0].origin_source, None);
    let written = toml::to_string(&c).unwrap();
    assert!(!written.contains("origin_source"), "{written}");
    let again: Config = toml::from_str(&written).unwrap();
    assert_eq!(
        toml::to_string(&again).unwrap(),
        written,
        "re-saved byte-identical"
    );

    // A named KYC default round-trips, lower-cased by validate (D67 §1: case doesn't matter).
    let named = format!("{old}origin_source = \"Exchange_A-1\"\n");
    let mut c: Config = toml::from_str(&named).unwrap();
    c.validate().unwrap();
    assert_eq!(c.wallets[0].origin_source.as_deref(), Some("exchange_a-1"));
    let text = toml::to_string(&c).unwrap();
    assert!(text.contains("origin_source = \"exchange_a-1\""), "{text}");
    let back: Config = toml::from_str(&text).unwrap();
    assert_eq!(
        back.wallets[0].origin_source.as_deref(),
        Some("exchange_a-1")
    );
    // The named source is not part of the wallet's id (D21: the descriptor alone decides it).
    assert_eq!(
        back.wallets[0].id().unwrap(),
        wallet_id(&format!("wpkh({XPUB}/<0;1>/*)")).unwrap()
    );

    // The previous version's Wallet struct (no origin_source field) reads the file: serde
    // ignores the field, so the old app opens it and sees the wallet as KYC (D67 §6).
    #[derive(serde::Deserialize)]
    struct PreviousWallet {
        name: String,
        descriptor: String,
        origin: Option<Origin>,
    }
    let previous: PreviousWallet = toml::from_str(&format!(
        "name = \"w\"\ndescriptor = \"wpkh({XPUB}/<0;1>/*)\"\norigin = \"kyc\"\n\
         origin_source = \"exchange-a\"\n"
    ))
    .unwrap();
    assert_eq!(previous.origin, Some(Origin::Kyc));
    assert_eq!(previous.name, "w");
    assert!(previous.descriptor.starts_with("wpkh("));

    // The page's invalid name is refused with a clear message.
    let mut bad: Config = toml::from_str(&format!("{old}origin_source = \"bad!\"\n")).unwrap();
    let err = bad.validate().unwrap_err().to_string();
    assert!(
        err.contains("source name") && err.contains("1 to 32"),
        "{err}"
    );

    // A name on an origin changed away from KYC is dropped by validate.
    let mut moved: Config = toml::from_str(&old.replace(
        "origin = \"kyc\"\n",
        "origin = \"non_kyc\"\norigin_source = \"exchange-a\"\n",
    ))
    .unwrap();
    moved.validate().unwrap();
    assert_eq!(moved.wallets[0].origin_source, None);
    assert!(!toml::to_string(&moved).unwrap().contains("origin_source"));
    let mut removed: Config =
        toml::from_str(&format!("{old}origin_source = \"exchange-a\"\n")).unwrap();
    removed.wallets[0].origin = None;
    removed.validate().unwrap();
    assert_eq!(removed.wallets[0].origin_source, None);

    // A bad name in a stored file doesn't lock the user out: unlock's check passes and it
    // reads as *Source not named*.
    let stored: Config = toml::from_str(&format!("{old}origin_source = \"bad!\"\n")).unwrap();
    stored.check_connection().unwrap();
    assert_eq!(stored.wallets[0].origin_source_name(), None);
}

// D49: the two markers. A vault saved without them reads as your own receive wallet and is
// written back byte-identical; set, they round-trip in lowercase; an unknown word is refused.
#[test]
fn the_node_markers_are_optional_and_round_trip() {
    let old = format!(
        "tor_proxy = \"127.0.0.1:9050\"\nelectrum_onion = \"{ONION}\"\nelectrum_port = 1\n\
         [[wallets]]\nname = \"w\"\ndescriptor = \"wpkh({XPUB}/1/*)\"\norigin = \"kyc\"\n"
    );
    let c: Config = toml::from_str(&old).unwrap();
    assert_eq!((c.wallets[0].source, c.wallets[0].chain), (None, None));
    let written = toml::to_string(&c).unwrap();
    assert!(
        !written.contains("source") && !written.contains("chain"),
        "{written}"
    );
    let again: Config = toml::from_str(&written).unwrap();
    assert_eq!(
        toml::to_string(&again).unwrap(),
        written,
        "re-saved byte-identical"
    );

    let mut c = c;
    c.wallets[0].source = Some(WalletSource::Node);
    c.wallets[0].chain = Some(ChainRole::Change);
    let text = toml::to_string(&c).unwrap();
    assert!(
        text.contains("source = \"node\"") && text.contains("chain = \"change\""),
        "{text}"
    );
    let again: Config = toml::from_str(&text).unwrap();
    assert_eq!(
        (again.wallets[0].source, again.wallets[0].chain),
        (Some(WalletSource::Node), Some(ChainRole::Change))
    );
    // Through JSON too (the page's config save): `null` = absent.
    let w: Wallet = serde_json::from_str(&format!(
        r#"{{"name":"w","descriptor":"wpkh({XPUB}/1/*)","source":null,"chain":"receive"}}"#
    ))
    .unwrap();
    assert_eq!((w.source, w.chain), (None, Some(ChainRole::Receive)));
    for bad in [
        "source = \"exchange\"\n",
        "source = \"Node\"\n",
        "chain = \"both\"\n",
        "chain = 1\n",
    ] {
        let text = old.replace("origin = \"kyc\"\n", bad);
        assert!(toml::from_str::<Config>(&text).is_err(), "{bad}");
    }
}

// D49: `chains()` — a `<0;1>` wallet is 0 and 1; a single-path one is 0, or 1 when marked
// change; a marker on a multipath descriptor is refused by validation, with the wallet named.
#[test]
fn chains_number_each_descriptor_shape() {
    let numbers = |w: &Wallet| -> Vec<u32> { w.chains().unwrap().iter().map(|c| c.0).collect() };
    let both = Wallet::new("b", format!("wpkh({XPUB}/<0;1>/*)"));
    assert_eq!(numbers(&both), [0, 1]);
    let mut single = Wallet::new("s", format!("wpkh({XPUB}/1/*)"));
    assert_eq!(numbers(&single), [0], "no marker: receive, as before");
    single.chain = Some(ChainRole::Receive);
    assert_eq!(numbers(&single), [0]);
    single.chain = Some(ChainRole::Change);
    assert_eq!(numbers(&single), [1]);
    assert!(single.receive_chain().unwrap().is_none());
    // The change chain derives the BIP84 vector's first change address.
    let (_, d) = &single.chains().unwrap()[0];
    assert_eq!(
        descriptor_address(d, &Secp256k1::new(), 0)
            .unwrap()
            .to_string(),
        "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el"
    );
    assert!(both.receive_chain().unwrap().is_some());
    // A marked wallet keeps its id: the marker isn't part of the descriptor.
    assert_eq!(single.id().unwrap(), wallet_id(&single.descriptor).unwrap());

    let mut c = config(&[format!("wpkh({XPUB}/<0;1>/*)")], 20);
    c.wallets[0].name = "Savings".into();
    for role in [ChainRole::Change, ChainRole::Receive] {
        c.wallets[0].chain = Some(role);
        let err = c.validate().unwrap_err().to_string();
        assert!(
            err.starts_with("wallet 1:") && err.contains("one chain"),
            "{err}"
        );
    }
    let mut c = config(&[format!("wpkh({XPUB}/1/*)")], 20);
    c.wallets[0].chain = Some(ChainRole::Change);
    c.wallets[0].source = Some(WalletSource::Node);
    c.validate().unwrap();
    assert!(c.wallets[0].is_node());
}

// D37: the dust threshold is 1..=100,000 sats.
#[test]
fn rejects_a_dust_threshold_out_of_range() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    for (sats, ok) in [
        (0, false),
        (1, true),
        (1_000, true),
        (MAX_DUST_THRESHOLD_SATS, true),
        (MAX_DUST_THRESHOLD_SATS + 1, false),
        (u64::MAX, false),
    ] {
        let mut c = config(&d, 20);
        c.dust_threshold_sats = sats;
        let result = c.validate();
        assert_eq!(result.is_ok(), ok, "{sats}");
        if let Err(e) = result {
            assert_eq!(
                e.to_string(),
                "dust threshold must be between 1 and 100,000 sats"
            );
        }
    }
}

// D29: a v3 onion (any case → stored lowercase); nothing else.
#[test]
fn the_electrum_host_must_be_a_v3_onion() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    let mut c = config(&d, 20);
    c.electrum_onion = ONION.to_uppercase();
    c.validate().unwrap();
    assert_eq!(c.electrum_onion, ONION); // normalized
    let v2 = "expyuzz4wqqyqhjn.onion"; // a retired 16-character v2 address
    let one_short = format!("{}.onion", "a".repeat(55));
    let bad_char = format!("{}1.onion", "a".repeat(55)); // '1' is not base32
    let with_port = format!("{ONION}:50001");
    for bad in [
        v2,
        "10.0.0.10",
        "electrum.example.com",
        "[::1]",
        "",
        ".onion",
        &one_short,
        &bad_char,
        &with_port,
        &ONION.replace(".onion", ".onion.evil.com"),
        &ONION.replace(".onion", ""),
    ] {
        let mut c = config(&d, 20);
        c.electrum_onion = bad.to_string();
        let err = c.validate().unwrap_err().to_string();
        assert!(err.contains("v3 onion"), "{bad}: {err}");
        let unlock = c.check_connection().unwrap_err().to_string();
        assert!(unlock.contains("v3 onion"), "{bad}: {unlock}");
    }
}

// D29: the proxy is on this machine, with a port.
#[test]
fn the_tor_proxy_must_be_on_loopback_with_a_port() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    for ok in [
        "127.0.0.1:9050",
        "localhost:9150",
        "[::1]:9050",
        "127.0.0.1:1",
        "127.0.0.1:65535",
    ] {
        let mut c = config(&d, 20);
        c.tor_proxy = ok.into();
        assert!(c.validate().is_ok(), "{ok}");
        assert!(c.check_connection().is_ok(), "{ok}");
    }
    for bad in [
        "127.0.0.1",       // missing port
        "localhost",       // missing port
        "127.0.0.1:",      // empty port
        "127.0.0.1:0",     // port 0
        "127.0.0.1:65536", // past u16
        "127.0.0.1:+9050", // not plain digits
        "10.0.0.5:9050",   // another machine
        "10.0.0.1:9050",
        "tor.example.com:9050",
        "::1:9050",       // IPv6 without brackets
        "127.0.0.2:9050", // loopback range, but not the canonical name
        "0.0.0.0:9050",
        "",
    ] {
        let mut c = config(&d, 20);
        c.tor_proxy = bad.into();
        let err = c.validate().unwrap_err().to_string();
        assert!(err.contains("this machine"), "{bad}: {err}");
        let unlock = c.check_connection().unwrap_err().to_string();
        assert!(unlock.contains("this machine"), "{bad}: {unlock}");
    }
}

/// A valid LND node: the app macaroon, made-up onion and port (D45).
fn lnd_lightning() -> LightningConfig {
    LightningConfig {
        kind: crate::lightning::NodeKind::Lnd,
        onion: ONION.into(),
        port: 8080,
        macaroon: Zeroizing::new(bitcoin::hex::DisplayHex::to_lower_hex_string(
            &crate::testing::fake_lnd::app_macaroon()[..],
        )),
        rune: None,
        cert: None,
    }
}

// D62: the config holds a Core Lightning node — kind, onion, port, rune (trimmed, checked) and
// certificate pin — and writes `kind = "cln"` and the rune, never a macaroon.
#[test]
fn a_cln_node_validates_and_round_trips() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    let rune = crate::lightning::rune::seven_method_rune();
    let mut c = config(&d, 20);
    c.lightning = Some(LightningConfig {
        kind: crate::lightning::NodeKind::Cln,
        onion: ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(format!("  {rune}  "))),
        cert: None,
    });
    c.validate().unwrap();
    let ln = c.lightning.as_ref().unwrap();
    assert_eq!(
        ln.rune.as_deref().map(|r| r.as_str()),
        Some(rune.as_str()),
        "trimmed"
    );
    let allowed = ln.allowed().expect("the checked rune");
    assert!(allowed.grants(crate::lightning::Call::Info));
    assert!(!allowed.grants(crate::lightning::Call::Accounts));
    let text = toml::to_string(&c).unwrap();
    assert!(text.contains("kind = \"cln\""), "{text}");
    assert!(text.contains(&format!("rune = \"{rune}\"")), "{text}");
    assert!(!text.contains("macaroon"), "{text}");
    let back: Config = toml::from_str(&text).unwrap();
    assert!(back.lightning.as_ref().unwrap() == ln);
    assert_eq!(
        toml::to_string(&back).unwrap(),
        text,
        "round-trips unchanged"
    );
}

// D62 §Seams: an LND vault keeps its bytes — no `kind`, no `rune`, the macaroon as before.
#[test]
fn an_lnd_node_is_still_written_without_kind_or_rune() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    let mut c = config(&d, 20);
    let ln = lnd_lightning();
    let mac = ln.macaroon.to_string();
    c.lightning = Some(ln);
    c.validate().unwrap();
    let text = toml::to_string(&c).unwrap();
    assert!(text.contains(&format!("macaroon = \"{mac}\"")), "{text}");
    assert!(!text.contains("kind ="), "{text}");
    assert!(!text.contains("rune ="), "{text}");
    let back: Config = toml::from_str(&text).unwrap();
    assert!(back.lightning == c.lightning);
    assert_eq!(
        back.lightning.as_ref().unwrap().kind,
        crate::lightning::NodeKind::Lnd
    );
}

// D62: exactly one credential, valid for the selected kind; an empty other-kind field is no
// credential and is normalized away.
#[test]
fn a_lightning_node_holds_exactly_one_credential_of_its_kind() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    let rune = crate::lightning::rune::seven_method_rune();
    // LND with a rune, and CLN with a macaroon: refused, saying which credential the kind uses.
    let mut c = config(&d, 20);
    let mut ln = lnd_lightning();
    ln.rune = Some(Zeroizing::new(rune.clone()));
    c.lightning = Some(ln);
    let err = c.validate().unwrap_err().to_string();
    assert!(
        err.contains("an LND node uses a macaroon, not a rune"),
        "{err}"
    );
    let mut c = config(&d, 20);
    c.lightning = Some(LightningConfig {
        kind: crate::lightning::NodeKind::Cln,
        onion: ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new("ab".repeat(32)),
        rune: Some(Zeroizing::new(rune.clone())),
        cert: None,
    });
    let err = c.validate().unwrap_err().to_string();
    assert!(
        err.contains("a Core Lightning node uses a rune, not a macaroon"),
        "{err}"
    );
    // Missing credential of the chosen kind.
    let mut c = config(&d, 20);
    c.lightning = Some(LightningConfig {
        kind: crate::lightning::NodeKind::Cln,
        onion: ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new(String::new()),
        rune: None,
        cert: None,
    });
    let err = c.validate().unwrap_err().to_string();
    assert!(err.contains("add the rune"), "{err}");
    let mut c = config(&d, 20);
    let mut ln = lnd_lightning();
    ln.macaroon = Zeroizing::new(String::new());
    c.lightning = Some(ln);
    let err = c.validate().unwrap_err().to_string();
    assert!(err.contains("add the macaroon"), "{err}");
    // An empty other-kind credential is normalized away, so nothing extra is written.
    let mut c = config(&d, 20);
    let mut ln = lnd_lightning();
    ln.rune = Some(Zeroizing::new("  ".into()));
    c.lightning = Some(ln);
    c.validate().unwrap();
    assert!(c.lightning.as_ref().unwrap().rune.is_none());
}

// D62 §2: a rune that allows more than the seven reads is refused with the reason and the
// create command, and the refusal never echoes the rune; one without getinfo says so.
#[test]
fn a_broad_rune_is_refused_with_its_reason() {
    let d = [format!("wpkh({XPUB}/<0;1>/*)")];
    let broad =
        crate::lightning::rune::encode_test_rune("=0&method^list|method^get|method=summary");
    let mut c = config(&d, 20);
    c.lightning = Some(LightningConfig {
        kind: crate::lightning::NodeKind::Cln,
        onion: ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(broad.clone())),
        cert: None,
    });
    let err = c.validate().unwrap_err().to_string();
    assert!(err.contains("doesn't limit its methods"), "{err}");
    assert!(
        err.contains(crate::lightning::rune::CREATE_COMMAND),
        "{err}"
    );
    assert!(!err.contains(&broad), "the error echoes the rune");
    let no_getinfo =
        crate::lightning::rune::encode_test_rune("=0&method=listinvoices|method=decode");
    let mut c = config(&d, 20);
    c.lightning = Some(LightningConfig {
        kind: crate::lightning::NodeKind::Cln,
        onion: ONION.into(),
        port: 3010,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(no_getinfo)),
        cert: None,
    });
    let err = c.validate().unwrap_err().to_string();
    assert!(err.contains("doesn't allow getinfo"), "{err}");
}
