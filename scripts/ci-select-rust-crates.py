#!/usr/bin/env python3
"""Select minimal affected Rust workspace crates for GOAT 2 fast PR/push CI.

Uses `cargo metadata --format-version 1 --no-deps --locked` to build the workspace
reverse-dependency graph (plus explicit cross-boundary `include_str!` edges) so
small Rust PRs compile/check only the affected crate closure instead of all 48
crates — critical on 4-vCPU `ubuntu-latest` runners used by contributor fork PRs.

Fail-open by design on changed-path diffs (any global manifest/toolchain/CI file,
deleted/unowned crate path, unknown non-Rust-free path, or diff failure falls back
to `--workspace`). Fail-closed on explicit `--crates <csv>` overrides (rejects
invalid syntax or unknown crate names with non-zero exit).
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import re
import subprocess
import sys
import tomllib
from typing import Any

CRATE_NAME_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
HEX40_RE = re.compile(r"^[0-9a-f]{40}$")
ZERO_SHA = "0" * 40

# Paths independent of `cargo fmt` / `cargo check` (mirrors .github/workflows/ci.yml
# and scripts/lane-merge.sh RUST_FREE + docs). Nested READMEs such as
# `crates/goat2-parity/README.md` are intentionally NOT matched because Rust tests
# embed them via `include_str!`.
RUST_FREE_RE = re.compile(
    r"^(apps/web/|apps/mobile-ios/|apps/mobile-android/|apps/desktop/src/|packages/(?:contracts|shared|pen-protocol)/|packages/goat2-client/|docs/|assets/|LICENSES/|"
    r"\.github/PULL_REQUEST_TEMPLATE\.md$|[^/]+\.md$|LICENSE$|NOTICE$)"
)

# Global Rust/CI files that always force a full `--workspace` check.
WORKSPACE_FALLBACK_RE = re.compile(
    r"^(?:Cargo\.toml|Cargo\.lock|rust-toolchain(?:\.toml)?|"
    r"\.cargo/.*|\.github/workflows/ci\.yml|"
    r"scripts/ci-select-rust-crates\.py|scripts/ci-rust-tests\.sh|scripts/ci-fast-check\.sh|scripts/ci-rustc-wrapper\.sh)$"
)

# Files whose modification warrants refreshing the hosted `ubuntu-latest` rust-cache
# on `push` to `goat2` so contributor fork PRs restore warm dependencies.
RUST_DEPS_CHANGED_RE = re.compile(
    r"^(?:Cargo\.toml|Cargo\.lock|rust-toolchain(?:\.toml)?|"
    r"\.cargo/.*|crates/[^/]+/Cargo\.toml)$"
)

# Non-crate paths embedded or consumed by specific workspace crates (`include_str!`
# or `CARGO_MANIFEST_DIR` contract checks). Order: specific prefixes/files first.
# The crates that read pen/: the host's Pen client, the phone's transport, and the goat2-pen-* crates. The vectors there were
# written by the Go node GOAT shipped until Phase 4c and are frozen.
PEN_HOST = ("goat2-host-mesh", "goat2-host", "goat2-mesh")
PEN_PHONE = (*PEN_HOST, "goat2-mobile-transport", "goat2-client-ffi")
PEN_PROTO, PEN_STORE, PEN_NET, PEN_DISCOVERY, PEN_NODE, PEN_RELAY, PEN_CLI = (
    "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net", "goat2-pen-discovery", "goat2-pen-node", "goat2-pen-relay",
    "goat2-pen-cli",
)
CROSS_BOUNDARY_PATH_CRATES: tuple[tuple[str, tuple[str, ...]], ...] = (
    # goat2-host-cli's build script packs the generated schemas and TypeScript for goat2 schema.
    ("packages/contracts-rs/", ("goat2-contracts", "goat2-host-cli")),
    # goat2-bot-face embeds the rig and replays the golden files, and the phone library carries both.
    ("packages/bot-face/rig/", ("goat2-bot-face", "goat2-client-ffi")),
    ("packages/bot-face/fixtures/", ("goat2-bot-face", "goat2-client-ffi")),
    ("packages/secret-redaction/", ("goat2-secret-redaction", "goat2-host-screen")),
    ("packages/browser-core/", ("goat2-host-screen",)),
    ("apps/server/", ("goat2-host-device",)),
    ("pen/conformance-vectors/host/", (PEN_PROTO, PEN_STORE, PEN_NET, PEN_DISCOVERY)),
    # 01-03 and 05 pin the shared proto modules (goat2-pen-proto, re-exported by the phone transport), 04 the race
    # plan in goat2-pen-net and the phone's pathrace.
    ("pen/conformance-vectors/", (*PEN_PHONE, PEN_PROTO, PEN_NET)),
    # mesh.json and owner.json pin the mesh store, stream.json the splice.
    ("pen/protocol/", (*PEN_PHONE, PEN_PROTO, PEN_STORE, PEN_NET)),
    # The Windows installer tests run pen/install/install.ps1.
    ("pen/install/", ("goat2-host-service",)),
    ("scripts/fetch-cua-driver.sh", ("goat2-host-cua",)),
    ("scripts/install-goat2-server.sh", ("goat2-host-service",)),
    ("scripts/install-goat2-server.ps1", ("goat2-host-service",)),
)

# PR test companions: a PR that touches the key crate also runs the tests of these crates, which PR shards would
# otherwise skip (they test touched crates only, without reverse dependencies). The phone transport's real-server
# harness lives in goat2-client-ffi.
PR_TEST_COMPANIONS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("goat2-mobile-transport", ("goat2-client-ffi",)),
    # goat2-host-screen compares its fenced hosts with blocked_hosts.rs.
    ("goat2-host-secrets", ("goat2-host-screen",)),
    # The tests of these crates run goat2-pen-rust as the live relay or daemon (goat2_pen_testkit::pen_binary, which
    # cargo metadata cannot show). goat2-pen-cli comes first: a crate added below for its harness does not pull its own.
    (PEN_CLI, ("goat2-mobile-transport", "goat2-client-ffi")),
    # The Rust Pen node is driven end to end by goat2-pen-cli's process-level harness (D8) and by the phone's.
    (PEN_NODE, (PEN_CLI, "goat2-mobile-transport", "goat2-client-ffi")),
    # So is the Rust relay (relay serve, and the P3-E load harness in goat2-pen-cli's tests); goat2-pen-net and
    # goat2-pen-node dial it.
    (PEN_RELAY, (PEN_CLI, PEN_NET, PEN_NODE, "goat2-mobile-transport", "goat2-client-ffi")),
    # The test peers themselves.
    (
        "goat2-pen-testkit",
        (PEN_STORE, PEN_NET, PEN_DISCOVERY, PEN_NODE, PEN_CLI, "goat2-mobile-transport", "goat2-client-ffi"),
    ),
)

# The same for one source folder: since gate X-1 goat2-pen-proto's src/pen/ holds the phone's identity, noise, wire,
# stream and login modules, which the phone's vector tests (goat2-mobile-transport tests/pen_conformance_vectors.rs)
# and its FFI harness still pin. Its host-only modules and the host vectors do not reach the phone.
PR_TEST_PATH_COMPANIONS: tuple[tuple[str, tuple[str, ...]], ...] = (
    # The address and label tables these read are checked where the host uses them.
    ("crates/goat2-secret-redaction/src/network.rs", ("goat2-host-screen",)),
    ("crates/goat2-secret-redaction/src/surfaces.rs", ("goat2-host-screen",)),
    ("crates/goat2-pen-proto/src/pen/", ("goat2-mobile-transport", "goat2-client-ffi")),
)

# Host integration test binaries pinned to specific contract/dispatch source files so PR shards run
# the matching goat2-host integration test whenever its contract source changes (#6675).
PR_TEST_HOST_IT_PATH_COMPANIONS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("crates/goat2-host-ports/src/mcp/control_extended.rs", ("mcp_control_extended",)),
    ("crates/goat2-host-mcp-dispatch/src/mcp/control_extended.rs", ("mcp_control_extended",)),
)

# Implicit cross-crate edges not declared in Cargo.toml (verified `include_str!`
# fixture embeds and wire-level parity runner).
IMPLICIT_REVERSE_DEPS: tuple[tuple[str, str], ...] = (
    ("goat2-screen-cell", "goat2-host-screen"),
    ("goat2-host", "goat2-host-core"),
    # include_str! of core/prompt_budget.json (goat2 doctor prompt-audit).
    ("goat2-host-core", "goat2-host-cli"),
    ("goat2-engine-acp", "goat2-host"),
    ("goat2-contracts", "goat2-parity"),
    ("goat2-host", "goat2-parity"),
)


def load_metadata(repo_root: pathlib.Path, metadata_path: str | None) -> dict[str, Any]:
    if metadata_path:
        return json.loads(pathlib.Path(metadata_path).read_text(encoding="utf-8"))
    raw = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=repo_root,
        text=True,
    )
    return json.loads(raw)


def load_toml_workspace(repo_root: pathlib.Path) -> dict[str, Any]:
    """Workspace packages and declared dependencies from Cargo.toml alone, without invoking cargo.

    The changes job plans PR check parts and test shards with this: it installs no Rust toolchain. The live test in
    scripts/ci-select-rust-crates.test.py checks it against cargo metadata.
    """
    root_manifest = tomllib.loads((repo_root / "Cargo.toml").read_text(encoding="utf-8"))
    workspace = root_manifest.get("workspace", {})
    excluded = {(repo_root / e).resolve() for e in workspace.get("exclude", [])}
    packages: list[dict[str, Any]] = []
    seen: set[pathlib.Path] = set()
    for member in workspace.get("members", []):
        for crate_dir in sorted(repo_root.glob(member)):
            manifest = crate_dir / "Cargo.toml"
            resolved = crate_dir.resolve()
            if resolved in excluded or resolved in seen or not manifest.is_file():
                continue
            seen.add(resolved)
            parsed = tomllib.loads(manifest.read_text(encoding="utf-8"))
            name = parsed.get("package", {}).get("name")
            if name:
                dep_names: set[str] = set()

                def collect(table: Any) -> None:
                    if not isinstance(table, dict):
                        return
                    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                        deps = table.get(section)
                        if isinstance(deps, dict):
                            for key, spec in deps.items():
                                pkg_name = spec.get("package", key) if isinstance(spec, dict) else key
                                dep_names.add(pkg_name)

                collect(parsed)
                for target_table in (parsed.get("target") or {}).values():
                    collect(target_table)
                packages.append({
                    "name": name,
                    "manifest_path": str(manifest.resolve()),
                    "dependencies": [{"name": dep} for dep in sorted(dep_names)],
                })
    return {"packages": packages, "workspace_root": str(repo_root.resolve())}


def build_workspace_graph(
    meta: dict[str, Any],
) -> tuple[dict[str, str], dict[str, set[str]]]:
    root = pathlib.Path(meta["workspace_root"]).resolve()
    crate_dirs: dict[str, str] = {}
    for pkg in meta["packages"]:
        manifest_dir = pathlib.Path(pkg["manifest_path"]).resolve().parent
        rel_dir = os.path.relpath(manifest_dir, root).replace(os.sep, "/")
        crate_dirs[pkg["name"]] = rel_dir

    ws_names = set(crate_dirs.keys())
    rdeps: dict[str, set[str]] = {name: set() for name in ws_names}
    for pkg in meta["packages"]:
        pkg_name = pkg["name"]
        for dep in pkg.get("dependencies", []):
            dep_name = dep.get("name")
            if dep_name in ws_names and dep_name != pkg_name:
                rdeps[dep_name].add(pkg_name)

    for src, dst in IMPLICIT_REVERSE_DEPS:
        if src in ws_names and dst in ws_names:
            rdeps[src].add(dst)

    return crate_dirs, rdeps


def expand_rdeps(seeds: set[str], rdeps: dict[str, set[str]]) -> list[str]:
    seen = set(seeds)
    stack = list(seeds)
    while stack:
        cur = stack.pop()
        for nxt in rdeps.get(cur, ()):
            if nxt not in seen:
                seen.add(nxt)
                stack.append(nxt)
    return sorted(seen)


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


def select_from_explicit_crates(
    raw_crates: str,
    ws_names: set[str],
    rdeps: dict[str, set[str]],
    include_rdeps: bool,
) -> dict[str, Any]:
    tokens = [t.strip() for t in re.split(r"[,\s]+", raw_crates) if t.strip()]
    if not tokens:
        raise ValueError("explicit --crates list is empty")

    invalid_syntax = [t for t in tokens if not CRATE_NAME_RE.match(t)]
    if invalid_syntax:
        raise ValueError(f"invalid crate name syntax: {', '.join(invalid_syntax)}")

    unknown = sorted({t for t in tokens if t not in ws_names})
    if unknown:
        raise ValueError(f"unknown workspace crate(s): {', '.join(unknown)}")

    touched = sorted(set(tokens))
    crates = expand_rdeps(set(touched), rdeps) if include_rdeps else touched
    check_args = [arg for c in crates for arg in ("-p", c)]
    return {
        "rust": True,
        "mode": "scoped",
        "crates": crates,
        "touched": touched,
        "check_args": check_args,
        "rust_deps_changed": False,
        "reason": "explicit-crates",
    }


def select_from_changed_paths(
    paths: list[str],
    crate_dirs: dict[str, str],
    rdeps: dict[str, set[str]],
    force_workspace: bool,
    include_rdeps: bool,
) -> dict[str, Any]:
    normalized = [p.strip().removeprefix("./") for p in paths if p.strip()]
    if not normalized:
        return {
            "rust": True,
            "mode": "workspace",
            "crates": sorted(crate_dirs.keys()),
            "touched": [],
            "check_args": ["--workspace"],
            "rust_deps_changed": False,
            "reason": "empty-diff",
        }

    ws_names = set(crate_dirs.keys())
    dir_items = sorted(crate_dirs.items(), key=lambda kv: len(kv[1]), reverse=True)
    touched: set[str] = set()
    fallback_reasons: list[str] = []
    rust_deps_changed = False

    for path in normalized:
        if RUST_DEPS_CHANGED_RE.match(path):
            rust_deps_changed = True

        if WORKSPACE_FALLBACK_RE.match(path):
            fallback_reasons.append(f"global:{path}")
            continue

        if RUST_FREE_RE.match(path):
            continue

        matched_crate = False
        for name, rel_dir in dir_items:
            if path == rel_dir or path.startswith(rel_dir + "/"):
                touched.add(name)
                matched_crate = True
                break
        if matched_crate:
            # The rich client compiles the GenUI source without the contract schema derives.
            if path.startswith("crates/goat2-contracts/src/genui/") and "goat2-client-rich" in ws_names:
                touched.add("goat2-client-rich")
            continue

        if path.startswith("crates/"):
            fallback_reasons.append(f"unowned-crate:{path}")
            continue

        matched_boundary = False
        for prefix, mapped in CROSS_BOUNDARY_PATH_CRATES:
            if (prefix.endswith("/") and path.startswith(prefix)) or path == prefix:
                for crate in mapped:
                    if crate in ws_names:
                        touched.add(crate)
                matched_boundary = True
                break
        if matched_boundary:
            continue

        fallback_reasons.append(f"unmapped:{path}")

    touched_sorted = sorted(touched)
    if force_workspace:
        fallback_reasons.insert(0, "forced-workspace")

    if fallback_reasons:
        return {
            "rust": True,
            "mode": "workspace",
            "crates": sorted(ws_names),
            "touched": touched_sorted,
            "check_args": ["--workspace"],
            "rust_deps_changed": rust_deps_changed,
            "reason": fallback_reasons[0],
        }

    if not touched_sorted:
        return {
            "rust": False,
            "mode": "none",
            "crates": [],
            "touched": [],
            "check_args": [],
            "rust_deps_changed": rust_deps_changed,
            "reason": "rust-free",
        }

    crates = expand_rdeps(touched, rdeps) if include_rdeps else touched_sorted
    if len(crates) >= len(ws_names):
        return {
            "rust": True,
            "mode": "workspace",
            "crates": sorted(ws_names),
            "touched": touched_sorted,
            "check_args": ["--workspace"],
            "rust_deps_changed": rust_deps_changed,
            "reason": "full-closure",
        }

    return {
        "rust": True,
        "mode": "scoped",
        "crates": crates,
        "touched": touched_sorted,
        "check_args": [arg for c in crates for arg in ("-p", c)],
        "rust_deps_changed": rust_deps_changed,
        "reason": f"scoped:{len(crates)}/{len(ws_names)}",
    }


# PR opt-in Rust tests (label ci:rust-test) run in the buckets of the lane=full rust-tests job (scripts/ci-rust-tests.sh),
# but only for the crates the PR touched. These rules mirror that script's family(); the live test in
# scripts/ci-select-rust-crates.test.py checks every crate and goat2-host test target against its --print output.
HOST_CRATE = "goat2-host"
HOST_BIN_CRATES = ("goat2-parity",)
SMOKE_SHARD = "smoke"
SHARD_ORDER = ("core", "engines", "host-crates", "host-lib")


def host_it_total(workflow_text: str) -> int:
    """n of the host-it-<i>-of-<n> shards in ci.yml's rust-tests matrix."""
    parts = workflow_text.split("\n  rust-tests:\n", 1)
    job = parts[1].split("\n  rust:\n", 1)[0] if len(parts) == 2 else ""
    totals = {int(n) for n in re.findall(r"\bhost-it-\d+-of-(\d+)\b", job)}
    if len(totals) != 1:
        raise ValueError(f"rust-tests matrix needs host-it-<i>-of-<n> shards for one n, found totals {sorted(totals)}")
    return totals.pop()


