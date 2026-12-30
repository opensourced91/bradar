use super::*;
use crate::lightning::kind::Call;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};

fn grants(allowed: &Allowed) -> Vec<Call> {
    Call::ALL
        .into_iter()
        .filter(|c| allowed.grants(*c))
        .collect()
}

fn all_seven() -> Vec<String> {
    METHODS.iter().map(|m| format!("method={m}")).collect()
}

/// The exact seven-method rune `createrune` makes: accepted, and it allows the app's reads —
/// everything except the on-chain wallet, which Core Lightning doesn't provide (D62 §7).
#[test]
fn accepts_the_seven_read_methods() {
    let rune = seven_method_rune();
    let allowed = check(&rune).expect("the seven-method rune");
    assert_eq!(allowed.credential_noun(), "rune");
    assert_eq!(
        grants(&allowed),
        vec![
            Call::Info,
            Call::Channels,
            Call::PendingChannels,
            Call::ClosedChannels,
            Call::Balance,
            Call::Payments,
            Call::Invoices,
        ]
    );
    assert!(!allowed.grants(Call::Accounts));
    assert_eq!(
        allowed.calls(),
        vec![
            "getinfo",
            "listpeerchannels",
            "listclosedchannels + listchainmoves",
            "listsendpays",
            "listinvoices + decode",
        ]
    );
    assert_eq!(allowed.missing(), vec!["unavailable on Core Lightning"]);
    // The create command is the exact one D62 records, naming the methods in order.
    assert!(CREATE_COMMAND.starts_with("lightning-cli createrune restrictions='[["));
    for method in METHODS {
        assert!(
            CREATE_COMMAND.contains(&format!("\"method={method}\"")),
            "{method}"
        );
    }
    let adr = include_str!("../../../docs/adr/0062-core-lightning-clnrest-rune.md");
    assert!(
        adr.contains(CREATE_COMMAND),
        "D62 carries the create command"
    );
}

/// Padded and unpadded base64 of the same rune both decode; `+` and `/` (the non-URL-safe
/// alphabet) are refused.
#[test]
fn decodes_url_safe_base64_with_or_without_padding() {
    let mut bytes = vec![0u8; HASH_BYTES];
    bytes.extend_from_slice(b"=0&method=getinfo");
    let padded = URL_SAFE.encode(&bytes);
    let unpadded = URL_SAFE_NO_PAD.encode(&bytes);
    assert!(padded.ends_with("==") || padded.ends_with('='), "{padded}");
    assert!(check(&padded).is_ok());
    assert!(check(&unpadded).is_ok());
    // Make the standard alphabet differ: a payload that encodes with '+' or '/'.
    let mut bytes = vec![0xffu8; HASH_BYTES];
    bytes.extend_from_slice(b"=0&method=getinfo");
    let padded = URL_SAFE.encode(&bytes);
    let standard = padded.replace('-', "+").replace('_', "/");
    assert_ne!(standard, padded);
    assert!(matches!(check(&standard), Err(Refusal::Malformed(_))));
    assert!(matches!(check("not a rune"), Err(Refusal::Malformed(_))));
    assert!(matches!(check(""), Err(Refusal::Malformed(_))));
}

/// A subset that allows `getinfo` is accepted; the app's calls map to the methods they need:
/// listpeerchannels backs channels, pending and balance; closed channels need both
/// listclosedchannels and listchainmoves; invoices need listinvoices and decode.
#[test]
fn a_subset_with_getinfo_is_accepted_and_maps_to_its_calls() {
    let rune = encode_test_rune("=0&method=getinfo|method=listpeerchannels|method=listinvoices");
    let allowed = check(&rune).expect("subset");
    assert_eq!(
        grants(&allowed),
        vec![
            Call::Info,
            Call::Channels,
            Call::PendingChannels,
            Call::Balance
        ]
    );
    let rune = encode_test_rune(
        "=0&method=getinfo|method=listclosedchannels|method=listchainmoves|method=decode",
    );
    let allowed = check(&rune).expect("subset");
    assert_eq!(grants(&allowed), vec![Call::Info, Call::ClosedChannels]);
    let rune = encode_test_rune("=0&method=getinfo|method=listclosedchannels");
    let allowed = check(&rune).expect("subset");
    assert_eq!(grants(&allowed), vec![Call::Info]);
    let rune = encode_test_rune("=0&method=getinfo|method=listinvoices|method=decode");
    let allowed = check(&rune).expect("subset");
    assert_eq!(grants(&allowed), vec![Call::Info, Call::Invoices]);
    let rune = encode_test_rune("=0&method=getinfo|method=listsendpays");
    let allowed = check(&rune).expect("subset");
    assert_eq!(grants(&allowed), vec![Call::Info, Call::Payments]);
}

