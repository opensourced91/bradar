# D22 — Fixed per-user data directory (0700), `--data-dir` override, one-time move
Status: Accepted · Date: 2026-11-01 · Revised by D38 · Supersedes —

## Context

`vault.age` and `history.db` used to live in the launch folder: starting the app elsewhere showed
Setup as if it were a first run, and data could scatter across folders.

## Decision

- **One fixed per-user data directory** — macOS `~/Library/Application Support/btc_tracker`, Linux
  `$XDG_DATA_HOME/btc_tracker` or `~/.local/share/btc_tracker` (resolved with the small, widely
  used `dirs` crate rather than hand-rolled per-OS rules) — created and kept **0700**.
- **`--data-dir <path>`** overrides it, with minimal hand-written arg parsing; no `clap` for one
  flag (YAGNI). Paths travel in `AppState`, not global consts.
- **Why.** A single per-user location makes the app find the same vault and history wherever it is
  launched, and keeps both private to the user's account.

## Alternatives considered

- **Hand-rolled per-OS directory rules.** Rejected: the `dirs` crate already resolves the
  platform's per-user directories, so a local copy would be code without a reason.
- **`clap` for one flag.** Rejected (YAGNI): the parser is small and hand-written.
- **Keep the launch folder as the data location.** Rejected: starting the app elsewhere shows
  Setup and data scatters across folders.

## Consequences

The app always finds the same data for the same user, and paths are passed explicitly rather than
read from globals. The directory is private (0700) on creation. The cost is one fixed location per
user and a hand-written parser to maintain. An existing vault/DB in a launch folder is no longer
moved into the fixed directory (D38; see Amendments): it stays where it is.

## Amendments

- **2026-11-01 — `--port <n>`.** The second flag of the same hand-written parser (moved to
  `cli.rs`): `1..=65535`, default 3000, `0` refused (an unguessable random port is no dashboard
  address). Only the port is configurable — the bind IP stays `127.0.0.1` with no flag to change
  it (D14). The Host/Origin allowlists and the startup URL are built from the actual port and
  passed to the guards as middleware state; the Host guard now also requires the bound port
  (missing/other port → 403, fail closed). Port 80 accepts the bare forms browsers send for
  HTTP's default port.
- **2026-11-10 — D38 removed the one-time move.** The move from the launch folder (`rename`, or
  copy + `fsync` + remove across filesystems, never overwriting anything) and its stray/blocked
  warnings are gone. When both places held a vault, neither was touched and a warning named the
  stray copy; that path is no longer run. D38 removed the move as an upgrade path for data no
  longer present, and older data is refused unchanged instead. The fixed 0700 data directory,
  `--data-dir` and `--port` stand.
- **2026-12-20 — `--version`/`-V` and `--open`.** `--version` and `-V` print
  `bradar <version>` (the crate's `CARGO_PKG_VERSION` at compile time) and exit successfully.
  Like `--help`, the parser returns at once and `main` returns before the data directory is
  prepared or touched; an unknown argument before the flag is still refused, an argument after
  it is not read. `--open` opens the dashboard in the browser only after the listener is bound:
  `open` on macOS and `xdg-open` on Linux, started directly (never a shell) with the loopback
  URL as its only argument, in its own process group with stdin, stdout and stderr on
  `/dev/null`, reaped in the background — Ctrl-C stops B-Radar, not the browser. It is off by
  default; if the opener cannot start, the first start keeps serving and prints the address (a
  second start prints the running instance's address and exits non-zero). With
  `--open` and a held lock, a second start reads the running instance's port from the lock
  file (D44), prints `Dashboard: http://127.0.0.1:<port>`, opens that dashboard and exits
  successfully; an empty or malformed port (still starting, or an older version) keeps the
  "already running" error and exit code. Without `--open` a second start is unchanged; the URL
  carries nothing but the loopback address.