def crate_bucket(name: str) -> str:
    if name == HOST_CRATE or name in HOST_BIN_CRATES:
        return HOST_CRATE
    if name.startswith("goat2-host-"):
        return "host-crates"
    if name.startswith("goat2-engine-"):
        return "engines"
    return "core"


def host_test_targets(tests_dir: pathlib.Path) -> list[str]:
    """goat2-host integration test targets as Cargo auto-discovers them: tests/<x>.rs and tests/<x>/main.rs."""
    if not tests_dir.is_dir():
        return []
    names = {p.stem for p in tests_dir.glob("*.rs")}
    names |= {p.parent.name for p in tests_dir.glob("*/main.rs")}
    return sorted(names)


def host_targets_for_path(rel: str, tests_dir: pathlib.Path, targets: list[str]) -> list[str]:
    """Integration test targets a changed path under goat2-host/tests/ affects (rel is relative to tests/)."""
    head, _, rest = rel.partition("/")
    if not rest:
        stem = head.removesuffix(".rs")
        if head.endswith(".rs"):
            # A deleted target has nothing left to run.
            return [stem] if stem in targets else []
        return list(targets)
    hit = {head} & set(targets)
    # Shared folders: modules (mod <dir>; / #[path = "<dir>/..."]) and fixtures (include_str!("<dir>/...")).
    module_re = re.compile(rf"\bmod\s+{re.escape(head)}\s*;|\"{re.escape(head)}/")
    for target in targets:
        source = tests_dir / f"{target}.rs"
        if not source.is_file():
            source = tests_dir / target / "main.rs"
        if source.is_file() and module_re.search(source.read_text(encoding="utf-8", errors="replace")):
            hit.add(target)
    if hit:
        return sorted(hit)
    # Nothing names the file: run every target unless the file is gone.
    return list(targets) if (tests_dir / rel).exists() else []


