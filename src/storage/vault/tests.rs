use super::*;

/// Made-up passphrase and paths for the fixture written by age 0.12 (never real data).
const AGE_0_12_PASSPHRASE: &str = "made-up fixture passphrase";
const AGE_0_12_VAULT_FIXTURE: &str = "tests/vectors/vault_age_0_12.age";

fn age_0_12_vault_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(AGE_0_12_VAULT_FIXTURE)
}

/// A vault written by age 0.12 still opens after the crate update.
#[test]
fn vault_fixture_written_by_age_0_12_opens() {
    let contents = load(&age_0_12_vault_path(), AGE_0_12_PASSPHRASE).unwrap();
    assert_eq!(contents.db_key, DbKey::test());
    assert_eq!(contents.config.wallets.len(), 1);
    assert_eq!(contents.config.wallets[0].name, "Test");
    assert_eq!(contents.config.tor_proxy, "127.0.0.1:9050");
    let err = load(&age_0_12_vault_path(), "not the fixture passphrase")
        .err()
        .unwrap();
    assert!(err.downcast_ref::<WrongPassphrase>().is_some());
}

/// Writes the fixture with age 0.12.1 and the test work factor. Run once:
/// `cargo test write_vault_age_0_12_fixture -- --ignored`.
#[test]
#[ignore = "writes tests/vectors/vault_age_0_12.age; run once, never regenerate"]
fn write_vault_age_0_12_fixture() {
    let path = age_0_12_vault_path();
    assert!(
        !path.exists(),
        "the fixture exists: it must never be regenerated"
    );
    save(
        &path,
        &VaultContents::new(config(), DbKey::test()),
        AGE_0_12_PASSPHRASE,
    )
    .unwrap();
}

#[test]
fn encrypt_then_decrypt_roundtrips() {
    let ct = encrypt("correct horse battery staple", b"descriptors and onion").unwrap();
    assert_ne!(ct, b"descriptors and onion"); // it's actually encrypted
    let pt = decrypt("correct horse battery staple", &ct).unwrap();
    assert_eq!(pt.as_slice(), b"descriptors and onion");
}

fn observe_directory_sync(directory: &Path) -> std::io::Result<()> {
    DIRECTORY_SYNCS.with(|count| count.set(count.get() + 1));
    assert_eq!(
        std::fs::read(directory.join("vault.age"))?,
        b"new ciphertext",
        "the directory sync must happen after the rename"
    );
    std::fs::File::open(directory)?.sync_all()
}

fn fail_directory_sync(_directory: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("injected directory-sync failure"))
}

