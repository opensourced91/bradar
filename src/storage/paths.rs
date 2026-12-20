//! Where the app keeps its files (D22): one fixed, private, per-user data directory.
//!
//! By default that is the OS's per-user data folder plus `bradar` — on macOS
//! `~/Library/Application Support/bradar`, on Linux `$XDG_DATA_HOME/bradar` or
//! `~/.local/share/bradar` — so the app finds its vault no matter which folder it is
//! launched from. `--data-dir <path>` (parsed in [`crate::cli`]) overrides it. The directory is
//! kept owner-only (0700).
//!
//! One-time move (D60): before the default directory is used, a folder under the app's old name
//! (`btc_tracker`) is renamed to `bradar` in the same parent ([`move_legacy_dir`]). `--data-dir`
//! never triggers it. A refused move is fatal — the app never starts on an empty new directory,
//! which would look like a first run.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The app's folder name inside the OS per-user data directory.
const APP_DIR: &str = "bradar";
/// The folder name before D60: moved to [`APP_DIR`] once, then never looked for again.
const LEGACY_APP_DIR: &str = "btc_tracker";
/// The encrypted config vault's file name (D15).
const VAULT_FILE: &str = "vault.age";
/// The encrypted history database's file name (D16). SQLite sidecars are `history.db-*`.
const DB_FILE: &str = "history.db";
/// The single-instance lock file (D44): held locked for the whole life of the process. Emptied
/// when the lock is taken, then holds the bound port for a second `--open` (D22).
const LOCK_FILE: &str = ".lock";
/// Read bound for the port in [`LOCK_FILE`] (D22, D44): a decimal port is 1–5 digits; a sixth
/// byte means the text is longer than any port, so it is refused rather than cut down to a
/// valid-looking prefix. The file is written by this app only.
const MAX_LOCK_PORT_BYTES: u64 = 6;

/// Every file location the app uses, all inside one data directory. Built once at startup and
/// handed to the handlers through `AppState` — no path is a global constant any more.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The data directory itself.
    pub dir: PathBuf,
    /// The encrypted config vault. Its atomic-write temp file sits next to it (`vault.age.tmp`).
    pub vault: PathBuf,
    /// The encrypted history database.
    pub db: PathBuf,
}

impl Paths {
    /// The standard file layout inside `dir`.
    pub fn in_dir(dir: PathBuf) -> Self {
        Paths {
            vault: dir.join(VAULT_FILE),
            db: dir.join(DB_FILE),
            dir,
        }
    }
}

/// The app's data directory inside a given per-user data folder `base`. Pure, so tests can
/// inject any base without ever touching the real one.
pub fn data_dir_under(base: &Path) -> PathBuf {
    base.join(APP_DIR)
}

/// The OS per-user data folder (`dirs` crate), the parent of the default data directory.
pub fn default_base() -> Result<PathBuf, Box<dyn std::error::Error>> {
    dirs::data_dir()
        .ok_or_else(|| "could not find your user data folder; pass --data-dir <path>".into())
}

/// What [`move_legacy_dir`] did with the folder from before D60.
#[derive(Debug)]
pub enum DirMove {
    /// No old folder under the base: nothing to move.
    None,
    /// The old folder was renamed to the new name.
    Moved {
        /// The old folder's path (for the line the caller prints).
        from: PathBuf,
    },
    /// Both folders exist: the new one is used and the old one is left untouched.
    BothExist {
        /// The old folder's path (for the warning the caller prints).
        old: PathBuf,
    },
}

/// Why [`move_legacy_dir`] refused. A refused move is fatal: the caller exits rather than
/// starting on an empty new directory, which would look like a first run.
#[derive(Debug)]
pub enum MoveError {
    /// Another process (almost surely the old version) holds the old folder's lock (D44): it may
    /// be writing there.
    Held(PathBuf),
    /// The old folder could not be locked.
    Lock(io::Error),
    /// The rename failed; the old folder is still in place, untouched.
    Rename {
        /// The folder that could not be renamed.
        from: PathBuf,
        /// The name it was to take.
        to: PathBuf,
        /// What the OS said.
        error: io::Error,
    },
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MoveError::Held(dir) => write!(
                f,
                "an older btc_tracker is still running with {}; stop it, then start again",
                dir.display()
            ),
            MoveError::Lock(e) => write!(f, "could not lock the old data folder: {e}"),
            MoveError::Rename { from, to, error } => write!(
                f,
                "could not move {} to {}: {error}",
                from.display(),
                to.display()
            ),
        }
    }
}

impl std::error::Error for MoveError {}

