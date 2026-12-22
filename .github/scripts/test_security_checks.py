#!/usr/bin/env python3
"""Tests for the security baseline scripts and the dependency audit script.

Run: python3 .github/scripts/test_security_checks.py
"""

import datetime
import contextlib
import importlib.util
import io
import json
import struct
import subprocess
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS = Path(__file__).resolve().parent
TODAY = datetime.date(2026, 12, 22)


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


baseline = load("check-security-baseline")
hardening = load("check-binary-hardening")
audit = load("check-new-advisories")
REAL = (SCRIPTS.parents[1] / baseline.BASELINE).read_text(encoding="utf-8")


def fixture():
    """Return a small valid baseline.

    The tests edit this copy, so a later change to the real baseline, such as a
    closed gap or a new expiry date, cannot break them.
    """

    def table(heading, header, rows):
        lines = [header, ["---"] * len(header), *rows]
        return "\n".join([f"## {heading}", "", *(f"| {' | '.join(line)} |" for line in lines), ""])

    status = {"DASA-1.1.1": "FAIL", "DASA-1.6.3": "FAIL", "DASA-1.8.2": "UNKNOWN"}
    evidence = {"DASA-1.1.2": "`clippy.toml`, `a_test_that_shows_it`"}
    rows = [
        [i, "all", "Summary", status.get(i, "PASS"), evidence.get(i, "Seen."), "Read it", "Code"]
        for i in baseline.REQUIRED
    ]
    return "\n".join(
        [
            table("Requirements", baseline.COLUMNS, rows),
            table(
                "Counts",
                ["Standard", *baseline.STATUSES, "Total"],
                [["DASA", "38", "2", "1", "0", "41"], ["LOCAL", "23", "0", "0", "0", "23"]],
            ),
            table(
                "Gaps",
                ["Risk", "ID", "What would close it"],
                [["Low", i, "A fix"] for i in ("DASA-1.1.1", "DASA-1.6.3")],
            ),
            table("Unknowns", ["ID", "Evidence needed"], [["DASA-1.8.2", "A test"]]),
            table(
                "Accepted exceptions",
                ["Exception", "ID", "Reason", "Owner", "Expires"],
                [["E-1", "DASA-1.1.1", "Accepted", "Project owner", "2030-01-31"]],
            ),
            table("CASA map", ["CASA", "Now"], [[f"CASA-{i}", "DASA"] for i in baseline.CASA]),
        ]
    )


TEXT = fixture()


def row(ident):
    return next(line for line in TEXT.splitlines() if line.startswith(f"| {ident} |"))


def edit(text, old, new):
    """Replace text that must be there, so that no test passes on an unchanged copy."""
    if old not in text:
        raise AssertionError(f"{old!r} is not in the text")
    return text.replace(old, new)


class AnyName:
    def __contains__(self, name):
        return True


def errors(text, today=TODAY, path_exists=lambda path: True, names=AnyName()):
    return baseline.check(text, today, path_exists, names)


