# D15 — Encrypted vault (passphrase) replaces `config.toml`; config entered in the UI
Status: Accepted · Date: 2026-09 · Revised by D23 · Supersedes D8

## Context

Wallet config (descriptors, `tor_proxy`, `electrum_onion`, `electrum_port`) must persist, but a plaintext file leaves it readable at rest and risks it entering version control.

## Decision

Config is entered in the dashboard and stored **encrypted at rest** as a vault file, replacing plaintext `config.toml`. The choice is a **single vault** (one passphrase, no username — a personal sovereign tool) plus the **`age`** crate (vetted passphrase encryption; do not hand-roll crypto).

Key design: **the passphrase IS the decryption key** — only salt and ciphertext are stored (age handles this), never the password or a hash; a wrong passphrase simply fails to decrypt. The decrypted config lives **only in server memory** for the session (behind `Arc<Mutex<…>>`) and is gone on restart, when the passphrase is entered again.

This complements D14: loopback guards the *network*, the vault guards the *data at rest* (a stolen, backed-up or synced file). The flow is: first run → "create vault" form; later → "unlock" form; then the dashboard. The session uses a cookie token.

## Alternatives considered

- Hand-rolling the cryptography was rejected: the `age` crate is vetted passphrase encryption.

## Consequences

The config is unreadable at rest. It exists only in memory while the server runs, so a restart requires the passphrase again. One passphrase covers the vault and, after D23, the history database key held in it.

D23 revised the vault: it also holds the history database's random key (format 2), and the passphrase never reaches SQLCipher.
