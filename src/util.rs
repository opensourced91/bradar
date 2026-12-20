//! Small cross-cutting helpers shared across modules.

use std::sync::{Mutex, MutexGuard};

/// Lock a `Mutex`, recovering the guard even when the lock is *poisoned*.
///
/// `std::sync::Mutex` becomes poisoned the moment a thread panics while holding the guard, and from
/// then on every plain `.lock().unwrap()` panics too — one panic would wedge the whole app forever.
/// Here that's the wrong trade: our critical sections are short and atomic (a single SQLite
/// statement, or a small in-memory state swap), so a mid-op panic can't leave a half-written
/// invariant behind. Recovering the guard (`PoisonError::into_inner`) and carrying on beats
/// wedging. Route every lock site through this so the policy lives in one place.
pub fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is `s` a txid in its canonical text form: exactly 64 **lowercase** hex characters? The one
/// check for every txid that crosses a trust boundary — a URL path or cursor from the browser, a
/// `tx_hash` from the node — before it is used or echoed back.
pub fn is_txid(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A port as decimal text: digits only (no sign, spaces or other bytes), in `1..=65535`. The
/// one rule for `--port` (`cli::parse_port`) and for the port the running instance writes in
/// its lock file (`storage::paths::read_lock_port`, D22, D44).
pub fn parse_port_text(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => None, // 0, or above 65535
        Ok(port) => Some(port),
    }
}

/// Test support: a uniquely named scratch path under the OS temp dir, deleted when the guard is
/// **dropped** — so a test that fails half-way (an `assert!` or `unwrap` panics, unwinding the
/// stack) still cleans up, which a `remove_file` on the test's last line never did.
///
/// Name: `bradar_{tag}_{pid}_{n}` (`n` from a process-wide counter, so parallel tests can
/// share a tag). Drop removes a directory recursively, or a file together with SQLite's sidecars
/// (`-journal`, `-wal`, `-shm`). Declare the guard **before** anything that uses the path:
/// locals drop in reverse order, so it then goes last, after e.g. an open DB connection.
#[cfg(test)]
pub struct TempPath(std::path::PathBuf);

#[cfg(test)]
impl TempPath {
    /// A fresh path, `.db` suffixed, that doesn't exist yet (a leftover of an earlier crashed
    /// run with the same name is removed first).
    pub fn db(tag: &str) -> Self {
        let path = Self::unique(tag, ".db");
        drop(TempPath(path.clone())); // clear any leftover under this name
        TempPath(path)
    }

    /// A freshly created, empty directory.
    pub fn dir(tag: &str) -> Self {
        let path = Self::unique(tag, "");
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create scratch dir");
        TempPath(path)
    }

    fn unique(tag: &str, suffix: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("bradar_{tag}_{}_{n}{suffix}", std::process::id()))
    }
}

#[cfg(test)]
impl std::ops::Deref for TempPath {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl AsRef<std::path::Path> for TempPath {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempPath {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir_all(&self.0);
            return;
        }
        let _ = std::fs::remove_file(&self.0);
        for sidecar in ["-journal", "-wal", "-shm"] {
            let mut name = self.0.as_os_str().to_owned();
            name.push(sidecar);
            let _ = std::fs::remove_file(name);
        }
    }
}

#[cfg(test)]
mod tests;
