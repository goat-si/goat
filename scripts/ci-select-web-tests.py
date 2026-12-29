#!/usr/bin/env python3
"""Select bounded affected Web unit and browser tests for GOAT 2 `ci:train` PRs.

Maps changed repository paths (from two-dot `git diff --name-only HEAD^1 HEAD` or
explicit stdin/flags) to:
  1. `pr_web_shards`: matrix shards for `pr-web` (`build-desktop`, `unit-changed`,
     or the full 3-shard `unit-1-of-3..unit-3-of-3` matrix on infra/escalation).
  2. `unit_files`: `src/...` unit test paths (relative to `apps/web/`) for
     `vitest run --project unit --project unit-compiled --passWithNoTests`.
  3. `browser_files`: bounded `src/...` `*.browser.test.{ts,tsx}` paths for
     `vitest run --project browser --passWithNoTests`, always excluding
     `*.performance.browser.test.tsx` (`browser-perf`) so train runs stay fast.

Pure Python 3 stdlib (zero Node/pnpm/Vite startup), deterministic, and fail-open
to full suites on diff errors or web test-infrastructure changes.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys
from typing import Any

HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
ZERO_SHA = "0" * 40

MAX_CHANGED_UNIT_FILES = 150
MAX_CHANGED_BROWSER_FILES = 30

FULL_WEB_SHARDS = ["build-desktop", "unit-1-of-3", "unit-2-of-3", "unit-3-of-3"]

WEB_SRC_PREFIX = "apps/web/src/"
DESKTOP_NATIVE_HELPER_PREFIX = "apps/desktop/native/computer-use-helper/"

# Web/test infrastructure files that invalidate scoped selection -> full unit + browser suites.
WEB_INFRA_RE = re.compile(
    r"^(?:apps/web/(?:vitest\.config\.[cm]?[jt]s|vite\.config\.[cm]?[jt]s|vite-resolve\.[cm]?[jt]s|"
    r"vite-plugin-[^/]+\.[cm]?[jt]s|package\.json|tsconfig\.json)|"
    r"apps/web/src/test/(?:drainDeferredEditorDestroy|preloadWebLocale|registerWebCatalogGroups|"
    r"markdownHtmlParser\.setup|isolateBrowserStorage|exfilTrapCommands|stunListenerCommands)\.ts|"
    r"scripts/ci-select-web-tests\.py|"
    r"tsconfig\.base\.json|package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml)$"
)

UNIT_TEST_RE = re.compile(r"\.test\.[jt]sx?$")
BROWSER_TEST_RE = re.compile(r"\.browser\.test\.[jt]sx?$")
PERF_TEST_RE = re.compile(r"\.(?:perf\.test|performance\.browser\.test)\.[jt]sx?$")

# Static JS/TS/CSS import specifiers (including dynamic import(), vi.mock(), and CSS @import).
IMPORT_RE = re.compile(
    r"""(?:\bfrom\s+|\bimport\s*\(\s*|\bvi\.mock\s*\(\s*|@import\s+(?:url\s*\(\s*)?)['"]([^'"]+)['"]"""
)
SIDE_EFFECT_IMPORT_RE = re.compile(r"""^\s*import\s+['"]([^'"]+)['"]""", re.MULTILINE)

# Multi-directory namespaces where 2nd-level subfolder is the true feature boundary.
TWO_LEVEL_FEATURE_DIRS = frozenset({"components", "settings", "features", "slot-features", "artifacts"})

# Tests that inspect CSS/tokens via fs.readFileSync (invisible to static JS import graphs).
CSS_GUARD_UNIT_TESTS = (
    "src/appCssTokens.test.ts",
    "src/__tests__/recessedPrecisionGate.test.ts",
)
CSS_GUARD_BROWSER_TESTS = (
    "src/__tests__/recessedPrecisionGate.browser.test.tsx",
    "src/themeCss.browser.test.tsx",
    "src/themeImportCss.browser.test.tsx",
)

RESOLVE_EXTENSIONS = ("", ".ts", ".tsx", ".js", ".jsx", ".css", "/index.ts", "/index.tsx", "/index.js")


def compute_git_diff_paths(
    repo_root: pathlib.Path, event: str, before_sha: str
) -> tuple[list[str] | None, str | None]:
    def run_git(*git_args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["git", *git_args],
            cwd=repo_root,
            text=True,
            capture_output=True,
            check=False,
        )

    if event == "pull_request":
        if run_git("rev-parse", "--verify", "HEAD^1").returncode != 0:
            return None, "missing-head-parent"
        diff = run_git("-c", "core.quotepath=false", "diff", "--name-only", "HEAD^1", "HEAD")
        if diff.returncode != 0:
            return None, "git-diff-failed"
        return [line.strip() for line in diff.stdout.splitlines() if line.strip()], None

    if event == "push":
        if not HEX40_RE.match(before_sha) or before_sha == ZERO_SHA:
            return None, "no-before-sha"
        if run_git("cat-file", "-e", f"{before_sha}^{{commit}}").returncode != 0:
            fetched = run_git("fetch", "--no-tags", "--depth=1", "origin", before_sha)
            if fetched.returncode != 0:
                return None, "fetch-before-sha-failed"
        diff = run_git("-c", "core.quotepath=false", "diff", "--name-only", before_sha, "HEAD")
        if diff.returncode != 0:
            return None, "git-diff-failed"
        return [line.strip() for line in diff.stdout.splitlines() if line.strip()], None

    return None, f"unhandled-event:{event}"


def load_workspace_package_map(repo_root: pathlib.Path) -> dict[str, str]:
    """Map `packages/<dir>/` prefix to its npm package name (e.g. `@goat2/client`)."""
    mapping: dict[str, str] = {}
    packages_dir = repo_root / "packages"
    if not packages_dir.is_dir():
        return mapping
    for pkg_json in sorted(packages_dir.glob("*/package.json")):
        try:
            data = json.loads(pkg_json.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        name = data.get("name")
        if isinstance(name, str) and name.strip():
            rel_dir = f"packages/{pkg_json.parent.name}/"
            mapping[rel_dir] = name.strip()
    return mapping


def discover_web_files(web_root: pathlib.Path) -> tuple[set[str], list[str], list[str]]:
    """Return (all_src_rel_files, unit_tests, browser_tests) as `src/...` POSIX paths."""
    src_dir = web_root / "src"
    if not src_dir.is_dir():
        return set(), [], []
    all_files: set[str] = set()
    unit_tests: list[str] = []
    browser_tests: list[str] = []
    for path in sorted(src_dir.rglob("*")):
        if not path.is_file():
            continue
        rel = "src/" + path.relative_to(src_dir).as_posix()
        all_files.add(rel)
        if PERF_TEST_RE.search(rel):
            continue
        if BROWSER_TEST_RE.search(rel):
            browser_tests.append(rel)
        elif UNIT_TEST_RE.search(rel):
            unit_tests.append(rel)
    return all_files, unit_tests, browser_tests


def resolve_local_import(importer_rel: str, spec: str, all_files: set[str]) -> str | None:
    """Resolve `~/...` or relative import specifier to a `src/...` file in `all_files`."""
    if spec.startswith("~/"):
        base = "src/" + spec[2:]
    elif spec.startswith("./") or spec.startswith("../"):
        parent = pathlib.PurePosixPath(importer_rel).parent
        joined = parent / spec
        parts: list[str] = []
        for part in joined.parts:
            if part == "." or part == "":
                continue
            if part == "..":
                if not parts:
                    return None
                parts.pop()
            else:
                parts.append(part)
        base = "/".join(parts)
    else:
        return None

    # Strip query/hash suffixes (e.g. `?raw`, `?url`) and normalize `.js`/`.jsx` ESM specifiers to `.ts`/`.tsx`.
    base = base.split("?", 1)[0].split("#", 1)[0]
    candidates = [base]
    if base.endswith(".js"):
        candidates.extend([base[:-3] + ".ts", base[:-3] + ".tsx"])
    elif base.endswith(".jsx"):
        candidates.append(base[:-4] + ".tsx")
    for cand in candidates:
        for ext in RESOLVE_EXTENSIONS:
            full = cand + ext
            if full in all_files:
                return full
    return None


def build_reverse_import_graph(
    web_root: pathlib.Path, all_files: set[str]
) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    """Return (rev_local[target_src_rel] -> importers, pkg_importers[pkg_name] -> importers)."""
    rev_local: dict[str, set[str]] = {}
    pkg_importers: dict[str, set[str]] = {}
    for rel in sorted(all_files):
        if not rel.endswith((".ts", ".tsx", ".js", ".jsx", ".css")):
            continue
        try:
            text = (web_root / rel).read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        specs = set(IMPORT_RE.findall(text))
        specs.update(SIDE_EFFECT_IMPORT_RE.findall(text))
        for spec in specs:
            if spec.startswith("@goat2/"):
                parts = spec.split("/")
                if len(parts) >= 2:
                    pkg_name = f"{parts[0]}/{parts[1]}"
                    pkg_importers.setdefault(pkg_name, set()).add(rel)
                continue
            target = resolve_local_import(rel, spec, all_files)
            if target and target != rel:
                rev_local.setdefault(target, set()).add(rel)
    return rev_local, pkg_importers


def feature_key(src_rel: str) -> str | None:
    """Return feature directory key for a `src/...` path, or None for root-level `src/<file>`."""
    parts = pathlib.PurePosixPath(src_rel).parts
    # parts[0] == "src"
    if len(parts) <= 2:
        return None
    top = parts[1]
    if top == "__tests__":
        return None
    if top in TWO_LEVEL_FEATURE_DIRS and len(parts) >= 4:
        return f"src/{top}/{parts[2]}"
    return f"src/{top}"


def file_stem(src_rel: str) -> str:
    name = pathlib.PurePosixPath(src_rel).name
    stem = re.sub(r"(?:\.browser)?\.test\.[jt]sx?$", "", name)
    stem = re.sub(r"\.[jt]sx?$|\.css$", "", stem)
    return stem.lower()


def stems_match(test_stem: str, changed_stem: str) -> bool:
    if len(changed_stem) < 4 or len(test_stem) < 4:
        return test_stem == changed_stem
    return test_stem == changed_stem or test_stem.startswith(changed_stem) or changed_stem.startswith(test_stem)


def is_web_ui_path(path: str) -> bool:
    if path.startswith("apps/web/"):
        return True
    if path.startswith("apps/desktop/") and not path.startswith(DESKTOP_NATIVE_HELPER_PREFIX):
        return True
    if path.startswith("packages/"):
        return True
    return False


def is_desktop_path(path: str) -> bool:
    return path.startswith("apps/desktop/") and not path.startswith(DESKTOP_NATIVE_HELPER_PREFIX)


def select_web_tests(
    paths: list[str],
    repo_root: pathlib.Path,
    *,
    force_full: bool = False,
    max_unit: int = MAX_CHANGED_UNIT_FILES,
    max_browser: int = MAX_CHANGED_BROWSER_FILES,
) -> dict[str, Any]:
    normalized = [p.strip().removeprefix("./") for p in paths if p.strip()]
    web_root = repo_root / "apps" / "web"

    if force_full:
        return {
            "web_ui": True,
            "desktop_changed": True,
            "unit_mode": "full",
            "unit_files": [],
            "browser_mode": "full",
            "browser_files": [],
            "pr_web_shards": list(FULL_WEB_SHARDS),
            "pr_web_browser": True,
            "pr_web_browser_mode": "full",
            "reason": "forced-full",
        }

    if not normalized:
        return {
            "web_ui": True,
            "desktop_changed": True,
            "unit_mode": "full",
            "unit_files": [],
            "browser_mode": "full",
            "browser_files": [],
            "pr_web_shards": list(FULL_WEB_SHARDS),
            "pr_web_browser": True,
            "pr_web_browser_mode": "full",
            "reason": "empty-diff",
        }

    for path in normalized:
        if WEB_INFRA_RE.match(path):
            return {
                "web_ui": True,
                "desktop_changed": True,
                "unit_mode": "full",
                "unit_files": [],
                "browser_mode": "full",
                "browser_files": [],
                "pr_web_shards": list(FULL_WEB_SHARDS),
                "pr_web_browser": True,
                "pr_web_browser_mode": "full",
                "reason": f"infra:{path}",
            }

    web_ui_paths = [p for p in normalized if is_web_ui_path(p)]
    desktop_changed = any(is_desktop_path(p) for p in normalized)
    if not web_ui_paths:
        return {
            "web_ui": False,
            "desktop_changed": False,
            "unit_mode": "none",
            "unit_files": [],
            "browser_mode": "none",
            "browser_files": [],
            "pr_web_shards": ["build-desktop"],
            "pr_web_browser": False,
            "pr_web_browser_mode": "changed",
            "reason": "no-web-changes",
        }

    all_files, all_unit_tests, all_browser_tests = discover_web_files(web_root)
    unit_set = set(all_unit_tests)
    browser_set = set(all_browser_tests)
    rev_local, pkg_importers = build_reverse_import_graph(web_root, all_files)
    pkg_map = load_workspace_package_map(repo_root)

    # Track lowest (best) rank tier per candidate test: 1=direct, 2=1-hop import, 3=2-hop import, 4=dir/css/stem.
    unit_rank: dict[str, int] = {}
    browser_rank: dict[str, int] = {}

    def record(test_path: str, tier: int) -> None:
        if test_path in unit_set:
            if tier < unit_rank.get(test_path, 99):
                unit_rank[test_path] = tier
        elif test_path in browser_set:
            if tier < browser_rank.get(test_path, 99):
                browser_rank[test_path] = tier

    changed_web_src: list[str] = []
    changed_pkgs: set[str] = set()
    css_changed = False

    for path in web_ui_paths:
        if path.startswith(WEB_SRC_PREFIX):
            src_rel = "src/" + path[len(WEB_SRC_PREFIX):]
            if src_rel.endswith(".css"):
                css_changed = True
            changed_web_src.append(src_rel)
            if src_rel in unit_set or src_rel in browser_set:
                record(src_rel, 1)
            continue
        for prefix, pkg_name in pkg_map.items():
            if path.startswith(prefix):
                changed_pkgs.add(pkg_name)
                break

    # Tier 2 & 3: 1-hop and 2-hop static reverse importers for changed web files & packages.
    hop1_nodes: set[str] = set()
    for src_rel in changed_web_src:
        for importer in rev_local.get(src_rel, ()):
            hop1_nodes.add(importer)
            record(importer, 2)
    for pkg_name in changed_pkgs:
        for importer in pkg_importers.get(pkg_name, ()):
            hop1_nodes.add(importer)
            record(importer, 2)

    for node in hop1_nodes:
        for importer in rev_local.get(node, ()):
            record(importer, 3)

    # Tier 4: same-feature-directory tests, root-level stem matches (never wildcarding all root tests), and CSS guards.
    changed_feature_keys = {k for src_rel in changed_web_src if (k := feature_key(src_rel)) is not None}
    changed_dirs = {
        pathlib.PurePosixPath(src_rel).parent.as_posix()
        for src_rel in changed_web_src
        if pathlib.PurePosixPath(src_rel).parent.as_posix() != "src"
    }
    root_changed_stems: set[str] = set()
    for src_rel in changed_web_src:
        if pathlib.PurePosixPath(src_rel).parent.as_posix() == "src" and src_rel not in unit_set and src_rel not in browser_set:
            stem = file_stem(src_rel)
            if stem:
                root_changed_stems.add(stem)

    if changed_feature_keys or changed_dirs or root_changed_stems:
        for test_path in (*all_unit_tests, *all_browser_tests):
            test_parent = pathlib.PurePosixPath(test_path).parent.as_posix()
            if test_parent in changed_dirs:
                record(test_path, 4)
                continue
            fk = feature_key(test_path)
            if fk is not None and fk in changed_feature_keys:
                record(test_path, 4)
                continue
            if test_parent == "src" and root_changed_stems:
                tstem = file_stem(test_path)
                if any(stems_match(tstem, cstem) for cstem in root_changed_stems):
                    record(test_path, 4)

    if css_changed:
        for guard in CSS_GUARD_UNIT_TESTS:
            record(guard, 4)
        for guard in CSS_GUARD_BROWSER_TESTS:
            record(guard, 4)

    ordered_unit = sorted(unit_rank, key=lambda p: (unit_rank[p], p))
    ordered_browser = sorted(browser_rank, key=lambda p: (browser_rank[p], p))

    if len(ordered_unit) > max_unit:
        unit_mode = "full"
        unit_files: list[str] = []
        pr_web_shards = list(FULL_WEB_SHARDS)
    elif ordered_unit:
        unit_mode = "changed"
        unit_files = sorted(ordered_unit)
        pr_web_shards = ["build-desktop", "unit-changed"]
    else:
        unit_mode = "none"
        unit_files = []
        pr_web_shards = ["build-desktop"]

    browser_capped = False
    if ordered_browser:
        if len(ordered_browser) > max_browser:
            browser_capped = True
            browser_files = ordered_browser[:max_browser]
        else:
            browser_files = ordered_browser
        browser_mode = "changed"
        pr_web_browser = True
    else:
        browser_files = []
        browser_mode = "none"
        pr_web_browser = False

    reason_parts = [f"unit={unit_mode}({len(ordered_unit)})", f"browser={browser_mode}({len(browser_files)}"]
    if browser_capped:
        reason_parts[-1] += f"/{len(ordered_browser)} capped"
    reason_parts[-1] += ")"
    if desktop_changed:
        reason_parts.append("desktop")

    return {
        "web_ui": True,
        "desktop_changed": desktop_changed,
        "unit_mode": unit_mode,
        "unit_files": unit_files,
        "browser_mode": browser_mode,
        "browser_files": browser_files,
        "pr_web_shards": pr_web_shards,
        "pr_web_browser": pr_web_browser,
        "pr_web_browser_mode": "full" if browser_mode == "full" else "changed",
        "reason": " ".join(reason_parts),
    }


def validate_emitted_paths(paths: list[str]) -> list[str]:
    """Ensure every emitted Vitest path is a safe `src/...` path (never a CLI flag or multiline string)."""
    for p in paths:
        if not p.startswith("src/") or "\n" in p or "\r" in p:
            raise ValueError(f"unsafe web test path: {p!r}")
    return paths


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Select affected GOAT 2 Web unit & browser tests for ci:train.")
    parser.add_argument("--repo-root", default=".", help="Workspace root directory")
    parser.add_argument("--changed-file", action="append", default=[], help="Changed repo path")
    parser.add_argument("--changed-stdin", action="store_true", help="Read changed paths from stdin")
    parser.add_argument("--git-diff", action="store_true", help="Compute changed paths from git diff")
    parser.add_argument("--event", default="", help="GitHub event name for --git-diff")
    parser.add_argument("--before-sha", default="", help="GitHub push before SHA for --git-diff")
    parser.add_argument("--force-full", action="store_true", help="Force full Web unit + browser suites")
    parser.add_argument("--max-unit", type=int, default=MAX_CHANGED_UNIT_FILES)
    parser.add_argument("--max-browser", type=int, default=MAX_CHANGED_BROWSER_FILES)
    parser.add_argument("--format", choices=("json", "github-output"), default="json")
    parser.add_argument("--unit-files", action="store_true", help="Print selected unit test paths, one per line")
    parser.add_argument("--browser-files", action="store_true", help="Print selected browser test paths, one per line")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()

    if args.force_full:
        result = select_web_tests([], repo_root, force_full=True, max_unit=args.max_unit, max_browser=args.max_browser)
    else:
        changed: list[str] = list(args.changed_file)
        if args.changed_stdin:
            changed.extend(sys.stdin.read().splitlines())
        elif args.git_diff:
            diff_paths, diff_err = compute_git_diff_paths(repo_root, args.event, args.before_sha)
            if diff_err is not None or diff_paths is None:
                if args.unit_files or args.browser_files:
                    print(f"ci-select-web-tests: diff error: {diff_err or 'unknown'}", file=sys.stderr)
                    return 2
                result = {
                    "web_ui": True,
                    "desktop_changed": True,
                    "unit_mode": "full",
                    "unit_files": [],
                    "browser_mode": "full",
                    "browser_files": [],
                    "pr_web_shards": list(FULL_WEB_SHARDS),
                    "pr_web_browser": True,
                    "pr_web_browser_mode": "full",
                    "reason": f"diff-error:{diff_err or 'unknown'}",
                }
            else:
                changed.extend(diff_paths)
                result = select_web_tests(
                    changed, repo_root, force_full=False, max_unit=args.max_unit, max_browser=args.max_browser
                )
        else:
            result = select_web_tests(
                changed, repo_root, force_full=False, max_unit=args.max_unit, max_browser=args.max_browser
            )

    if args.unit_files:
        for p in validate_emitted_paths(result["unit_files"]):
            print(p)
        return 0
    if args.browser_files:
        for p in validate_emitted_paths(result["browser_files"]):
            print(p)
        return 0

    if args.format == "github-output":
        shards_json = json.dumps(result["pr_web_shards"], separators=(",", ":"))
        print(f"shards={shards_json}")
        print(f"pr_web_browser={'true' if result['pr_web_browser'] else 'false'}")
        print(f"pr_web_browser_mode={result['pr_web_browser_mode']}")
        print(f"unit_mode={result['unit_mode']}")
        print(f"browser_mode={result['browser_mode']}")
        print(f"reason={result['reason']}")
        return 0

    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
