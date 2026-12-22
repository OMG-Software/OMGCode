#!/usr/bin/env python3
"""Check that docs/security/baseline.md is complete and consistent.

It checks the form of the baseline, not the truth of a status:

- each DASA and LOCAL ID below is in exactly one row, with a valid status;
- the counts, the gap list, and the unknown list match the rows;
- every file path and Rust function name given as evidence exists;
- the CASA map names each of the 48 CASA IDs once;
- no accepted exception is past its expiry date.

With --base-parent it reads the baseline of the checked-out commit's first
parent, the base branch of a pull request's merge commit. A status that is no
longer PASS, or that becomes N/A, then fails the check, unless an accepted
exception names the ID. The exception must already be on the base branch, so
that no change approves itself. A new or edited exception is a warning. Every other changed status and every row whose
evidence changed is a warning, because only a reviewer can judge them.

Usage: check-security-baseline.py [--base-parent]
"""

import argparse
import datetime
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = "docs/security/baseline.md"

# From the pinned source, tag v2.2.0. Change these only with the pin.
DASA = """
1.1.1 1.1.2 1.1.3 1.2.1 1.2.2 1.2.3 1.2.4 1.3.1 1.3.2 1.3.3 1.4.1 1.4.2 1.4.3
1.4.4 1.5.1 1.5.2 1.6.1 1.6.2 1.6.3 1.7.1 1.7.2 1.8.1 1.8.2 1.9.1 1.10.1 1.10.2
2.1.1 2.1.2 2.1.3 2.1.4 2.2.1 2.3.1 3.1.1 3.1.2 3.2.1 3.3.1 3.3.2 4.1.1 4.1.2
4.1.3 4.2.1
""".split()
CASA = """
1.1.1 1.1.2 1.1.3 1.2.1 1.3.1 1.3.2 1.3.3 1.3.4 2.1.1 2.2.1 2.2.2 2.2.3 2.3.1
2.3.2 2.3.3 2.3.4 2.4.1 3.1.1 3.1.2 3.1.3 3.1.4 3.1.5 3.1.6 3.2.1 3.2.2 3.3.1
4.1.1 4.1.2 4.1.3 4.1.4 5.1.1 5.1.2 5.1.3 5.1.4 5.1.5 5.1.6 5.1.7 5.1.8 5.1.9
5.1.10 5.2.1 6.1.1 6.2.1 6.3.1 6.4.1 6.5.1 6.6.1 6.7.1
""".split()
# This project's own controls. Removing one needs the owner's decision.
LOCAL = [
    f"{group}-{number}"
    for group, count in (("WEB", 7), ("NET", 4), ("AUTH", 4), ("ACC", 4), ("DATA", 1), ("OPS", 3))
    for number in range(1, count + 1)
]

STATUSES = ("PASS", "FAIL", "UNKNOWN", "N/A")
COLUMNS = ["ID", "Component", "Summary", "Status", "Evidence", "How to verify", "Affected by"]
REQUIRED = [f"DASA-{i}" for i in DASA] + [f"LOCAL-{i}" for i in LOCAL]
# A path is checked when it is written from the repository root. A file in the
# root itself is known by its suffix, so that a symbol is not taken for one.
ROOTED = re.compile(
    r"(?:crates|docs|packaging|\.github)/[\w./-]+|[\w.-]+\.(?:toml|lock|md|properties|yaml)"
)
# Any snake_case name given as evidence must be a Rust function in crates, so a
# test in another language is cited by its file, and a function of a dependency
# is written with parentheses.
FUNCTION = re.compile(r"[a-z0-9]+(?:_[a-z0-9]+)+")


def tables(text):
    """Yield (heading, header cells, list of row cells) for each table."""
    heading, header, rows = "", None, []
    for line in text.splitlines() + [""]:
        if line.startswith("|"):
            cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
            if header is None:
                header = cells
            elif not all(re.fullmatch(r":?-+:?", cell) for cell in cells):
                rows.append(cells)
            continue
        if header is not None:
            yield heading, header, rows
            header, rows = None, []
        if line.startswith("#"):
            heading = line.lstrip("#").strip()


def requirement_rows(text):
    """Return every requirement row, in order, as column dictionaries."""
    return [
        dict(zip(COLUMNS, row))
        for _, header, rows in tables(text)
        if header == COLUMNS
        for row in rows
    ]


def once_each(name, found, expected):
    errors = [f"{name}: {i} is missing" for i in expected if i not in found]
    errors += [f"{name}: {i} appears {found.count(i)} times" for i in expected if found.count(i) > 1]
    errors += [f"{name}: {i} is not a known ID" for i in dict.fromkeys(found) if i not in expected]
    return errors