def plan_pr_rust_tests(
    paths: list[str],
    crate_dirs: dict[str, str],
    rdeps: dict[str, set[str]],
    repo_root: pathlib.Path,
    host_it_n: int,
    include_host_it: bool = False,
) -> dict[str, list[str]]:
    """Cargo commands per PR test shard, for the touched crates only (no reverse dependencies)."""
    touched = select_from_changed_paths(paths, crate_dirs, rdeps, force_workspace=False, include_rdeps=False)["touched"]
    changed = [p.strip().removeprefix("./") for p in paths]
    for prefix, companions in PR_TEST_PATH_COMPANIONS:
        if any(path.startswith(prefix) for path in changed):
            touched = sorted(set(touched) | {c for c in companions if c in crate_dirs})
    for key, companions in PR_TEST_COMPANIONS:
        if key in touched:
            touched = sorted(set(touched) | {c for c in companions if c in crate_dirs})
    buckets: dict[str, list[str]] = {}
    host_lib = False
    host_tests: set[str] = set()
    host_bin_crates: list[str] = []
    host_dir = crate_dirs.get(HOST_CRATE)
    tests_dir = repo_root / host_dir / "tests" if host_dir else repo_root / "missing"
    targets = host_test_targets(tests_dir)
    if include_host_it:
        host_tests.update(targets)
    for prefix, it_targets in PR_TEST_HOST_IT_PATH_COMPANIONS:
        if any(path == prefix or path.startswith(prefix) for path in changed):
            host_tests.update(t for t in it_targets if t in targets)
    for name in touched:
        bucket = crate_bucket(name)
        if name in HOST_BIN_CRATES:
            host_bin_crates.append(name)
        elif bucket != HOST_CRATE:
            buckets.setdefault(bucket, []).append(name)
    if HOST_CRATE in touched:
        prefix = f"{host_dir}/tests/"
        host_paths = [p.strip().removeprefix("./") for p in paths]
        for path in host_paths:
            if path.startswith(prefix):
                host_tests.update(host_targets_for_path(path[len(prefix):], tests_dir, targets))
            elif path == host_dir or path.startswith(f"{host_dir}/"):
                host_lib = True
        # Touched through a mapped non-crate path (pen/): its library tests.
        if not any(p == host_dir or p.startswith(f"{host_dir}/") for p in host_paths):
            host_lib = True

    plan: dict[str, list[str]] = {}
    for shard in ("core", "engines", "host-crates"):
        if shard in buckets:
            args = " ".join(f"-p {c}" for c in sorted(buckets[shard]))
            plan[shard] = [f"cargo test --locked --no-fail-fast {args}"]
    if host_lib:
        plan["host-lib"] = [f"cargo test --locked --no-fail-fast -p {HOST_CRATE} --lib"]
    for i in range(1, host_it_n + 1):
        mine = [t for k, t in enumerate(targets) if k % host_it_n + 1 == i and t in host_tests]
        cmds = [f"cargo test --locked --no-fail-fast -p {HOST_CRATE} " + " ".join(f"--test {t}" for t in mine)] if mine else []
        if i == 1 and host_bin_crates:
            # As in host-it-1 of lane=full: these crates' tests run target/debug/goat2-host.
            cmds.append(f"cargo build --locked -p {HOST_CRATE} --bins")
            cmds.append("cargo test --locked --no-fail-fast " + " ".join(f"-p {c}" for c in sorted(host_bin_crates)))
        if cmds:
            plan[f"host-it-{i}-of-{host_it_n}"] = cmds
    if not plan:
        # Cargo.lock, toolchain or CI-only Rust changes: one quick crate proves the workspace still builds and tests.
        plan[SMOKE_SHARD] = ["cargo test --locked --no-fail-fast -p goat2-contracts"]
    return plan


