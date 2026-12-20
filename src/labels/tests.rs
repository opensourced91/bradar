use super::*;

const TXID: &str = "4d1c2a9e0f7b3c5d6e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";
const RECV_0: &str = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";
const RECV_1: &str = "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g";
const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

#[test]
fn sanitize_turns_breaks_into_one_space_and_trims() {
    let s = sanitize("  Rent\r\n\n\tsplit\u{2028}with\u{85}flatmates  ");
    assert_eq!(s.text, "Rent split with flatmates");
    assert!(!s.shortened);
}

#[test]
fn sanitize_drops_controls_and_trojan_source_characters() {
    // C0 / DEL / C1 controls, bidi overrides + isolates, direction marks, zero-width space,
    // byte-order mark: all gone. The visible text stays.
    let raw = "a\u{0}b\u{7}c\u{1B}[31m\u{7F}d\u{9B}e\u{202E}fdp.exe\u{202C}\u{2066}g\u{2069}\
               \u{200E}h\u{200F}\u{061C}i\u{200B}j\u{FEFF}k";
    assert_eq!(sanitize(raw).text, "abc[31mdefdp.exeghijk");
    // Joiners stay (emoji sequences, Persian…).
    assert_eq!(sanitize("👩\u{200D}💻").text, "👩\u{200D}💻");
    // Only invisible characters → empty → "no label".
    assert_eq!(sanitize("\u{202E}\u{200B}\n\t ").text, "");
}

#[test]
fn sanitize_counts_unicode_scalar_values_not_bytes() {
    let accents = "é".repeat(MAX_LABEL_CHARS); // 510 bytes, 255 chars: kept whole
    let s = sanitize(&accents);
    assert_eq!(
        (s.text.chars().count(), s.shortened),
        (MAX_LABEL_CHARS, false)
    );
    let long = format!("{}xyz", "€".repeat(MAX_LABEL_CHARS));
    let s = sanitize(&long);
    assert_eq!(s.text, "€".repeat(MAX_LABEL_CHARS));
    assert!(s.shortened);
    // A cut never leaves a trailing space.
    let s = sanitize(&format!("{} tail", "a".repeat(MAX_LABEL_CHARS - 1)));
    assert_eq!(s.text, "a".repeat(MAX_LABEL_CHARS - 1));
    assert!(s.shortened);
}

#[test]
fn refs_are_checked_per_type_and_canonicalized() {
    use LabelType::*;
    assert_eq!(normalize_ref(Tx, &TXID.to_uppercase()).unwrap(), TXID);
    assert!(normalize_ref(Tx, &TXID[1..]).is_err());
    assert!(normalize_ref(Tx, &format!("{TXID}:0")).is_err());
    assert_eq!(
        normalize_ref(Output, &format!("{TXID}:007")).unwrap(),
        format!("{TXID}:7")
    );
    assert_eq!(
        normalize_ref(Input, &format!("{TXID}:0")).unwrap(),
        format!("{TXID}:0")
    );
    for bad in ["", ":1", "x:1", "+1", "-1", "1.0", "4294967296", " 1", "1 "] {
        let r = format!("{TXID}:{bad}");
        assert!(normalize_ref(Output, &r).is_err(), "{r}");
    }
    assert!(normalize_ref(Output, TXID).is_err());
    assert_eq!(normalize_ref(Addr, &RECV_0.to_uppercase()).unwrap(), RECV_0);
    assert!(normalize_ref(Addr, "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx").is_err()); // testnet
    assert!(normalize_ref(Addr, "bc1qnotanaddress").is_err());
    assert_eq!(normalize_ref(Xpub, XPUB).unwrap(), XPUB);
    assert!(normalize_ref(Xpub, &XPUB[..100]).is_err());
    assert_eq!(
        normalize_ref(Pubkey, &"AB".repeat(33)).unwrap(),
        "ab".repeat(33)
    );
    assert!(normalize_ref(Pubkey, &"ab".repeat(34)).is_err());
    assert!(normalize_ref(Spscan, "has space").is_err());
    assert!(LabelType::parse("tx").is_some() && LabelType::parse("TX").is_none());
    assert!(LabelType::parse("future").is_none());
    assert_eq!(
        LabelType::ALL.iter().filter(|t| t.editable()).count(),
        3,
        "the page edits tx, output and addr"
    );
}