class BaselineTest(unittest.TestCase):
    def test_the_real_baseline_is_well_formed(self):
        # The script itself checks the dates, against the day it runs.
        self.assertEqual(errors(REAL), [])

    def test_the_fixture_is_well_formed(self):
        self.assertEqual(errors(TEXT), [])

    def test_the_id_lists_have_the_pinned_sizes(self):
        self.assertEqual(len(set(baseline.DASA)), 41)
        self.assertEqual(len(set(baseline.CASA)), 48)

    def test_removing_any_row_fails(self):
        for ident in baseline.REQUIRED:
            with self.subTest(ident):
                found = errors(edit(TEXT, row(ident) + "\n", ""))
                self.assertIn(f"requirements: {ident} is missing", found)

    def test_a_repeated_row_fails(self):
        line = row("DASA-1.1.2") + "\n"
        found = errors(edit(TEXT, line, line * 2))
        self.assertIn("requirements: DASA-1.1.2 appears 2 times", found)

    def test_an_unknown_id_fails(self):
        found = errors(edit(TEXT, "| DASA-1.1.2 |", "| DASA-9.9.9 |"))
        self.assertIn("requirements: DASA-9.9.9 is not a known ID", found)

    def test_an_invalid_status_fails(self):
        line = row("DASA-1.1.2")
        found = errors(edit(TEXT, line, edit(line, "| PASS |", "| Met |")))
        self.assertIn("DASA-1.1.2: invalid status 'Met'", found)

    def test_a_status_that_disagrees_with_the_lists_fails(self):
        line = row("DASA-1.1.2")
        found = errors(edit(TEXT, line, edit(line, "| PASS |", "| FAIL |")))
        self.assertIn("Gaps: DASA-1.1.2 is missing", found)
        self.assertTrue(any(error.startswith("Counts:") for error in found))

    def test_empty_evidence_fails(self):
        line = row("DASA-3.1.2")
        found = errors(edit(TEXT, line, edit(line, "| Seen. |", "| |")))
        self.assertIn("DASA-3.1.2: Evidence is empty", found)

    def test_missing_evidence_fails(self):
        self.assertTrue(errors(TEXT, path_exists=lambda path: False))
        self.assertTrue(errors(TEXT, names=set()))

    def test_a_missing_file_of_any_kind_fails(self):
        for path in (
            ".github/scripts/missing.py",
            ".github/scripts/missing.ps1",
            ".github/workflows/missing.yml",
            "packaging/linux/missing.sh",
        ):
            with self.subTest(path):
                cited = edit(TEXT, "`clippy.toml`", f"`{path}`")
                found = errors(cited, path_exists=baseline.path_exists)
                self.assertEqual(found, [f"DASA-1.1.2: {path} does not exist"])

    def test_a_name_that_is_no_rust_function_fails(self):
        for name in ("tls_policy", "test_tls_policy", "test_a_repeated_row_fails"):
            with self.subTest(name):
                cited = edit(TEXT, "a_test_that_shows_it", name)
                found = errors(cited, names={"a_test_that_shows_it"})
                self.assertEqual(found, [f"DASA-1.1.2: no function is named {name}"])

    def test_a_missing_file_in_the_repository_root_fails(self):
        found = errors(TEXT, path_exists=lambda path: path != "clippy.toml")
        self.assertTrue(any("clippy.toml does not exist" in error for error in found))
        self.assertIsNone(baseline.ROOTED.fullmatch("restrict_to_system_folder"))

    def test_evidence_outside_the_repository_does_not_count(self):
        inside = "docs/security/baseline.md"
        self.assertTrue(baseline.path_exists(inside))
        self.assertTrue(baseline.path_exists("crates/omgcode-core/src/lib"))
        outside = f"docs/../../{baseline.ROOT.name}/../"
        self.assertTrue((baseline.ROOT / outside).exists())
        self.assertFalse(baseline.path_exists(outside))

    def test_an_exception_without_a_date_fails(self):
        found = errors(edit(TEXT, "| 2030-01-31 |", "| not set |"))
        self.assertEqual(found, ["E-1: invalid expiry date 'not set'"])

    def test_an_expired_exception_fails(self):
        dated = edit(TEXT, "| 2030-01-31 |", "| 2026-12-22 |")
        self.assertIn("E-1: expired on 2026-12-22; the owner must review it", errors(dated))
        self.assertEqual(errors(dated, today=datetime.date(2026, 12, 21)), [])

    def test_a_weaker_status_fails_without_an_exception(self):
        line = row("DASA-1.1.2")
        for status in ("FAIL", "UNKNOWN", "N/A"):
            with self.subTest(status):
                weaker = edit(TEXT, line, edit(line, "| PASS |", f"| {status} |"))
                change = f"DASA-1.1.2: PASS -> {status}"
                self.assertEqual(
                    baseline.compare(TEXT, weaker),
                    ([f"{change}: weaker, with no exception on the base branch"], []),
                )
                own = ("| E-1 | DASA-1.1.1 |", "| E-1 | DASA-1.1.2 |")
                self.assertEqual(
                    baseline.compare(edit(TEXT, *own), edit(weaker, *own)),
                    ([], [f"{change}: weaker; the reviewer must check that E-1 covers it"]),
                )

    def test_a_change_cannot_approve_its_own_exception(self):
        line = row("DASA-1.1.2")
        weaker = edit(TEXT, line, edit(line, "| PASS |", "| FAIL |"))
        first = row("E-1")
        added = edit(first, "| E-1 | DASA-1.1.1 |", "| E-2 | DASA-1.1.2 |")
        edited = edit(first, "| DASA-1.1.1 |", "| DASA-1.1.2 |")
        for name, table in (("E-2", f"{first}\n{added}"), ("E-1", edited)):
            with self.subTest(name):
                self.assertEqual(
                    baseline.compare(TEXT, edit(weaker, first, table)),
                    (
                        ["DASA-1.1.2: PASS -> FAIL: weaker, with no exception on the base branch"],
                        [f"{name}: new or edited exception; the owner must approve it"],
                    ),
                )

    def test_removing_an_exception_is_a_warning(self):
        self.assertEqual(
            baseline.compare(TEXT, edit(TEXT, row("E-1") + "\n", "")),
            ([], ["E-1: exception removed; check the status of DASA-1.1.1"]),
        )

    def test_a_known_gap_cannot_become_not_applicable(self):
        for ident, status in (("DASA-1.6.3", "FAIL"), ("DASA-1.8.2", "UNKNOWN")):
            with self.subTest(ident):
                line = row(ident)
                hidden = edit(TEXT, line, edit(line, f"| {status} |", "| N/A |"))
                self.assertEqual(
                    baseline.compare(TEXT, hidden),
                    ([f"{ident}: {status} -> N/A: weaker, with no exception on the base branch"], []),
                )

    def test_other_changes_are_warnings(self):
        self.assertEqual(baseline.compare(TEXT, TEXT), ([], []))
        line = row("DASA-1.6.3")
        better = edit(TEXT, line, edit(line, "| FAIL |", "| PASS |"))
        self.assertEqual(
            baseline.compare(TEXT, better), ([], ["DASA-1.6.3: FAIL -> PASS: status changed"])
        )
        line = row("DASA-3.1.2")
        evidence = edit(TEXT, line, edit(line, "| Seen. |", "| Other. |"))
        failures, notes = baseline.compare(TEXT, evidence)
        self.assertEqual(failures, [])
        self.assertEqual([note.split(":")[0] for note in notes], ["DASA-3.1.2"])