def check(text, today, path_exists, test_names):
    """Return the errors in the baseline text."""
    errors = []
    all_tables = list(tables(text))
    for heading, header, rows in all_tables:
        for row in rows:
            if len(row) != len(header):
                errors.append(f"{heading}: row {row[0]} has {len(row)} cells, expected {len(header)}")

    rows = requirement_rows(text)
    errors += once_each("requirements", [row["ID"] for row in rows], REQUIRED)
    for row in rows:
        ident = row["ID"]
        if row.get("Status") not in STATUSES:
            errors.append(f"{ident}: invalid status {row.get('Status')!r}")
        errors += [f"{ident}: {column} is empty" for column in COLUMNS if not row.get(column)]
        for span in re.findall(r"`([^`]+)`", " ".join(row.values())):
            if ROOTED.fullmatch(span) and not path_exists(span):
                errors.append(f"{ident}: {span} does not exist")
        for span in re.findall(r"`([^`]+)`", row.get("Evidence", "")):
            if FUNCTION.fullmatch(span) and span not in test_names:
                errors.append(f"{ident}: no function is named {span}")

    def first_column(title, index=0):
        return [
            row[index]
            for heading, _, table in all_tables
            if heading == title
            for row in table
            if len(row) > index
        ]

    def with_status(status):
        return [row["ID"] for row in rows if row.get("Status") == status]

    errors += once_each("Gaps", first_column("Gaps", 1), with_status("FAIL"))
    errors += once_each("Unknowns", first_column("Unknowns"), with_status("UNKNOWN"))
    errors += once_each("CASA map", first_column("CASA map"), [f"CASA-{i}" for i in CASA])

    counts = [[row[0], *row[1:]] for h, _, table in all_tables if h == "Counts" for row in table]
    expected = []
    for standard in ("DASA", "LOCAL"):
        statuses = [row.get("Status") for row in rows if row["ID"].startswith(standard)]
        expected.append([standard, *(str(statuses.count(s)) for s in STATUSES), str(len(statuses))])
    if counts != expected:
        errors.append(f"Counts: the table says {counts}, the rows give {expected}")

    for heading, header, table in all_tables:
        if heading != "Accepted exceptions":
            continue
        for row in table:
            exception = dict(zip(header, row))
            name, expires = exception.get("Exception"), exception.get("Expires", "")
            if exception.get("ID") not in REQUIRED:
                errors.append(f"{name}: names no known ID")
            errors += [f"{name}: {c} is empty" for c in ("Reason", "Owner") if not exception.get(c)]
            try:
                if datetime.date.fromisoformat(expires) <= today:
                    errors.append(f"{name}: expired on {expires}; the owner must review it")
            except ValueError:
                errors.append(f"{name}: invalid expiry date {expires!r}")
    return errors


def exceptions(text):
    """Return the accepted exceptions as {name: row dictionary}."""
    return {
        row[0]: dict(zip(header, row))
        for heading, header, table in tables(text)
        if heading == "Accepted exceptions"
        for row in table
    }


def compare(base, text):
    """Return (errors, warnings) for each status or evidence that changed."""
    before = {row["ID"]: row for row in requirement_rows(base)}
    approved, current = exceptions(base), exceptions(text)
    # Only an exception that this change neither adds nor edits counts.
    excepted = {row.get("ID"): name for name, row in current.items() if approved.get(name) == row}
    errors = []
    warnings = [
        f"{name}: new or edited exception; the owner must approve it"
        for name, row in current.items()
        if approved.get(name) != row
    ]
    # A row that relied on it does not go back to its old status by itself.
    warnings += [
        f"{name}: exception removed; check the status of {row.get('ID')}"
        for name, row in approved.items()
        if name not in current
    ]
    for row in requirement_rows(text):
        old = before.get(row["ID"])
        if old is None:
            continue
        if old["Status"] != row["Status"]:
            change = f"{row['ID']}: {old['Status']} -> {row['Status']}"
            # N/A takes a requirement out of scope, which can hide a known gap.
            if old["Status"] != "PASS" and row["Status"] != "N/A":
                warnings.append(f"{change}: status changed")
            elif row["ID"] in excepted:
                # Its bounds are prose, so the script cannot compare them.
                name = excepted[row["ID"]]
                warnings.append(f"{change}: weaker; the reviewer must check that {name} covers it")
            else:
                errors.append(f"{change}: weaker, with no exception on the base branch")
        elif old["Evidence"] != row["Evidence"]:
            warnings.append(f"{row['ID']}: evidence changed; status stays {row['Status']}")
    return errors, warnings


def path_exists(path):
    """Whether evidence names something inside the repository."""
    # A module is written without its suffix when both forms belong to it.
    found = ((ROOT / name).resolve() for name in (path, f"{path}.rs"))
    return any(item.is_relative_to(ROOT) and item.exists() for item in found)


def main():
    parser = argparse.ArgumentParser(description="Check the security baseline")
    parser.add_argument("--base-parent", action="store_true")
    args = parser.parse_args()

    text = (ROOT / BASELINE).read_text(encoding="utf-8")
    listing = subprocess.run(
        ["git", "grep", "-hoE", r"\bfn [a-z0-9_]+", "--", "crates"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    names = {line.removeprefix("fn ") for line in listing.splitlines()}

    errors, warnings = check(text, datetime.date.today(), path_exists, names), []
    if args.base_parent:
        base = subprocess.run(
            ["git", "show", f"HEAD^1:{BASELINE}"],
            cwd=ROOT,
            capture_output=True,
            encoding="utf-8",
            check=False,
        )
        # Only the change that adds the baseline has no earlier copy.
        if base.returncode == 0:
            weaker, changed = compare(base.stdout, text)
            errors += weaker
            warnings += changed
        else:
            warnings.append("the base branch has no baseline to compare with")
    for warning in warnings:
        print(f"::warning file={BASELINE}::{warning}")
    for error in errors:
        print(f"::error file={BASELINE}::{error}")
    if errors:
        print(f"Security baseline check failed: {len(errors)} errors")
        return 1
    print(f"Security baseline check passed: {len(DASA)} DASA and {len(LOCAL)} LOCAL rows")
    return 0


if __name__ == "__main__":
    sys.exit(main())
