# D56 — `/app.js` assembled from parts at compile time; page tests and the live engine in files by area
Status: Accepted · Date: 2026-11-20 · Supersedes —

## Context

A refactor on 2026-11-20. Three files had grown to several thousand lines, so a change to one tab,
one area of page tests or one job of the engine meant opening a very large file. The change is
behaviour-neutral: the browser gets the same `/app.js` (only two comments changed, naming current
files), and there is no schema or dependency change.

## Decision

- **`/app.js` is its parts joined.** The source is `src/web/app/*.js` (14 parts of 109–607
  lines, by tab or job), listed once, in order, in `src/web/app/parts.txt`. `server/assets.rs`
  builds `APP_JS` with `concat!(include_str!(…), …)` at compile time, so the browser gets one
  file and one IIFE: it opens in `head.js` and closes in `wire.js`. A part is not a script on its
  own — it uses the names of the parts before it. A Rust test keeps the `include_str!` list and
  `parts.txt` the same, in the same order, and `APP_JS` equal to the parts joined.
- **Why not ES modules or one `<script>` per part.** Separate classic scripts would make every
  top-level name a global, and the page harness evaluates into a JavaScriptCore global that
  already holds the ObjC bridge as `$` — it would clash with the page's `const $`. Modules would
  change how the page loads and what the CSP and `index.html` see. Joining at compile time
  changes nothing the browser sees.
- **The checks read the parts.** The `api()` static check scans each part and names a finding
  as part and line (`src/web/app/coins.js:178`); the page harness evaluates the parts joined in
  `parts.txt`'s order — the exact served text.
- **The page tests:** `tests/page/page_test.js` is still the one command. It evaluates
  `tests/page/harness.js` (the DOM stand-in, browser globals, fixtures, `boot()`, the check
  helpers) and then `tests/page/sections/NN-<area>.js` in order, as one function body: a
  section uses what earlier sections set (the booted page, a fixture), as the single file did.
- **The live engine:** `chain/live.rs` keeps the types, `Engine` and the views; the `Worker`'s
  methods are four `impl Worker` blocks in `chain/live/`, one file per job — `worker.rs` (run,
  session, follow, the live loop, commands, write gate, sleeps), `catch_up.rs`, `pending.rs`,
  `next_spend_step.rs` (not `next_spend.rs`: `live.rs` already imports `privacy::next_spend`
  under that name). A method another file calls is `pub(super)`.
- **Why.** The three largest files (`app.js` 4,154 lines, `page_test.js` 2,531, `live.rs` 2,069)
  become files of 36–1,030 lines: a change to one tab, one area of page tests or one job of the
  engine opens one file. *(Decided and built 2026-11-20.)*

## Alternatives considered

- **Load ES modules.** Rejected: modules would change how the page loads and what the CSP and
  `index.html` see.
- **Use one classic `<script>` per part.** Rejected: every top-level name would become a global,
  and the page harness's JavaScriptCore global already holds the ObjC bridge as `$`, clashing
  with the page's `const $`.
- **Keep the three large files whole.** Rejected: the three largest files were 4,154, 2,531 and
  2,069 lines; splitting them by tab or job opens one file per change.

## Consequences

The browser receives one file and one IIFE, exactly as before; only two comments changed. A part
is not a script on its own and relies on the parts before it, with a Rust test keeping the
`include_str!` list, `parts.txt` and `APP_JS` in step. The `api()` static check names findings by
part and line, and the page harness evaluates the parts in the served order. `page_test.js`
remains the one command, with sections that use what earlier sections set. The live engine keeps
its types, `Engine` and views in `chain/live.rs`, with four `impl Worker` blocks by job in
`chain/live/`. The three largest files become files of 36–1,030 lines. There is no schema or
dependency change.
