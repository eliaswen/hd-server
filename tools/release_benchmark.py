#!/usr/bin/env python3
"""Print the Turn replay benchmark section of a release's notes.

The benchmark job in .github/workflows/ci.yml replays tools/benchmarks/turns.json
and uploads the report as benchmark.json; the release job attaches it to the
release as hd-server-<version>-benchmark.json and runs this script with it,
and with the previous release's report when there is one:

    python3 tools/release_benchmark.py --report benchmark.json --label 0.5.4 \\
        --previous 0.5.3.json --previous-label 0.5.3

Figures come from the fastest of the report's runs. Two reports compare only
when they replayed the same benchmark file, which the digest in each report
tells; otherwise the table shows both and says so.
"""

import argparse
import json
import sys
from pathlib import Path

# Label, key in figures(), unit, and whether a lower value is better.
ROWS = (
    ("Wall time", "wall", "s", True),
    ("Turns per second", "turns_per_s", "", False),
    ("Commands per second", "commands_per_s", "", False),
    ("Median turn", "p50", "ms", True),
    ("95th percentile turn", "p95", "ms", True),
    ("Replay time", "replay", "s", True),
    ("Validation time", "validate", "s", True),
)


def describe(hardware: dict | None) -> str | None:
    """One line naming the CPU and memory a report was measured on."""
    if not hardware:
        return None
    parts = [hardware.get("cpu") or "unknown CPU"]
    if hardware.get("threads"):
        parts.append(f"{hardware['threads']} threads")
    if hardware.get("memory_kib"):
        parts.append(f"{hardware['memory_kib'] / 1024 / 1024:.0f} GiB RAM")
    parts.append(f"{hardware.get('os', '')} {hardware.get('arch', '')}".strip())
    return ", ".join(part for part in parts if part)


def figures(report: dict) -> dict:
    """The benchmark's figures, from the fastest run a report names."""
    try:
        walls = report["wall_secs"]
        micros = report["turn_micros"]
        wall = min(walls)
        return {
            "runs": len(walls),
            "wall": wall,
            "turns": report["turns"],
            "commands": report["commands"],
            "turns_per_s": report["turns"] / wall,
            "commands_per_s": report["commands"] / wall,
            "p50": micros["p50"] / 1000,
            "p95": micros["p95"] / 1000,
            "replay": report["replay_secs"],
            "validate": report["validate_secs"],
            "scenarios": report["scenarios"],
            "types": len(report["command_types"]),
            "areas": report["areas"],
            "notes": sum(report["notes"].values()),
            "matched": report["checksum_matched"],
            "recovered": report["checksum_recovered"],
            "unsolved": report["checksum_unsolved"],
            "failures": len(report["failures"]),
            "digest": report["benchmark_digest"],
            # Reports from before hardware was recorded have none.
            "hardware": describe(report.get("hardware")),
        }
    except (KeyError, TypeError, ZeroDivisionError, ValueError) as e:
        raise ValueError(f"not a benchmark report: {e!r}") from e


def load(path: Path) -> dict:
    """The figures of the report in `path`."""
    with path.open(encoding="utf-8") as file:
        report = json.load(file)
    if not isinstance(report, dict):
        raise ValueError(f"{path} is not a benchmark report")
    return figures(report)


def change(old: float, new: float, lower_is_better: bool) -> str:
    """The change from `old` to `new` as a signed percentage."""
    if not old:
        return "—"
    percent = (new - old) / old * 100
    if abs(percent) < 0.05:
        return "±0%"
    text = f"{'+' if percent > 0 else '−'}{abs(percent):.1f}%"
    if lower_is_better:
        return f"{text} {'slower' if percent > 0 else 'faster'}"
    return text


def cell(value: float, unit: str) -> str:
    if unit == "ms":
        return f"{value:.1f} ms" if value < 100 else f"{value:.0f} ms"
    if unit == "s":
        return f"{value:.2f} s" if value < 10 else f"{value:.1f} s"
    return f"{value:.0f}"


def render(
    now: dict, before: dict | None, label: str, previous_label: str, report_url: str | None = None
) -> str:
    """The section: this release's figures, next to the previous release's."""
    areas = ", ".join(f"{count} {name}" for name, count in sorted(now["areas"].items(), key=lambda item: -item[1]))
    lines = [
        "## Turn replay benchmark",
        "",
        f"Replaying the {now['turns']:,} turns ({now['commands']:,} commands, {now['types']} command types) "
        f"of `tools/benchmarks/turns.json` in {now['scenarios']:,} scenarios ({areas}), as a signed-in session "
        f"applies them. Best of {now['runs']} runs on the CI runner.",
        "",
    ]
    if now["hardware"]:
        lines += [f"Hardware: {now['hardware']}.", ""]
    if before is None:
        lines += [f"| | {label} |", "| --- | ---: |"]
        lines += [f"| {name} | **{cell(now[key], unit)}** |" for name, key, unit, _ in ROWS]
        lines += ["", "_First release with a benchmark report._"]
    else:
        lines += [f"| | {previous_label} | {label} | Change |", "| --- | ---: | ---: | ---: |"]
        for name, key, unit, lower in ROWS:
            lines.append(
                f"| {name} | {cell(before[key], unit)} | **{cell(now[key], unit)}** "
                f"| {change(before[key], now[key], lower)} |"
            )
        lines.append("")
        if now["digest"] and now["digest"] == before["digest"]:
            lines.append(f"Both releases replayed the same benchmark file (sha1 `{now['digest']}`).")
        else:
            lines.append(
                f"_The benchmark file changed between {previous_label} and {label}; "
                "the figures are not directly comparable._"
            )
        if now["hardware"] and before["hardware"] and now["hardware"] != before["hardware"]:
            lines += ["", f"_{previous_label} ran on different hardware: {before['hardware']}._"]
    lines.append("")
    lines.append(
        f"Turn checksums: {now['matched']:,} matched, {now['recovered']:,} recovered, "
        f"{now['unsolved']:,} unsolved. Replay notes: {now['notes']:,} "
        f"({100 * now['notes'] / max(now['commands'], 1):.1f}% of commands)."
    )
    if now["failures"]:
        lines.append("")
        lines.append(f"⚠️ {now['failures']:,} scenario{'s' if now['failures'] != 1 else ''} stopped early.")
    if report_url:
        lines += ["", f"[Full report]({report_url})"]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--report", type=Path, required=True, help="this release's benchmark report")
    parser.add_argument("--label", required=True, help="name of this release, e.g. 0.5.4")
    parser.add_argument("--previous", type=Path, help="the previous release's benchmark report")
    parser.add_argument("--previous-label", help="name of the previous release, e.g. 0.5.3")
    parser.add_argument("--report-url", help="link to the release's benchmark report asset")
    args = parser.parse_args()
    try:
        now = load(args.report)
        before = load(args.previous) if args.previous else None
    except (OSError, ValueError) as e:
        print(f"no benchmark report: {e}", file=sys.stderr)
        return 2
    print(render(now, before, args.label, args.previous_label or "previous", args.report_url), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
