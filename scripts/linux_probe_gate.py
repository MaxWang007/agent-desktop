#!/usr/bin/env python3
"""Fail when a unit's gating probes have no row in probes/linux/FINDINGS.md.

Probe rows use the id shape P<probe>-<n> (for example P1-1), next to the L<area>-<n> rows.
The mapping below is copied from the plan: the Gates column of Pre-Implementation Verification Probes
and the Waits on lines of the PR that holds each unit.
"""
import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LEDGER = ROOT / "probes/linux/FINDINGS.md"
UNIT_PROBES = {
    "U4": ("P12",),
    "U5": ("P1",),
    "U9": ("P5",),
    "U12": ("P2",),
    "U13": ("P3",),
    "U15": ("P16",),
    "U18": ("P5",),
    "U19": ("P6",),
    "U21": ("P14",),
    "U22": ("P3", "P6", "P7", "P14", "P15"),
    "U23": ("P10",),
    "U24": ("P8",),
    "U25": ("P9",),
    "U26": ("P12",),
    "U27": ("P11",),
    "U28": ("P13", "P14"),
}
UNITS = tuple(f"U{n}" for n in range(1, 29))
OPTIONAL_PROBES = frozenset({"P4", "P28"})
KNOWN_PROBES = frozenset(p for probes in UNIT_PROBES.values() for p in probes) | OPTIONAL_PROBES
PROBE_ROW = re.compile(r"^\|\s*(P\d+)-\d+\s*\|", re.MULTILINE)


def recorded_probes(text):
    return set(PROBE_ROW.findall(text))


def missing_probes(unit, text):
    recorded = recorded_probes(text)
    return [probe for probe in UNIT_PROBES.get(unit, ()) if probe not in recorded]


def self_test():
    row = "| P1-1 | probe | tool | box | none | observed | CONFIRMS | none |\n"
    assert missing_probes("U5", "") == ["P1"]
    assert missing_probes("U5", row) == []
    assert missing_probes("U5", row.replace("P1-1", "P12-1")) == ["P1"]
    assert missing_probes("U1", "") == []
    assert missing_probes("U28", row) == ["P13", "P14"]
    assert set(UNIT_PROBES) <= set(UNITS)
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--unit")
    parser.add_argument("--ledger", type=Path, default=LEDGER)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if args.unit not in UNITS:
        print(f"linux-probe-gate: --unit must be one of U1 to U28, got {args.unit!r}")
        return 2
    text = args.ledger.read_text() if args.ledger.exists() else ""
    missing = missing_probes(args.unit, text)
    if missing:
        print(f"linux-probe-gate: {args.unit} waits on {', '.join(missing)}: no row in {args.ledger.name}")
        return 1
    gated = ", ".join(UNIT_PROBES.get(args.unit, ())) or "no probes"
    print(f"linux-probe-gate: {args.unit} OK ({gated})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
