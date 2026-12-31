# D65 — Continuous integration on hosted runners
Status: Accepted · Date: 2026-12-05 · Supersedes —

## Context

B-Radar runs on macOS and Linux, and the Definition-of-Done gates live in `tools/gates.sh`. The
page harness in those gates needs macOS JavaScriptCore (`osascript`), so the same command cannot
run on a Linux machine. A push and a pull request should show whether the gates pass before a
maintainer reads the change, and a pull request from a fork must run without write access to the
repository or access to the maintainer's machine.

## Decision

- **Two jobs on GitHub's hosted standard runners.**
  - `gates` on `macos-latest` runs `tools/gates.sh` without `--shots`: fmt, clippy, tests, the page
    harness, the test count and rustdoc.
  - `linux` on `ubuntu-latest` runs `cargo clippy --all-targets -- -D warnings` and `cargo test`.
    It covers the Linux build and tests without the macOS-only page harness.
- **Triggers:** `push` to `master`, `pull_request`, and `workflow_dispatch` only. Never
  `pull_request_target`, which would give a fork's code the target repository's token.
- **Permissions:** top-level `permissions: contents: read`; no secrets. `actions/checkout` runs with
  `persist-credentials: false`, so the job's token is not left in the checkout's git config.
- **Actions:** only `actions/checkout` and `actions/cache`, each pinned to a full commit SHA with
  its version in a comment. Rust comes from the runner's preinstalled `rustup` (stable, with clippy
  and rustfmt added through it); no toolchain action.
- **Cost bounds:**
  - standard runner labels only, never a larger runner (larger runners are billed even on public
    repositories);
  - each job runs only when `github.event.repository.private == false`, so work on a private
    repository spends no minutes;
  - `timeout-minutes` on each job;
  - one `concurrency` group per ref with `cancel-in-progress: true`, so a new push cancels the
    superseded run;
  - `actions/cache` for `~/.cargo/registry`, `~/.cargo/git` and `target/`, keyed on the runner OS
    and the hash of `Cargo.lock`, with `CARGO_INCREMENTAL=0`: a CI build never reuses incremental
    data, which would only enlarge each cache entry.
- **Why hosted runners:** standard hosted runners are free on a public repository. A self-hosted
  runner would execute a stranger's pull request on the maintainer's machine, and
  `pull_request_target` would give fork code write access.

## Alternatives considered

- **A leak scan in CI.** Rejected: a failing run is too late, because by then the push is already
  public. The scan runs before anything leaves the machine.
- **A self-hosted runner.** Rejected: a pull request from a stranger would run on the maintainer's
  machine, with its files and credentials.
- **`pull_request_target` to label or comment on a fork's pull request.** Rejected: it hands the
  target repository's token to fork code. The workflow needs neither.
- **A toolchain action.** Not needed: the runner images carry stable Rust and rustup, which adds
  clippy and rustfmt.
- **A larger runner.** Rejected: billed even on a public repository, for a workload that fits the
  standard runner.

## Consequences

A pull request shows green or red, and a push to `master` is checked, without spending minutes on
a private repository. The first public run is the first Linux test of the Rust suite; a failure
there is fixed before the release. Caches make later runs faster but count against the repository's
cache storage, and a cache key changes whenever `Cargo.lock` changes. CI takes no screenshots, runs
no leak scan, runs no `cargo audit` and does not test the minimum supported Rust version; those
stay manual.

## Amendments

**2026-12-18.** The `gates` job runs on `macos-26-intel` instead of `macos-latest`. The floating
`macos-latest` label pointed at the `macos-26` arm64 image, and jobs targeting arm64 macOS runners
were not acquired by a hosted runner even after multiple attempts, under a capacity constraint. A
pinned arm64 label (`macos-15`) was not acquired either, so the job uses the versioned Intel label
`macos-26-intel`. Both are standard hosted runner labels, free on a public repository, and the
job's steps, cache key and timeout are unchanged.

**2026-12-20.** A second workflow, `.github/workflows/release.yml`, builds the release archives on
the four standard hosted runner labels, including `macos-26`: Apple-chip runners were acquired on
2026-12-20 (D68). `ci.yml` and its jobs are unchanged.

**2026-12-31 — the tests run under a time limit.** Gate 3 of `tools/gates.sh` builds the test
programs first with `cargo test --no-run` (a compile error shows its text, untimed), then runs
`cargo test` under a 900-second (15-minute) limit that covers only the test run, not the build.
On 30 December three `gates` macOS jobs printed nothing after clippy and were cancelled at the
job's 60-minute limit with the unit-test program still running; gate 3 sent its output to a file
shown only at the end, so the hanging test was never named. At the limit the script stops the test
programs and all their children, prints the tests still running first (from Rust's "has been
running for over 60 seconds" lines), then the usual bounded output, and fails the test gate; the
later gates still run. An interrupted gates run stops them too. The limit comes from measured
runs, recorded in the script's header: gate 3 took 2 m 26 s to 9 m 21 s on CI; the six failed
runs that logged a build time show a 2 m 27 s to 4 m 51 s build and a 1 m 23 s to 2 m 41 s test
run; and a heavily loaded local Mac ran the tests in 43 s. 15 minutes is over 5× the slowest
measured test run and leaves room under the job limit for the remaining gates. `GATES_TEST_LIMIT`
overrides the limit in seconds for trying the limit.