#[test]
fn write_atomic_replaces_target_owner_only_and_syncs_directory_once_after_rename() {
    let dir = crate::util::TempPath::dir("vault");
    let path = dir.join("vault.age");
    std::fs::write(&path, b"old").unwrap();
    // Confirm the test platform supports syncing a directory before testing the write sequence.
    std::fs::File::open(&*dir).unwrap().sync_all().unwrap();

    DIRECTORY_SYNCS.with(|count| count.set(0));
    DIRECTORY_SYNC_HOOK.with(|hook| hook.set(Some(observe_directory_sync)));
    write_atomic(&path, b"new ciphertext").unwrap();
    DIRECTORY_SYNC_HOOK.with(|hook| hook.set(None));

    assert_eq!(DIRECTORY_SYNCS.with(|count| count.get()), 1);
    assert_eq!(std::fs::read(&path).unwrap(), b"new ciphertext");
    assert!(!dir.join("vault.age.tmp").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_directory_sync_failure_returns_ok_and_the_new_vault_reads_back() {
    let dir = crate::util::TempPath::dir("vault_sync_failure");
    let path = dir.join("vault.age");
    DIRECTORY_SYNC_HOOK.with(|hook| hook.set(Some(fail_directory_sync)));
    let result = save(
        &path,
        &VaultContents::new(config(), DbKey::test()),
        "pass phrase 1",
    );
    DIRECTORY_SYNC_HOOK.with(|hook| hook.set(None));

    result.unwrap();
    assert_eq!(load(&path, "pass phrase 1").unwrap().db_key, DbKey::test());
}

// The new vault's data reaches the disk before the rename: if that fails, the old vault stays.
#[test]
fn a_file_sync_failure_keeps_the_old_vault() {
    let dir = crate::util::TempPath::dir("vault_file_sync_failure");
    let path = dir.join("vault.age");
    std::fs::write(&path, b"old").unwrap();
    FILE_SYNC_FAILS.with(|fails| fails.set(true));
    let result = write_atomic(&path, b"new ciphertext");
    FILE_SYNC_FAILS.with(|fails| fails.set(false));

    assert!(result.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    assert!(!dir.join("vault.age.tmp").exists());
}

#[test]
fn wrong_passphrase_fails() {
    let ct = encrypt("the-right-one", b"secret").unwrap();
    assert!(decrypt("the-wrong-one", &ct).is_err());
}

fn config() -> Config {
    Config::for_tests(vec![crate::wallet::config::Wallet {
            name: "Test".into(),
            descriptor: "wpkh([73c5da0a/84'/0'/0']xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)".into(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        }])
}

// D38: a bare Config (no `format`, no key) and a vault left mid-way through the old key
// move are both refused as OldFormat — never read as a config.
#[test]
fn old_formats_are_refused() {
    let bare = toml::to_string(&config()).unwrap();
    assert!(!bare.contains("format"));
    assert!(
        parse(&bare)
            .err()
            .unwrap()
            .downcast_ref::<OldFormat>()
            .is_some()
    );
    let mut pending = VaultContents::new(config(), DbKey::test());
    pending.migration_pending = true;
    let text = toml::to_string(&pending).unwrap();
    assert!(
        parse(&text)
            .err()
            .unwrap()
            .downcast_ref::<OldFormat>()
            .is_some()
    );
}

#[test]
fn current_format_roundtrips_with_key_and_flag_off() {
    let text = toml::to_string(&VaultContents::new(config(), DbKey::test())).unwrap();
    assert!(text.contains("format = 2"));
    assert!(text.contains("migration_pending = false")); // the on-disk format is unchanged
    let c = parse(&text).unwrap();
    assert_eq!(c.db_key, DbKey::test());
    assert_eq!(c.config.wallets[0].name, "Test");
}

#[test]
fn unknown_future_format_is_refused() {
    let text = toml::to_string(&VaultContents::new(config(), DbKey::test()))
        .unwrap()
        .replace("format = 2", "format = 3");
    let err = parse(&text).err().unwrap().to_string();
    assert!(err.contains("newer"), "{err}");
}

#[test]
fn save_then_load_and_wrong_passphrase_is_typed() {
    let dir = crate::util::TempPath::dir("vault_rt");
    let path = dir.join("vault.age");
    save(
        &path,
        &VaultContents::new(config(), DbKey::test()),
        "pass phrase 1",
    )
    .unwrap();
    assert_eq!(load(&path, "pass phrase 1").unwrap().db_key, DbKey::test());
    let err = load(&path, "pass phrase 2").err().unwrap();
    assert!(err.downcast_ref::<WrongPassphrase>().is_some());
}

#[test]
fn oversized_vault_files_are_refused_before_decryption() {
    let dir = crate::util::TempPath::dir("vault_oversize");
    let path = dir.join("vault.age");
    std::fs::write(
        &path,
        vec![0; usize::try_from(MAX_VAULT_BYTES + 1).unwrap()],
    )
    .unwrap();
    let err = load(&path, "pass phrase 1").err().unwrap();
    assert!(err.to_string().contains("vault is larger"), "{err}");
    assert!(err.downcast_ref::<WrongPassphrase>().is_none());
}

#[test]
fn decrypted_vault_plaintext_is_capped() {
    let plaintext = vec![b'x'; usize::try_from(MAX_VAULT_BYTES + 1).unwrap()];
    let ciphertext = encrypt("pass phrase 1", &plaintext).unwrap();
    assert!(decrypt("pass phrase 1", &ciphertext).is_err());
}

// D44: the vault is written at the pinned work factor, whatever the machine's speed.
#[test]
fn saves_use_the_pinned_work_factor() {
    let ct = encrypt("pass phrase 1", b"x").unwrap();
    let text = String::from_utf8_lossy(&ct);
    let stanza = text.lines().find(|l| l.starts_with("-> scrypt ")).unwrap();
    assert!(
        stanza.ends_with(&format!(" {VAULT_WORK_FACTOR}")),
        "{stanza}"
    );
}

// D44: a vault asking for more than the ceiling is refused as TooMuchWork — before any
// scrypt work, and never as a wrong passphrase.
#[test]
fn a_vault_above_the_ceiling_is_its_own_error() {
    let dir = crate::util::TempPath::dir("vault_heavy");
    let path = dir.join("vault.age");
    save(
        &path,
        &VaultContents::new(config(), DbKey::test()),
        "pass phrase 1",
    )
    .unwrap();
    let file = std::fs::read(&path).unwrap();
    let text = String::from_utf8_lossy(&file).into_owned();
    let stanza = text.lines().find(|l| l.starts_with("-> scrypt ")).unwrap();
    let heavy = stanza.replace(&format!(" {VAULT_WORK_FACTOR}"), " 30");
    let at = text.find(stanza).unwrap();
    let mut hostile = file.clone();
    hostile.splice(at..at + stanza.len(), heavy.bytes());
    std::fs::write(&path, &hostile).unwrap();
    let started = std::time::Instant::now();
    let err = load(&path, "pass phrase 1").err().unwrap();
    assert_eq!(err.downcast_ref::<TooMuchWork>().unwrap().required, 30);
    assert!(err.downcast_ref::<WrongPassphrase>().is_none());
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

// C-13 (D59): one helper serves the vault and the labels export, each with its own pinned
// factor; age's fresh salt and nonce keep the output randomised.
#[test]
fn the_age_scrypt_helper_randomises_the_output_and_roundtrips() {
    let a = encrypt_with_work_factor("pass phrase", b"labels", 10).unwrap();
    let b = encrypt_with_work_factor("pass phrase", b"labels", 10).unwrap();
    assert_ne!(a, b, "same plaintext, different ciphertext");
    assert_eq!(
        decrypt("pass phrase", &a).unwrap().as_slice(),
        b"labels",
        "the same helper's output decrypts"
    );
}

/// A format-2 vault written by the code before the node kind and rune fields existed: an LND
/// node with onion, port, macaroon and pinned certificate. It opens to the same config and is
/// written back byte-identical — no `kind`, no `rune` (D62 §Seams, D38).
#[test]
fn an_lnd_vault_written_before_node_kinds_round_trips_unchanged() {
    // Built at run time so the test source holds no 64-hex literal.
    let db_key = "42".repeat(32);
    let macaroon = "ab".repeat(32);
    let old = format!(
        r#"format = 2
migration_pending = false
db_key = "{db_key}"

[config]
tor_proxy = "127.0.0.1:9050"
electrum_onion = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion"
electrum_port = 50001
gap_limit = 20
auto_lock_minutes = 15
dust_threshold_sats = 1000
check_next_spends = true

[[config.wallets]]
name = "Test"
descriptor = "wpkh([73c5da0a/84'/0'/0']xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V/<0;1>/*)"

[config.lightning]
onion = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion"
port = 8080
macaroon = "{macaroon}"
cert = "cdcdcdcdcdcdcdcd"
"#
    );
    let dir = crate::util::TempPath::dir("vault_old_lnd");
    let path = dir.join("vault.age");
    let ciphertext = encrypt("made-up fixture passphrase", old.as_bytes()).unwrap();
    std::fs::write(&path, ciphertext).unwrap();
    let contents = load(&path, "made-up fixture passphrase").unwrap();
    let ln = contents.config.lightning.as_ref().unwrap();
    assert_eq!(
        ln.kind,
        crate::lightning::NodeKind::Lnd,
        "an absent kind is LND"
    );
    assert!(ln.rune.is_none());
    assert_eq!(ln.macaroon.as_str(), macaroon);
    assert_eq!(ln.cert.as_deref(), Some("cdcdcdcdcdcdcdcd"));
    assert_eq!(
        toml::to_string(&contents).unwrap(),
        old,
        "re-saved byte-identical"
    );
}
