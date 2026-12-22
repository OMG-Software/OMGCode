#!/usr/bin/env python3
"""Tests for the two security baseline scripts.

Run: python3 .github/scripts/test_security_checks.py
"""

import datetime
import importlib.util
import struct
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
TODAY = datetime.date(2026, 12, 22)


def load(name):
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), SCRIPTS / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


baseline = load("check-security-baseline")
hardening = load("check-binary-hardening")
TEXT = (SCRIPTS.parents[1] / baseline.BASELINE).read_text(encoding="utf-8")


def row(ident):
    return next(line for line in TEXT.splitlines() if line.startswith(f"| {ident} |"))


class AnyName:
    def __contains__(self, name):
        return True


def errors(text, today=TODAY, path_exists=lambda path: True, names=AnyName()):
    return baseline.check(text, today, path_exists, names)


class BaselineTest(unittest.TestCase):
    def test_the_real_baseline_is_well_formed(self):
        self.assertEqual(errors(TEXT), [])

    def test_the_id_lists_have_the_pinned_sizes(self):
        self.assertEqual(len(set(baseline.DASA)), 41)
        self.assertEqual(len(set(baseline.CASA)), 48)

    def test_removing_any_row_fails(self):
        for ident in baseline.REQUIRED:
            with self.subTest(ident):
                found = errors(TEXT.replace(row(ident) + "\n", ""))
                self.assertIn(f"requirements: {ident} is missing", found)

    def test_a_repeated_row_fails(self):
        line = row("DASA-1.1.2") + "\n"
        found = errors(TEXT.replace(line, line * 2))
        self.assertIn("requirements: DASA-1.1.2 appears 2 times", found)

    def test_an_unknown_id_fails(self):
        found = errors(TEXT.replace("| DASA-1.1.2 |", "| DASA-9.9.9 |"))
        self.assertIn("requirements: DASA-9.9.9 is not a known ID", found)

    def test_an_invalid_status_fails(self):
        line = row("DASA-1.1.2")
        found = errors(TEXT.replace(line, line.replace("| PASS |", "| Met |")))
        self.assertIn("DASA-1.1.2: invalid status 'Met'", found)

    def test_a_status_that_disagrees_with_the_lists_fails(self):
        line = row("DASA-1.1.2")
        found = errors(TEXT.replace(line, line.replace("| PASS |", "| FAIL |")))
        self.assertIn("Gaps: DASA-1.1.2 is missing", found)
        self.assertTrue(any(error.startswith("Counts:") for error in found))

    def test_empty_evidence_fails(self):
        line = row("DASA-3.1.2")
        found = errors(TEXT.replace(line, line.replace("| As DASA-3.1.1. |", "| |")))
        self.assertIn("DASA-3.1.2: Evidence is empty", found)

    def test_missing_evidence_fails(self):
        self.assertTrue(errors(TEXT, path_exists=lambda path: False))
        self.assertTrue(errors(TEXT, names=set()))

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
        found = errors(TEXT.replace("| 2051-12-22 |", "| not set |"))
        self.assertEqual(found, ["E-1: invalid expiry date 'not set'"])

    def test_an_expired_exception_fails(self):
        dated = TEXT.replace("| 2051-12-22 |", "| 2026-12-22 |")
        self.assertIn("E-1: expired on 2026-12-22; the owner must review it", errors(dated))
        self.assertEqual(errors(dated, today=datetime.date(2026, 12, 21)), [])

    def test_a_weaker_status_fails_without_an_exception(self):
        line = row("DASA-1.1.2")
        for status in ("FAIL", "UNKNOWN", "N/A"):
            with self.subTest(status):
                weaker = TEXT.replace(line, line.replace("| PASS |", f"| {status} |"))
                change = f"DASA-1.1.2: PASS -> {status}"
                self.assertEqual(
                    baseline.compare(TEXT, weaker),
                    ([f"{change}: weaker, with no exception on the base branch"], []),
                )
                own = ("| E-1 | DASA-1.1.1 |", "| E-1 | DASA-1.1.2 |")
                self.assertEqual(
                    baseline.compare(TEXT.replace(*own), weaker.replace(*own)),
                    ([], [f"{change}: weaker, under an accepted exception"]),
                )

    def test_a_change_cannot_approve_its_own_exception(self):
        line = row("DASA-1.1.2")
        weaker = TEXT.replace(line, line.replace("| PASS |", "| FAIL |"))
        first = row("E-1")
        added = first.replace("| E-1 | DASA-1.1.1 |", "| E-2 | DASA-1.1.2 |")
        edited = first.replace("| DASA-1.1.1 |", "| DASA-1.1.2 |")
        for name, table in (("E-2", f"{first}\n{added}"), ("E-1", edited)):
            with self.subTest(name):
                self.assertEqual(
                    baseline.compare(TEXT, weaker.replace(first, table)),
                    (
                        ["DASA-1.1.2: PASS -> FAIL: weaker, with no exception on the base branch"],
                        [f"{name}: new or edited exception; the owner must approve it"],
                    ),
                )

    def test_a_known_gap_cannot_become_not_applicable(self):
        for ident, status in (("DASA-1.6.3", "FAIL"), ("DASA-1.8.2", "UNKNOWN")):
            with self.subTest(ident):
                line = row(ident)
                hidden = TEXT.replace(line, line.replace(f"| {status} |", "| N/A |"))
                self.assertEqual(
                    baseline.compare(TEXT, hidden),
                    ([f"{ident}: {status} -> N/A: weaker, with no exception on the base branch"], []),
                )

    def test_other_changes_are_warnings(self):
        self.assertEqual(baseline.compare(TEXT, TEXT), ([], []))
        line = row("DASA-1.6.3")
        better = TEXT.replace(line, line.replace("| FAIL |", "| PASS |"))
        self.assertEqual(
            baseline.compare(TEXT, better), ([], ["DASA-1.6.3: FAIL -> PASS: status changed"])
        )
        line = row("DASA-3.1.2")
        evidence = TEXT.replace(line, line.replace("| As DASA-3.1.1. |", "| Other. |"))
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

    def test_every_reported_id_has_a_row(self):
        recorded = hardening.statuses(TEXT)
        for results in (hardening.inspect_pe(pe(0)), hardening.inspect_elf(elf())):
            for ident, _ in results:
                self.assertIn(ident, recorded)


if __name__ == "__main__":
    unittest.main()
