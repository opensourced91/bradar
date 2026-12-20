#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES for one target's release archive.

Reads the dependency graph for the target from `cargo metadata` (normal and
build dependencies, not dev-dependencies), collects the licence files shipped
in each downloaded crate — including licence files bundled inside a crate's
source — and writes them to one file. A crate that ships no licence file must
have an explicit source in MISSING_LICENSES; any other crate without licence
text fails the build, naming the crate.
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
FETCH_TIMEOUT_SECONDS = 30
SKIP_DIRS = {".git", "target"}

# Crates that ship no licence file in their package. Each entry is
# (name, version) -> [(label, source URL)]. Upstream files are fetched from the
# tag for that release; where the source repository has no licence file, the
# canonical text is fetched from the SPDX license list. A source must be HTTPS.
# hex_lit, intl_pluralrules and io_tee declare their licence in the package and
# README but ship no licence file in the published crate or repository.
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
        ("MITNFA (SPDX text)", "https://raw.githubusercontent.com/spdx/license-list-data/main/text/MITNFA.txt"),
    ],
    ("intl_pluralrules", "7.0.2"): [
        ("Apache-2.0 (SPDX text)", "https://raw.githubusercontent.com/spdx/license-list-data/main/text/Apache-2.0.txt"),
        ("MIT (SPDX text)", "https://raw.githubusercontent.com/spdx/license-list-data/main/text/MIT.txt"),
    ],
    ("io_tee", "0.1.1"): [
        ("MIT (SPDX text)", "https://raw.githubusercontent.com/spdx/license-list-data/main/text/MIT.txt"),
        ("Apache-2.0 (SPDX text)", "https://raw.githubusercontent.com/spdx/license-list-data/main/text/Apache-2.0.txt"),
    ],
}


class LicenseError(Exception):
    """A missing or unreadable licence file or source."""


def fail(message: str) -> None:
    raise LicenseError(message)


def read_license(data: bytes, where: str) -> str:
    if len(data) > MAX_LICENSE_BYTES:
        fail(f"{where} is larger than {MAX_LICENSE_BYTES} bytes")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"{where} is not UTF-8: {error}")
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    if not text.strip():
        fail(f"{where} has no licence text")
    return text.rstrip() + "\n"


def read_local_license(path: Path, crate: str) -> str:
    try:
        size = path.stat().st_size
    except OSError as error:
        fail(f"{crate}: cannot read {path}: {error}")
    if size > MAX_LICENSE_BYTES:
        fail(f"{crate}: {path} is larger than {MAX_LICENSE_BYTES} bytes")
    try:
        data = path.read_bytes()
    except OSError as error:
        fail(f"{crate}: cannot read {path}: {error}")
    return read_license(data, f"{crate}: {path}")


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


def find_license_files(crate_dir: Path) -> list[Path]:
    found: list[Path] = []
    for current, dirs, files in os.walk(crate_dir):
        dirs[:] = sorted(name for name in dirs if name not in SKIP_DIRS)
        for name in sorted(files):
            if LICENSE_NAME.match(name) or COPYRIGHT_NAME.match(name):
                path = Path(current) / name
                if path.is_file():
                    found.append(path)
    return found


def package_license_entries(package: dict) -> list[tuple[str, str]]:
    crate = f"{package['name']} {package['version']}"
    crate_dir = Path(package["manifest_path"]).parent
    files = find_license_files(crate_dir)
    if files:
        return [
            (path.relative_to(crate_dir).as_posix(), read_local_license(path, crate))
            for path in files
        ]
    sources = MISSING_LICENSES.get((package["name"], package["version"]))
    if not sources:
        fail(
            f"no licence text for crate {crate}: no licence file in {crate_dir} "
            "and no entry in MISSING_LICENSES"
        )
    return [
        (f"{label} ({url})", fetch_license(url, crate))
        for label, url in sources
    ]


def render(root: dict, packages: list[dict], target: str) -> str:
    lines = [
        f"Third-party licenses for B-Radar {root['version']} ({target})",
        "",
        "Generated by tools/third-party-licenses.py from cargo metadata and the",
        "licence files shipped with each downloaded crate. B-Radar's own licence",
        "is in LICENSE.",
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
