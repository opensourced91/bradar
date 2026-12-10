//! The history database's key (D23): 256 random bits, generated once, kept only inside the
//! encrypted vault. SQLCipher gets it as a **raw key** (`x'…'`), so it skips its own
//! passphrase KDF — the passphrase protects the vault (scrypt), the vault protects this key.
//!
//! Every copy we make of the key — the bytes, the hex text, the SQL that carries it — lives in a
//! `Zeroizing` buffer, so it is overwritten when dropped. Best effort: copies inside SQLCipher,
//! `toml` or `age` are out of our reach.

use rand::TryRng;
use rand::rngs::SysRng;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::error::Error;
use std::fmt::{self, Write};
use zeroize::Zeroizing;

/// Key length in bytes: SQLCipher's raw AES-256 key.
const KEY_BYTES: usize = 32;

/// A 256-bit SQLCipher key. Scrubbed on drop; `Debug` never prints it; serialized (into the
/// vault's TOML only) as 64 lowercase hex characters.
#[derive(Clone, PartialEq)]
pub struct DbKey(Zeroizing<[u8; KEY_BYTES]>);

impl DbKey {
    /// A fresh key from the operating system's CSPRNG (`getrandom` via `rand::rngs::SysRng`).
    /// Fails (rather than falling back to anything weaker) if the OS can't provide randomness.
    pub fn generate() -> Result<Self, Box<dyn Error>> {
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
        SysRng.try_fill_bytes(&mut bytes[..])?;
        Ok(DbKey(bytes))
    }

    /// The key as 64 lowercase hex characters.
    pub fn to_hex(&self) -> Zeroizing<String> {
        let mut hex = Zeroizing::new(String::with_capacity(KEY_BYTES * 2));
        for byte in self.0.iter() {
            // Writing into a String can't fail; capacity is reserved, so no reallocation leaves
            // an unscrubbed copy behind.
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    /// Parse exactly 64 hex characters (either case) back into a key.
    pub fn from_hex(hex: &str) -> Result<Self, Box<dyn Error>> {
        if hex.len() != KEY_BYTES * 2 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("database key must be 64 hex characters".into());
        }
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES]);
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)?;
        }
        Ok(DbKey(bytes))
    }

    /// SQLCipher's raw-key literal `x'<64 hex>'`: a key in this exact form is used as the AES key
    /// directly, with no PBKDF2 — the point of D23. Used for `PRAGMA key`/`ATTACH … KEY`.
    pub fn sqlcipher_literal(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("x'{}'", self.to_hex().as_str()))
    }

    /// A fixed, well-known key for tests (never use outside tests).
    #[cfg(test)]
    pub(crate) fn test() -> Self {
        DbKey(Zeroizing::new([0x42; KEY_BYTES]))
    }
}

impl fmt::Debug for DbKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DbKey(<redacted>)")
    }
}

impl Serialize for DbKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for DbKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Wrap the decoded text at once so our copy is scrubbed too.
        let hex = Zeroizing::new(String::deserialize(deserializer)?);
        DbKey::from_hex(&hex).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests;