/// Whether a rune allows `listchainmoves` decides if the client asks for it while a channel
/// closes; a missing, narrowed or malformed rune never permits the call.
#[test]
fn knows_whether_the_rune_allows_chain_moves() {
    assert!(allows_chain_moves(&seven_method_rune()));
    let narrow = encode_test_rune("=0&method=getinfo|method=listpeerchannels");
    assert!(!allows_chain_moves(&narrow));
    let with_chain_moves =
        encode_test_rune("=0&method=getinfo|method=listpeerchannels|method=listchainmoves");
    assert!(allows_chain_moves(&with_chain_moves));
    let narrowed = encode_test_rune(
        "=0&method=getinfo|method=listpeerchannels|method=listchainmoves&method/listchainmoves",
    );
    assert!(!allows_chain_moves(&narrowed), "an AND rule can remove it");
    assert!(!allows_chain_moves("not a rune"));
}

/// Other syntactically valid restrictions may remain: being ANDed they only narrow. A prefix,
/// contains or not-equal method rule is one of them, never the allowlist itself.
#[test]
fn other_restrictions_narrow_but_do_not_count_as_the_allowlist() {
    // Everything plus an expiry and a rate limit: all seven still allowed.
    let mut restrictions = format!("=0&{}", all_seven().join("|"));
    restrictions.push_str("&time<1800000000&per=10sec&rate=30");
    let allowed = check(&encode_test_rune(&restrictions)).expect("expiry and rate");
    assert!(grants(&allowed).contains(&Call::Invoices));

    // A not-equal method rule that doesn't touch the seven reads: still all allowed.
    let restrictions = format!("=0&{}&method/listpay", all_seven().join("|"));
    assert!(check(&encode_test_rune(&restrictions)).is_ok());

    // A prefix rule narrowing the seven: getinfo and list* still pass, decode doesn't.
    let restrictions = format!("=0&{}&method^get|method^list", all_seven().join("|"));
    let allowed = check(&encode_test_rune(&restrictions)).expect("narrowed");
    assert_eq!(
        grants(&allowed),
        vec![
            Call::Info,
            Call::Channels,
            Call::PendingChannels,
            Call::ClosedChannels,
            Call::Balance,
            Call::Payments,
        ],
        "decode is narrowed away with the prefix rule"
    );

    // A prefix rule alone is not an allowlist.
    let rune = encode_test_rune("=0&method^list|method^get");
    assert_eq!(check(&rune).unwrap_err(), Refusal::NotRestricted);
    // A not-equal rule alone is not an allowlist.
    let rune = encode_test_rune("=0&method/listpay");
    assert_eq!(check(&rune).unwrap_err(), Refusal::NotRestricted);
    // A contains rule alone is not an allowlist.
    let rune = encode_test_rune("=0&method~list");
    assert_eq!(check(&rune).unwrap_err(), Refusal::NotRestricted);
    // A rule removing getinfo leaves the rune without the required read.
    let restrictions = format!("=0&{}&method/getinfo", all_seven().join("|"));
    assert_eq!(
        check(&encode_test_rune(&restrictions)).unwrap_err(),
        Refusal::NoGetInfo
    );
    // `<` and `>` fail on a string field like method; `!` fails because method is present.
    for rule in ["method<zz", "method>aa", "method!x"] {
        let restrictions = format!("=0&{}&{rule}", all_seven().join("|"));
        assert_eq!(
            check(&encode_test_rune(&restrictions)).unwrap_err(),
            Refusal::NoGetInfo,
            "{rule}"
        );
    }
}

