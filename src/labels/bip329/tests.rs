use super::*;
use std::str::FromStr;

const TXID: &str = "f91d0a8a78462bc59398f2c5d7a84fcff491c26ba54c4833478b202796c8aafd";
const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
const RECV_0: &str = "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu";

#[test]
fn parses_known_types_and_ignores_unknown_ones_and_bad_refs() {
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"Rent\",\"origin\":\"wpkh([d34db33f/84'/0'/0'])\",\"height\":800000,\"rate\":{{\"USD\":1}}}}\n\
         {{\"type\":\"addr\",\"ref\":\"{RECV_0}\",\"label\":\"Salary\"}}\r\n\
         \n\
         {{\"type\":\"output\",\"ref\":\"{TXID}:1\",\"label\":\"Change\",\"spendable\":false}}\n\
         {{\"type\":\"input\",\"ref\":\"{TXID}:0\",\"label\":\"From exchange\",\"spendable\":true}}\n\
         {{\"type\":\"xpub\",\"ref\":\"{XPUB}\",\"label\":\"Account 0\"}}\n\
         {{\"type\":\"spaceship\",\"ref\":\"x\",\"label\":\"future type\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"not-a-txid\",\"label\":\"bad ref\"}}\n\
         {{\"type\":\"addr\",\"ref\":\"tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx\",\"label\":\"testnet\"}}\n\
         {{\"type\":\"output\",\"ref\":\"{TXID}:2\",\"spendable\":true}}\n"
    );
    let p = parse(format!("\u{FEFF}{file}").as_bytes()).unwrap();
    assert_eq!(p.ignored, 3);
    assert_eq!(p.shortened, 0);
    let kinds: Vec<_> = p.records.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["tx", "addr", "output", "input", "xpub", "output"]);
    assert_eq!(
        p.records[0].origin.as_deref(),
        Some("wpkh([d34db33f/84'/0'/0'])")
    );
    assert_eq!(p.records[2].spendable, Some(false));
    assert_eq!(
        p.records[3].spendable, None,
        "spendable is for outputs only"
    );
    assert_eq!(
        (p.records[5].label.as_deref(), p.records[5].spendable),
        (None, Some(true))
    );
}

#[test]
fn strict_parsing_rejects_the_file_with_the_line_number() {
    let ok = format!("{{\"type\":\"tx\",\"ref\":\"{TXID}\"}}\n");
    for (bad, why) in [
        ("not json", "line 2: not valid JSON"),
        ("[1,2]", "line 2: not a JSON object"),
        (
            "{\"type\":\"tx\"}",
            "line 2: \"type\" and \"ref\" are required",
        ),
        (
            "{\"type\":1,\"ref\":\"x\"}",
            "line 2: \"type\" must be a string",
        ),
        (
            &format!("{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":5}}"),
            "line 2: \"label\" must be a string",
        ),
        (
            &format!("{{\"type\":\"output\",\"ref\":\"{TXID}:0\",\"spendable\":\"false\"}}"),
            "line 2: \"spendable\" must be true or false",
        ),
    ] {
        let file = format!("{ok}{bad}\n");
        assert_eq!(parse(file.as_bytes()).unwrap_err().0, why, "{bad}");
    }
    assert!(parse(&[0xff, 0xfe, b'{']).is_err(), "not UTF-8");
}

#[test]
fn caps_lines_sanitizes_labels_and_keeps_the_last_duplicate() {
    // Blank lines still count toward the cap; this avoids 500,000 JSON parses in the test.
    let at_cap = "\n".repeat(MAX_IMPORT_LINES - 1);
    assert!(
        parse(at_cap.as_bytes()).is_ok(),
        "the cap counts lines (a last empty one too)"
    );
    let over = "\n".repeat(MAX_IMPORT_LINES);
    assert!(
        parse(over.as_bytes())
            .unwrap_err()
            .0
            .contains("too many lines")
    );
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"first\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{}\",\"label\":\"x\\u202e{}\\n\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{}\",\"label\":\" \\t \"}}\n",
        TXID.to_uppercase(),
        "y".repeat(300),
        "ab".repeat(32),
    );
    let p = parse(file.as_bytes()).unwrap();
    assert_eq!(
        p.records.len(),
        2,
        "same tx under two spellings = one record"
    );
    assert_eq!(
        p.records[0].label.as_deref(),
        Some(format!("x{}", "y".repeat(254)).as_str())
    );
    assert_eq!(p.shortened, 1);
    assert_eq!(
        p.records[1].label, None,
        "an empty label after cleaning = no label"
    );
}

