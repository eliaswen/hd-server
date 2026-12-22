#!/usr/bin/env python3
"""Print a Markdown chart of the commits and changed lines in a git range,
followed by the average per release.

Commits are grouped by their prefix (`feat:`, `fix(scope):`, ...). The release
job in .github/workflows/ci.yml puts the output in the release notes:

    python3 tools/release_activity.py 0.3.1..HEAD

Merge commits, "Release x.y.z" commits and commits by bots are left out, and so
are the lines of generated files.

The average covers every release up to the end of the range: each x.y.z tag,
and the end of the range itself when it is not tagged yet. The first release is
left out, as it holds the whole initial history.
"""

import re
import subprocess
import sys

# Label, bar cell and the commit prefixes that count towards it.
CATEGORIES = (
    ("Features", "🟩", ("feat",)),
    ("Fixes", "🟥", ("fix",)),
    ("Performance and refactoring", "🟧", ("perf", "refactor", "style")),
    ("Tests", "🟨", ("test",)),
    ("Documentation", "🟦", ("docs",)),
    ("CI and builds", "🟪", ("ci", "build")),
    ("Chores", "🟫", ("chore",)),
    ("Other", "⬜", ()),
)
PREFIX = re.compile(r"^([A-Za-z]+)(?:\([^)]*\))?!?:")
RELEASE = re.compile(r"^Release \d")
VERSION_TAG = re.compile(r"\d+\.\d+\.\d+")
# Written by tools, so their size says nothing about the work done.
GENERATED = (
    "Cargo.lock",
    "docs/progress.md",
    "docs/progress/*.md",
    "docs/progress/*.svg",
)
BAR_WIDTH = 20


def category(subject: str) -> str:
    match = PREFIX.match(subject)
    prefix = match.group(1).lower() if match else None
    return next((label for label, _, prefixes in CATEGORIES if prefix in prefixes), "Other")


def git_log(revisions: str, *args: str) -> str:
    command = ["git", "log", "--no-merges", *args, revisions, "--"]
    if "--numstat" in args:
        command += [".", *(f":(exclude,glob){path}" for path in GENERATED)]
    return subprocess.run(command, check=True, capture_output=True, encoding="utf-8").stdout


def parse_lines(numstat: str) -> dict[str, tuple[int, int]]:
    """Added and removed lines per commit, from `--format=@%H --numstat`."""
    lines: dict[str, tuple[int, int]] = {}
    sha = ""
    for line in numstat.splitlines():
        if line.startswith("@"):
            sha = line[1:]
        elif line:
            added, removed, _ = line.split("\t", 2)
            if added != "-":  # "-" marks a binary file
                old = lines.get(sha, (0, 0))
                lines[sha] = (old[0] + int(added), old[1] + int(removed))
    return lines


def collect(log: str, lines: dict[str, tuple[int, int]]) -> dict[str, list[int]]:
    """Commits, added lines and removed lines per category."""
    totals: dict[str, list[int]] = {}
    for record in log.splitlines():
        sha, author, subject = record.split("\t", 2)
        if author.endswith("[bot]") or RELEASE.match(subject):
            continue
        added, removed = lines.get(sha, (0, 0))
        total = totals.setdefault(category(subject), [0, 0, 0])
        total[0] += 1
        total[1] += added
        total[2] += removed
    return totals


def git(*args: str) -> str:
    return subprocess.run(["git", *args], check=True, capture_output=True, encoding="utf-8").stdout


def totals_for(revisions: str) -> dict[str, list[int]]:
    log = git_log(revisions, "--format=%H%x09%an%x09%s")
    lines = parse_lines(git_log(revisions, "--format=@%H", "--numstat"))
    return collect(log, lines)


def release_ranges(tags: list[str], end: str, end_is_tagged: bool) -> list[str]:
    """One revision range per release after the first, oldest first.

    `tags` are in version order.
    """
    points = [tag for tag in tags if VERSION_TAG.fullmatch(tag)]
    if not end_is_tagged:
        points.append(end)
    return [f"{a}..{b}" for a, b in zip(points, points[1:])]


def releases_up_to(end: str) -> list[str]:
    tags = git("tag", "--merged", end, "--sort=version:refname").split()
    tagged_here = git("tag", "--points-at", end).split()
    return release_ranges(tags, end, any(map(VERSION_TAG.fullmatch, tagged_here)))


