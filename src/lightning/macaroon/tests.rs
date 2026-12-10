use super::*;
use crate::testing::fake_lnd::{Caveat, bake};

const ALL: &[&str] = &CALLS;

fn uri(calls: &[&str]) -> Vec<(&'static str, Vec<String>)> {
    vec![("uri", calls.iter().map(|c| c.to_string()).collect())]
}

/// The exact eight calls: accepted, all allowed.
#[test]
fn accepts_the_exact_list() {
    let m = bake(&uri(ALL), &[]);
    let allowed = check(&m).expect("the baked macaroon");
    assert_eq!(allowed.calls(), CALLS.to_vec());
    assert!(allowed.missing().is_empty());
}

/// A macaroon baked for the first five calls (before payments and invoices were read)
/// stays valid: the channels as before, payments and invoices missing (D46).
#[test]
fn a_five_call_macaroon_stays_valid_with_payments_missing() {
    let five = &CALLS[..5];
    let allowed = check(&bake(&uri(five), &[])).expect("still accepted");
    assert_eq!(allowed.calls(), five.to_vec());
    assert_eq!(
        allowed.missing(),
        vec![LIST_PAYMENTS, LIST_INVOICES, LIST_ACCOUNTS]
    );
    assert!(!allowed.allows(LIST_PAYMENTS) && allowed.allows(CHANNEL_BALANCE));
}

/// A macaroon baked for seven calls (before the node's wallet could be watched) stays
/// valid: only `ListAccounts` is missing (D48).
#[test]
fn a_seven_call_macaroon_stays_valid_without_list_accounts() {
    let seven = &CALLS[..7];
    let allowed = check(&bake(&uri(seven), &[])).expect("still accepted");
    assert_eq!(allowed.missing(), vec![LIST_ACCOUNTS]);
    assert!(allowed.allows(LIST_INVOICES) && !allowed.allows(LIST_ACCOUNTS));
}

/// The bake commands name exactly [`CALLS`], in order, each as `uri:` — and nothing else.
#[test]
fn the_bake_commands_name_exactly_the_calls() {
    for (command, head) in [
        (BAKE_COMMAND, "lncli bakemacaroon --save_to bradar.macaroon"),
        (
            BAKE_COMMAND_UMBREL,
            "docker exec -it lightning_lnd_1 lncli bakemacaroon",
        ),
    ] {
        let uris: Vec<String> = CALLS.iter().map(|c| format!("uri:{c}")).collect();
        assert_eq!(command, format!("{head} {}", uris.join(" ")));
    }
}

/// A subset with GetInfo: accepted, the missing calls known.
#[test]
fn accepts_a_subset_and_names_what_is_missing() {
    let m = bake(&uri(&[GET_INFO, CHANNEL_BALANCE]), &[]);
    let allowed = check(&m).unwrap();
    assert!(allowed.allows(GET_INFO) && allowed.allows(CHANNEL_BALANCE));
    assert_eq!(
        allowed.missing(),
        vec![
            LIST_CHANNELS,
            PENDING_CHANNELS,
            CLOSED_CHANNELS,
            LIST_PAYMENTS,
            LIST_INVOICES,
            LIST_ACCOUNTS
        ]
    );
}

#[test]
fn refuses_a_subset_without_get_info() {
    let m = bake(&uri(&[LIST_CHANNELS]), &[]);
    assert_eq!(check(&m), Err(Refusal::NoGetInfo));
    let none = bake(&[], &[]);
    assert_eq!(check(&none), Err(Refusal::NoGetInfo));
}

/// First-party caveats (an expiry, an IP lock) only restrict: accepted, with a location too.
#[test]
fn accepts_first_party_caveats() {
    let caveats = [
        Caveat::first("time-before 2030-01-01T00:00:00Z"),
        Caveat::first("ipaddr 127.0.0.1"),
        Caveat {
            location: Some("lnd"),
            id: "lnd-custom x y",
            vid: None,
        },
    ];
    assert!(check(&bake(&uri(ALL), &caveats)).is_ok());
}

#[test]
fn refuses_a_third_party_caveat() {
    let caveats = [Caveat {
        location: Some("https://example.invalid"),
        id: "third",
        vid: Some(b"vid"),
    }];
    assert_eq!(check(&bake(&uri(ALL), &caveats)), Err(Refusal::ThirdParty));
}

/// The shape of LND's admin macaroon: every entity, read and write.
fn admin() -> Vec<(&'static str, Vec<String>)> {
    [
        "address", "info", "invoices", "macaroon", "message", "offchain", "onchain", "peers",
        "signer",
    ]
    .iter()
    .map(|e| (*e, vec!["read".to_string(), "write".to_string()]))
    .collect()
}

#[test]
fn refuses_the_admin_macaroon_naming_a_few_permissions() {
    let e = check(&bake(&admin(), &[])).unwrap_err();
    let Refusal::TooBroad(extra) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(extra.len(), NAMED_EXTRAS + 1);
    assert_eq!(extra[0], "address:read");
    assert_eq!(extra[NAMED_EXTRAS], "and 14 more");
    let text = e.to_string();
    assert!(
        text.contains("refused") && text.contains(BAKE_COMMAND),
        "{text}"
    );
}

