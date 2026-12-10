# D8 — Connection/wallet config is private and external (never committed)
Status: Superseded by D15 · Date: 2026-07-05

## Context

Connection and wallet settings are sensitive: the Fulcrum `.onion` address, the port and real xpubs must not enter version control.

## Decision

Sensitive settings must be configurable and kept out of git. The plan: a git-ignored config file (e.g. `config.toml`) plus a committed `config.example.toml` template with dummy values. The target environment is **Fulcrum**, an Electrum server reached over **Tor SOCKS5 at 127.0.0.1:9050**, on the plaintext Electrum port **50001** (no TLS). A stand-in onion with the same features: `fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion:50001`.

## Alternatives considered

No alternatives were recorded.

## Consequences

Superseded by D15: the config is no longer a file — it is entered in the dashboard and kept encrypted in `vault.age`. The target environment (Fulcrum, Tor at 127.0.0.1:9050, plain port 50001) still describes a typical setup; D29 later required the host to be a v3 onion and the proxy to be on loopback.