fn index() -> LabelIndex {
    let mut ix = LabelIndex::default();
    ix.insert(
        LabelType::Tx,
        "aa".repeat(32),
        "Rent split — October".into(),
    );
    ix.insert(LabelType::Addr, RECV_0.into(), "Salary — Octobre".into());
    ix.insert(LabelType::Addr, RECV_1.into(), "Été bonus".into());
    ix.insert(
        LabelType::Output,
        format!("{}:1", "bb".repeat(32)),
        "Change".into(),
    );
    ix.insert(LabelType::Xpub, XPUB.into(), "not shown".into());
    ix
}

fn out(vout: u32, address: &str, owner: Option<&str>) -> OutputView {
    OutputView {
        vout,
        value: 1,
        address: Some(address.into()),
        owner: owner.map(str::to_string),
        change: false,
        path: None,
        chain: 0,
    }
}

#[test]
fn a_coin_inherits_own_then_address_then_transaction() {
    let ix = index();
    let (a, b) = ("aa".repeat(32), "bb".repeat(32));
    let own = ix.coin_inherited(&b, 1, Some(RECV_0)).unwrap();
    assert_eq!((own.text.as_str(), own.from), ("Change", Source::Coin));
    let from_addr = ix.coin_inherited(&a, 0, Some(RECV_0)).unwrap();
    assert_eq!(from_addr.from, Source::Address);
    let from_tx = ix.coin_inherited(&a, 0, Some("bc1qother")).unwrap();
    assert_eq!(
        (from_tx.text.as_str(), from_tx.from),
        ("Rent split — October", Source::Transaction)
    );
    assert_eq!(
        ix.coin(&a, 0, Some("bc1qother")),
        None,
        "detail: no tx inheritance"
    );
    assert_eq!(ix.coin_inherited(&"cc".repeat(32), 0, None), None);
    assert_eq!(
        (ix.tx.len(), ix.addr.len(), ix.output.len()),
        (1, 2, 1),
        "xpub labels are not indexed"
    );
}

#[test]
fn a_row_title_is_the_tx_label_else_its_receiving_addresses() {
    let ix = index();
    let own = ix.row(&"aa".repeat(32), [RECV_0]).unwrap();
    assert_eq!(
        (own.text.as_str(), own.inherited),
        ("Rent split — October", false)
    );
    let inherited = ix
        .row(&"cc".repeat(32), [RECV_0, RECV_1, RECV_0, "bc1qnolabel"])
        .unwrap();
    assert_eq!(inherited.text, "Salary — Octobre, Été bonus");
    assert!(inherited.inherited);
    assert_eq!(ix.row(&"cc".repeat(32), ["bc1qnolabel"]), None);
    // Change outputs are not "receiving".
    let outs = [
        out(0, RECV_0, Some("W")),
        out(1, RECV_1, Some("W")),
        out(2, "x", None),
    ];
    assert_eq!(receiving(&outs, &[false, true, false]), vec![RECV_0]);
    assert_eq!(receiving(&outs, &[]), vec![RECV_0, RECV_1]);
}

#[test]
fn search_is_case_insensitive_unicode_and_sees_inherited_labels() {
    let ix = index();
    let q = parse_query(Some("  OCTOBER ")).unwrap().unwrap();
    assert!(ix.tx_matches(&"aa".repeat(32), &[], &q));
    let q = parse_query(Some("ÉTÉ")).unwrap().unwrap();
    assert_eq!(q, "été");
    let outs = [out(0, RECV_1, Some("W"))];
    assert!(
        ix.tx_matches(&"cc".repeat(32), &outs, &q),
        "through the address label"
    );
    let foreign = [out(0, RECV_1, None)];
    assert!(
        !ix.tx_matches(&"cc".repeat(32), &foreign, &q),
        "only your outputs count"
    );
    let q = fold("change");
    let outs = [out(1, "bc1qx", Some("W"))];
    assert!(
        ix.tx_matches(&"bb".repeat(32), &outs, &q),
        "through a coin label"
    );
    assert_eq!(parse_query(Some("   ")).unwrap(), None);
    assert_eq!(parse_query(None).unwrap(), None);
    assert!(parse_query(Some(&"x".repeat(MAX_QUERY_CHARS + 1))).is_err());
}

// ---------- origin tags (D40) ----------