def cells(values: list[int], width: int = BAR_WIDTH) -> list[int]:
    """Split `width` cells in proportion to `values`, by largest remainder.

    A value above zero gets at least one cell, so that it stays visible.
    """
    whole = sum(values)
    if not whole:
        return [0] * len(values)
    exact = [value * width / whole for value in values]
    result = [max(int(share), 1) if value else 0 for value, share in zip(values, exact)]
    while sum(result) < width:
        result[max(range(len(values)), key=lambda i: exact[i] - result[i])] += 1
    while sum(result) > width:
        result[max((i for i, n in enumerate(result) if n > 1), key=lambda i: result[i] - exact[i])] -= 1
    return result


def share(value: int, whole: int) -> str:
    if not value:
        return "0%"
    percent = round(100 * value / whole)
    return f"{percent}%" if percent else "<1%"


def render(totals: dict[str, list[int]]) -> str:
    """The Markdown section, or nothing when there is no commit to count."""
    rows = [(label, cell, totals[label]) for label, cell, _ in CATEGORIES if label in totals]
    if not rows:
        return ""
    commits, added, removed = (sum(total[i] for _, _, total in rows) for i in range(3))
    changed = added + removed

    def bar(values: list[int]) -> str:
        return "".join(cell * n for (_, cell, _), n in zip(rows, cells(values))) or "none"

    out = [
        "## Work breakdown",
        "",
        f"**Commits** ({commits:,})",
        "",
        bar([total[0] for _, _, total in rows]),
        "",
        f"**Lines changed** ({changed:,})",
        "",
        bar([total[1] + total[2] for _, _, total in rows]),
        "",
        "| Category | Commits | Share | Lines added | Lines removed | Share |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]
    for label, cell, (count, plus, minus) in rows:
        out.append(
            f"| {cell} {label} | {count:,} | {share(count, commits)} "
            f"| +{plus:,} | −{minus:,} | {share(plus + minus, changed)} |"
        )
    out += [
        f"| **Overall** | **{commits:,}** | **100%** | **+{added:,}** | **−{removed:,}** "
        f"| **{share(changed, changed)}** |",
        "",
        "Categories come from commit prefixes. Merge, release and bot commits, "
        "and generated files, are not counted.",
    ]
    return "\n".join(out) + "\n"


def render_average(current: dict[str, list[int]], releases: list[dict[str, list[int]]]) -> str:
    """This release next to the mean of `releases`, which includes it."""
    count = len(releases)
    rows = [
        (label, cell)
        for label, cell, _ in CATEGORIES
        if any(label in totals for totals in releases)
    ]
    if not rows:
        return ""

    def values(totals: dict[str, list[int]], labels) -> tuple[int, int]:
        chosen = [totals.get(label, [0, 0, 0]) for label in labels]
        return sum(t[0] for t in chosen), sum(t[1] + t[2] for t in chosen)

    def line(name: str, labels: list[str], mark: str = "") -> str:
        commits, changed = values(current, labels)
        past = [values(totals, labels) for totals in releases]
        mean_commits = sum(c for c, _ in past) / count
        mean_changed = sum(n for _, n in past) / count
        cols = [name, f"{commits:,}", f"{mean_commits:,.1f}", f"{changed:,}", f"{mean_changed:,.0f}"]
        return "| " + " | ".join(f"{mark}{col}{mark}" for col in cols) + " |"

    out = [
        "## Average per release",
        "",
        f"Over {count:,} release{'s' if count != 1 else ''}, this one included. The first release is not counted.",
        "",
        "| Category | Commits | Average | Lines changed | Average |",
        "| --- | ---: | ---: | ---: | ---: |",
        *(line(f"{cell} {label}", [label]) for label, cell in rows),
        line("Overall", [label for label, _ in rows], "**"),
    ]
    return "\n".join(out) + "\n"


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: release_activity.py <revision or range>", file=sys.stderr)
        return 2
    revisions = sys.argv[1]
    end = revisions.rpartition("..")[2] or "HEAD"
    current = totals_for(revisions)
    history = [totals_for(r) for r in releases_up_to(end)]
    sections = (render(current), render_average(current, history))
    print("\n".join(section for section in sections if section), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
