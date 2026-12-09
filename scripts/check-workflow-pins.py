#!/usr/bin/env python3
"""Fail when a GitHub Actions uses: ref is not pinned to a full commit SHA.

Checks .github/workflows/*.yml|yaml and .github/actions/**/action.yml|yaml. Allowed refs:
  uses: owner/repo[/path]@<40-hex sha> # <version>   (the comment names the tag or branch the SHA was resolved from)
  uses: ./local/action                               (code in this repository, pinned by the checkout itself)
  uses: docker://image@sha256:<64-hex digest>
Floating refs (@v4, @master, @main, a short SHA) and pins without a version comment fail. Resolve a pin with
gh api repos/<owner>/<repo>/commits/<tag> --jq .sha, never by hand.

  python3 scripts/check-workflow-pins.py [--root <repo>]
"""

import argparse
import pathlib
import re
import sys

# Any line whose key is uses (bare or quoted) is checked; a value this cannot read is reported (fail closed).
USES_KEY = re.compile(r"""^\s*(?:-\s+)?(?P<kq>["']?)uses(?P=kq)\s*:(?P<value>.*)$""")
VALUE = re.compile(r"""^\s*(?P<q>["']?)(?P<ref>[^"'\s#]+)(?P=q)(?:\s+(?P<rest>#.*))?\s*$""")
PINNED = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_./-]+@[0-9a-f]{40}$")
DOCKER = re.compile(r"^docker://[^@\s]+@sha256:[0-9a-f]{64}$")
COMMENT = re.compile(r"^#\s*\S")


def check_file(path: pathlib.Path, rel: str) -> list[str]:
    problems = []
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        key = USES_KEY.match(line)
        if not key:
            continue
        m = VALUE.match(key.group("value"))
        if not m:
            problems.append(f"{rel}:{lineno}: cannot read this uses: value; write it as owner/repo@<sha> # <version>")
            continue
        ref, rest = m.group("ref"), (m.group("rest") or "").strip()
        if ref.startswith("./") or DOCKER.match(ref):
            continue
        if not PINNED.match(ref):
            problems.append(f"{rel}:{lineno}: '{ref}' is not pinned to a full commit SHA")
        elif not COMMENT.match(rest):
            problems.append(f"{rel}:{lineno}: '{ref}' needs a '# <version>' comment naming the resolved tag")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", default=str(pathlib.Path(__file__).resolve().parent.parent))
    root = pathlib.Path(parser.parse_args().root)
    gh = root / ".github"
    files = sorted(
        [p for ext in ("yml", "yaml") for p in (gh / "workflows").glob(f"*.{ext}")]
        + [p for ext in ("yml", "yaml") for p in (gh / "actions").glob(f"**/action.{ext}")]
    )
    problems = [p for f in files for p in check_file(f, f.relative_to(root).as_posix())]
    if problems:
        print("ERROR: unpinned GitHub Actions refs (pin to a 40-char SHA with a '# vX.Y.Z' comment):")
        print("\n".join(problems))
        return 1
    print(f"workflow pins: {len(files)} files, every uses: ref pinned")
    return 0


if __name__ == "__main__":
    sys.exit(main())
