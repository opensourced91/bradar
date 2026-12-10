use super::*;
use std::sync::Arc;

// A panicking test still cleans up: the guard's Drop runs while the stack unwinds.
#[test]
fn temp_path_is_removed_even_when_the_test_panics() {
    let (file, dir) = (TempPath::db("util_guard"), TempPath::dir("util_guard"));
    let (file_path, dir_path) = (file.to_path_buf(), dir.to_path_buf());
    let journal = std::path::PathBuf::from(format!("{}-journal", file_path.display()));
    let outcome = std::panic::catch_unwind(move || {
        std::fs::write(&*file, b"db").unwrap();
        std::fs::write(&journal, b"j").unwrap();
        std::fs::write(dir.join("inner"), b"x").unwrap();
        panic!("a failing assertion");
    });
    assert!(outcome.is_err());
    assert!(!file_path.exists() && !dir_path.exists());
    assert!(!std::path::PathBuf::from(format!("{}-journal", file_path.display())).exists());
}

#[test]
fn is_txid_accepts_only_64_lowercase_hex() {
    assert!(is_txid(&"0123456789abcdef".repeat(4)));
    for bad in [
        String::new(),
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),                 // uppercase is not the canonical form
        format!("{}g", "a".repeat(63)), // not hex
        format!("{}é", "a".repeat(62)), // 64 bytes, but not ASCII hex
    ] {
        assert!(!is_txid(&bad), "{bad}");
    }
}

#[test]
fn locked_recovers_from_poison() {
    let m = Arc::new(Mutex::new(5));
    let m2 = Arc::clone(&m);
    // Poison the mutex by panicking while holding its guard.
    let _ = std::thread::spawn(move || {
        let _g = m2.lock().unwrap();
        panic!("boom");
    })
    .join();
    // A plain `.lock().unwrap()` would now panic; `locked` recovers and sees the data intact.
    assert_eq!(*locked(&m), 5);
}