/// The `readonly` shortcut, an unrestricted rune, mixed alternatives and anything that isn't an
/// exact method allowlist over the seven reads are refused with the reason and the create
/// command.
#[test]
fn refuses_readonly_unrestricted_and_non_allowlist_runes() {
    let cases = [
        // The readonly shortcut CLN expands: prefix rules plus a not-equal rule.
        "=0&method^list|method^get|method=summary&method/listdatastore",
        // Unrestricted: only the unique id.
        "=0",
        // A method outside the seven reads.
        "=0&method=getinfo|method=pay",
        // A mixed alternative is not a method allowlist.
        "=0&method=getinfo|time<1800000000",
        // No method restriction at all.
        "=0&time<1800000000",
        // Only a comment.
        "=0&dumb#comment",
    ];
    for restrictions in cases {
        let rune = encode_test_rune(restrictions);
        let err = check(&rune).unwrap_err();
        assert!(
            matches!(err, Refusal::NotRestricted | Refusal::NoGetInfo),
            "{restrictions}: {err}"
        );
        let text = err.to_string();
        assert!(!text.contains(&rune), "the refusal must not echo the rune");
        assert!(text.contains(CREATE_COMMAND), "{text}");
    }
    // A qualifying allowlist ANDed with an outside method (`pay`): only getinfo passes both,
    // so the outside method is not allowed (restrictions are ANDed).
    let rune = encode_test_rune("=0&method=getinfo|method=pay&method=getinfo|method=listinvoices");
    let allowed = check(&rune).expect("only getinfo survives the AND");
    assert_eq!(grants(&allowed), vec![Call::Info]);
    for restrictions in [
        "=0&method^list|method^get|method=summary",
        "=0",
        "=0&method=getinfo|method=pay",
        "=0&method=getinfo|time<1800000000",
    ] {
        assert_eq!(
            check(&encode_test_rune(restrictions)).unwrap_err(),
            Refusal::NotRestricted,
            "{restrictions}"
        );
    }
}

/// A list without getinfo, a mixed alternative consumed by an allowlist's AND, and an allowlist
/// whose getinfo is narrowed away are refused for the missing read.
#[test]
fn refuses_runes_without_getinfo() {
    for restrictions in [
        "=0&method=listinvoices|method=decode",
        "=0&method=listpeerchannels",
        "=0&method=getinfo|method=listinvoices&method=listinvoices|method=decode",
        "=0&method=getinfo|method=listinvoices&method^list|method^nothing",
    ] {
        let err = check(&encode_test_rune(restrictions)).unwrap_err();
        assert_eq!(err, Refusal::NoGetInfo, "{restrictions}");
        assert!(err.to_string().contains("getinfo"));
    }
}

/// The unique id is the first restriction, the only alternative, and numeric (D62: so the user
/// can blacklist the rune).
#[test]
fn requires_the_numeric_unique_id_first() {
    assert_eq!(
        check(&encode_test_rune("method=getinfo|method=listinvoices")).unwrap_err(),
        Refusal::NoUniqueId
    );
    assert_eq!(
        check(&encode_test_rune("")).unwrap_err(),
        Refusal::NoUniqueId
    );
    assert_eq!(
        check(&encode_test_rune("=abc&method=getinfo")).unwrap_err(),
        Refusal::BadUniqueId
    );
    assert_eq!(
        check(&encode_test_rune("=&method=getinfo")).unwrap_err(),
        Refusal::BadUniqueId
    );
    assert_eq!(
        check(&encode_test_rune("=99999999999999999999&method=getinfo")).unwrap_err(),
        Refusal::BadUniqueId
    );
    // A version suffix is how CLN splits the unique id value (`<n>-<version>`).
    assert!(check(&encode_test_rune("=7-v1&method=getinfo")).is_ok());
    // A later empty field name, a mixed one, or another condition fails to parse, as in CLN.
    for bad in [
        "=0&method=getinfo&=5",
        "=0|method=getinfo",
        "#comment&method=getinfo",
        "method=getinfo&=0",
    ] {
        let err = check(&encode_test_rune(bad)).unwrap_err();
        assert!(matches!(err, Refusal::Malformed(_)), "{bad}: {err}");
    }
}

/// The restriction grammar matches CLN's decoder: `&` separates restrictions, `|` alternatives,
/// `\` escapes the next character, a trailing `&` is consumed, and malformed text is refused.
#[test]
fn parses_restrictions_exactly_as_cln_does() {
    // Escapes in a value and a trailing `&` (consumed by CLN's decoder).
    assert!(check(&encode_test_rune("=0&method=getinfo&extra=a\\|b\\&c\\\\d&")).is_ok());
    // A comment alternative always passes.
    assert!(check(&encode_test_rune("=0&method=getinfo|x#note&method=getinfo")).is_ok());
    for bad in [
        "=0&method=getinfo|",
        "=0&method=getinfo\\",
        "=0&method=getinfo|x?y",
        "=0&method=getinfo&&x=y",
        "=0&method",
        "=0&method=getinfo||method=listinvoices",
    ] {
        let err = check(&encode_test_rune(bad)).unwrap_err();
        assert!(matches!(err, Refusal::Malformed(_)), "{bad}: {err}");
    }
    // A restriction with no condition, and a condition that isn't one of CLN's.
    assert!(matches!(
        check(&encode_test_rune("=0&method")),
        Err(Refusal::Malformed(_))
    ));
    assert!(matches!(
        check(&encode_test_rune("=0&method=getinfo&x=1&field?value")),
        Err(Refusal::Malformed(_))
    ));
}

