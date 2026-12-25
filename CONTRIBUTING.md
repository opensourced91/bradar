# Contributing to B-Radar

The rules every change follows, whether a person or a coding agent writes it. A change is reviewed
against this file.

## 1. What this project is

A **private, watch-only** Bitcoin viewer in Rust. It watches its user's wallets (output
descriptors) and LND or Core Lightning node through the user's own Electrum server, over Tor, and
shows balances, activity, coins and privacy findings in a browser page served on loopback only.

- **North star: trust your own node, leak nothing** (decisions D5, D13, D59). Electrum and your
  LND or Core Lightning node are the user's own infrastructure. The app must stay correct when
  they fail, stall, return unexpected honest data, or the wallet is large. It is not designed to
  survive a node that lies on purpose, so don't add checks that would refuse honest data, or caps
  that lock out a large legitimate wallet (D59).
- **Watch-only:** no private keys, no signing, no PSBT, no broadcasting. Never add any of these.

## 2. Find your way, and read little

The codebase is built so that a change needs a few hundred lines of reading, not the whole
repository (D57).

1. `docs/code-map.md`: one line per file and its key items, and "Where to start for X" for common
   kinds of change.
2. The named items (`file::function`), each item's `///` doc and its module's `//!` header.
3. The decision behind a choice: `docs/adr/README.md` is the index; `D46` is `docs/adr/0046-*`.
4. `docs/architecture.md`, the entry page, then the one part under `docs/architecture/` that
   holds the section you need (the entry page's index names them). `cargo doc --no-deps --open`
   for the API docs.

## 3. Scope and design

- Do one thing per change. **YAGNI** carries as much weight as SOLID: add an abstraction only when
  a second real case or a named reason to change exists, never "just in case".
- **SOLID, the Rust way:** small modules with one reason to change, small traits, composition,
  enums for states, dependencies passed in (`main.rs` is the composition root). Pure logic stays
  pure: `wallet/` and `privacy/` do no I/O, except `privacy/history.rs`, which loads.
- **Confirm a bug first:** reproduce it with a test that fails on current code before fixing it.
- **Ask in the issue first** before any of these: a new dependency; a database schema change; a
  change to the threat model or to what the app trusts; a product or UX choice. When an option
  repeats a request to the node, state its page or payload size, how often its trigger holds on an
  ordinary node, and its volume per day, not only a request count.
- One logical change per commit.

## 4. Test data only

- **Never use real wallet data** in code, tests, docs, commit messages, issues, pull requests,
  screenshots or any external service: no real xpubs, descriptors, addresses, txids, amounts,
  macaroons or onion hosts.
- Use the fakes in `src/testing/` (`FakeElectrum`, `FakeLnd`, `FakeCln`) and public test vectors
  (BIP84 and similar, Bitcoin Core multisig vectors).
- Don't run a development build against your real data directory (`~/Library/Application
  Support/bradar` on macOS, `$XDG_DATA_HOME/bradar` on Linux): a branch's schema migration would
  upgrade your database. Use `--data-dir` with a scratch folder.
- Scratch files go in the repository's git-ignored `tmp/` (`tools/gates.sh` puts test scratch in
  `tmp/test-tmp` unless `TMPDIR` is set).

## 5. Security and robustness: part of "done", never a follow-up

Every change is hardened as it is written, not later:

- Threat-model the change: who can reach it (browser page, local process, node), and what a
  malformed or oversized input does.
- **Bound every input:** no unbounded read, line, allocation, loop or queue. Bounds are named
  constants with a `///` doc giving the value and the reason, listed in
  `docs/architecture/security.md` § Limits and caps. Size them from measured legitimate use; a
  large honest wallet must still work.
- **Cost repeated requests by size × frequency:** state the page or payload size, how often the
  trigger holds on an ordinary node, and the volume per day.
- **No panic on malformed input:** no `unwrap` / `expect` / indexing on data from the network,
  the disk or the browser. Return an error and handle every failure path. Writing through an
  index panics too: `value["key"].take()` on a `serde_json::Value` that isn't an object panics,
  so use `value.get_mut("key")` (reading `value["key"]` is safe: it gives `Null`).
- **Locks:** follow each module's documented lock order (for example DB → live state in
  `chain/live.rs`); never hold a `std::sync::Mutex` across an `.await`; use `util::locked`
  (poison-tolerant). Blocking work goes through `server/blocking.rs` (`run_blocking`, `read_db`).
- **Keep the existing boundaries:**
  - loopback bind only (D14);
  - exact Host/Origin checks, and session cookie plus `X-BT-Key` on every gated route (D44): the
    page calls gated routes only through `head.js::api`;
  - strict CSP, and a self-contained page with no CDN or external request (D14);
  - age/scrypt vault + SQLCipher, and owner-only file permissions;
  - the narrowest LND macaroon (`macaroon.rs::CALLS`, GET only) or Core Lightning rune
    (`rune.rs::METHODS`, fixed read paths over POST);
  - Electrum traffic only to onion hosts through the Tor proxy (D29).
- **Secrets stay secret:** the app never logs passphrases, the database key, macaroons, runes,
  certificates, or vault and export contents, and never writes them to disk unencrypted (a labels
  export is a download the user asks for, encrypted by default). Passphrases, the database key,
  macaroons, runes and certificates are never sent back to the page. See
  [`docs/architecture/security.md`](docs/architecture/security.md) for the enforcing rows
  (Count-only logs, Zeroized secrets — best effort, Key hierarchy, Never sent back, Labels).
