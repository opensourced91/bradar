#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES for one target's release archive.

Reads the dependency graph for the target from `cargo metadata` (normal and
build dependencies, not dev-dependencies), collects the licence files shipped
in each downloaded crate — requiring a licence file at the crate's root,
including licence files bundled inside a crate's source — adds the Rust
standard library's copyright notice from the installed toolchain, and writes
them to one file. A crate that ships no licence file at its root must have an
explicit source in MISSING_LICENSES; any other crate without licence text fails
the build, naming the crate.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSE_NAME = re.compile(
    r"^(?:licen[cs]e|copying|notice|unlicense)(?:[._-].*)?$",
    re.IGNORECASE,
)
COPYRIGHT_NAME = re.compile(r"^copyright$", re.IGNORECASE)
MAX_LICENSE_BYTES = 1024 * 1024
# The rustc toolchain ships the Rust standard library's notices as one HTML
# file: 1.5 MB with Rust 1.100, and it grows with the toolchain, so it gets its
# own bound.
MAX_RUST_LIBRARY_LICENSE_BYTES = 4 * 1024 * 1024
FETCH_TIMEOUT_SECONDS = 30
SKIP_DIRS = {".git", "target"}
# A source module can be named like a licence file (for example license.rs);
# those are code, not licence texts.
SOURCE_SUFFIXES = {
    ".c", ".cc", ".cpp", ".go", ".h", ".hpp", ".java", ".js", ".m", ".mm",
    ".mjs", ".pl", ".pm", ".py", ".rb", ".rs", ".sh", ".sql", ".swift", ".ts",
}
# license-list-data v3.29.0, pinned by commit so a release's texts never move.
SPDX_LICENSE_LIST = (
    "https://raw.githubusercontent.com/spdx/license-list-data/"
    "31ba1a50e5397e00a304dbadc76531740e89ee48/text"
)

# Crates that ship no licence file in their package. Each entry is
# (name, version) -> [(label, source URL)]. Upstream files are fetched from a
# pinned tag or commit; where the source repository has no licence file, the
# canonical text is fetched from the pinned SPDX license list. A source must be
# HTTPS. hex_lit and io_tee declare their licence in the package and README but
# ship no licence file or copyright notice in the published crate or repository.
MISSING_LICENSES = {
    ("age", "0.13.0"): [
        ("LICENSE-MIT", "https://raw.githubusercontent.com/str4d/rage/v0.13.0/LICENSE-MIT"),
        ("LICENSE-APACHE", "https://raw.githubusercontent.com/str4d/rage/v0.13.0/LICENSE-APACHE"),
    ],
    ("age-core", "0.13.0"): [
        ("LICENSE-MIT", "https://raw.githubusercontent.com/str4d/rage/v0.13.0/LICENSE-MIT"),
        ("LICENSE-APACHE", "https://raw.githubusercontent.com/str4d/rage/v0.13.0/LICENSE-APACHE"),
    ],
    ("base58ck", "0.1.101"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/base58ck-0.1.101/LICENSE"),
    ],
    ("bitcoin", "0.32.101"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin-0.32.101/LICENSE"),
    ],
    ("bitcoin-consensus-encoding", "1.0.0"): [
        (
            "LICENSE",
            "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin-consensus-encoding-1.0.0/LICENSE",
        ),
    ],
    ("bitcoin-internals", "0.5.0"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin-internals-0.5.0/LICENSE"),
    ],
    ("bitcoin-io", "0.1.101"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin-io-0.1.101/LICENSE"),
    ],
    ("bitcoin-units", "0.1.101"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin-units-0.1.101/LICENSE"),
    ],
    ("bitcoin_hashes", "0.14.101"): [
        ("LICENSE", "https://raw.githubusercontent.com/rust-bitcoin/rust-bitcoin/bitcoin_hashes-0.14.101/LICENSE"),
    ],
    ("cookie-factory", "0.3.3"): [
        ("LICENSES/MIT.txt", "https://raw.githubusercontent.com/rust-bakery/cookie-factory/0.3.3/LICENSES/MIT.txt"),
    ],
    ("fluent-langneg", "0.13.1"): [
        (
            "LICENSE-MIT",
            "https://raw.githubusercontent.com/projectfluent/fluent-langneg-rs/fluent-langneg@0.13.1/LICENSE-MIT",
        ),
        (
            "LICENSE-APACHE",
            "https://raw.githubusercontent.com/projectfluent/fluent-langneg-rs/fluent-langneg@0.13.1/LICENSE-APACHE",
        ),
    ],
    ("hex_lit", "0.1.1"): [
        ("MITNFA.txt", f"{SPDX_LICENSE_LIST}/MITNFA.txt"),
    ],
    ("intl_pluralrules", "7.0.2"): [
        (
            "LICENSE-MIT",
            "https://raw.githubusercontent.com/zbraniecki/pluralrules/78480fd929af34e76616666c7c0a5dc8ecb11198/intl_pluralrules/LICENSE-MIT",
        ),
        (
            "LICENSE-APACHE",
            "https://raw.githubusercontent.com/zbraniecki/pluralrules/78480fd929af34e76616666c7c0a5dc8ecb11198/intl_pluralrules/LICENSE-APACHE",
        ),
    ],
    ("io_tee", "0.1.1"): [
        ("MIT.txt", f"{SPDX_LICENSE_LIST}/MIT.txt"),
        ("Apache-2.0.txt", f"{SPDX_LICENSE_LIST}/Apache-2.0.txt"),
    ],
}

