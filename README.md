# B-Radar

B-Radar: a private, watch-only Bitcoin dashboard in Rust. It watches your wallets and your LND
or Core Lightning node through your own Electrum server over Tor, and leaks nothing.

![The Overview tab: total balance, pending transactions, the balance chart, one card per wallet and recent activity](docs/images/overview.png)

## Quick start

You need your own Bitcoin node with an Electrum server (e.g. Fulcrum) reachable as a **v3 Tor
onion service**, Tor running on this machine (the Tor service on `127.0.0.1:9050`, or Tor
Browser on `127.0.0.1:9150` while it is open), **macOS or Linux**, **Rust 1.95+**
([rustup](https://rustup.rs)) and a C toolchain (macOS: `xcode-select --install`;
Debian/Ubuntu: `build-essential perl`) — the build compiles SQLCipher and OpenSSL.

1. **Get the code** (`git clone` this repository) and, in its folder, **run**
   `cargo run --release`. Put the app's own options after Cargo's `--`, e.g.
   `cargo run --release -- --data-dir /path/to/folder --port 3999` (see `--help`).
2. **Open** <http://127.0.0.1:3000> — reachable from this machine only.
3. **Set up** your vault: name your wallets, paste their descriptors, enter your Tor proxy and
   Electrum onion address, and choose a passphrase of at least 12 characters.
4. **Watch it catch up**: the status pill shows the progress, and the page fills in by itself.
5. **Back up** `vault.age` from the data directory (printed at startup) and a labels export
   from *Settings → Data*.

The [user guide](docs/user-guide.md#start-here) walks through each step with screenshots.

## Features

- **Five tabs:** Overview, Activity (filter by wallet, type and label), Coins (age and status),
  Privacy and Lightning; a **Receive** button (QR code, fresh address, no balance on screen) and
  **Settings** (wallets, node, privacy, security, data) in the top bar.
- **Your Lightning node, read-only:** connect your own mainnet LND node over Tor with a macaroon that can
  only read, or your own mainnet Core Lightning node through clnrest with a restricted rune that can
  only read — channels, what you can send and receive, opening and closing channels, your payments
  and invoices (sent, received, to yourself) — and the total balance counts on-chain plus Lightning.
- **Public wildcard descriptors**, mainnet extended keys only (raw public keys are accepted):
  native SegWit `wpkh`, Taproot `tr`, `sh(…)` (nested SegWit and legacy multisig), legacy
  `pkh` and script `wsh(…)`, including multisig (`wsh(sortedmulti/multi)`,
  `sh(wsh(sortedmulti))`, Taproot `multi_a`); multisig derivation checked against Bitcoin Core
  v31.2.0 vectors.
- **Always up to date:** follows your node on its own — pending payments appear at once,
  confirmed transactions are stored, chain reorganizations are corrected, and a status pill
  shows what it's doing.
- **Labels** for transactions, coins and addresses, with inheritance and search; **BIP329**
  export and import, encrypted with your passphrase or plain for Sparrow and other wallets.
- **Privacy notes** per transaction: what a chain observer could learn — address reuse, merged
  coins, identifiable change, dust, coinjoins — with what to do in your signing wallet; and
  **per coin**: which of your coins an observer could link, peel chains, links to coins you
  tagged `#kyc` / `#nokyc` in their labels, and whether its public key is visible on the
  blockchain; a **Privacy tab** shows your coins as the groups an
  observer could link, why each two are linked, which KYC sources can be linked to how much of
  your balance, and what to avoid when you spend; and each coin's **history** traces the
  transactions it came through, the notes each one added and the privacy a coinjoin gained.
  Worked out locally; the only questions it asks — how the payments you made were spent next —
  go to your own server (a setting, on by default).
- **Private by design:** onion-only connection, loopback-only dashboard, strict
  Content-Security-Policy, no third-party requests, *Hide amounts*, encrypted at rest, auto-lock
  after 15 minutes (1–720).
- **It cannot spend.** It holds public keys only.

## Documentation

- **[User guide](docs/user-guide.md)** — setup, every tab with screenshots, labels, settings,
  sync and the status pill, locking, backup and restore, privacy, troubleshooting — in an entry
  page and its parts.
- **[Architecture](docs/architecture.md)** — how the pieces fit, in an entry page and its
  parts: routes, data at rest, the live engine, the security model, labels, testing.
- **[Code map](docs/code-map.md)** — where each thing is in the code, and where to start for a
  change.

## Developing

- **Design notes:** [Decisions (ADRs)](docs/adr/README.md) · API docs: `cargo doc --no-deps --open`.
- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md) — the rules every change follows.
- **Gates:** `tools/gates.sh` runs every check a change must pass — `cargo fmt --check`,
  clippy with `-D warnings`, `cargo test`, the page harness, the test count and `cargo doc` with no warnings — and prints one
  line per gate (`--shots` also rebuilds the screenshots). Exit 0 = all passed.
- **Dependency audit:** `cargo audit` (RustSec) is its own command, run on a dependency change and
  before a release; `tools/gates.sh` does not run it. Justified ignores live in `.cargo/audit.toml`,
  each with its reason.
- **Tests:** `cargo test` runs offline. The live engine and the event stream are tested end to
  end against an in-process fake Electrum node that can mine, reorg and drop connections.
  Multisig derivation is checked against Bitcoin Core vectors in
  `tests/vectors/multisig_core.json` (public test keys).
- **Page logic:** `osascript -l JavaScript tests/page/page_test.js "$PWD"` (macOS
  JavaScriptCore, no browser).
- **Manual run:** `cargo run --example fake_electrum` serves the fake node; drive its chain
  with stdin commands (`pay`, `spend`, `replace`, `block`, `reorg`, `orphan`, `drop`, …). Run
  the app against it **always with a scratch `--data-dir` and another `--port`** — see
  [Architecture → Testing](docs/architecture/testing.md#testing).
- **Screenshots:** `tools/screenshots.sh` rebuilds every image in `docs/images/` from the real
  app against the fake node (macOS: WKWebView via `osascript`, `sips`, `jq`). It uses a fresh
  scratch folder under the repo's git-ignored `tmp/` (never `/tmp` or `$TMPDIR`) and ports
  47610–47613 (fixed: `APP_PORT` accepts only 47610, so the images do not depend on the runner;
  port 3000 is refused), builds into `$CARGO_TARGET_DIR`
  if set (else `tmp/target-shots`), and stops everything and deletes the scratch folder on
  exit. Test keys only. See [Architecture → Screenshots](docs/architecture/testing.md#screenshots).

## License

Copyright © 2026 opensourced91.

B-Radar is free software: you can redistribute it and/or modify it under the terms of the GNU
Affero General Public License as published by the Free Software Foundation, either version 3 of
the License, or (at your option) any later version. It is distributed in the hope that it will be
useful, but WITHOUT ANY WARRANTY; see [`LICENSE`](LICENSE) for the full terms.
