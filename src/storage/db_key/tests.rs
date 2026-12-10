use super::*;

#[test]
fn generated_keys_are_random_and_roundtrip_through_hex() {
    let a = DbKey::generate().unwrap();
    let b = DbKey::generate().unwrap();
    assert_ne!(a, b);
    let hex = a.to_hex();
    assert_eq!(hex.len(), 64);
    assert!(
        hex.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    );
    assert_eq!(DbKey::from_hex(&hex).unwrap(), a);
    assert_eq!(DbKey::from_hex(&hex.to_uppercase()).unwrap(), a);
}

#[test]
fn from_hex_rejects_wrong_length_and_non_hex() {
    assert!(DbKey::from_hex("").is_err());
    assert!(DbKey::from_hex(&"a".repeat(63)).is_err());
    assert!(DbKey::from_hex(&"a".repeat(66)).is_err());
    assert!(DbKey::from_hex(&"g".repeat(64)).is_err());
    assert!(DbKey::from_hex(&format!("+{}", "a".repeat(63))).is_err());
    // Multi-byte characters can't sneak past the length check into a bad slice.
    assert!(DbKey::from_hex(&"é".repeat(32)).is_err());
}

#[test]
fn debug_and_literal_formats() {
    let key = DbKey::test();
    assert_eq!(format!("{key:?}"), "DbKey(<redacted>)");
    assert_eq!(*key.sqlcipher_literal(), format!("x'{}'", "42".repeat(32)));
}