#[test]
fn duplicate_lines_merge_field_by_field() {
    let out0 = format!("{TXID}:0");
    let out1 = format!("{TXID}:1");
    let file = format!(
        "{{\"type\":\"output\",\"ref\":\"{out0}\",\"label\":\"Rent\"}}\n\
         {{\"type\":\"output\",\"ref\":\"{out0}\",\"spendable\":false}}\n\
         {{\"type\":\"output\",\"ref\":\"{out1}\",\"spendable\":false}}\n\
         {{\"type\":\"output\",\"ref\":\"{out1}\",\"label\":\"Change\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"First\",\"origin\":\"wpkh([01020304])\"}}\n\
         {{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"Second\"}}\n"
    );
    let p = parse(file.as_bytes()).unwrap();
    assert_eq!(p.records.len(), 3);
    let find = |reference: &str| p.records.iter().find(|r| r.reference == reference).unwrap();
    let first = find(&out0);
    assert_eq!(
        (first.label.as_deref(), first.spendable),
        (Some("Rent"), Some(false)),
        "label then spendable keeps both"
    );
    let second = find(&out1);
    assert_eq!(
        (second.label.as_deref(), second.spendable),
        (Some("Change"), Some(false)),
        "spendable then label keeps both"
    );
    let tx = find(TXID);
    assert_eq!(
        (tx.label.as_deref(), tx.origin.as_deref()),
        (Some("Second"), Some("wpkh([01020304])")),
        "the later label wins, and an omitted origin stays"
    );
}

/// An unknown field is skipped while parsing, not built as a `Value`: nesting past
/// serde_json's 128-level limit inside it is accepted, and the record still imports.
#[test]
fn unknown_fields_are_skipped_without_building_them() {
    let depth = 300;
    let line = format!(
        "{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"Rent\",\"unknown\":{}{}}}\n",
        "[".repeat(depth),
        "]".repeat(depth)
    );
    let p = parse(line.as_bytes()).unwrap();
    assert_eq!(p.records.len(), 1);
    assert_eq!(p.records[0].label.as_deref(), Some("Rent"));
}

/// A repeated key in one JSON object still follows the last value, as `Value` did.
#[test]
fn repeated_keys_in_one_line_keep_the_last_value() {
    let file = format!(
        "{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"First\",\"label\":\"Second\"}}\n"
    );
    let p = parse(file.as_bytes()).unwrap();
    assert_eq!(p.records[0].label.as_deref(), Some("Second"));
    let bad = format!("{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"OK\",\"label\":5}}\n");
    assert_eq!(
        parse(bad.as_bytes()).unwrap_err().0,
        "line 1: \"label\" must be a string"
    );
}

// A single line filling the whole byte cap is parsed and shortened, never rejected for its
// length; a deeply nested top-level JSON value is an ordinary error, not a stack overflow.
#[test]
fn one_huge_line_at_the_byte_cap_is_shortened_and_deep_nesting_is_an_error() {
    let head = format!("{{\"type\":\"tx\",\"ref\":\"{TXID}\",\"label\":\"");
    let tail = "\"}";
    let label_len = MAX_IMPORT_BYTES - head.len() - tail.len();
    let mut line = String::with_capacity(MAX_IMPORT_BYTES);
    line.push_str(&head);
    line.extend(std::iter::repeat_n('a', label_len));
    line.push_str(tail);
    assert_eq!(line.len(), MAX_IMPORT_BYTES, "one line at the byte bound");
    let p = parse(line.as_bytes()).unwrap();
    assert_eq!(p.shortened, 1);
    assert_eq!(
        p.records[0].label.as_deref().unwrap().chars().count(),
        crate::labels::MAX_LABEL_CHARS
    );

    let mut nested = String::new();
    for _ in 0..300 {
        nested.insert(0, '[');
        nested.push(']');
    }
    let err = parse(nested.as_bytes()).unwrap_err();
    assert!(err.0.contains("not a JSON object"), "{err}");
}

// RUSTSEC-2026-0650: serde_json before 1.0.157 restarted its parser on the string inside a map
// whose only key is "$serde_json::private::RawValue", with a fresh nesting limit, so a crafted
// label file could overflow the stack — and a stack overflow aborts the whole process. An import
// file is untrusted input: every such file must come back as an ordinary error.
#[test]
fn crafted_raw_value_nesting_is_rejected_not_a_stack_overflow() {
    let mut nested = String::from("1");
    for _ in 0..200 {
        let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120))
            .replace('\\', "\\u005c")
            .replace('"', "\\u0022");
        nested = format!("{{\"$serde_json::private::RawValue\":\"{text}\"}}");
    }
    assert!(
        nested.len() <= MAX_IMPORT_BYTES,
        "one line within the byte cap"
    );
    let err = parse(nested.as_bytes()).unwrap_err();
    assert!(err.0.contains("\"type\" and \"ref\" are required"), "{err}");
}