- `unsafe` is forbidden (`Cargo.toml` lints). Don't weaken a security check to make a test pass.
- **No known vulnerability ships:** a failing security check, an open `cargo audit` advisory
  without a documented reason (see [`docs/architecture/security.md`](docs/architecture/security.md)
  § Dependencies), or a hole found in review is fixed before the merge, not after.
- Found a vulnerability? Report it privately: see [`SECURITY.md`](SECURITY.md).

## 6. Tests

- A bug fix lands with a **regression test that fails before the fix**.
- End-to-end tests run against the fakes (`FakeElectrum` can mine, reorg, drop connections and
  count requests; `FakeLnd` checks TLS, permissions and paging; `FakeCln` checks the clnrest
  rune, TLS, refusals and forward paging). Prefer extending the test file `docs/code-map.md` names
  over creating a new one.
- Interleaving and race bugs need tests that force the interleaving: barriers or `#[cfg(test)]`
  hooks, never sleeps. Test-only code stays behind `#[cfg(test)]`.
- A move or refactor keeps every test name. Compare `cargo test -- --list` before and after.

## 7. Documentation: part of "done", in the same commit

Undocumented code is not finished. **One home per explanation** (D57): every kind of knowledge has
one place; elsewhere it is a link or a `D#`, never a copy. Before a sentence leaves one place, check
that its home says it; if not, move it there, never delete a fact.

| What changed | Update |
|---|---|
| a module's purpose or an invariant | its `//!` header |
| an item's behaviour, field, limit | its `///` doc |
| a diagram of one module | that module's header (the docs link to it) |
| a cross-module flow, a route, a threat, data at rest, a bound | `docs/architecture.md` (the entry page) or its part under `docs/architecture/` (an overview, no per-item lists) |
| a file or named item added, moved or renamed | `docs/code-map.md`: every name in it must exist |
| something a user can notice | `docs/user-guide.md` (the entry page) or its part under `docs/user-guide/` (and `README.md` if it is in its overview) |
| a design choice and its alternatives | `docs/adr/`: a dated `## Amendments` entry in the ADR that decided it, or a new ADR (the next free number) for a new decision; the rules are in `docs/adr/README.md` |

Rules for the user-facing text (user guide, README, the page):

- **Describe current behaviour only.** Never "now", "no longer", "instead of", "with no buttons",
  or retired features. History belongs in the ADRs.
- **The page never mentions plans**: no epics, phases, D-numbers or "coming later" features,
  including in tooltips, empty states and error messages.
- Check every claim against the code before writing it.

## 8. UI work (`src/web/`)

- Follow the **Bitcoin Design Guide** (<https://bitcoin.design/guide/>):
  - amounts right-aligned, with trailing zeros kept;
  - received money green with "+"; sent "−" and **not red**, because red is for errors;
  - "coins" in user-facing text, "UTXO" in technical text;
  - technical details behind an expansion;
  - the receive screen shows no balance, a large high-contrast QR code (uppercase bech32) and a
    BIP21 `bitcoin:` link;
  - BTC with 8 decimals and sats, switchable both in Settings and in context.
  
  Useful pages: `designing-products/units-and-symbols/`, `daily-spending-wallet/activity/`,
  `daily-spending-wallet/requesting/`, `how-it-works/coin-selection/`.
- **Long lists:** any list that can grow long always shows its most important lines and folds
  the rest behind one click ("Show N more …"). Where order is information (transaction inputs
  and outputs), keep the order and fold hidden runs in place as a gap. Use the shared helper,
  not a per-list copy.
- The server sends data; the words live in the page's JS (for example `activity.js::FINDINGS`).
- **Screenshots** in `docs/images/` come only from `tools/screenshots.sh` (macOS) against the
  fakes. A pull request doesn't include regenerated images; say which pages and states your change
  makes visible, and the maintainer regenerates and checks them.

## 9. Gates and commits

**Gates:** `tools/gates.sh` must be all green: fmt, clippy `-D warnings`, tests, the page harness,
the test count, and `cargo doc` with no warnings. The page harness runs under macOS
JavaScriptCore (`osascript`); on another system that one gate fails locally. Run `cargo audit`
when dependencies change.

**Continuous integration:** a push to `master`, a pull request and a manual run execute two jobs
on GitHub's standard hosted runners: on macOS, `tools/gates.sh` without `--shots` (the full gates,
including the page harness); on Linux, `cargo clippy --all-targets -- -D warnings` then
`cargo test`. CI has read-only repository permission, uses no secrets and caches Cargo's
downloads and build output. CI takes no screenshots. A pull request that changes
`.github/workflows/release.yml` or `tools/third-party-licenses.py` also runs the release workflow's
four build jobs on standard hosted runners (D68).

**Commit message:** `<kind> (<D#>): <what changed, in plain words>`, where the `D#` is the decision
the change belongs to. The kind is exactly one of `fix`, `feat`, `perf`, `docs`, `refactor` and
`tools`; a privacy or page change takes the kind of what it does (a fix, a feature, …). Never real
wallet data.

**Pull request:** say what changed for a user, the details and the choices you made, anything not
done, and the gates' output (one line per gate).
