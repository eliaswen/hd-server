#!/usr/bin/env python3
"""Print the release notes the next release would get, without the AI summary.

    python3 tools/preview_release.py            # next patch version
    python3 tools/preview_release.py 0.4.0
    python3 tools/preview_release.py > preview.md

The sections are built as the release job in .github/workflows/ci.yml builds
them, from the previous x.y.z tag to HEAD. Differences from the published notes:

- There is no summary.
- The "Release x.y.z" commit is only listed once it exists.
- The progress figures come from the working tree, so they include
  uncommitted changes to docs/progress.

Run it before or after making the release commit. Fetch tags first
(`git fetch --tags`), as CI's release tags may be missing locally.
"""

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VERSION = re.compile(r"\d+\.\d+\.\d+")


def run(*command: str) -> str:
    return subprocess.run(
        command, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True
    ).stdout


def git(*args: str) -> str:
    return run("git", *args).strip()


def previous_tag() -> str | None:
    # HEAD^, as in CI: a tag on the release commit itself is not the previous one.
    tags = git("tag", "--merged", "HEAD^", "--sort=-version:refname").splitlines()
    return next((tag for tag in tags if VERSION.fullmatch(tag)), None)


def next_version(previous: str | None) -> str:
    release = re.fullmatch(r"Release (\d+\.\d+\.\d+)", git("log", "-1", "--pretty=%s"))
    if release:
        return release[1]
    if previous is None:
        sys.exit("No previous release tag; pass the version as an argument.")
    major, minor, patch = map(int, previous.split("."))
    return f"{major}.{minor}.{patch + 1}"


def repository_url() -> str:
    url = git("remote", "get-url", "origin").removesuffix(".git")
    # git@host:owner/repo and ssh://git@host/owner/repo to https://host/owner/repo
    url = re.sub(r"^(?:ssh://)?git@([^:/]+)[:/]", r"https://\1/", url)
    return url


def progress(version: str, previous: str | None, repository: str) -> str:
    command = [
        sys.executable, "tools/update_progress.py",
        "--release-notes", version,
        "--report-url", f"{repository}/blob/{git('rev-parse', 'HEAD')}/docs/progress.md",
    ]
    if previous is None:
        return run(*command)
    with tempfile.TemporaryDirectory() as temporary:
        base = str(Path(temporary) / "previous")
        git("worktree", "add", "--quiet", "--detach", base, previous)
        try:
            return run(*command, "--base", base, "--base-label", previous)
        finally:
            git("worktree", "remove", "--force", base)


def commit_list(revisions: str, previous: str | None, repository: str) -> str:
    heading = f"## Commits since {previous}" if previous else "## Commits"
    lines = [heading, ""]
    for line in git("log", "--reverse", "--pretty=tformat:%H%x09%s", revisions).splitlines():
        sha, subject = line.split("\t", 1)
        lines.append(f"- [`{sha[:7]}`]({repository}/commit/{sha}) {subject}")
    return "\n".join(lines) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version", nargs="?", help="version being released, e.g. 0.4.0")
    args = parser.parse_args()

    previous = previous_tag()
    version = args.version or next_version(previous)
    revisions = f"{previous}..HEAD" if previous else "HEAD"
    repository = repository_url()

    sections = [
        progress(version, previous, repository),
        run(sys.executable, "tools/release_activity.py", revisions),
        commit_list(revisions, previous, repository),
    ]
    print(f"# Release {version}\n")
    print("\n".join(section for section in sections if section.strip()), end="")

    if not git("branch", "--remotes", "--contains", "HEAD"):
        print("Note: HEAD is not pushed, so some links will not work yet.", file=sys.stderr)


if __name__ == "__main__":
    main()