#[test]
fn export_lines_are_json_with_only_known_fields_and_round_trip() {
    let hostile = "a\"b\\c</script>\u{e9}";
    let rec = ExportRecord {
        kind: "output",
        reference: &format!("{TXID}:1"),
        label: Some(hostile),
        origin: Some("wpkh([73c5da0a/84'/0'/0'])"),
        spendable: Some(false),
        value: Some(1250),
        keypath: Some("/1/3".into()),
        ..Default::default()
    };
    let line = to_line(&rec).unwrap();
    assert!(line.ends_with("}\n") && !line[..line.len() - 1].contains('\n'));
    assert!(line.starts_with("{\"type\":\"output\",\"ref\":"));
    assert!(!line.contains("height") && !line.contains("fee"));
    let back = parse(line.as_bytes()).unwrap();
    assert_eq!(back.records[0].label.as_deref(), Some(hostile));
    assert_eq!(back.records[0].spendable, Some(false));
}

#[test]
fn iso_time_is_utc() {
    assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_time(1_600_000_000), "2020-09-13T12:26:40Z");
    assert_eq!(iso_time(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(iso_time(4_102_444_799), "2099-12-31T23:59:59Z");
}

#[test]
fn origin_is_the_descriptor_without_keys() {
    let d = |s: &str| Descriptor::<DescriptorPublicKey>::from_str(s).unwrap();
    let with_origin = d(&format!("wpkh([73c5da0a/84h/0h/0h]{XPUB}/<0;1>/*)"));
    assert_eq!(
        abbreviated_origin(&with_origin),
        "wpkh([73c5da0a/84'/0'/0'])"
    );
    // No origin: the xpub's own fingerprint, no path.
    let bare = d(&format!("tr({XPUB}/<0;1>/*)"));
    let fp = DescriptorPublicKey::from_str(&format!("{XPUB}/0/*"))
        .unwrap()
        .master_fingerprint();
    assert_eq!(abbreviated_origin(&bare), format!("tr([{fp}])"));
    let multi = d(&format!(
        "wsh(sortedmulti(1,[73c5da0a/48h/0h/0h/2h]{XPUB}/<0;1>/*,[deadbeef/48h/0h/0h/2h]{XPUB}/<0;1>/*))"
    ));
    assert_eq!(
        abbreviated_origin(&multi),
        "wsh(sortedmulti(1,[73c5da0a/48'/0'/0'/2'],[deadbeef/48'/0'/0'/2']))"
    );
    assert!(!abbreviated_origin(&multi).contains("xpub"));
    assert_eq!(xpubs(&multi), vec![XPUB.to_string(), XPUB.to_string()]);
    assert!(is_age(b"age-encryption.org/v1\n-> scrypt") && !is_age(b"{\"type\""));
}

// D44: over every multisig vector and a few miniscript policies, the exported origin
// never holds a key — and a key that can't be found (or a leftover key) gives the script
// type only.
#[test]
fn origin_never_holds_a_key() {
    let d = |s: &str| Descriptor::<DescriptorPublicKey>::from_str(s).unwrap();
    let mut descriptors: Vec<String> = crate::testing::multisig_vectors::core()
        .descriptors
        .iter()
        .flat_map(|v| [v.with_checksum(), v.multipath()])
        .collect();
    let raw = "02e493dbf1c10d80f3581e4904930b1404cc6c13900ee0758474fa94abe8c4cd13";
    descriptors.extend([
        format!("wsh(or_d(pk({XPUB}/0/*),and_v(v:pkh({XPUB}/1/*),older(1000))))"),
        format!("tr({XPUB}/0/*,{{pk({XPUB}/1/*),and_v(v:pk({XPUB}/2/*),after(800000))}})"),
        format!("sh(wsh(thresh(2,pk({XPUB}/0/*),s:pk({XPUB}/1/*),sln:older(144))))"),
        format!("wsh(multi(1,{raw},[deadbeef/48h/0h/0h/2h]{XPUB}/<0;1>/*))"),
    ]);
    for text in &descriptors {
        let origin = abbreviated_origin(&d(text));
        assert!(!looks_keyed(&origin), "{text} → {origin}");
        assert!(origin.is_ascii() && !origin.contains('#'), "{origin}");
    }
    // Fail closed: a key the printed form doesn't hold, or a key left behind.
    let full = format!("sh(wsh(sortedmulti(2,{XPUB}/0/*,{XPUB}/1/*)))#abcd1234");
    let missing = [("zz".to_string(), "[00000000]".to_string())];
    assert_eq!(replace_keys(&full, &missing), "sh(wsh(sortedmulti()))");
    let one_of_two = [(format!("{XPUB}/0/*"), "[00000000]".to_string())];
    assert_eq!(replace_keys(&full, &one_of_two), "sh(wsh(sortedmulti()))");
    assert_eq!(script_type_only(&format!("tr({XPUB})")), "tr()");
}