# Fast Rust check and Fast Windows Rust check split their targets over parallel jobs (ci.yml fast-rust, fast-rust-more and
# the Windows pair). goat2-contracts, goat2-host-core, goat2-host-mcp-dispatch and goat2-host build one after the other, so
# a job that needs goat2-host has idle cores for most of its time and starts its tests late.
# - "crates": the goat2-host-* crates up to goat2-host-core, and the client, phone and Pen crates goat2-host does not use.
# - "other": the crates built on goat2-host-core, and the crates below goat2-host outside goat2-host-*.
# - "host-1" and "host-2": goat2-host, each with half of its integration tests.
# - "contracts": the tests of goat2-contracts, only when that crate is selected (--check-parts).
# A part is up to two cargo check commands, one after the other. The library and the unit tests of goat2-contracts take
# about 7 GB of memory each, and checking both at once got the compiler killed on a 16 GB machine. So the first command of
# "contracts" checks one small test, which builds the library, and the second one the rest.
# Together the parts check exactly the targets of cargo check --all-targets (scripts/ci-fast-check.test.py).
# Timings: docs/design/devlog/2026-12-27-ci-fast-rust-under-10m.md.
CHECK_HOST_PARTS = ("host-1", "host-2")
CHECK_PARTS = ("crates", "other", *CHECK_HOST_PARTS, "contracts")
HOST_CORE_CRATE = "goat2-host-core"
CONTRACTS_CRATE = "goat2-contracts"
LIB_KINDS = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}
# Source bytes that take about as long to check as starting one more test target.
CHECK_TARGET_BASE_WEIGHT = 8000


