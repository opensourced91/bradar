# D68 — GitHub builds the release downloads and prepares a draft

Status: Accepted · Date: 2026-12-20 · Supersedes —

## Context

Installing B-Radar from source needs Rust and a C compiler, and a long first build. People need
downloadable files for the four platforms: macOS on Apple and Intel chips, and Linux on x86-64 and
ARM64. People enter their wallet descriptors into the program after downloading it, so anyone must
be able to check where a file came from before running it.

A trial on GitHub's hosted runners built and started all four files: `macos-26` (Apple chip),
`macos-26-intel`, `ubuntu-22.04` and `ubuntu-22.04-arm`. Each native build took about three to
seven minutes. Files were 17 to 21 MB; the Linux files need glibc 2.34 (Ubuntu 22.04, Debian 12 or
newer) and the macOS files need macOS 13 or newer. Building on a maintainer's machine would tie the
downloads to that machine, and a tag-triggered workflow would leave a public tag behind when a
build failed.

## Decision

- **A manual workflow starts a release.** `.github/workflows/release.yml` runs on
  `workflow_dispatch` with a `version` input. A first job refuses the run unless the ref is
  `master`, the input equals the `Cargo.toml` version, and neither the tag `v<version>` nor a
  release for it exists. The input is passed to shell steps through `env`, never interpolated into
  a script. The last job repeats the check with draft releases visible before creating anything.
- **Four native builds on GitHub's standard hosted runners.** One job each on `macos-26`,
  `macos-26-intel`, `ubuntu-22.04` and `ubuntu-22.04-arm` runs `cargo build --release --locked`
  with `MACOSX_DEPLOYMENT_TARGET=13.0`, starts the binary with `--help`, and makes
  `bradar-<version>-<target>.tar.gz`. The archive holds one folder with `bradar`, `LICENSE`,
  `README.md` and `THIRD-PARTY-LICENSES`. There is no build cache.
- **The licence file comes from the crate sources.** `tools/third-party-licenses.py` (standard
  library only) reads `cargo metadata` for the target, collects the licence files in the downloaded
  crates — including the bundled SQLCipher and OpenSSL licence files — and the Rust standard
  library's copyright notice from the installed toolchain, and writes `THIRD-PARTY-LICENSES`. A
  crate with no licence file at its root fails the build, naming the crate; a crate that ships none
  has an explicit pinned source in the script.
- **A last job attests and prepares a draft.** This is the only job with `contents: write`,
  `id-token: write` and `attestations: write`; every other job has `contents: read`. It downloads
  the four archives, repeats the tag and release check with draft releases visible before creating
  anything, writes one `SHA256SUMS`, attests the archives with GitHub's `actions/attest`, and
  creates a **draft** release for the built commit with the archives, `SHA256SUMS` and notes
  containing the checksum command and `gh attestation verify`. Nothing is published and no tag is
  pushed; publishing the draft creates the tag.
- **Pull requests prove the build jobs.** A pull request that changes the workflow or
  `tools/third-party-licenses.py` runs the four build, archive and start jobs, without the first
  check job or the last release job.
- **Untrusted input and least privilege.** The workflow never uses `pull_request_target`, runs only
  when the repository is public, uses standard runner labels and a `timeout-minutes` on every job,
  pins every action (all GitHub's own) to a full commit SHA with its version in a comment, uses
  `persist-credentials: false`, and uses no secret beyond the job's own token.

## Alternatives considered

- **A release tool.** Rejected: a short workflow and one small script cover four native builds, the
  licence file, attestations and a draft release without another dependency or configuration.
- **Builds on a maintainer's machine.** Rejected: the downloads would depend on one machine and
  its toolchain, and GitHub could not attest where a file built there came from.
- **A tag push trigger.** Rejected: a failed build would leave a public tag, and the tag would be
  created before the files were checked and published. A manual run with a draft release keeps the
  tag until a maintainer publishes.
- **Cross-building the Apple-chip file on an Intel runner.** Rejected for now: the trial built and
  started the Apple-chip file on its native runner, and native builds keep each job simple.

## Consequences

A maintainer starts a release with the version typed in, checks the draft, and publishes it; the
four archives and one checksum file become public only then. An attestation proves which
repository, commit and workflow built a file, not that the code is good or safe to run, and
verifying it relies on GitHub. Checksums detect a changed download but do not prove who built it
unless the checksum file is obtained through a trusted path. Signing with an Apple account,
reproducible builds and other package formats are outside this decision.

## Amendments

None.
