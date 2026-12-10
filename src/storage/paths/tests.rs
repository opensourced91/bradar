use super::*;

/// A fresh, empty scratch directory under the system temp dir (never the real data dir).
/// Removed recursively when the guard drops — even if the test fails.
fn scratch(tag: &str) -> crate::util::TempPath {
    crate::util::TempPath::dir(&format!("paths_{tag}"))
}

#[test]
fn data_dir_is_app_folder_under_the_injected_base() {
    let base = Path::new("/base/Library/Application Support");
    assert_eq!(
        data_dir_under(base),
        PathBuf::from("/base/Library/Application Support/bradar")
    );
    let paths = Paths::in_dir(data_dir_under(Path::new("/home/u/.local/share")));
    assert_eq!(
        paths.vault,
        PathBuf::from("/home/u/.local/share/bradar/vault.age")
    );
    assert_eq!(
        paths.db,
        PathBuf::from("/home/u/.local/share/bradar/history.db")
    );
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn ensure_private_dir_creates_0700_and_tightens_loose_perms() {
    use std::os::unix::fs::PermissionsExt;
    let base = scratch("perms");
    let dir = base.join("nested").join("bradar");
    assert!(!ensure_private_dir(&dir).unwrap()); // created, nothing to tighten
    assert_eq!(mode(&dir), 0o700);

    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(ensure_private_dir(&dir).unwrap()); // tightened → caller warns
    assert_eq!(mode(&dir), 0o700);
    assert!(!ensure_private_dir(&dir).unwrap()); // already private
}

// D60: the default folder moved from `btc_tracker` to `bradar` once. Every test uses a temp
// base; the real data folder is never touched.
#[test]
fn a_legacy_data_dir_is_moved_to_the_new_name() {
    let base = scratch("move");
    let old = base.join(LEGACY_APP_DIR);
    fs::create_dir(&old).unwrap();
    fs::write(old.join(VAULT_FILE), b"vault").unwrap();
    assert!(matches!(
        move_legacy_dir(&base).unwrap(),
        DirMove::Moved { .. }
    ));
    let new = data_dir_under(&base);
    assert_eq!(fs::read(new.join(VAULT_FILE)).unwrap(), b"vault");
    assert!(!old.exists());
    // Once moved, there is nothing left to do on the next start.
    assert!(matches!(move_legacy_dir(&base).unwrap(), DirMove::None));
}

#[test]
fn both_data_dirs_are_left_untouched() {
    let base = scratch("move_both");
    let old = base.join(LEGACY_APP_DIR);
    let new = data_dir_under(&base);
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::write(old.join(VAULT_FILE), b"old").unwrap();
    fs::write(new.join(VAULT_FILE), b"new").unwrap();
    assert!(matches!(
        move_legacy_dir(&base).unwrap(),
        DirMove::BothExist { .. }
    ));
    assert_eq!(fs::read(old.join(VAULT_FILE)).unwrap(), b"old");
    assert_eq!(fs::read(new.join(VAULT_FILE)).unwrap(), b"new");
}

#[test]
fn a_held_legacy_dir_refuses_the_move_and_changes_nothing() {
    let base = scratch("move_held");
    let old = base.join(LEGACY_APP_DIR);
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join(VAULT_FILE), b"vault").unwrap();
    let held = lock_data_dir(&old).unwrap(); // the old version is still running
    assert!(matches!(
        move_legacy_dir(&base),
        Err(MoveError::Held(ref dir)) if dir == &old
    ));
    assert_eq!(fs::read(old.join(VAULT_FILE)).unwrap(), b"vault");
    assert!(!data_dir_under(&base).exists());
    drop(held);
    // With the old copy gone, the move goes through.
    assert!(matches!(
        move_legacy_dir(&base).unwrap(),
        DirMove::Moved { .. }
    ));
}

#[test]
fn no_legacy_dir_means_nothing_to_move() {
    let base = scratch("move_none");
    assert!(matches!(move_legacy_dir(&base).unwrap(), DirMove::None));
    assert!(!data_dir_under(&base).exists());
}

// D44: a second lock on the same folder is refused while the first guard lives, and works
// again once it drops; two different folders lock independently. (`flock` locks belong to
// the open file, so two opens in ONE process conflict just as two processes would.)
#[test]
fn one_lock_per_data_folder() {
    let a = scratch("lock_a");
    let b = scratch("lock_b");
    let first = lock_data_dir(&a).unwrap();
    assert!(matches!(lock_data_dir(&a), Err(LockError::Held)));
    let other = lock_data_dir(&b).unwrap(); // a different folder: no conflict
    drop(first);
    let again = lock_data_dir(&a).unwrap();
    #[cfg(unix)]
    assert_eq!(mode(&a.join(LOCK_FILE)), 0o600);
    drop((again, other));
}