/// Move the folder from before D60 (`<base>/btc_tracker`) to the new name (`<base>/bradar`),
/// once, under the D38 policy. Pure-ish: it takes `base`, so tests use a temp folder only.
///
/// The old folder's lock is taken for the rename (D44) and released after it; a running old
/// version therefore refuses the move instead of writing into a renamed folder. The rename
/// stays in one parent, so it is atomic. If both folders exist, neither is touched — checked
/// again under the lock, because renaming onto an existing empty folder would replace it.
pub fn move_legacy_dir(base: &Path) -> Result<DirMove, MoveError> {
    let old = base.join(LEGACY_APP_DIR);
    let new = data_dir_under(base);
    if !old.exists() {
        return Ok(DirMove::None);
    }
    if new.exists() {
        return Ok(DirMove::BothExist { old });
    }
    let lock = lock_data_dir(&old).map_err(|e| match e {
        LockError::Held => MoveError::Held(old.clone()),
        LockError::Io(error) => MoveError::Lock(error),
    })?;
    if new.exists() {
        return Ok(DirMove::BothExist { old });
    }
    if let Err(error) = fs::rename(&old, &new) {
        return Err(MoveError::Rename {
            from: old,
            to: new,
            error,
        });
    }
    drop(lock);
    Ok(DirMove::Moved { from: old })
}

/// Make sure `dir` exists and is owner-only (0700 on Unix). A missing directory is created
/// (parents as needed, the directory itself 0700); an existing one with looser permissions is
/// tightened. Returns `true` when it had to tighten, so the caller can warn.
pub fn ensure_private_dir(dir: &Path) -> io::Result<bool> {
    if !dir.exists() {
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700); // owner-only from the start (umask can only narrow it)
        }
        builder.create(dir)?;
        return Ok(false);
    }
    if !dir.is_dir() {
        return Err(io::Error::other(format!(
            "{} exists but is not a directory",
            dir.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Why [`lock_data_dir`] refused.
#[derive(Debug)]
pub enum LockError {
    /// Another process (almost surely another B-Radar) holds the lock on this folder.
    Held,
    /// The lock file could not be created or locked.
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Held => f.write_str("bradar is already running with this data folder"),
            LockError::Io(e) => write!(f, "could not lock the data folder: {e}"),
        }
    }
}

/// One instance per data folder (D44): take an exclusive, non-blocking lock on `<dir>/.lock`
/// (created 0600) and hand back the open file. The lock lives exactly as long as the returned
/// [`fs::File`] — an RAII guard: keep it alive for the whole process, and the OS releases it
/// when the process ends, however it ends (crash and `kill -9` included), so no stale lock
/// survives. Two instances on one folder would each run an engine writing the same
/// `history.db` and overwrite each other's vault saves. The file is emptied as soon as the
/// lock is taken, so a port written by an earlier run never survives; the running instance
/// writes its bound port later with [`write_lock_port`] (D22).
pub fn lock_data_dir(dir: &Path) -> Result<fs::File, LockError> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(dir.join(LOCK_FILE)).map_err(LockError::Io)?;
    match file.try_lock() {
        Ok(()) => {
            file.set_len(0).map_err(LockError::Io)?;
            Ok(file)
        }
        Err(fs::TryLockError::WouldBlock) => Err(LockError::Held),
        Err(fs::TryLockError::Error(e)) => Err(LockError::Io(e)),
    }
}

/// Write the bound `port` into the lock file this process holds (D22, D44), as plain decimal
/// text — the port only (no newline, path, key or token) — so a second start with `--open`
/// can find the running dashboard. Called once, after the listener is bound; until then the
/// file is empty (a start still in progress looks malformed to a second start), and on a new
/// lock [`lock_data_dir`] has already emptied any old value.
pub fn write_lock_port(file: &mut fs::File, port: u16) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(port.to_string().as_bytes())
}

/// Read the port the running instance wrote into `<dir>/.lock` (D44), for a second start
/// with `--open` (D22). At most [`MAX_LOCK_PORT_BYTES`] bytes are read; the text must be
/// decimal digits for a port in `1..=65535` ([`crate::util::parse_port_text`], the `--port`
/// rule). `Ok(None)` when the file is empty or malformed (still starting, or an older version
/// wrote no port); an I/O error (such as a missing file) is returned.
pub fn read_lock_port(dir: &Path) -> io::Result<Option<u16>> {
    let file = fs::File::open(dir.join(LOCK_FILE))?;
    let mut bytes = Vec::with_capacity(MAX_LOCK_PORT_BYTES as usize);
    file.take(MAX_LOCK_PORT_BYTES).read_to_end(&mut bytes)?;
    if bytes.len() as u64 == MAX_LOCK_PORT_BYTES {
        return Ok(None);
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(None);
    };
    Ok(crate::util::parse_port_text(text))
}

#[cfg(test)]
mod tests;
