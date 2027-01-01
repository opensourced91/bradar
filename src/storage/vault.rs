//! Encrypted vault (D15, D23). The vault's plaintext — the wallet config **and** the history
//! database's key ([`VaultContents`]) — is serialized to TOML and encrypted with the `age` crate
//! using a user passphrase.
//!
//! The passphrase IS the key: we store only age's output (which embeds the scrypt salt and
//! the authentication tag) — never the passphrase or a hash of it. A wrong passphrase fails
//! to decrypt. `age` handles the KDF (scrypt), nonce, and AEAD; we do not hand-roll crypto.
//!
//! **Format.** The vault is a table with an explicit `format = 2` (D23), the DB key, a
//! `migration_pending` flag (always `false`) and the `[config]`. Anything else is refused, never
//! rewritten (D38): a plaintext with no `format` field, or with the flag set, is an
//! [`OldFormat`]; a higher `format` was written by a newer app.

use crate::storage::db_key::DbKey;
use crate::wallet::config::Config;
use age::secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::io::{Read, Write};
use std::path::Path;
use zeroize::Zeroizing;

/// The vault format this version reads and writes.
pub const FORMAT: u32 = 2;

/// The largest vault file or decrypted plaintext accepted: 1 MiB. Fifty 4,096-byte descriptors
/// need about 200 KiB before the small remaining config and age overhead, so this leaves ample
/// room for every valid format-2 vault while preventing an oversized local file from being read
/// or decrypted without a bound.
const MAX_VAULT_BYTES: u64 = 1024 * 1024;

/// scrypt work factor (log2 N) every vault save uses (D44): 2^18 — `age -p`'s own default, about
/// a second and 256 MiB here. Pinned, not calibrated from a timing sample at each save, so a
/// busy or throttled machine (or a debug build) can never write a cheaper-to-guess vault.
/// (Tests use 2^10: the same code path without seconds of scrypt per save in a debug build.)
pub const VAULT_WORK_FACTOR: u8 = if cfg!(test) { 10 } else { 18 };

/// Highest scrypt work factor [`load`] accepts (D44): 2^22, a fixed ceiling — 16× the pinned
/// cost, so every vault an earlier, calibrating version wrote (about a second's worth, well
/// below 2^22) still opens; the next save rewrites it at [`VAULT_WORK_FACTOR`]. Above it the
/// file is refused before any scrypt work is done ([`TooMuchWork`]).
pub const VAULT_MAX_WORK_FACTOR: u8 = 22;

/// What a format-2 vault holds. `Config` itself is unchanged and has no key field, so the
/// key can never leak through anything that serializes a `Config` (e.g. `GET /api/config`).
#[derive(Serialize, Deserialize)]
pub struct VaultContents {
    /// Always [`FORMAT`]; checked on load.
    format: u32,
    /// Always written `false`, and kept so the format stays as it is on disk. `true` marks a
    /// vault left half-way through the move to a vault-held DB key (D23), whose DB may still be
    /// keyed by the passphrase: [`load`] refuses it as an [`OldFormat`] (D38).
    migration_pending: bool,
    /// The history database's random raw key.
    pub db_key: DbKey,
    /// The wallet config. Last, because TOML needs plain values before tables.
    pub config: Config,
}

impl VaultContents {
    /// Format-2 contents.
    pub fn new(config: Config, db_key: DbKey) -> Self {
        VaultContents {
            format: FORMAT,
            migration_pending: false,
            db_key,
            config,
        }
    }
}

/// The vault decrypted, but it is in a format this app no longer opens (D38): a bare config
/// (no DB key — the DB is keyed by the passphrase) or one left half-way through the move to a
/// vault-held key. Its own type so `crate::storage::access` can tell the user what to do; the file is not
/// touched.
#[derive(Debug)]
pub struct OldFormat;

impl fmt::Display for OldFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the vault is in an old format this app no longer opens")
    }
}

impl Error for OldFormat {}

/// The vault did not decrypt: wrong passphrase (or a damaged file). Its own type so callers can
/// tell it from I/O or format errors (`downcast_ref`) and answer 401/403 for it only.
#[derive(Debug)]
pub struct WrongPassphrase;

impl fmt::Display for WrongPassphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("wrong passphrase")
    }
}

impl Error for WrongPassphrase {}

/// The vault asks for more scrypt work than [`VAULT_MAX_WORK_FACTOR`]: refused before any
/// scrypt work is done. Its own type, so the user is never told a correct passphrase is wrong.
#[derive(Debug)]
pub struct TooMuchWork {
    /// The file's work factor (log2 N).
    pub required: u8,
}

