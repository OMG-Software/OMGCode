#!/usr/bin/env python3
"""Fail a pull request only for the advisories it brings in (ADR-0182).

It scans both lockfiles of the checked-out merge commit with OSV-Scanner, then
the same lockfiles of its first parent, the base branch. An advisory that the
base branch already has is a warning, because this pull request did not cause
it. Any other advisory fails the check. Both scans use the checked-out
osv-scanner.toml.

An advisory is known by its lockfile, package, and ID, not by the version, so
an update to a version that is still affected does not count as new.

The daily scan of main and the scan before a release do not use this script.
They fail on every advisory without a reviewed exception.

A scan that ends with an error, or whose result this script cannot read, fails
the check. Needs osv-scanner on PATH.

Usage: check-new-advisories.py
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOCKFILES = ("Cargo.lock", "crates/omgcode-desktop/ui/package-lock.json")


def items(value):
    """Return value if it is a list. Another empty value must not pass for one."""
    if not isinstance(value, list):
        raise TypeError(f"expected a list, not {value!r:.80}")
    return value


def advisories(report):
    """Return {(lockfile, ecosystem, package, advisory ID)} from a JSON report."""
    found = set()
    # A clean scan can write null for its empty list.
    results = report["results"]
    for result in [] if results is None else items(results):
        path = Path(result["source"]["path"]).as_posix()
        lockfile = next((name for name in LOCKFILES if path.endswith(f"/{name}")), None)
        if lockfile is None:
            raise ValueError(f"unexpected lockfile {path!r}")
        for entry in items(result["packages"]):
            package = entry["package"]
            for vulnerability in items(entry.get("vulnerabilities", [])):
                key = (lockfile, package["ecosystem"], package["name"], vulnerability["id"])
                found.add(key)
    return found


def scan(folder):
    """Scan the lockfiles below folder. Return their advisories."""
    # As in dependency-audit.yml: it reads the lockfiles and runs no code.
    done = subprocess.run(
        [
            "osv-scanner",
            "scan",
            "source",
            f"--config={ROOT / 'osv-scanner.toml'}",
            *(f"--lockfile={folder / name}" for name in LOCKFILES),
            "--no-call-analysis=all",
            "--format=json",
        ],
        stdout=subprocess.PIPE,
        check=False,
    )
    # 0: no advisory without an exception. 1: at least one.
    if done.returncode not in (0, 1):
        raise ValueError(f"osv-scanner ended with exit status {done.returncode}")
    found = advisories(json.loads(done.stdout))
    if bool(found) != (done.returncode == 1):
        raise ValueError(
            f"osv-scanner ended with exit status {done.returncode}, "
            f"but its result names {len(found)} advisories"
        )
    return found


def scan_base():
    """Scan the lockfiles of the merge commit's first parent."""
    with tempfile.TemporaryDirectory() as folder:
        for name in LOCKFILES:
            content = subprocess.run(
                ["git", "show", f"HEAD^1:{name}"], cwd=ROOT, stdout=subprocess.PIPE, check=True
            ).stdout
            target = Path(folder, name)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content)
        return scan(Path(folder))


def main():
    try:
        # The base is scanned last, so an advisory published in between is
        # taken for an existing one and not blamed on the pull request.
        found = scan(ROOT)
        existing = found & scan_base() if found else set()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        print(f"::error::The dependency audit could not finish: {error!r}")
        return 1
    for lockfile, _, package, ident in sorted(existing):
        print(f"::warning file={lockfile}::{ident} in {package} is already on the base branch")
    new = sorted(found - existing)
    for lockfile, _, package, ident in new:
        print(f"::error file={lockfile}::{ident} in {package} is new in this pull request")
    print(f"Advisories without an exception: {len(new)} new, {len(existing)} on the base branch")
    return 1 if new else 0


if __name__ == "__main__":
    sys.exit(main())
