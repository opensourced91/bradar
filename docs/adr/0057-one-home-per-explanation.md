# D57 — One home per explanation; `docs/code-map.md` and `tools/gates.sh`
Status: Accepted · Date: 2026-11-20 · Revised by D63 · Supersedes —

## Context

A documentation and tooling change on 2026-11-20. Docs, `//!` comments and one script: no code
line changes. The architecture's Module map had grown to 46 rows (≈ 28 KB) and already drifted
from the code, and finding one file meant reading a long file or a summary that could drift.

## Decision

- **One home per explanation.** Every kind of knowledge has one place; elsewhere it is a link
  or a `D#`, never a copy:

  | Knowledge | Its one home |
  |---|---|
  | What a module does, what must always hold in it (its invariants) | its `//!` header |
  | One item's detail (a field, a limit, a rule) | the item itself and its `///` doc |
  | A diagram of one module (the live engine's states) | that module's header; the docs link to it |
  | Why it is so, and the alternatives | `docs/adr/`; headers and docs cite the `D#` |
  | How the pieces fit: cross-module flows, the threat model, routes and the session model, data at rest, diagrams of the whole | `architecture.md` — an overview, no per-function or per-field lists |
  | Where things are | `docs/code-map.md` |
  | How to use the app | `user-guide.md` |

  **Move, never delete:** before a sentence leaves one place, its home must say it; if not, it
  moves there.
- **`docs/code-map.md`** replaces architecture's Module map (46 rows, ≈ 28 KB, already drifting:
  it listed `Config`'s fields without D53's `check_next_spends`) and its reading order: one line
  per file with its key items, "Where to start for X" (a Settings field, a privacy finding, a
  Lightning endpoint, a schema change, a route, a page section, a live-engine step). It names
  items, not their details, so it drifts only when a file or an item is renamed — and a script
  can check every name.
- **`tools/gates.sh`** runs the Definition-of-Done gates in order — `cargo fmt --check`, clippy
  with `-D warnings`, `cargo test`, the page harness, the test count, `cargo doc` with no warnings; `--shots` adds the
  screenshots — and prints one line per gate, the output only of a gate that fails; non-zero
  exit on any failure. It takes `CARGO_TARGET_DIR` and `TMPDIR` from the caller and binds no
  port.
- **Why.** Reading architecture.md's 3,168 lines (≈ 300 KB) or its Module map to find a file
  is no longer needed: code-map.md is ≈ 14 KB, one architecture section is read by offset,
  and the gates print six summary lines instead of their full output. *(Decided and built
  2026-11-20.)*

## Alternatives considered

- **Keep the long architecture.md with its Module map.** Rejected: 46 rows and ≈ 28 KB already
  drifted from the code, and every reader paid for the whole file to find one path.
- **Delete the moved text instead of moving it.** Rejected: move, never delete — before a
  sentence leaves one place, its new home must say it.
- **Run the gates by hand in a fixed order.** Rejected in favour of one script that prints six
  summary lines and exits non-zero on any failure.

## Consequences

Each kind of knowledge has one home, and everything else links to it or cites a `D#`. The
code-map names files and items rather than describing them, so it drifts only on a rename; a
script can check every name. The gates are one command with six summary lines, `--shots` adds
the screenshots, and a failing gate prints only its own output. The cost is that the code-map
must be updated when a file or an item is renamed. No code line changed.

## Amendments

**2026-11-29 — screenshot tooling.** Both deterministic fake data and tolerant installs were
chosen. The standalone fake LND uses `Ledger::demo_at` with a fixed anchor, while the app's own
pending-first-seen and saved-confirmation clocks and its live catch-up progress stay real.
Determinism alone therefore leaves small residuals; installing on every byte difference alone
rewrites the Lightning images on every run. The install threshold is 8,000 changed pixels (the
comparisons' largest clock-only residual was 6,201), with `SHOTS_FORCE` for intentional smaller
changes and unconditional installation of new sizes. The shots summary names installed images and
kept differences, whose fresh captures stay in `tmp/shots-review/` for review. The screenshot port
trio is fixed at 47610–47612; another `APP_PORT` is refused, choosing a failed run over
port-specific images. No app code or dependency changes.

**2026-12-02 — screenshot queue.** The fixed 47610–47612 trio made two screenshot runs at once
collide: the second stopped at once with `port … is already in use`. A shared lock is used over
per-worktree ports, which would change the Settings images. After its build, each run takes
`<main checkout>/tmp/screenshots.lock` with an atomic `mkdir` and writes its PID and worktree
inside; only the capture phase is queued, so builds still run in parallel. A second run
prints the holder and waits up to 1800 s before stopping with a message naming it. A dead holder
(PID not a running `screenshots.sh`, or no PID file older than the wait limit) is taken over. The
port check still runs with the lock held, so a foreign listener on the trio fails at once. No new
dependency (macOS has no `flock`) and no app code, image or schema change.

**2026-12-11 — screenshots in UTC.** The page shows times in the browser's timezone, which is right
for its user, but the captures were taken on a machine whose offset then showed in the images.
`TZ` is no help: WKWebView follows the system timezone. The decided fix is a `WKUserScript` at
document start that pins the page to UTC, plus a clock check before every shot that fails a run
which is not in UTC (architecture § Screenshots). The alternatives were an app change, which would
change what users see, and accepting the offset in every image. No app code or schema change;
only the images' times change.

**2026-12-12 — the architecture in parts.** `docs/architecture.md` reached 3,451 lines (≈ 300 KB),
too long to read or navigate on GitHub. It is now an entry page — the opening, Overview, Module
map, Where to look next, and an index of the parts, one line each — and eight parts under
`docs/architecture/` hold its sections: `http.md` (routes and the session model), `data.md` (data
at rest), `sync.md` (the live engine, the store pipeline, the gap walk, live updates, the
portfolio, the retired Refresh), `page.md` (the page, the transaction history view, labels),
`privacy.md` (findings, coin privacy, the Privacy tab, the fingerprint, chain analysis,
next-spend change, a coin's history), `lightning.md` (the node, payments, its wallet, channel
transactions, lightning privacy), `security.md` (the security model; limits and caps), and
`testing.md` (testing, measuring). Every moved section keeps its heading text and level, so its
anchor keeps its name in its part; only the part's title, the link back to the entry page, link
targets, and the section separators dropped at part boundaries are different. The entry page stays
because it is the one page a newcomer reads first and the page the other documents link to. The
rejected alternative was one file with a table of contents: the length and the reading cost stay.
The split lands before 0.1.0, so a link to a section names its part from the start.

**2026-12-16 — the user guide in parts.** The split rule of 2026-12-12 applies to
`docs/user-guide.md` too: it reached 1,966 lines (about 150 KB). It is now an entry page — the
opening, the note that it only watches, "Start here" and Contents — and six parts under
`docs/user-guide/`: `getting-started.md` (what you need, install and run, set up your vault,
unlock, how the pieces fit together), `everyday-use.md` (the top bar, Overview, Activity, Coins,
Receive, Labels), `privacy.md` (Privacy; what stays private — and what doesn't), `lightning.md`
(Lightning), `settings.md` (Settings) and `maintenance.md` (staying in sync, locking and
auto-lock, backup and restore, troubleshooting). Every moved section keeps its heading text and
level and its `<a id>` anchors, so its anchor keeps its name in its part; only the part's title,
the link back to the entry page, link and image targets, a directional word that pointed across
a page break, and the section separators dropped at part boundaries are different. `#start-here`
stays on the entry page because README links to it. The rejected alternatives were one long file
(the length and reading cost stay) and rewriting the text (a move keeps every statement where
it was).