def rust_source_bytes(path: pathlib.Path) -> int:
    files = path.rglob("*.rs") if path.is_dir() else [path]
    return sum(f.stat().st_size for f in files if f.is_file())


def other_part_crates(meta: dict[str, Any]) -> set[str]:
    """Crates of the part "other", from the real dependencies only (not IMPLICIT_REVERSE_DEPS)."""
    deps: dict[str, set[str]] = {pkg["name"]: set() for pkg in meta["packages"]}
    rdeps: dict[str, set[str]] = {name: set() for name in deps}
    for pkg in meta["packages"]:
        for dep in pkg.get("dependencies", []):
            # A dev-dependency delays only the tests of its crate.
            if dep.get("name") in deps and dep.get("kind") != "dev":
                deps[pkg["name"]].add(dep["name"])
                rdeps[dep["name"]].add(pkg["name"])
    above_core = set(expand_rdeps({HOST_CORE_CRATE}, rdeps)) if HOST_CORE_CRATE in deps else set()
    below_host = set(expand_rdeps({HOST_CRATE}, deps)) if HOST_CRATE in deps else set()
    other = above_core | {name for name in below_host if not name.startswith(f"{HOST_CRATE}-")}
    return other - {HOST_CORE_CRATE, HOST_CRATE, CONTRACTS_CRATE}