# Crates whose entry uses the SPDX template text because the package ships no
# licence file or copyright notice; their package metadata authors, when any,
# are named beside the text.
SPDX_TEMPLATE_CRATES = {("hex_lit", "0.1.1"), ("io_tee", "0.1.1")}


class LicenseError(Exception):
    """A missing or unreadable licence file or source."""


def fail(message: str) -> None:
    raise LicenseError(message)


def read_license(data: bytes, where: str, limit: int = MAX_LICENSE_BYTES) -> str:
    if len(data) > limit:
        fail(f"{where} is larger than {limit} bytes")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"{where} is not UTF-8: {error}")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    if not text.strip():
        fail(f"{where} has no licence text")
    return text.rstrip() + "\n"


def read_local_license(
    path: Path, crate: str, limit: int = MAX_LICENSE_BYTES
) -> str:
    try:
        size = path.stat().st_size
    except OSError as error:
        fail(f"{crate}: cannot read {path}: {error}")
    if size > limit:
        fail(f"{crate}: {path} is larger than {limit} bytes")
    try:
        data = path.read_bytes()
    except OSError as error:
        fail(f"{crate}: cannot read {path}: {error}")
    return read_license(data, f"{crate}: {path}", limit)


def fetch_license(url: str, crate: str) -> str:
    if not url.startswith("https://"):
        fail(f"{crate}: licence source is not HTTPS: {url}")
    request = urllib.request.Request(
        url, headers={"User-Agent": "bradar-third-party-licenses"}
    )
    try:
        with urllib.request.urlopen(request, timeout=FETCH_TIMEOUT_SECONDS) as response:
            data = response.read(MAX_LICENSE_BYTES + 1)
    except Exception as error:  # URLError, HTTPError, timeout, socket errors
        fail(f"{crate}: cannot fetch licence from {url}: {error}")
    if len(data) > MAX_LICENSE_BYTES:
        fail(f"{crate}: licence from {url} is larger than {MAX_LICENSE_BYTES} bytes")
    return read_license(data, f"{crate}: licence from {url}")


def load_metadata(target: str) -> dict:
    command = [
        "cargo",
        "metadata",
        "--format-version",
        "1",
        "--locked",
        "--filter-platform",
        target,
        "--manifest-path",
        str(ROOT / "Cargo.toml"),
    ]
    try:
        result = subprocess.run(command, check=True, capture_output=True, text=True)
    except FileNotFoundError:
        fail("cargo is not on PATH")
    except subprocess.CalledProcessError as error:
        detail = error.stderr.strip()
        fail(f"cargo metadata failed{': ' + detail if detail else ''}")
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as error:
        fail(f"cargo metadata returned invalid JSON: {error}")


def reachable_packages(metadata: dict) -> tuple[dict, list[dict]]:
    packages = {package["id"]: package for package in metadata.get("packages", [])}
    resolve = metadata.get("resolve") or {}
    nodes = {node["id"]: node for node in resolve.get("nodes", [])}
    root_id = resolve.get("root")
    if root_id is None or root_id not in packages:
        fail("cargo metadata has no root package")
    seen: set[str] = set()
    stack = [root_id]
    while stack:
        package_id = stack.pop()
        if package_id in seen:
            continue
        seen.add(package_id)
        node = nodes.get(package_id)
        if node is None:
            fail(f"cargo metadata has no resolve node for {package_id}")
        for dependency in node.get("deps", []):
            kinds = dependency.get("dep_kinds", [])
            if any(kind.get("kind") in (None, "build") for kind in kinds):
                stack.append(dependency["pkg"])
    root = packages[root_id]
    others = [packages[package_id] for package_id in seen if package_id != root_id]
    others.sort(
        key=lambda package: (
            package["name"].lower(),
            package["name"],
            package["version"],
            package["id"],
        )
    )
    return root, others