def pe(flags, signature=0):
    data = bytearray(0x200)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x40)
    data[0x40:0x44] = b"PE\0\0"
    struct.pack_into("<H", data, 0x44, 0x8664)
    struct.pack_into("<H", data, 0x58, 0x20B)
    struct.pack_into("<H", data, 0x58 + 70, flags)
    struct.pack_into("<I", data, 0x58 + 148, signature)
    return bytes(data)


def elf(kind=3, stack=6, flags_1=0x08000001, names=b"\0__stack_chk_fail\0__memcpy_chk\0"):
    segments = [(1, 5, 0, 0, 0, 0x400), (2, 6, 0x200, 0x200, 0, 64), (0x6474E551, stack, 0, 0, 0, 0)]
    segments.append((0x6474E552, 4, 0, 0, 0, 0))
    data = bytearray(0x400)
    data[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<H", data, 16, kind)
    struct.pack_into("<Q", data, 32, 64)
    struct.pack_into("<HH", data, 54, 56, len(segments))
    for index, segment in enumerate(segments):
        struct.pack_into("<IIQQQQQQ", data, 64 + index * 56, *segment, 0, 0)
    struct.pack_into("<8Q", data, 0x200, 5, 0x300, 10, len(names), 0x6FFFFFFB, flags_1, 0, 0)
    data[0x300 : 0x300 + len(names)] = names
    return bytes(data)


class HardeningTest(unittest.TestCase):
    def missing(self, results):
        return {name for (_, name), present in results.items() if not present}

    def test_pe_flags(self):
        self.assertEqual(self.missing(hardening.inspect_pe(pe(0x4160, 8))), set())
        self.assertEqual(
            self.missing(hardening.inspect_pe(pe(0))),
            {"ASLR", "DEP", "Control Flow Guard", "high-entropy ASLR", "Authenticode signature"},
        )

    def test_elf_properties(self):
        self.assertEqual(self.missing(hardening.inspect_elf(elf())), set())
        self.assertEqual(self.missing(hardening.inspect_elf(elf(kind=2))), {"PIE"})
        self.assertEqual(self.missing(hardening.inspect_elf(elf(stack=7))), {"NX"})
        self.assertEqual(self.missing(hardening.inspect_elf(elf(flags_1=0x08000000))), {"full RELRO"})
        self.assertEqual(
            self.missing(hardening.inspect_elf(elf(names=b"\0read\0"))),
            {"stack canary", "FORTIFY_SOURCE"},
        )

    def test_rpm_signature(self):
        def rpm(tag):
            data = bytearray(160)
            data[96:99] = b"\x8e\xad\xe8"
            struct.pack_into(">II", data, 104, 1, 0)
            struct.pack_into(">I", data, 112, tag)
            return bytes(data)

        self.assertEqual(self.missing(hardening.inspect_rpm(rpm(268))), set())
        self.assertEqual(self.missing(hardening.inspect_rpm(rpm(1000))), {"package signature"})

    def test_deb_signature(self):
        def deb(*members):
            body = b"".join(n.ljust(48) + s.ljust(10) + b"`\n" for n, s in members)
            return b"!<arch>\n" + body

        plain = (b"debian-binary", b"0")
        self.assertEqual(self.missing(hardening.inspect_deb(deb(plain))), {"package signature"})
        self.assertEqual(self.missing(hardening.inspect_deb(deb(plain, (b"_gpgorigin", b"0")))), set())
        for size in (b"-60", b"-1", b"4"):
            with self.subTest(size), self.assertRaises(ValueError):
                hardening.inspect_deb(deb((b"debian-binary", size)))

    def test_a_missing_property_fails_unless_it_is_a_known_gap(self):
        judge = hardening.judge
        self.assertTrue(judge("DASA-2.1.1", "ASLR", False, "PASS")[0])
        self.assertTrue(judge("DASA-2.1.1", "ASLR", False, "UNKNOWN")[0])
        self.assertFalse(judge("DASA-2.1.2", "Control Flow Guard", False, "FAIL")[0])
        self.assertTrue(judge("DASA-4.1.2", "full RELRO", False, "FAIL")[0])
        self.assertFalse(judge("DASA-2.1.1", "ASLR", True, "PASS")[0])

    def test_a_signature_is_never_reported_as_verified(self):
        self.assertIn(("DASA-2.2.1", "Authenticode signature"), hardening.inspect_pe(pe(0, 1)))
        for ident, name in (
            ("DASA-1.6.3", "package signature"),
            ("DASA-2.2.1", "Authenticode signature"),
        ):
            for status in ("PASS", "FAIL", "UNKNOWN"):
                with self.subTest(name=name, status=status):
                    self.assertIn("NOT VERIFIED", hardening.judge(ident, name, True, status)[1])

    def test_every_reported_id_has_a_row(self):
        recorded = hardening.statuses(TEXT)
        for results in (hardening.inspect_pe(pe(0)), hardening.inspect_elf(elf())):
            for ident, _ in results:
                self.assertIn(ident, recorded)


def report(*idents, lockfile="Cargo.lock", version="1.0.0"):
    """An OSV-Scanner JSON report of one package with these advisories."""
    package = {"name": "example", "version": version, "ecosystem": "crates.io"}
    entry = {"package": package, "vulnerabilities": [{"id": ident} for ident in idents]}
    source = {"path": f"/somewhere/{lockfile}", "type": "lockfile"}
    return json.dumps({"results": [{"source": source, "packages": [entry]}]}).encode()


def not_lists():
    """Reports with an empty value that is not a list, at each level."""
    source = {"path": "/somewhere/Cargo.lock", "type": "lockfile"}
    package = {"name": "example", "version": "1.0.0", "ecosystem": "crates.io"}
    for empty in (False, 0, "", {}):
        entry = {"package": package, "vulnerabilities": empty}
        for results in (
            empty,
            [{"source": source, "packages": empty}],
            [{"source": source, "packages": [entry]}],
        ):
            yield json.dumps({"results": results}).encode()


CLEAN = (0, b'{"results": []}')


class DependencyAuditTest(unittest.TestCase):
    def audit(self, head, base=CLEAN):
        """Run the script on two scans, each (exit status, output)."""
        scans = [head, base]

        def run(command, **_):
            if command[0] == "git":
                self.assertIn(command[2], [f"HEAD^1:{name}" for name in audit.LOCKFILES])
                return subprocess.CompletedProcess(command, 0, b"base")
            return subprocess.CompletedProcess(command, *scans.pop(0))

        output = io.StringIO()
        with mock.patch.object(audit.subprocess, "run", run), contextlib.redirect_stdout(output):
            return audit.main(), output.getvalue()

    def test_no_advisory_passes(self):
        for clean in (CLEAN, (0, b'{"results": null}'), (0, report())):
            with self.subTest(clean=clean):
                self.assertEqual(self.audit(clean)[0], 0)

    def test_a_new_advisory_fails(self):
        status, output = self.audit((1, report("A-1")))
        self.assertEqual(status, 1)
        self.assertIn("::error file=Cargo.lock::A-1 in example is new", output)

    def test_an_advisory_on_the_base_branch_is_a_warning(self):
        old, new = report("A-1", version="1.0.0"), report("A-1", version="1.0.1")
        status, output = self.audit((1, new), (1, old))
        self.assertEqual(status, 0)
        self.assertIn("::warning file=Cargo.lock::A-1 in example is already", output)

    def test_an_existing_advisory_does_not_hide_a_new_one(self):
        status, output = self.audit((1, report("A-1", "A-2")), (1, report("A-1")))
        self.assertEqual(status, 1)
        self.assertIn("::warning file=Cargo.lock::A-1", output)
        self.assertIn("::error file=Cargo.lock::A-2", output)

    def test_the_same_advisory_in_the_other_lockfile_is_new(self):
        other = report("A-1", lockfile=audit.LOCKFILES[1])
        self.assertEqual(self.audit((1, other), (1, report("A-1")))[0], 1)

    def test_a_scan_that_cannot_be_read_fails(self):
        good = (1, report("A-1"))
        for bad in (
            (127, b""),
            (128, b""),
            (1, b""),
            (1, b"{}"),
            (1, b"[]"),
            (1, b'{"results": []}'),
            (1, report()),
            (1, report("A-1", lockfile="other.lock")),
            (0, b""),
            (0, b"not JSON"),
            (0, b"{}"),
            (0, report("A-1")),
            *((0, malformed) for malformed in not_lists()),
        ):
            for scans in ((bad, good), (good, bad)):
                with self.subTest(scans=scans):
                    status, output = self.audit(*scans)
                    self.assertEqual(status, 1)
                    self.assertIn("could not finish", output)


if __name__ == "__main__":
    unittest.main()
