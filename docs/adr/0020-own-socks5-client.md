# D20 — Own minimal SOCKS5 client instead of the `socks` crate
Status: Accepted · Date: 2026-10-31 · Supersedes —

## Context

The `socks` crate opens its own `TcpStream` and offers no timeout for the SOCKS5 handshake, so a stuck proxy (or a slow Tor circuit build) could hang a connect forever. No well-maintained *blocking* alternative takes a caller-owned stream.

## Decision

`src/socks5.rs` implements only what the app uses: no-auth negotiation and `CONNECT` with `ATYP = DOMAINNAME` (the hostname goes to Tor; DNS never leaves it). Every reply byte is strictly validated. The code is generic over `Read + Write`, so it is unit-tested against a fake proxy and runs under the provider's `DeadlineStream` (TCP connect ≤ 10 s, whole handshake ≤ 120 s).

## Alternatives considered

- The `socks` crate was rejected: it opens its own stream and has no handshake timeout, so a stuck proxy can hang a connect forever.
- No well-maintained blocking alternative takes a caller-owned stream.

## Consequences

The SOCKS5 exchange is bounded by `DeadlineStream` (TCP connect ≤ 10 s, whole handshake ≤ 120 s), and every reply byte is checked. The app keeps one dependency fewer, at the cost of maintaining a ~100-line framing implementation; it is a framing protocol, not cryptography, so the "don't hand-roll" rule does not apply.