def run_rustc(args: list[str]) -> str:
    try:
        result = subprocess.run(
            ["rustc", *args], check=True, capture_output=True, text=True
        )
    except FileNotFoundError:
        fail("rustc is not on PATH")
    except subprocess.CalledProcessError as error:
        detail = error.stderr.strip()
        call = " ".join(args)
        fail(f"rustc {call} failed{': ' + detail if detail else ''}")
    output = result.stdout.strip()
    if not output:
        fail(f"rustc {' '.join(args)} returned nothing")
    return output


def rust_library_license() -> tuple[str, str]:
    version = run_rustc(["--version"])
    sysroot = Path(run_rustc(["--print", "sysroot"]))
    path = sysroot / "share" / "doc" / "rust" / "COPYRIGHT-library.html"
    if not path.is_file():
        fail(f"Rust standard library licence file is missing: {path}")
    text = read_local_license(
        path, "Rust standard library", MAX_RUST_LIBRARY_LICENSE_BYTES
    )
    return f"Rust standard library ({version})", text


def find_license_files(crate_dir: Path) -> list[Path]:
    found: list[Path] = []
    for current, dirs, files in os.walk(crate_dir):
        dirs[:] = sorted(name for name in dirs if name not in SKIP_DIRS)
        for name in sorted(files):
            if LICENSE_NAME.match(name) or COPYRIGHT_NAME.match(name):
                path = Path(current) / name
                if path.is_file() and path.suffix.lower() not in SOURCE_SUFFIXES:
                    found.append(path)
    return found


def package_license_entries(package: dict) -> list[tuple[str, str]]:
    crate = f"{package['name']} {package['version']}"
    crate_dir = Path(package["manifest_path"]).parent
    files = find_license_files(crate_dir)
    root_files = [path for path in files if path.parent == crate_dir]
    nested_files = [path for path in files if path.parent != crate_dir]
    entries: list[tuple[str, str]] = []
    if root_files:
        entries.extend(
            (path.relative_to(crate_dir).as_posix(), read_local_license(path, crate))
            for path in root_files
        )
    else:
        key = (package["name"], package["version"])
        sources = MISSING_LICENSES.get(key)
        if not sources:
            fail(
                f"no licence text for crate {crate}: no licence file at {crate_dir} "
                "and no entry in MISSING_LICENSES"
            )
        note = ""
        if key in SPDX_TEMPLATE_CRATES:
            note = (
                "SPDX template text; the package ships no licence file or "
                "copyright notice"
            )
            authors = package.get("authors") or []
            if authors:
                note += "; authors: " + ", ".join(authors)
            note = f" ({note})"
        entries.extend(
            (f"{label} ({url}){note}", fetch_license(url, crate))
            for label, url in sources
        )
    entries.extend(
        (path.relative_to(crate_dir).as_posix(), read_local_license(path, crate))
        for path in nested_files
    )
    return entries


def render(root: dict, packages: list[dict], target: str) -> str:
    stdlib_title, stdlib_text = rust_library_license()
    lines = [
        f"Third-party licenses for B-Radar {root['version']} ({target})",
        "",
        "Generated by tools/third-party-licenses.py from cargo metadata and the",
        "licence files shipped with each downloaded crate, plus the Rust standard",
        "library's copyright notice from the toolchain. B-Radar's own licence is",
        "in LICENSE.",
        "",
        "=" * 80,
        stdlib_title,
        "License: MIT OR Apache-2.0 (with the third-party notices in the text)",
        "Source: the installed Rust toolchain (rustc --print sysroot)",
        "-" * 80,
        "File: share/doc/rust/COPYRIGHT-library.html",
        "",
        stdlib_text.rstrip("\n"),
        "",
    ]
    for package in packages:
        crate = f"{package['name']} {package['version']}"
        entries = package_license_entries(package)
        declared = package.get("license") or "see the files below"
        source = (
            package.get("repository")
            or package.get("homepage")
            or package.get("source")
            or "source not recorded"
        )
        lines.extend(
            [
                "=" * 80,
                crate,
                f"License: {declared}",
                f"Source: {source}",
                "-" * 80,
            ]
        )
        for name, text in entries:
            lines.extend([f"File: {name}", "", text.rstrip("\n"), ""])
    return "\n".join(lines).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Write the THIRD-PARTY-LICENSES file for a release target."
    )
    parser.add_argument("target", help="Rust target triple, for example aarch64-apple-darwin")
    parser.add_argument("output", help="path to write, for example THIRD-PARTY-LICENSES")
    args = parser.parse_args()
    try:
        metadata = load_metadata(args.target)
        root, packages = reachable_packages(metadata)
        text = render(root, packages, args.target)
        output = Path(args.output)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(text, encoding="utf-8")
    except LicenseError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    print(f"wrote {len(packages)} third-party licences to {output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
