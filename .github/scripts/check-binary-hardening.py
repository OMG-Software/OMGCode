#!/usr/bin/env python3
"""Inspect built programs and packages against docs/security/baseline.md.

It reads ELF and PE files directly, runs none of them, and reports each
hardening property under its DASA ID. The row's status in the baseline
decides what a missing property means:

- FAIL: a known gap, reported without failing the check;
- PASS or UNKNOWN: the check fails. Fix the build, or record the failure in
  the baseline with the owner's agreement.

A property that is present where the row says FAIL or UNKNOWN is reported, so
that the row can be updated. For a signature the check shows only that
something is in its place. It verifies neither the signature nor the signer,
so it is never evidence that a file is signed, and it says so.

It reads only files inside the repository folder.

Usage: check-binary-hardening.py FILE...
"""

import argparse
import re
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / "docs/security/baseline.md"

PT_DYNAMIC, PT_GNU_STACK, PT_GNU_RELRO = 2, 0x6474E551, 0x6474E552
DT_NULL, DT_STRTAB, DT_STRSZ, DT_RPATH, DT_BIND_NOW = 0, 5, 10, 15, 24
DT_RUNPATH, DT_FLAGS, DT_FLAGS_1 = 29, 30, 0x6FFFFFFB
DF_BIND_NOW, DF_1_NOW, DF_1_PIE = 0x8, 0x1, 0x08000000
PF_X, PT_LOAD, ET_DYN = 1, 1, 3
# RPM signature header tags: DSA, RSA, OPENPGP, PGP, and GPG.
RPM_SIGNATURE_TAGS = {267, 268, 278, 1002, 1005}
# These hold today inside rows that fail for another reason, so losing one is
# a regression whatever the row says.
HELD_IN_FAILED_ROWS = {"full RELRO", "no RPATH or RUNPATH"}


def inspect_elf(data):
    """Return {(DASA ID, property): present} for a 64-bit little-endian ELF."""
    if data[4] != 2 or data[5] != 1:
        raise ValueError("not a 64-bit little-endian ELF file")
    kind = struct.unpack_from("<H", data, 16)[0]
    table = struct.unpack_from("<Q", data, 32)[0]
    size, count = struct.unpack_from("<HH", data, 54)
    segments = []
    for index in range(count):
        entry = struct.unpack_from("<IIQQQQQQ", data, table + index * size)
        segments.append(dict(zip(("type", "flags", "offset", "vaddr", "_", "filesz"), entry)))

    dynamic = {}
    for segment in segments:
        if segment["type"] != PT_DYNAMIC:
            continue
        for offset in range(segment["offset"], segment["offset"] + segment["filesz"], 16):
            tag, value = struct.unpack_from("<QQ", data, offset)
            if tag == DT_NULL:
                break
            dynamic[tag] = value

    names = set()
    for segment in segments:
        start = dynamic.get(DT_STRTAB, -1) - segment["vaddr"]
        if segment["type"] == PT_LOAD and 0 <= start < segment["filesz"]:
            begin = segment["offset"] + start
            names = set(data[begin : begin + dynamic.get(DT_STRSZ, 0)].split(b"\0"))
    if not names:
        raise ValueError("no dynamic string table, so symbols cannot be checked")

    stacks = [s for s in segments if s["type"] == PT_GNU_STACK]
    bind_now = (
        DT_BIND_NOW in dynamic
        or dynamic.get(DT_FLAGS, 0) & DF_BIND_NOW
        or dynamic.get(DT_FLAGS_1, 0) & DF_1_NOW
    )
    return {
        ("DASA-4.1.1", "PIE"): kind == ET_DYN and bool(dynamic.get(DT_FLAGS_1, 0) & DF_1_PIE),
        ("DASA-4.1.1", "NX"): bool(stacks) and not any(s["flags"] & PF_X for s in stacks),
        ("DASA-4.1.2", "full RELRO"): bool(bind_now)
        and any(s["type"] == PT_GNU_RELRO for s in segments),
        ("DASA-4.1.2", "stack canary"): b"__stack_chk_fail" in names,
        ("DASA-4.1.3", "FORTIFY_SOURCE"): any(re.fullmatch(rb"__\w+_chk", n) for n in names),
        ("DASA-1.5.2", "no RPATH or RUNPATH"): not {DT_RPATH, DT_RUNPATH} & dynamic.keys(),
    }