impl fmt::Display for TooMuchWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the vault asks for scrypt work 2^{}, above this app's limit of 2^{VAULT_MAX_WORK_FACTOR}",
            self.required
        )
    }
}

impl Error for TooMuchWork {}

// The vault's location is not a constant: it lives in the data directory (D22), passed in as
// `path` (see `crate::storage::paths::Paths`).

/// Does a vault already exist at `path`? (first run → set one up; otherwise → unlock)
pub fn exists(path: &Path) -> bool {
    path.exists()
}

/// Encrypt `contents` under `passphrase` and write them to the vault file at `path` —
/// atomically: a crash or full disk mid-write leaves the previous vault intact, never a truncated
/// one. The TOML plaintext (it contains the DB key) is scrubbed after encryption.
pub fn save(path: &Path, contents: &VaultContents, passphrase: &str) -> Result<(), Box<dyn Error>> {
    let toml = Zeroizing::new(toml::to_string(contents)?);
    let ciphertext = encrypt(passphrase, toml.as_bytes())?;
    write_atomic(path, &ciphertext)
}

/// Test support: write a vault in the old format — a bare `Config`, no `format` field, no key.
#[cfg(test)]
pub(crate) fn save_old_format(path: &Path, config: &Config, passphrase: &str) {
    let toml = toml::to_string(config).unwrap();
    write_atomic(path, &encrypt(passphrase, toml.as_bytes()).unwrap()).unwrap();
}

/// Test support: write a vault left half-way through the old key move (`migration_pending`).
#[cfg(test)]
pub(crate) fn save_mid_migration(path: &Path, config: Config, passphrase: &str) {
    let mut contents = VaultContents::new(config, DbKey::test());
    contents.migration_pending = true;
    save(path, &contents, passphrase).unwrap();
}

/// Delete the vault file at `path`. Used to undo a setup whose history DB then failed to open,
/// so setup is all-or-nothing.
pub fn remove(path: &Path) -> Result<(), Box<dyn Error>> {
    std::fs::remove_file(path)?;
    Ok(())
}

// Test seams: fail a file sync or observe/fail a directory sync on this thread without affecting
// parallel tests.
#[cfg(test)]
type DirectorySyncHook = fn(&Path) -> std::io::Result<()>;
#[cfg(test)]
thread_local! {
    static FILE_SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DIRECTORY_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DIRECTORY_SYNC_HOOK: std::cell::Cell<Option<DirectorySyncHook>> =
        const { std::cell::Cell::new(None) };
}

/// Write `bytes` to `path` via a temp file in the same directory + `rename`, which replaces the
/// target in one step on POSIX. The temp file is created owner-only (0600) from the start, so the
/// ciphertext is never group/world-readable, not even for an instant — the vault's threat surface
/// is offline brute-force, so a backup/sync tool shouldn't be able to copy it. After the rename,
/// the containing directory is synced so its new entry is persisted too. A directory-sync failure
/// is logged but returns `Ok`: the rename has already made the new vault the one on disk. Errors
/// before or at the rename are returned.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // A leftover temp from a crashed save would keep ITS permissions; start fresh.
    let _ = std::fs::remove_file(&tmp);

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        sync_file(&file)?; // data on disk BEFORE the rename makes it visible
        std::fs::rename(&tmp, path)?;
        if let Err(e) = sync_directory(directory) {
            eprintln!("vault saved, but its folder could not be synced: {e}");
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp); // best effort: don't leave a stray temp behind
    }
    Ok(result?)
}

/// Sync the new vault's own data. Tests can make it fail on their thread.
fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    #[cfg(test)]
    if FILE_SYNC_FAILS.with(|fails| fails.get()) {
        return Err(std::io::Error::other("injected file-sync failure"));
    }
    file.sync_all()
}

/// Sync a replaced vault's containing directory. Tests can inject their own per-thread sync.
fn sync_directory(directory: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(hook) = DIRECTORY_SYNC_HOOK.with(|hook| hook.get()) {
        return hook(directory);
    }
    std::fs::File::open(directory)?.sync_all()
}

