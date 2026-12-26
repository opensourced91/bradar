use super::*;
use crate::storage::store::OwnedAddress;
use crate::util::TempPath;
use crate::wallet::config::Wallet;

// BIP84 test vector (public test data): the account-0 xpub.
const XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

fn segwit() -> Wallet {
    Wallet {
        name: "Segwit".into(),
        descriptor: format!("wpkh({XPUB}/<0;1>/*)"),
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    }
}
fn taproot() -> Wallet {
    Wallet {
        name: "Taproot".into(),
        descriptor: format!("tr({XPUB}/<0;1>/*)"),
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    }
}
fn config(wallets: Vec<Wallet>) -> Config {
    Config {
        electrum_port: 1,
        ..Config::for_tests(wallets)
    }
}
/// A scratch DB path, removed when the guard drops — even if the test fails.
fn temp_db(tag: &str) -> TempPath {
    TempPath::db(&format!("ownership_{tag}"))
}
fn open(tag: &str) -> (TempPath, Connection) {
    let path = temp_db(tag);
    let conn = store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    (path, conn)
}
#[test]
fn forgotten_ids_are_removed_or_changed_wallets() {
    let old = config(vec![segwit(), taproot()]);
    // Reorder + rename: nothing forgotten.
    let mut renamed = taproot();
    renamed.name = "Cold".into();
    assert!(
        forgotten_ids(&old, &config(vec![renamed, segwit()]))
            .unwrap()
            .is_empty()
    );
    // Remove one: its id is forgotten.
    assert_eq!(
        forgotten_ids(&old, &config(vec![segwit()])).unwrap(),
        vec![taproot().id().unwrap()]
    );
    // Edit a descriptor: the old id is forgotten (remove + add).
    let edited = Wallet {
        name: "Segwit".into(),
        descriptor: format!("wpkh({XPUB}/0/*)"),
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    };
    assert_eq!(
        forgotten_ids(&old, &config(vec![edited, taproot()])).unwrap(),
        vec![segwit().id().unwrap()]
    );
}

// A confirmed removal whose mark names a wallet the config no longer has is finished by
// reconcile; a wallet no mark names is left alone (the unlock refuses it first).
#[test]
fn reconcile_forgets_only_wallets_the_pending_mark_names() {
    let (_path, mut conn) = open("selfheal"); // `_path`, not `_`: the guard must live to the end
    let gone = taproot().id().unwrap();
    store::record_addresses(
        &mut conn,
        &[OwnedAddress {
            address: "bc1pgone".into(),
            wallet_id: gone.clone(),
            chain: 0,
            index: 0,
        }],
    )
    .unwrap();
    let cfg = config(vec![segwit()]);
    reconcile(&mut conn, &cfg).unwrap();
    assert!(
        store::recorded_wallet_ids(&conn).unwrap().contains(&gone),
        "an unmarked wallet is not purged"
    );
    let mut marked = std::collections::BTreeSet::new();
    marked.insert(gone.clone());
    store::set_pending_forget(&conn, &marked).unwrap();
    reconcile(&mut conn, &cfg).unwrap();
    assert!(!store::recorded_wallet_ids(&conn).unwrap().contains(&gone));
    drop(conn);
}