/// The decoded bytes must be at least the 32-byte hash followed by valid text: short input,
/// non-UTF-8 bytes and an embedded NUL are refused.
#[test]
fn refuses_short_binary_and_non_text_runes() {
    for bytes in [
        vec![0u8; 0],
        vec![0u8; 31],
        {
            let mut b = vec![0u8; HASH_BYTES];
            b.extend_from_slice(&[0xff, 0xfe]);
            b
        },
        {
            let mut b = vec![0u8; HASH_BYTES];
            b.extend_from_slice(b"=0&method=getinfo\0");
            b
        },
    ] {
        let rune = URL_SAFE_NO_PAD.encode(&bytes);
        assert!(
            matches!(check(&rune), Err(Refusal::Malformed(_))),
            "{} bytes",
            bytes.len()
        );
    }
}

/// Both sizes are bounded before any parsing; a refused oversized rune never echoes its text.
#[test]
fn bounds_the_encoded_and_decoded_sizes() {
    let big = "A".repeat(MAX_RUNE_BASE64 + 4);
    assert_eq!(check(&big).unwrap_err(), Refusal::TooLarge);
    assert!(!Refusal::TooLarge.to_string().contains(&big));
    const {
        assert!(MAX_RUNE_BYTES == MAX_RUNE_BASE64 / 4 * 3);
    }
    // The largest safe restriction text under the bound still decodes and checks.
    let mut restrictions = format!("=0&{}", all_seven().join("|"));
    while restrictions.len() + HASH_BYTES <= MAX_RUNE_BYTES - 16 {
        restrictions.push_str("&x=a");
    }
    let rune = encode_test_rune(&restrictions);
    assert!(rune.len() <= MAX_RUNE_BASE64);
    assert!(check(&rune).is_ok());
}

/// Some restriction's every alternative is literally `method=<one of the seven>`.
fn has_allowlist(decoded: &[u8]) -> bool {
    let Some(text) = decoded
        .get(HASH_BYTES..)
        .and_then(|b| std::str::from_utf8(b).ok())
    else {
        return false;
    };
    let seven = all_seven();
    text.split('&')
        .any(|r| r.split('|').all(|a| seven.iter().any(|m| m == a)))
}

/// Every truncation of a valid rune is accepted or refused without a panic, and every accepted
/// truncation or mutation — nine byte values at each decoded position, eight characters at each
/// base64 position — grants no call outside the seven reads and keeps a pure method allowlist
/// (one restriction whose every alternative is literally `method=<one of the seven>`).
#[test]
fn truncated_or_mutated_input_never_panics_or_widens() {
    let good = seven_method_rune();
    let full = check(&good).expect("the seven-method rune");
    let within = |allowed: &Allowed| grants(allowed).into_iter().all(|call| full.grants(call));
    for n in 0..good.len() {
        if let Ok(allowed) = check(&good[..n]) {
            assert!(within(&allowed), "prefix of {n} chars widens");
            let decoded = URL_SAFE_ANY_PADDING
                .decode(&good[..n])
                .expect("accepted, so base64");
            assert!(
                has_allowlist(&decoded),
                "prefix of {n} chars drops the allowlist"
            );
        }
    }
    let bytes = URL_SAFE_NO_PAD.decode(&good).expect("valid base64");
    for i in 0..bytes.len() {
        for value in [0x00, 0x01, 0x02, 0x26, 0x3d, 0x7c, 0x7f, 0x80, 0xff] {
            let mut mutated = bytes.clone();
            mutated[i] = value;
            let rune = URL_SAFE_NO_PAD.encode(&mutated);
            if let Ok(allowed) = check(&rune) {
                assert!(within(&allowed), "byte mutation at {i} widens");
                assert!(has_allowlist(&mutated), "byte {i} = {value:#x} widens");
            }
        }
    }
    for i in 0..good.len() {
        for value in ['A', '0', '-', '_', '=', '+', '/', '?'] {
            let mut text = good.clone().into_bytes();
            text[i] = value as u8;
            let rune = String::from_utf8(text).expect("ASCII");
            if let Ok(allowed) = check(&rune) {
                assert!(within(&allowed), "text mutation at {i} widens");
                let decoded = URL_SAFE_ANY_PADDING
                    .decode(&rune)
                    .expect("accepted, so base64");
                assert!(
                    has_allowlist(&decoded),
                    "text mutation at {i} = {value:?} drops the allowlist"
                );
            }
        }
    }
}
