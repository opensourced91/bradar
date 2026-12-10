# D29 — Electrum host: a v3 `.onion` only; Tor proxy: on this machine only
Status: Accepted · Date: 2026-11-01 · Revised by D32, D38 · Supersedes —

## Context

The config accepted any `electrum_onion` and any `tor_proxy`; enforcing `.onion` had been deferred
for a design decision.

## Decision

- **Why only an onion.** The Electrum protocol is plain-text JSON-RPC, and the app trusts it for
  every address, history and balance. To an onion service, Tor encrypts end to end into the server.
  To a clearnet host or an IP, Tor still carries the request — but it leaves the Tor network at an
  **exit node**, run by a stranger, which then sees every address the app asks about (the whole
  wallet) and can **alter** the answers (fake balances, fake histories — the status checks of D27
  verify consistency, not truth). That is the opposite of *leak nothing*.
- **Only v3 onions**: exactly 56 base32 characters (`a`–`z`, `2`–`7`) + `.onion`; v2 (16
  characters) was retired by Tor in 2021. Case-insensitive, stored **lowercase** (one spelling of
  a host). A port inside the host is refused: it has its own field.
- **Why a local proxy.** The app → proxy hop is plain SOCKS5. A proxy on another machine would see
  which onion the app connects to and carry everything over the LAN readable to it. Only
  `127.0.0.1:<port>`, `localhost:<port>`, `[::1]:<port>` (port 1–65535) are accepted.
- **Where.** `Config::validate` (now `&mut self`: it normalizes) runs at setup and config save →
  **400** with a message saying what is accepted: *Electrum host must be a .onion address — fix it
  in Settings → Connection* / *Tor proxy must be on this machine (127.0.0.1) — fix it in Settings →
  Connection*. A stored config that breaks the rule is refused at unlock (**409**, nothing
  changed) (D38); the `Misconfigured` phase is gone. The engine still re-checks
  `Config::connection_problem` before connecting and, if the config breaks the rule, never touches
  the network: a breach is `Failed`, with nothing sent.
- **Why.** The Electrum server sees the whole wallet; only an onion service keeps that view inside
  Tor, and only a proxy on the same machine keeps the app → proxy hop off the LAN.

## Alternatives considered

- **A warning only.** Rejected: the leak happens before anyone reads the warning.
- **An opt-in "allow clearnet" switch.** Rejected (YAGNI): the north star says *your own node*,
  which can always be an onion service.
- **Resolving names to check "is it loopback".** Rejected: DNS outside Tor, and `localhost` is the
  only name needed.

## Consequences

Electrum traffic goes only to a v3 onion through a proxy on the same machine, so an exit node never
sees the wallet or the answers. The cost is that the node must be reachable as an onion service
and the proxy must run locally; a stored config that breaks either rule is refused at unlock until
the user fixes it, rather than connecting in a weaker mode. A port belongs in its own field, and a
host is stored in one lowercase spelling.

## Amendments

- **2026-11-01 — D32.** The messages now say *"… — fix it in Settings → Connection"* (the config
  panel became the Settings tab).
- **2026-11-10 — D38 removed the tolerance for a stored config that breaks the rule.** Unlock
  refuses it (**409**, nothing changed) and the `Misconfigured` phase is gone; validation at setup
  and config save stands, and the engine re-checks before connecting (a breach → `Failed`, nothing
  sent). Previously, a vault saved before the rule unlocked normally and the engine showed
  `Misconfigured`; that path no longer exists.