CHECK_TARGET_SCOPES = ("all-targets", "lib-bins")


def needed_check_parts(crates: list[str], target_scope: str = "all-targets") -> list[str]:
    """The parts ci.yml starts beside "crates".

    In `lib-bins` mode (Stage 1 normal PRs), `fast-rust` checks `--lib --bins` for every selected crate in a single
    runner so `fast-rust-more` starts 0 extra runners. In `all-targets` mode (`ci:train`, `ci:rust-full`, `ci:full`,
    `push`, `workflow_dispatch`), only changes reaching goat2-contracts select "contracts".
    """
    if target_scope == "lib-bins":
        return []
    return [part for part in CHECK_PARTS[1:] if part != "contracts" or CONTRACTS_CRATE in crates]


def plan_check_parts(
    crates: list[str],
    meta: dict[str, Any],
    target_scope: str = "all-targets",
) -> dict[str, dict[str, str]]:
    """Arguments of the two cargo check commands of each part, first_args and second_args. An empty one runs nothing.

    In `lib-bins` mode (Stage 1 normal PRs), part "crates" checks `--lib --bins` for every selected crate in one
    command (omitting integration test binaries and cfg(test) targets, which Stage 2 `ci:train` checks via full
    `all-targets` mode). In `all-targets` mode, the host parts name their integration tests because `--all-targets`
    cannot be split; `--profile test` checks the library and binaries of goat2-host with cfg(test), and the second
    command checks them without it.
    """
    packages = {pkg["name"]: pkg for pkg in meta["packages"]}
    parts = {name: {"first_args": "", "second_args": ""} for name in CHECK_PARTS}
    if target_scope == "lib-bins":
        if crates:
            if len(crates) >= len(packages):
                parts["crates"]["first_args"] = "--workspace --lib --bins"
            else:
                parts["crates"]["first_args"] = "--lib --bins " + " ".join(f"-p {c}" for c in crates)
        return parts

    in_other = other_part_crates(meta)
    for name in ("crates", "other"):
        group = [c for c in crates if c not in (HOST_CRATE, CONTRACTS_CRATE) and (c in in_other) == (name == "other")]
        if group:
            parts[name]["first_args"] = "--all-targets " + " ".join(f"-p {c}" for c in group)
    if CONTRACTS_CRATE in crates:
        small_test = min(t["name"] for t in packages[CONTRACTS_CRATE]["targets"] if "test" in t["kind"])
        parts["contracts"]["first_args"] = f"-p {CONTRACTS_CRATE} --test {small_test}"
        parts["contracts"]["second_args"] = f"--all-targets -p {CONTRACTS_CRATE}"
    if HOST_CRATE not in crates:
        return parts

    # Heaviest test first into the lighter part.
    weighted: list[tuple[int, str]] = []
    for target in packages[HOST_CRATE]["targets"]:
        if "test" in target["kind"]:
            source = pathlib.Path(target["src_path"])
            source = source.parent if source.name == "main.rs" else source
            weighted.append((CHECK_TARGET_BASE_WEIGHT + rust_source_bytes(source), target["name"]))
    loads = {name: 0 for name in CHECK_HOST_PARTS}
    tests: dict[str, list[str]] = {name: [] for name in CHECK_HOST_PARTS}
    for weight, test in sorted(weighted, key=lambda item: (-item[0], item[1])):
        part = min(CHECK_HOST_PARTS, key=lambda name: loads[name])
        loads[part] += weight
        tests[part].append(test)
    for name in CHECK_HOST_PARTS:
        flags = [f"--test {t}" for t in sorted(tests[name])]
        parts[name]["first_args"] = " ".join(["--profile test", f"-p {HOST_CRATE}", *flags])
    # The library and the binaries of goat2-host themselves are small, so one part checks them.
    parts[CHECK_HOST_PARTS[0]]["first_args"] += " --lib --bins"
    parts[CHECK_HOST_PARTS[0]]["second_args"] = f"-p {HOST_CRATE} --lib --bins --examples --benches"
    return parts