#[test]
fn an_origin_tag_is_a_whole_word_in_any_case() {
    assert_eq!(origin_tag("Bitstamp #kyc"), Some(Origin::Kyc));
    assert_eq!(origin_tag("#KYC withdrawal"), Some(Origin::Kyc));
    assert_eq!(origin_tag("meetup  #NoKyc  cash"), Some(Origin::NonKyc));
    // Not a whole word: never counts.
    for text in [
        "#kycx",
        "x#kyc",
        "#kyc-ish",
        "kyc",
        "#nokyc2",
        "Bitstamp#kyc",
        "",
    ] {
        assert_eq!(origin_tag(text), None, "{text:?}");
    }
    // Both tags in one label: it contradicts itself → unknown.
    assert_eq!(origin_tag("#kyc #nokyc"), Some(Origin::Unknown));
    // Only ASCII case folds: a look-alike Kelvin sign (U+212A) is not a K.
    assert_eq!(origin_tag("#\u{212A}YC"), None);
}

#[test]
fn a_tagged_origin_follows_coin_then_address_then_transaction() {
    let (tx, other) = ("aa".repeat(32), "dd".repeat(32));
    let mut ix = LabelIndex::default();
    ix.insert(LabelType::Tx, tx.clone(), "Exchange withdrawal #kyc".into());
    // Only the transaction is tagged: every coin of it inherits KYC.
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    // An address label without a tag doesn't hide the transaction's tag…
    ix.insert(LabelType::Addr, RECV_0.into(), "Savings".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    // …but a tagged one decides before it.
    ix.insert(LabelType::Addr, RECV_0.into(), "Savings #nokyc".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::NonKyc));
    // The coin's own tag decides before both.
    ix.insert(LabelType::Output, outpoint_ref(&tx, 0), "#KYC".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    // A coin carrying both tags is unknown — and doesn't fall through to its address.
    ix.insert(
        LabelType::Output,
        outpoint_ref(&tx, 0),
        "#kyc #nokyc".into(),
    );
    assert_eq!(
        ix.tagged_origin(&tx, 0, Some(RECV_0)),
        Some(Origin::Unknown)
    );
    // Another output of the same tx at an untagged address: from the transaction.
    assert_eq!(ix.tagged_origin(&tx, 1, Some(RECV_1)), Some(Origin::Kyc));
    // No label anywhere, or no address known: no tag — never a guess.
    assert_eq!(ix.tagged_origin(&other, 0, None), None);
    // D44: and whose label decided.
    assert_eq!(
        ix.tagged_origin_from(&tx, 1, Some(RECV_1))
            .map(|(_, from)| from),
        ix.tagged_origin(&tx, 1, Some(RECV_1))
            .map(|_| OriginFrom::Transaction)
    );
    assert_eq!(
        serde_json::to_value([Origin::Kyc, Origin::NonKyc, Origin::Unknown]).unwrap(),
        serde_json::json!(["kyc", "non_kyc", "unknown"])
    );
    // The same words read back (the vault's config stores a wallet's default origin).
    let back: Vec<Origin> =
        serde_json::from_value(serde_json::json!(["kyc", "non_kyc", "unknown"])).unwrap();
    assert_eq!(back, [Origin::Kyc, Origin::NonKyc, Origin::Unknown]);
    assert!(serde_json::from_value::<Origin>(serde_json::json!("KYC")).is_err());
}

#[test]
fn a_named_kyc_tag_counts_as_kyc_and_inherits() {
    assert_eq!(origin_tag("Bitstamp #kyc:exchange-a"), Some(Origin::Kyc));
    assert_eq!(origin_tag("#KYC:Exchange-A"), Some(Origin::Kyc));
    let (tx, other) = ("aa".repeat(32), "dd".repeat(32));
    let mut ix = LabelIndex::default();
    ix.insert(
        LabelType::Tx,
        tx.clone(),
        "Exchange withdrawal #kyc:exchange-a".into(),
    );
    // The transaction's named tag is inherited by every coin, unless a tagged label decides.
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    ix.insert(LabelType::Addr, RECV_0.into(), "Savings".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    ix.insert(LabelType::Addr, RECV_0.into(), "Savings #nokyc".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::NonKyc));
    ix.insert(LabelType::Output, outpoint_ref(&tx, 0), "#KYC:Own".into());
    assert_eq!(ix.tagged_origin(&tx, 0, Some(RECV_0)), Some(Origin::Kyc));
    assert_eq!(ix.tagged_origin(&tx, 1, Some(RECV_1)), Some(Origin::Kyc));
    assert_eq!(ix.tagged_origin(&other, 0, None), None);
}

#[test]
fn origin_tags_gives_the_origin_and_lower_cased_distinct_sources() {
    let tags = origin_tags("Bitstamp #kyc:exchange-a");
    assert_eq!(
        (tags.origin, tags.sources),
        (Some(Origin::Kyc), vec!["exchange-a".to_string()])
    );
    // Case doesn't matter; the name is lower-cased.
    let tags = origin_tags("#KYC:Exchange-A");
    assert_eq!(tags.origin, Some(Origin::Kyc));
    assert_eq!(tags.sources, vec!["exchange-a".to_string()]);
    // Two names, no duplicates; plain #kyc next to a named one adds nothing.
    let tags = origin_tags("#kyc #kyc:alpha #KYC:Beta #kyc:ALPHA");
    assert_eq!(tags.origin, Some(Origin::Kyc));
    assert_eq!(tags.sources, vec!["alpha".to_string(), "beta".to_string()]);
    let tags = origin_tags("#kyc:alpha #kyc");
    assert_eq!(
        (tags.origin, tags.sources),
        (Some(Origin::Kyc), vec!["alpha".to_string()])
    );
    // Alongside #nokyc: unknown, with the name still parsed.
    let tags = origin_tags("#kyc:exchange-a #nokyc");
    assert_eq!(tags.origin, Some(Origin::Unknown));
    assert_eq!(tags.sources, vec!["exchange-a".to_string()]);
}

#[test]
fn an_invalid_source_name_counts_as_plain_kyc() {
    assert_eq!(source_name("Exchange_A-1"), Some("exchange_a-1".into()));
    assert_eq!(
        source_name(&"a".repeat(MAX_SOURCE_NAME_CHARS)),
        Some("a".repeat(MAX_SOURCE_NAME_CHARS))
    );
    let too_long_name = "a".repeat(MAX_SOURCE_NAME_CHARS + 1);
    for bad in [
        "",
        too_long_name.as_str(),
        "bad!",
        "bad/name",
        "échange",
        "two words",
    ] {
        assert_eq!(source_name(bad), None, "{bad:?}");
    }
    let too_long = format!("#kyc:{too_long_name}");
    let just_right = format!("#kyc:{}", "a".repeat(MAX_SOURCE_NAME_CHARS));
    assert_eq!(
        origin_tags(&just_right).sources,
        vec!["a".repeat(MAX_SOURCE_NAME_CHARS)]
    );
    // An invalid name counts as plain #kyc, so a typo never hides a link.
    for text in [
        "#kyc:",
        too_long.as_str(),
        "#kyc:bad!",
        "#kyc:bad/name",
        "#kyc:échange",
        "#kyc:a#kyc",
        "#kyc:a#kyc-b",
    ] {
        let tags = origin_tags(text);
        assert_eq!(tags.origin, Some(Origin::Kyc), "{text:?}");
        assert!(tags.sources.is_empty(), "{text:?}: {:?}", tags.sources);
    }
    assert_eq!(origin_tag("#kyc #kyc:exchange-a"), Some(Origin::Kyc));
    assert_eq!(origin_tag("#kyc:exchange-a #kyc"), Some(Origin::Kyc));
    // Not tags: #kycx, #nokyc:x, a word inside another, a bare word.
    for text in ["#kycx", "x#kyc:exchange-a", "#nokyc:x", "kyc:a"] {
        assert_eq!(origin_tag(text), None, "{text:?}");
    }
    assert_eq!(
        origin_tag("#kyc:exchange-a #nokyc"),
        Some(Origin::Unknown),
        "a named tag with #nokyc contradicts itself"
    );
}

#[test]
fn source_names_are_distinct_sorted_and_ignore_untagged_labels() {
    let mut ix = LabelIndex::default();
    ix.insert(
        LabelType::Tx,
        "aa".repeat(32),
        "Rent #kyc:Exchange-B".into(),
    );
    ix.insert(
        LabelType::Tx,
        "bb".repeat(32),
        "Salary #kyc:alpha #kyc:exchange-b".into(),
    );
    ix.insert(LabelType::Addr, RECV_0.into(), "Savings".into());
    ix.insert(LabelType::Addr, RECV_1.into(), "Meetup #nokyc".into());
    ix.insert(
        LabelType::Output,
        format!("{}:0", "cc".repeat(32)),
        "#kyc:alpha".into(),
    );
    ix.insert(
        LabelType::Output,
        format!("{}:1", "cc".repeat(32)),
        "#kyc:bad!".into(),
    );
    assert_eq!(
        source_names(&ix),
        vec!["alpha".to_string(), "exchange-b".to_string()]
    );
}