#[test]
fn refuses_the_generic_readonly_macaroon() {
    let readonly: Vec<_> = ["info", "offchain", "onchain", "invoices"]
        .iter()
        .map(|e| (*e, vec!["read".to_string()]))
        .collect();
    assert!(matches!(
        check(&bake(&readonly, &[])),
        Err(Refusal::TooBroad(_))
    ));
}

/// An entity-level permission, even next to the right uri list, is refused.
#[test]
fn refuses_an_entity_level_permission() {
    let mut ops = uri(ALL);
    ops.push(("offchain", vec!["read".into()]));
    assert_eq!(
        check(&bake(&ops, &[])),
        Err(Refusal::TooBroad(vec!["offchain:read".into()]))
    );
}

/// One call beyond the list (routing income, a spending call, more of the node's wallet) is
/// refused.
#[test]
fn refuses_an_extra_uri() {
    for extra in [
        "/lnrpc.Lightning/ForwardingHistory",
        "/lnrpc.Lightning/SendPaymentSync",
        "/lnrpc.Lightning/AddInvoice",
        "/walletrpc.WalletKit/ListUnspent",
        "/lnrpc.Lightning/NewAddress",
    ] {
        let mut calls: Vec<&str> = ALL.to_vec();
        calls.push(extra);
        assert_eq!(
            check(&bake(&uri(&calls), &[])),
            Err(Refusal::TooBroad(vec![format!("uri:{extra}")])),
            "{extra}"
        );
    }
    // A uri action under another entity name is not a uri permission.
    let wrong = vec![("Uri", vec![GET_INFO.to_string()])];
    assert!(matches!(
        check(&bake(&wrong, &[])),
        Err(Refusal::TooBroad(_))
    ));
}

#[test]
fn refuses_an_oversized_macaroon() {
    assert_eq!(
        check(&vec![2u8; MAX_MACAROON_BYTES + 1]),
        Err(Refusal::TooLarge)
    );
}

/// Every truncation of a valid macaroon is refused without a panic — and so is every
/// single-byte change that makes it unreadable (some changes only alter the nonce or the
/// signature, which we don't read: those stay accepted with the same permissions).
#[test]
fn truncated_or_mutated_input_never_panics_or_widens() {
    let good = bake(
        &uri(ALL),
        &[Caveat::first("time-before 2030-01-01T00:00:00Z")],
    );
    for n in 0..good.len() {
        assert!(check(&good[..n]).is_err(), "prefix of {n} bytes accepted");
    }
    let mut extended = good.clone();
    extended.push(0);
    assert!(check(&extended).is_err(), "a trailing byte is refused");
    for i in 0..good.len() {
        for value in [0x00, 0x01, 0x02, 0x06, 0x7f, 0x80, 0xff] {
            let mut m = good.clone();
            m[i] = value;
            if let Ok(allowed) = check(&m) {
                // Still readable: it can only ever allow calls of the list.
                assert!(allowed.calls().iter().all(|c| CALLS.contains(c)));
            }
        }
    }
}

#[test]
fn refuses_malformed_shapes() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("v1 text", b"AgEDbG5k".to_vec()),
        ("header without identifier", vec![2, 1, 1, b'x', 0]),
        ("unknown field", vec![2, 3, 1, b'x', 0]),
        ("fields out of order", vec![2, 2, 1, 3, 1, 1, b'x', 0]),
        ("10-byte varint overflow", {
            let mut v = vec![2, 2];
            v.extend([0xff; 9]);
            v.push(0x7f);
            v
        }),
        ("varint too long", {
            let mut v = vec![2, 2];
            v.extend([0x80; 11]);
            v
        }),
        ("huge length", vec![2, 2, 0xff, 0xff, 0xff, 0xff, 0x0f]),
    ];
    for (what, bytes) in cases {
        assert!(
            matches!(check(&bytes), Err(Refusal::Malformed(_))),
            "{what}: {:?}",
            check(&bytes)
        );
    }
}

/// Inside the identifier: a wrong wire type, an unknown field, non-UTF-8 text.
#[test]
fn refuses_odd_identifier_content() {
    use crate::testing::fake_lnd::macaroon_from_id;
    let varint_field = vec![3, 0x08, 0x01]; // field 1, wire type 0
    let unknown = vec![3, 0x22, 0x00]; // field 4, length-delimited, empty
    let bad_text = {
        let op = [0x0a, 0x02, 0xff, 0xfe]; // entity = invalid UTF-8
        let mut id = vec![3, 0x1a, op.len() as u8];
        id.extend(op);
        id
    };
    let version_2 = vec![2];
    for id in [varint_field, unknown, bad_text, version_2] {
        assert!(matches!(
            check(&macaroon_from_id(&id)),
            Err(Refusal::Malformed(_))
        ));
    }
}