def format_output(result: dict[str, Any], fmt: str) -> str:
    if fmt == "json":
        return json.dumps(result, sort_keys=True)
    if fmt == "github-output":
        lines = [
            f"rust={'true' if result['rust'] else 'false'}",
            f"mode={result['mode']}",
            f"crates={' '.join(result['crates'])}",
            f"touched={' '.join(result['touched'])}",
            f"check_args={' '.join(result['check_args'])}",
            f"rust_deps_changed={'true' if result['rust_deps_changed'] else 'false'}",
            f"reason={result['reason']}",
        ]
        lines += [f"{key}={result[key]}" for key in ("first_args", "second_args") if key in result]
        return "\n".join(lines)
    raise ValueError(f"unsupported format: {fmt}")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Select affected GOAT 2 Rust crates for CI.")
    parser.add_argument("--repo-root", default=".", help="Workspace root directory")
    parser.add_argument("--metadata", help="Optional precomputed cargo metadata JSON file")
    parser.add_argument("--changed-file", action="append", default=[], help="Changed repo path")
    parser.add_argument("--changed-stdin", action="store_true", help="Read changed paths from stdin")
    parser.add_argument("--git-diff", action="store_true", help="Compute changed paths from git diff")
    parser.add_argument("--event", default="", help="GitHub event name for --git-diff")
    parser.add_argument("--before-sha", default="", help="GitHub push before SHA for --git-diff")
    parser.add_argument("--crates", default=None, help="Explicit CSV crate override (fail-closed)")
    parser.add_argument("--force-workspace", action="store_true", help="Force --workspace check")
    parser.add_argument("--include-rdeps", dest="include_rdeps", action="store_true", default=None)
    parser.add_argument("--no-rdeps", dest="include_rdeps", action="store_false")
    parser.add_argument("--format", choices=("json", "github-output"), default="json")
    parser.add_argument(
        "--check-part",
        choices=CHECK_PARTS,
        help="Also print the cargo check arguments of one part of the Fast Rust checks (first_args and second_args)",
    )
    parser.add_argument(
        "--check-parts",
        action="store_true",
        help="Print the parts of the Fast Rust checks to start beside crates (JSON array); reads Cargo.toml, no cargo",
    )
    parser.add_argument(
        "--target-scope",
        choices=CHECK_TARGET_SCOPES,
        default="all-targets",
        help="Target scope for --check-part / --check-parts: all-targets (default; ci:train/push/full) or lib-bins (Stage 1 single-runner fast check)",
    )
    parser.add_argument(
        "--pr-shards",
        action="store_true",
        help="Print the PR opt-in Rust test shards (JSON array) for the changed paths; reads Cargo.toml, no cargo",
    )
    parser.add_argument(
        "--pr-shard",
        default=None,
        help="Print the cargo commands of one PR opt-in Rust test shard, one per line; reads Cargo.toml, no cargo",
    )
    parser.add_argument(
        "--include-host-it",
        action="store_true",
        help="Include all goat2-host integration test shards (host-it-1..n) in the PR test plan (ci:rust-full)",
    )
    parser.add_argument("--workflow", default=".github/workflows/ci.yml", help="ci.yml whose rust-tests matrix sets n")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()
    if args.pr_shards or args.pr_shard is not None:
        return pr_main(args, repo_root)
    try:
        # The changes job plans the parts with --check-parts and installs no Rust.
        meta = load_toml_workspace(repo_root) if args.check_parts else load_metadata(repo_root, args.metadata)
        crate_dirs, rdeps = build_workspace_graph(meta)
    except Exception as exc:
        # A part cannot be planned without the crate list, and an empty one must not pass as a green check.
        if args.crates is not None or args.check_part is not None or args.check_parts:
            print(f"ci-select-rust-crates: metadata error: {exc}", file=sys.stderr)
            return 2
        fallback = {
            "rust": True,
            "mode": "workspace",
            "crates": [],
            "touched": [],
            "check_args": ["--workspace"],
            "rust_deps_changed": False,
            "reason": f"metadata-error:{type(exc).__name__}",
        }
        print(format_output(fallback, args.format))
        return 0

    def show(result: dict[str, Any]) -> None:
        if args.check_part is not None:
            result = {**result, **plan_check_parts(result["crates"], meta, target_scope=args.target_scope)[args.check_part]}
        if args.check_parts:
            print(json.dumps(needed_check_parts(result["crates"], target_scope=args.target_scope), separators=(",", ":")))
        else:
            print(format_output(result, args.format))

    if args.crates is not None:
        include_rdeps = False if args.include_rdeps is None else args.include_rdeps
        try:
            result = select_from_explicit_crates(
                args.crates, set(crate_dirs.keys()), rdeps, include_rdeps
            )
        except ValueError as exc:
            print(f"ci-select-rust-crates: {exc}", file=sys.stderr)
            return 2
        show(result)
        return 0

    changed: list[str] = list(args.changed_file)
    if args.changed_stdin:
        changed.extend(sys.stdin.read().splitlines())
    elif args.git_diff:
        diff_paths, diff_err = compute_git_diff_paths(repo_root, args.event, args.before_sha)
        if diff_err is not None or diff_paths is None:
            result = {
                "rust": True,
                "mode": "workspace",
                "crates": sorted(crate_dirs.keys()),
                "touched": [],
                "check_args": ["--workspace"],
                "rust_deps_changed": False,
                "reason": diff_err or "diff-error",
            }
            show(result)
            return 0
        changed.extend(diff_paths)

    include_rdeps = True if args.include_rdeps is None else args.include_rdeps
    result = select_from_changed_paths(
        changed,
        crate_dirs,
        rdeps,
        force_workspace=args.force_workspace,
        include_rdeps=include_rdeps,
    )
    show(result)
    return 0


