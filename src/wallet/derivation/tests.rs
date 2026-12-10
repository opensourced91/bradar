use super::*;
use std::str::FromStr;

const TEST_XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

#[test]
fn advance_index_stops_at_the_cap_and_on_overflow() {
    assert_eq!(advance_index(0, 1).unwrap(), 1);
    assert_eq!(
        advance_index(MAX_ADDRESS_INDEX - 50, 50).unwrap(),
        MAX_ADDRESS_INDEX
    );
    assert!(advance_index(MAX_ADDRESS_INDEX, 1).is_err());
    assert!(advance_index(u32::MAX, 1).is_err()); // overflow is an error, not a wrap to 0
}

#[test]
fn scripthash_matches_known_vector() {
    let addr = Address::from_str("bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu")
        .unwrap()
        .assume_checked();
    assert_eq!(
        scripthash(&addr),
        "6e4f16236139f15046b38f399a683fb2aa8edf5fd128b3e5db017fb0ac74078a"
    );
}
#[test]
fn descriptor_derives_bip84_vectors() {
    let secp = Secp256k1::new();
    let receive =
        Descriptor::<DescriptorPublicKey>::from_str(&format!("wpkh({TEST_XPUB}/0/*)")).unwrap();
    let change =
        Descriptor::<DescriptorPublicKey>::from_str(&format!("wpkh({TEST_XPUB}/1/*)")).unwrap();
    assert_eq!(
        descriptor_address(&receive, &secp, 0).unwrap().to_string(),
        "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu"
    );
    assert_eq!(
        descriptor_address(&receive, &secp, 1).unwrap().to_string(),
        "bc1qnjg0jd8228aq7egyzacy8cys3knf9xvrerkf9g"
    );
    assert_eq!(
        descriptor_address(&change, &secp, 0).unwrap().to_string(),
        "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el"
    );
}
