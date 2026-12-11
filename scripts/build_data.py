"""Builds the compact lookup tables embedded in the executable.

Inputs (data/raw, refreshed with --download):
  manuf                     Wireshark export of the IEEE MA-L / MA-M / MA-S registries
  company_identifiers.yaml  Bluetooth SIG company identifiers
  member_uuids.yaml         Bluetooth SIG 16-bit member service UUIDs

Outputs (src-tauri/data):
  oui.bin  deflate( "OUI2" | u32 n_vendors | vendors | 3 tables (24, 28, 36 bit prefixes) )
  bt.bin   deflate( "BTD1" | u16 n | (u16 id, u8 len, name)* | u16 n | (u16 uuid, u8 len, name)* )

Run:  python scripts/build_data.py [--download]
"""
from __future__ import annotations

import re
import struct
import sys
import urllib.request
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw"
OUT = ROOT / "src-tauri" / "data"

SOURCES = {
    "manuf": "https://www.wireshark.org/download/automated/data/manuf",
    "company_identifiers.yaml": "https://bitbucket.org/bluetooth-SIG/public/raw/main/assigned_numbers/company_identifiers/company_identifiers.yaml",
    "member_uuids.yaml": "https://bitbucket.org/bluetooth-SIG/public/raw/main/assigned_numbers/uuids/member_uuids.yaml",
}

# Legal suffixes removed from vendor names to keep the table small and the UI readable.
SUFFIX = re.compile(
    r"[\s,.]*\b(co\.?,?\s*ltd|co\.?\s*limited|company\s+limited|ltd|inc|incorporated|corp|corporation|"
    r"limited|llc|l\.l\.c|gmbh|ag|s\.?a\.?s?|s\.?p\.?a|b\.?v|n\.?v|plc|oy|ab|a/s|as|s\.?r\.?l|pte|pvt|"
    r"co|kg|sarl|sa de cv)\b\.?\s*$",
    re.IGNORECASE,
)


def clean_vendor(name: str) -> str:
    name = " ".join(name.replace('"', "").split())
    for _ in range(4):
        new = SUFFIX.sub("", name).rstrip(" ,.-&")
        if new == name or len(new) < 3:
            break
        name = new
    return name[:120]


def download() -> None:
    RAW.mkdir(parents=True, exist_ok=True)
    for fname, url in SOURCES.items():
        print("download", url)
        with urllib.request.urlopen(url, timeout=60) as r:
            (RAW / fname).write_bytes(r.read())


def build_oui() -> None:
    tables: dict[int, dict[int, str]] = {24: {}, 28: {}, 36: {}}
    for line in (RAW / "manuf").read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        cols = line.split("\t")
        if len(cols) < 2:
            continue
        prefix = cols[0].strip()
        vendor = clean_vendor((cols[2] if len(cols) > 2 and cols[2].strip() else cols[1]).strip())
        bits = 24
        if "/" in prefix:
            prefix, b = prefix.split("/")
            bits = int(b)
        if bits not in tables:
            continue
        hexs = prefix.replace(":", "").replace("-", "")
        value = int(hexs, 16) << (48 - len(hexs) * 4)  # left-aligned 48-bit MAC
        key = value >> (48 - bits)
        tables[bits][key] = vendor

    vendors = sorted({v for t in tables.values() for v in t.values()})
    index = {v: i for i, v in enumerate(vendors)}
    out = bytearray(b"OUI2")
    out += struct.pack("<I", len(vendors))
    for v in vendors:
        b = v.encode("utf-8")[:255]
        out += struct.pack("<B", len(b)) + b
    for bits, key_len in ((24, 3), (28, 4), (36, 5)):
        items = sorted(tables[bits].items())
        out += struct.pack("<I", len(items))
        for key, v in items:
            out += key.to_bytes(key_len, "little") + index[v].to_bytes(3, "little")
    data = zlib.compress(bytes(out), 9)
    (OUT / "oui.bin").write_bytes(data)
    print(f"oui.bin: {sum(len(t) for t in tables.values())} prefixes, {len(vendors)} vendors, {len(data) // 1024} KiB")


def parse_sig_yaml(path: Path) -> list[tuple[int, str]]:
    rows, value = [], None
    for line in path.read_text(encoding="utf-8").splitlines():
        m = re.match(r"\s*-\s*(?:value|uuid):\s*0x([0-9A-Fa-f]+)", line)
        if m:
            value = int(m.group(1), 16)
            continue
        m = re.match(r"\s*name:\s*(['\"])(.*)\1\s*$", line)
        if m and value is not None:
            rows.append((value, clean_vendor(m.group(2).replace("''", "'"))))
            value = None
    return sorted(set(rows))


def build_bt() -> None:
    companies = parse_sig_yaml(RAW / "company_identifiers.yaml")
    uuids = parse_sig_yaml(RAW / "member_uuids.yaml")
    out = bytearray(b"BTD1")
    for rows in (companies, uuids):
        out += struct.pack("<H", len(rows))
        for value, name in rows:
            b = name.encode("utf-8")[:255]
            out += struct.pack("<HB", value, len(b)) + b
    data = zlib.compress(bytes(out), 9)
    (OUT / "bt.bin").write_bytes(data)
    print(f"bt.bin: {len(companies)} companies, {len(uuids)} member UUIDs, {len(data) // 1024} KiB")


if __name__ == "__main__":
    if "--download" in sys.argv:
        download()
    OUT.mkdir(parents=True, exist_ok=True)
    build_oui()
    build_bt()
