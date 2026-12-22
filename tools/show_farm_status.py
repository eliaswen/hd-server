#!/usr/bin/env python3
"""Show progress, balances, and inventory from a saved Hay Day server farm."""

from __future__ import annotations

import argparse
import csv
import json
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[1]
DEFAULT_HOME = ROOT / "data" / "9" / "home.json"
STARTER_TABLES = ROOT / "resources" / "starter" / "tables.json"
MONEY_IDS = ROOT / "resources" / "money-ids.json"
EXP_LEVELS = ROOT / "resources" / "exp-levels.csv"

def read_names() -> dict[int, str]:
    names: dict[int, str] = {}
    tables = json.loads(STARTER_TABLES.read_text())
    for table in tables:
        kind = table.get("kind")
        for index, row in enumerate(table.get("rows", [])):
            name = row.get("Name")
            if name:
                names[kind * 100_000 + index] = name
    money = json.loads(MONEY_IDS.read_text())
    for name, data_id in money.items():
        names[int(data_id)] = name
    return names


def level_threshold(level: int) -> int | None:
    with EXP_LEVELS.open(newline="") as f:
        for row in csv.DictReader(f):
            if int(row["Level"]) == level:
                return int(row["ExpToNextLevel"])
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("home", nargs="?", type=Path, default=DEFAULT_HOME,
                        help="saved home.json (default: %(default)s)")
    args = parser.parse_args()

    try:
        home = json.loads(args.home.read_text())
        version = home.get("version")
        if version == 1:
            progress = home.get("progress", {})
            balances = home.get("balances", {})
            level = int(progress.get("level") if progress.get("level") is not None else 1)
            xp = int(progress.get("within_level_xp") or 0)
            cash, free_cash = int(balances.get("coins") or 0), int(balances.get("roadside_coins") or 0)
            diamonds = int(balances.get("diamonds") or 0)
            items = home.get("inventory", {}).items()
        elif version is None:
            stats = home.get("avatar_stats", {})
            names = read_names()
            level, xp = int(stats.get("1900002", 1)), int(stats.get("1900003", 0))
            cash, free_cash = int(stats.get("1900000", 0)), int(stats.get("1900131", 0))
            diamonds = int(stats.get("1900001", 0))
            items = [
                (names.get(int(data_id), f"Unknown item ({data_id})"), quantity)
                for data_id, quantity in stats.items() if int(data_id) // 100_000 != 19
            ]
        else:
            raise ValueError(f"unsupported farm save version {version}")
        needed = level_threshold(level)
        nonzero_items = [(name, int(quantity)) for name, quantity in items if int(quantity)]
    except (OSError, KeyError, TypeError, ValueError, AttributeError) as exc:
        print(f"Could not read farm data: {exc}", file=sys.stderr)
        return 1

    print(f"Saved farm: {args.home}")
    print("\nProgress")
    print(f"  Level:       {level}")
    if needed is None:
        print(f"  XP progress: {xp} (threshold unavailable)")
    else:
        print(f"  XP progress: {xp}/{needed}")

    print("\nBalances")
    print(f"  Cash:        {cash}")
    print(f"  Free cash:   {free_cash}")
    print(f"  Total gold:  {cash + free_cash}")
    print(f"  Diamonds:    {diamonds}")

    print("\nInventory")
    for name, quantity in sorted(nonzero_items, key=lambda item: item[0].casefold()):
        print(f"  {name}: {quantity}")
    if not nonzero_items:
        print("  (no items saved)")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