def inspect_pe(data):
    """Return {(DASA ID, property): present} for a PE file."""
    header = struct.unpack_from("<I", data, 0x3C)[0]
    if data[header : header + 4] != b"PE\0\0":
        raise ValueError("not a PE file")
    machine = struct.unpack_from("<H", data, header + 4)[0]
    optional = header + 24
    if struct.unpack_from("<H", data, optional)[0] != 0x20B:
        raise ValueError("not a 64-bit PE file")
    flags = struct.unpack_from("<H", data, optional + 70)[0]
    # The fifth data directory is the certificate table.
    signature = struct.unpack_from("<I", data, optional + 112 + 4 * 8 + 4)[0]
    return {
        ("DASA-2.1.1", "ASLR"): bool(flags & 0x40),
        ("DASA-2.1.1", "DEP"): bool(flags & 0x100),
        ("DASA-2.1.2", "Control Flow Guard"): bool(flags & 0x4000),
        ("DASA-2.1.3", "high-entropy ASLR"): bool(flags & 0x20),
        ("DASA-2.1.4", "x86_64"): machine == 0x8664,
        ("DASA-2.2.1", "Authenticode signature"): signature != 0,
    }


def inspect_rpm(data):
    # The signature header follows the 96-byte lead.
    if data[96:99] != b"\x8e\xad\xe8":
        raise ValueError("no RPM signature header")
    count = struct.unpack_from(">I", data, 104)[0]
    tags = {struct.unpack_from(">I", data, 112 + index * 16)[0] for index in range(count)}
    return {("DASA-1.6.3", "package signature"): bool(tags & RPM_SIGNATURE_TAGS)}


def inspect_deb(data):
    # An ar archive: 60-byte member headers, each body padded to 2 bytes.
    names, offset = [], 8
    while offset + 60 <= len(data):
        names.append(data[offset : offset + 16].strip())
        length = int(data[offset + 48 : offset + 58])
        if not 0 <= length <= len(data) - offset - 60:
            raise ValueError("an archive member does not fit in the file")
        offset += 60 + length + length % 2
    if b"debian-binary" not in names and b"debian-binary/" not in names:
        raise ValueError("not a Debian package")
    return {("DASA-1.6.3", "package signature"): any(n.startswith(b"_gpg") for n in names)}


def inspect(path):
    path = path.resolve()
    if not path.is_relative_to(ROOT):
        raise ValueError("outside the repository folder")
    data = path.read_bytes()
    try:
        if data.startswith(b"\x7fELF"):
            return inspect_elf(data)
        if data.startswith(b"MZ"):
            return inspect_pe(data)
        if data.startswith(b"\xed\xab\xee\xdb"):
            return inspect_rpm(data)
        if data.startswith(b"!<arch>\n"):
            return inspect_deb(data)
    except (IndexError, struct.error) as error:
        raise ValueError(f"truncated or malformed file: {error}") from error
    if path.name.endswith(".pkg.tar.zst"):
        # Arch signs a package with a separate file beside it.
        signed = path.with_name(path.name + ".sig").exists()
        return {("DASA-1.6.3", "package signature"): signed}
    raise ValueError("unknown file type")


def statuses(baseline):
    rows = re.findall(r"^\| (DASA-[\d.]+) \|[^|]*\|[^|]*\| (\S+) \|", baseline, re.MULTILINE)
    return dict(rows)


def judge(ident, name, present, status):
    """Return (fails, message) for one property."""
    if present:
        if name.endswith("signature"):
            return False, "present but NOT VERIFIED, so no evidence that the file is signed"
        if status == "PASS" or name in HELD_IN_FAILED_ROWS:
            return False, "present"
        return False, f"present; the baseline says {status}, so review the row"
    if status == "FAIL" and name not in HELD_IN_FAILED_ROWS:
        return False, "MISSING, a known gap in the baseline"
    return True, f"MISSING, but the baseline does not record it as a known gap ({status})"


def main():
    parser = argparse.ArgumentParser(description="Check binary hardening")
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()

    recorded = statuses(BASELINE.read_text(encoding="utf-8"))
    failed = False
    for path in args.files:
        print(path)
        try:
            results = inspect(path)
        except (OSError, ValueError) as error:
            print(f"::error::{path}: {error}")
            failed = True
            continue
        for (ident, name), present in results.items():
            fails, message = judge(ident, name, present, recorded.get(ident, "no row"))
            print(f"  {ident:<11} {name:<24} {message}")
            if fails:
                print(f"::error::{path.name}: {ident} {name}: {message}")
                failed = True
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