/// Read the vault at `path` and decrypt it with `passphrase`. A wrong passphrase (anything age
/// can't decrypt) is a [`WrongPassphrase`] error, a vault above the work ceiling a
/// [`TooMuchWork`], a vault in the old format an [`OldFormat`]; I/O and other format problems
/// are other errors. A file above [`MAX_VAULT_BYTES`] is refused from its metadata before its
/// contents are read; a second take bound covers a file growing during the read, and decrypted
/// plaintext has the same ceiling. Only reads the file.
pub fn load(path: &Path, passphrase: &str) -> Result<VaultContents, Box<dyn Error>> {
    let file = std::fs::File::open(path)?;
    let declared = file.metadata()?.len();
    let too_large = || -> Box<dyn Error> {
        format!("vault is larger than the {MAX_VAULT_BYTES}-byte format limit").into()
    };
    if declared > MAX_VAULT_BYTES {
        return Err(too_large());
    }
    let mut ciphertext = Vec::with_capacity(usize::try_from(declared)?);
    file.take(MAX_VAULT_BYTES + 1)
        .read_to_end(&mut ciphertext)?;
    if u64::try_from(ciphertext.len())? > MAX_VAULT_BYTES {
        // The file grew after its metadata was read: the take bound still stopped the read.
        return Err(too_large());
    }
    let plaintext = decrypt(passphrase, &ciphertext).map_err(|e| -> Box<dyn Error> {
        match e {
            age::DecryptError::ExcessiveWork { required, .. } => Box::new(TooMuchWork { required }),
            _ => Box::new(WrongPassphrase),
        }
    })?;
    parse(std::str::from_utf8(&plaintext)?)
}

/// Check the explicit `format` field first: absent → [`OldFormat`] (a bare `Config`), [`FORMAT`]
/// → the contents (refused as [`OldFormat`] too if `migration_pending` is set), anything else →
/// an error (a newer app wrote it; refuse rather than guess and risk rewriting it without fields
/// we don't know).
fn parse(text: &str) -> Result<VaultContents, Box<dyn Error>> {
    /// Reads only `format`; serde skips every other field (the key included).
    #[derive(Deserialize)]
    struct Probe {
        format: Option<u32>,
    }
    match toml::from_str::<Probe>(text)?.format {
        None => Err(Box::new(OldFormat)),
        Some(FORMAT) => {
            let contents: VaultContents = toml::from_str(text)?;
            if contents.migration_pending {
                return Err(Box::new(OldFormat));
            }
            Ok(contents)
        }
        Some(other) => Err(format!(
            "vault format {other} is newer than this app understands (it reads up to {FORMAT}); \
             update the app"
        )
        .into()),
    }
}

/// Encrypt `plaintext` to `passphrase` with age's scrypt recipient at `work_factor` (log2 N).
/// The one age/scrypt helper: the vault and the encrypted labels export (the export's
/// `EXPORT_WORK_FACTOR` in `server/routes/labels.rs`) pin their own factors and call this. age draws a fresh salt and
/// nonce per call, so the same plaintext never gives the same bytes (D44).
pub(crate) fn encrypt_with_work_factor(
    passphrase: &str,
    plaintext: &[u8],
    work_factor: u8,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut recipient = age::scrypt::Recipient::new(SecretString::from(passphrase.to_owned()));
    recipient.set_work_factor(work_factor);
    let encryptor =
        age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))?;
    let mut out = Vec::new();
    let mut writer = encryptor.wrap_output(&mut out)?;
    writer.write_all(plaintext)?;
    writer.finish()?;
    Ok(out)
}

/// Encrypt to `passphrase` at the pinned [`VAULT_WORK_FACTOR`].
fn encrypt(passphrase: &str, plaintext: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    encrypt_with_work_factor(passphrase, plaintext, VAULT_WORK_FACTOR)
}

/// Decrypt into a scrubbed-on-drop buffer: the plaintext holds the DB key. A file asking for
/// more than [`VAULT_MAX_WORK_FACTOR`] is `ExcessiveWork`, before any scrypt work. The plaintext
/// read is capped at [`MAX_VAULT_BYTES`] just like the ciphertext file. (An I/O error while
/// reading is reported as `DecryptionFailed`: the bytes are already in memory, so it can only be
/// a damaged payload.)
fn decrypt(passphrase: &str, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, age::DecryptError> {
    let decryptor = age::Decryptor::new(ciphertext)?;
    let mut identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
    identity.set_max_work_factor(VAULT_MAX_WORK_FACTOR);
    let mut out = Zeroizing::new(Vec::new());
    let reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity))?;
    reader
        .take(MAX_VAULT_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| age::DecryptError::DecryptionFailed)?;
    if u64::try_from(out.len()).map_err(|_| age::DecryptError::DecryptionFailed)? > MAX_VAULT_BYTES
    {
        return Err(age::DecryptError::DecryptionFailed);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