def pr_main(args: argparse.Namespace, repo_root: pathlib.Path) -> int:
    """--pr-shards / --pr-shard: fail-closed (a wrong plan must not pass as a green opt-in run)."""
    try:
        meta = load_metadata(repo_root, args.metadata) if args.metadata else load_toml_workspace(repo_root)
        crate_dirs, rdeps = build_workspace_graph(meta)
        workflow = pathlib.Path(args.workflow)
        host_it_n = host_it_total((workflow if workflow.is_absolute() else repo_root / workflow).read_text(encoding="utf-8"))
    except (OSError, ValueError, KeyError, tomllib.TOMLDecodeError) as exc:
        print(f"ci-select-rust-crates: PR shard plan: {exc}", file=sys.stderr)
        return 2
    changed: list[str] = list(args.changed_file)
    if args.changed_stdin:
        changed.extend(sys.stdin.read().splitlines())
    elif args.git_diff:
        diff_paths, diff_err = compute_git_diff_paths(repo_root, args.event, args.before_sha)
        if diff_err is not None or diff_paths is None:
            print(f"ci-select-rust-crates: PR shard plan: {diff_err or 'diff-error'}", file=sys.stderr)
            return 2
        changed.extend(diff_paths)
    plan = plan_pr_rust_tests(
        changed,
        crate_dirs,
        rdeps,
        repo_root,
        host_it_n,
        include_host_it=args.include_host_it,
    )
    if args.pr_shard is None:
        print(json.dumps(list(plan), separators=(",", ":")))
        return 0
    if args.pr_shard not in plan:
        print(f"ci-select-rust-crates: no touched crates in PR shard {args.pr_shard}", file=sys.stderr)
        return 2
    print("\n".join(plan[args.pr_shard]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
