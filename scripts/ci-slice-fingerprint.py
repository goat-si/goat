#!/usr/bin/env python3
"""Content-addressed SHA-256 input fingerprinter for GOAT 2 PR CI slices.

Computes deterministic, rebase-proof and merge-proof input fingerprints from git
blob/tree hashes (`git ls-tree -r -z <ref>` + `git cat-file --batch`) so
PR slices can safely skip spawning runners when an identical input set
already passed on the same PR.

Pure Python 3 stdlib (zero Rust/Node/pnpm startup), read-only against the git
object store, and strictly fail-open on any ambiguity or missing git object.
"""

from __future__ import annotations

import argparse
import fnmatch
import functools
import hashlib
import importlib.util
import json
import pathlib
import posixpath
import re
import subprocess
import sys
import tomllib
from typing import Any, Iterable

SCHEMA_VERSION = "v1"
FINGERPRINT_HEX_LEN = 40

CI_WORKFLOW_PATH = ".github/workflows/ci.yml"
WIRE_BUDGET = "scripts/metrics/wire/budgets.json"
FAST_RUST_JOBS = {
    "fast-rust": "fast-rust", "fast-rust-more": "fast-rust-more",
    "fast-windows-rust": "fast-windows", "fast-windows-rust-more": "fast-windows-more",
}

COMMON_SLICE_PATHS: tuple[str, ...] = (
    "scripts/ratchets.json",
    ".github/actions/prepare-runner-env/action.yml",
    "scripts/ci-runner-env.sh",
    "scripts/ci-lidge-target-cache.sh",
)

TRUST_SCRIPT_PATHS: tuple[str, ...] = (
    "scripts/ci-select-rust-crates.py",
    "scripts/ci-select-web-tests.py",
    "scripts/ci-slice-fingerprint.py",
    "scripts/ci-slice-reuse.py",
)

# Paths whose modification by a prior PR commit could forge a slice proof if
# reverted in a later commit. Used both in forward fingerprints and in
# ci-slice-reuse.py's tamper-then-revert check.
GUARDED_TRUST_PREFIXES: tuple[str, ...] = (
    CI_WORKFLOW_PATH,
    ".github/workflows/wire-budget.yml",
    ".github/actions/setup-cargo-xwin/",
    "scripts/ci-fast-check.sh",
    "scripts/ci-rustc-wrapper.sh",
    "scripts/ci-select-rust-crates.py",
    "scripts/ci-select-web-tests.py",
    "scripts/ci-slice-fingerprint.py",
    "scripts/ci-slice-reuse.py",
    ".github/actions/prepare-runner-env/",
    "scripts/ci-runner-env.sh",
    "scripts/ci-lidge-target-cache.sh",
)

RUST_SELECTOR_PATH = "scripts/ci-select-rust-crates.py"
RUST_SELECTOR_CHECK_PARTS_MARKER = "# Fast Rust check and Fast Windows Rust check"

RUST_GLOBAL_PATHS: tuple[str, ...] = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
    "clippy.toml",
    ".clippy.toml",
    "scripts/ci-rust-tests.sh",
)
RUST_GLOBAL_PREFIXES: tuple[str, ...] = (".cargo/",)

PNPM_GLOBAL_PATHS: tuple[str, ...] = (
    "package.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "tsconfig.base.json",
)
PNPM_GLOBAL_PREFIXES: tuple[str, ...] = ("patches/",)

# Crates that depend implicitly on another workspace crate at build or test time
# (compile-time include_str!, runtime binary builds, or Cargo [[bin]] path links).
# Direction: (dependent_crate, dependency_crate).
IMPLICIT_FORWARD_DEPS: tuple[tuple[str, str], ...] = (
    ("goat2-host-screen", "goat2-screen-cell"),
    ("goat2-host-core", "goat2-host"),
    ("goat2-host-cli", "goat2-host-core"),
    ("goat2-host", "goat2-engine-acp"),
    ("goat2-host", "goat2-engine-claude"),
    ("goat2-parity", "goat2-contracts"),
    ("goat2-parity", "goat2-host"),
    # crates/goat2-pen-testkit/src/pen_binary.rs builds goat2-pen-cli at test runtime.
    ("goat2-pen-testkit", "goat2-pen-cli"),
)

# Crates whose tests walk broad repository directories via CARGO_MANIFEST_DIR.
# Applied whenever the crate itself is in the shard's tested crates.
CRATE_TEST_SCAN_PREFIXES: dict[str, tuple[str, ...]] = {
    "goat2-host-core": ("crates/",),
    "goat2-host-testkit": ("crates/",),
    "goat2-host-ws": ("crates/",),
    "goat2-host-assets": ("apps/web/src/", "packages/goat2-client/src/shared/themePalettes.ts"),
    "goat2-phone": ("apps/mobile-ios/Configs/", "apps/mobile-android/app/build.gradle.kts"),
    "goat2-host-skills": (
        "crates/goat2-contracts/src/",
        "crates/goat2-host-cua/src/",
        "crates/goat2-host-device/src/",
        "crates/goat2-host-mcp-catalog/src/",
        "crates/goat2-host-mcp-dispatch/src/",
        "crates/goat2-host-ports/src/",
        "crates/goat2-host-screen/src/",
        "crates/goat2-phone/src/",
        "crates/goat2-screen-cell/src/",
    ),
}

# Cross-boundary paths outside a crate's own directory read at compile or test time
# (build.rs, CARGO_MANIFEST_DIR, external path deps excluded from workspace members).
# Static include_str!/include_bytes! paths are ALSO discovered automatically below.
CRATE_EXTERNAL_INPUTS: dict[str, tuple[str, ...]] = {
    "goat2-bot-face": ("packages/bot-face/rig/", "packages/bot-face/fixtures/"),
    "goat2-client-core": (
        "crates/goat2-contracts/src/subscribe/",
        "crates/goat2-contracts/tests/fixtures/",
        "crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json",
        "crates/goat2-host-ws/src/ws/phone_device_preview.rs",
        "packages/goat2-client/fixtures/golden/",
        "packages/goat2-client/src/botNotifyDedup.parity.json",
        "packages/goat2-client/src/remoteCommandGates.ts",
    ),
    "goat2-client-ffi": (
        "crates/goat2-client-core/tests/fixtures/",
        "crates/goat2-contracts/tests/fixtures/",
        "crates/goat2-mobile-transport/tests/fixtures/",
        "crates/goat2-pen-proto/src/secret_seal/",
        "native/goat-pen-rs/scripts/build-goat-pen-rs.sh",
    ),
    "goat2-client-markdown": ("packages/shared/src/artifactLinks.vectors.json",),
    "goat2-client-rich": ("crates/goat2-contracts/src/genui/",),
    "goat2-contracts": (
        "packages/contracts-rs/",
        "packages/contracts/src/agentSurface/goat2SettingsAccess.json",
        "packages/goat2-client/fixtures/golden/",
        "crates/goat2-client-core/tests/fixtures/live-v2-approval.json",
        "pnpm-workspace.yaml",
    ),
    "goat2-fleet": ("crates/goat2-contracts/tests/fixtures/",),
    "goat2-host": (
        "crates/goat2-contracts/src/subscribe/",
        "crates/goat2-contracts/tests/fixtures/",
        "crates/goat2-engine-acp/src/registry/testing/",
        "packages/contracts-rs/schema/",
        "pen/protocol/",
        "scripts/install-goat2-server.sh",
    ),
    "goat2-host-cli": (
        "packages/contracts-rs/schema/",
        "packages/contracts-rs/src/generated/",
        "crates/goat2-host-core/src/",
        "crates/goat2-client-core/tests/",
    ),
    "goat2-host-connectors": ("docs/user-guides/connector-packages.md",),
    "goat2-host-cua": (
        "vendor/cua-driver-contract/",
        "scripts/fetch-cua-driver.sh",
        "apps/desktop/native/computer-use-helper/",
    ),
    "goat2-host-device": (
        "apps/server/src/device/deviceToolVersions.json",
        "apps/android-bridge/fixtures/",
    ),
    "goat2-host-kit": (
        "packs/answer-highlights/",
        "crates/goat2-fleet/src/",
        "packages/contracts/src/model.ts",
        "packages/goat2-client/src/settings.ts",
    ),
    "goat2-host-ports": (
        "docs/user-guides/",
        "packages/shared/src/artifactLinks.vectors.json",
    ),
    "goat2-host-screen": (
        "crates/goat2-screen-cell/src/",
        "packages/browser-core/src/page-scripts/",
        "packages/browser-core/src/shared/attachedCdpMethods.json",
        "packages/secret-redaction/",
        "apps/desktop/src/preview/sensitiveOriginHosts.ts",
        "packages/contracts/src/screenCodeOps.ts",
    ),
    "goat2-host-service": (
        "apps/desktop/resources/release-public-key.pem",
        "scripts/install-goat2-server.sh",
        "scripts/install-goat2-server.ps1",
        "pen/install/",
    ),
    "goat2-host-speech": ("crates/goat2-client-core/tests/",),
    "goat2-host-worktree": ("packages/contracts-rs/test/worktreeAgentRules.fixture.json",),
    "goat2-host-ws": (WIRE_BUDGET,),
    "goat2-memory": ("crates/goat2-host/Cargo.toml",),
    "goat2-mesh": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-mobile-transport": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-parity": ("crates/goat2-contracts/tests/frozen_v1/",),
    "goat2-pen-discovery": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-pen-net": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-pen-node": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-pen-proto": (
        "pen/conformance-vectors/",
        "pen/protocol/",
        "packages/goat2-client/fixtures/golden/pen-node-id.json",
        "crates/goat2-contracts/src/public_webhook_v1.json",
    ),
    "goat2-pen-relay": (
        "crates/goat2-contracts/src/public_webhook_v1.json",
        "crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json",
    ),
    "goat2-pen-store": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-pen-testkit": ("pen/conformance-vectors/", "pen/protocol/"),
    "goat2-screen-cell": ("scripts/bench/phone-use/cell.js",),
    "goat2-secret-redaction": ("packages/secret-redaction/",),
    "goat2-state-kernels": ("formal/traces/positive/",),
    "goat2-thread-store": (
        "crates/goat2-contracts/tests/fixtures/",
        "crates/goat2-contracts/tests/frozen_v1/",
        "packages/goat2-client/src/botNotifyDedup.parity.json",
    ),
}

# External compile-time inputs outside `crates/` needed by workspace-wide Clippy
# (`pr-rust-clippy` and `pr-macos`).
WORKSPACE_CLIPPY_EXTRA_PREFIXES: tuple[str, ...] = (
    "vendor/cua-driver-contract/",
    "packages/contracts-rs/",
    "packages/bot-face/rig/",
    "packages/bot-face/fixtures/",
    "packages/browser-core/src/page-scripts/",
    "packages/browser-core/src/shared/attachedCdpMethods.json",
    "packages/secret-redaction/",
    "packages/contracts/src/model.ts",
    "packages/shared/src/artifactLinks.vectors.json",
    "packages/goat2-client/src/settings.ts",
    "packages/goat2-client/src/botNotifyDedup.parity.json",
    "packages/goat2-client/fixtures/golden/",
    "apps/server/src/device/deviceToolVersions.json",
    "apps/desktop/resources/release-public-key.pem",
    "pen/conformance-vectors/",
    "pen/protocol/",
    "scripts/fetch-cua-driver.sh",
    "scripts/install-goat2-server.sh",
    "scripts/install-goat2-server.ps1",
    "scripts/bench/phone-use/cell.js",
    "docs/user-guides/",
)

# Extra inputs specific to `pr-macos` (installers, Swift helper, MACOS_TEST_CRATES).
MACOS_EXTRA_PREFIXES: tuple[str, ...] = (
    "LICENSE",
    "NOTICE",
    "scripts/release/installer-ed25519.test.ts",
    "scripts/release/pen-install-trust.test.ts",
    "scripts/test-install-goat2-server.sh",
    "scripts/install-goat2-server.sh",
    "scripts/install-goat2-server.ps1",
    "scripts/test-computer-use-helper.sh",
    "scripts/build-computer-use-helper.sh",
    "scripts/fetch-cua-driver.sh",
    "pen/install/",
    "pen/scripts/build.sh",
    "apps/desktop/native/computer-use-helper/",
    "apps/desktop/resources/release-public-key.pem",
    "packs/answer-highlights/",
)

# External non-web files read by apps/web Vitest & Vite configs or unit/browser tests.
WEB_EXTRA_PREFIXES: tuple[str, ...] = (
    "scripts/ci-select-web-tests.py",
    "scripts/paper-parts.py",
    "scripts/release/office-packs.ts",
    "scripts/lib/third-party-licenses.ts",
    "scripts/lib/third-party-licenses-config.ts",
    "third-party-licenses.config.json",
    "third-party-licenses/",
    "apps/server/src/device/deviceToolVersions.json",
    "crates/goat2-host-assets/src/assets/",
    "crates/goat2-host-assets/src/artifact_render/",
    "crates/goat2-client-core/tests/fixtures/",
    "crates/goat2-contracts/src/public_webhook_base_url_v1.json",
    "crates/goat2-contracts/tests/fixtures/",
    "crates/goat2-host-core/src/bot/registry.rs",
    "crates/goat2-host-kit/tests/fixtures/",
    "crates/goat2-host-mcp-catalog/src/registry.json",
    "crates/goat2-host-ports/src/core/engine_start.rs",
    ".github/workflows/web-app-deploy.yml",
    "apps/desktop/src/i18n/",
    "assets/goat2/",
    "scripts/lib/",
)

# Retain conservative base bindings for desktop proofs from before the standalone policy gate.
RATCHET_BASE_REF_FILES: tuple[str, ...] = (
    "scripts/ratchets.json",
    "scripts/frontend-layers.json",
    "scripts/frontend-layer-allowlist.json",
    "scripts/lifted-v1-package-files.json",
    "scripts/react-compiler-bailouts.json",
    "scripts/regex-linear-baseline.json",
)

# The separate repo-policy job owns repo-wide ratchets. Desktop tests also read
# Rust contracts, the release public key and dynamically named CDP fixtures.
BUILD_DESKTOP_PREFIXES: tuple[str, ...] = (
    "apps/",
    "packages/",
    *WEB_EXTRA_PREFIXES,
    "crates/goat2-contracts/src/connector.rs",
    "crates/goat2-host-service/src/update/release-mldsa65-public-key.pem",
    "crates/goat2-host-screen/src/direct_cdp/testdata/",
    "native/",
    "pen/",
    "scripts/",
    "tools/",
)

RUST_INCLUDE_RE = re.compile(r"""(?:include_str!|include_bytes!)\(\s*"([^"\n]+)"\s*\)""")
WEB_REL_ESCAPE_RE = re.compile(r"""['"`](\.\.?/[^'"`\n?#]+|apps/desktop/src/[^'"`\n?#]+)['"`?#]""")
SLICE_PROOF_STEP_PREFIX = "Slice proof ["

_SELECTOR_CACHE: dict[str, Any] = {}


def _load_sibling_module(script_name: str) -> Any:
    cached = _SELECTOR_CACHE.get(script_name)
    if cached is not None:
        return cached
    path = pathlib.Path(__file__).resolve().parent / script_name
    spec = importlib.util.spec_from_file_location(f"_{script_name.replace('-', '_').replace('.', '_')}", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"unable to load sibling script {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    _SELECTOR_CACHE[script_name] = mod
    return mod


class GitTreeIndex:
    """Read-only snapshot of a git commit tree backed by `git ls-tree` and `git cat-file`."""

    def __init__(self, repo_root: pathlib.Path, ref: str) -> None:
        self.repo_root = repo_root.resolve()
        self.ref = ref
        self.commit_sha = self._rev_parse(ref)
        self.entries: dict[str, tuple[str, str]] = {}
        self._load_tree()
        self.sorted_paths: tuple[str, ...] = tuple(sorted(self.entries))
        self._blob_cache: dict[str, bytes] = {}
        self._workspace_cache: dict[str, Any] | None = None

    @functools.cached_property
    def web_relative_escapes(self) -> set[str]:
        return scan_web_relative_escapes(self)

    @functools.cached_property
    def workspace_rust_inputs(self) -> set[str]:
        external = {p for paths in CRATE_EXTERNAL_INPUTS.values() for p in paths}
        paths = self.matching_paths([
            "crates/", *RUST_GLOBAL_PATHS, *RUST_GLOBAL_PREFIXES, *WORKSPACE_CLIPPY_EXTRA_PREFIXES, *external,
        ])
        return set(paths) | scan_rust_includes(self, ["crates"])

    def _rev_parse(self, ref: str) -> str:
        proc = subprocess.run(
            ["git", "rev-parse", "--verify", f"{ref}^{{commit}}"],
            cwd=self.repo_root,
            text=True,
            capture_output=True,
            check=False,
        )
        if proc.returncode != 0:
            raise ValueError(f"git rev-parse failed for {ref!r}: {proc.stderr.strip()}")
        return proc.stdout.strip()

    def _load_tree(self) -> None:
        proc = subprocess.run(
            ["git", "ls-tree", "-r", "-z", self.commit_sha],
            cwd=self.repo_root,
            capture_output=True,
            check=False,
        )
        if proc.returncode != 0:
            raise ValueError(f"git ls-tree failed for {self.commit_sha}: {proc.stderr.decode('utf-8', 'replace').strip()}")
        for rec in proc.stdout.split(b"\x00"):
            if not rec:
                continue
            tab = rec.find(b"\t")
            if tab < 0:
                continue
            meta = rec[:tab].decode("ascii", "strict").split(" ")
            if len(meta) != 3:
                continue
            mode, _obj_type, oid = meta
            path = rec[tab + 1 :].decode("utf-8", "surrogateescape")
            self.entries[path] = (mode, oid)

    def has_path(self, path: str) -> bool:
        return path in self.entries

    def matching_paths(self, prefixes: Iterable[str]) -> list[str]:
        exact: set[str] = set()
        dir_prefixes: list[str] = []
        for p in prefixes:
            if p.endswith("/"):
                dir_prefixes.append(p)
            else:
                exact.add(p)
        out: list[str] = []
        for path in self.sorted_paths:
            if path in exact or any(path.startswith(pref) for pref in dir_prefixes):
                out.append(path)
        return out

    def read_blobs(self, paths: Iterable[str]) -> dict[str, bytes]:
        result: dict[str, bytes] = {}
        needed: list[tuple[str, str]] = []
        for path in paths:
            entry = self.entries.get(path)
            if entry is None:
                continue
            mode, oid = entry
            if mode == "160000":
                continue
            cached = self._blob_cache.get(oid)
            if cached is not None:
                result[path] = cached
            else:
                needed.append((path, oid))
        if not needed:
            return result

        unique_oids = list(dict.fromkeys(oid for _, oid in needed))
        stdin_bytes = ("\n".join(unique_oids) + "\n").encode("ascii")
        proc = subprocess.run(
            ["git", "cat-file", "--batch"],
            cwd=self.repo_root,
            input=stdin_bytes,
            capture_output=True,
            check=False,
        )
        if proc.returncode != 0:
            raise ValueError(f"git cat-file --batch failed: {proc.stderr.decode('utf-8', 'replace').strip()}")

        buf = proc.stdout
        pos = 0
        for expected_oid in unique_oids:
            nl = buf.find(b"\n", pos)
            if nl < 0:
                raise ValueError(f"truncated git cat-file header for {expected_oid}")
            header = buf[pos:nl].decode("ascii", "strict")
            pos = nl + 1
            parts = header.split(" ")
            if len(parts) < 3 or parts[1] == "missing":
                raise ValueError(f"missing git blob {expected_oid}")
            size = int(parts[2])
            data = buf[pos : pos + size]
            pos += size + 1  # trailing newline after object payload
            self._blob_cache[expected_oid] = data

        for path, oid in needed:
            result[path] = self._blob_cache[oid]
        return result

    def read_text(self, path: str) -> str | None:
        blobs = self.read_blobs([path])
        raw = blobs.get(path)
        return None if raw is None else raw.decode("utf-8", "replace")


def parse_workflow_jobs(yml: str) -> dict[str, str]:
    idx = yml.find("\njobs:\n")
    if idx < 0:
        return {}
    body = yml[idx + len("\njobs:\n") :]
    blocks: dict[str, str] = {}
    for chunk in re.split(r"(?m)^(?=  [a-zA-Z0-9_-]+:\n)", body):
        m = re.match(r"^  ([a-zA-Z0-9_-]+):\n", chunk)
        if m:
            blocks[m.group(1)] = chunk
    return blocks


def parse_job_steps(job_block: str) -> list[str]:
    idx = job_block.find("\n    steps:\n")
    if idx < 0:
        return []
    body = job_block[idx + len("\n    steps:\n") :]
    return [
        chunk.rstrip()
        for chunk in re.split(r"\n(?=      - [a-zA-Z0-9_-]+:)", body)
        if chunk.startswith("      - ")
    ]


def strip_yaml_comments_and_blanks(text: str) -> str:
    lines = [line.rstrip() for line in text.splitlines() if line.strip() and not line.lstrip().startswith("#")]
    return "\n".join(lines)


def canonical_workflow_preamble(yml: str) -> str:
    """Capture top-level workflow `env:` / `defaults:` if present."""
    idx = yml.find("\njobs:\n")
    head = yml[:idx] if idx >= 0 else yml
    kept: list[str] = []
    capture = False
    for line in head.splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line.startswith(" "):
            capture = line.startswith(("env:", "defaults:"))
        if capture:
            kept.append(line.rstrip())
    return "\n".join(kept)


def canonical_slice_job_text(yml: str, job_id: str, *, strip_proof_step: bool) -> str:
    jobs = parse_workflow_jobs(yml)
    block = jobs.get(job_id)
    if block is None:
        raise ValueError(f"job {job_id!r} not found in {CI_WORKFLOW_PATH}")
    if not strip_proof_step:
        return strip_yaml_comments_and_blanks(block)

    steps_marker = "\n    steps:\n"
    idx = block.find(steps_marker)
    if idx < 0:
        return strip_yaml_comments_and_blanks(block)
    header = block[: idx + len(steps_marker)]
    kept_steps: list[str] = []
    for step in parse_job_steps(block):
        first_line = step.splitlines()[0] if step else ""
        if f"- name: {SLICE_PROOF_STEP_PREFIX}" in first_line:
            continue
        kept_steps.append(step)
    return strip_yaml_comments_and_blanks(header + "\n".join(kept_steps))


def canonical_rust_selector_pr_section(text: str) -> str:
    """Return the PR-shard planning portion of `scripts/ci-select-rust-crates.py`.

    Changes exclusively to Stage 1 `fast-rust` `--check-parts` / `--target-scope`
    below `RUST_SELECTOR_CHECK_PARTS_MARKER` do not alter `pr-rust-test` shard
    execution, allowing retroactive recognition across Stage 1 fast-CI updates.
    """
    head, _sep, _tail = text.partition(RUST_SELECTOR_CHECK_PARTS_MARKER)
    return head.strip()


def _path_glob_match(rel_dir: str, pattern: str) -> bool:
    """Segment-exact Cargo workspace glob match (`*` does not cross `/`, matching `Path.glob`)."""
    dir_parts = rel_dir.strip("/").split("/")
    pat_parts = pattern.strip("/").split("/")
    if len(dir_parts) != len(pat_parts):
        return False
    return all(fnmatch.fnmatchcase(d, p) for d, p in zip(dir_parts, pat_parts))


def canonical_changes_job_text(yml: str, *, retro: bool) -> str:
    jobs = parse_workflow_jobs(yml)
    block = jobs.get("changes")
    if block is None:
        raise ValueError(f"job 'changes' not found in {CI_WORKFLOW_PATH}")
    if not retro:
        return strip_yaml_comments_and_blanks(block)
    # In retroactive mode, the prior run actually executed the target slice job
    # itself (verified via `canonical_slice_job_text` + non-tamper PR diff checks),
    # so Stage 1 fast-CI edits inside `changes` do not invalidate already-passed
    # opt-in slices.
    return "retro-direct-execution"


def load_rust_workspace_from_tree(tree: GitTreeIndex) -> dict[str, Any]:
    if tree._workspace_cache is not None:
        return tree._workspace_cache
    root_toml_text = tree.read_text("Cargo.toml")
    if root_toml_text is None:
        raise ValueError("Cargo.toml missing from git tree")
    root_manifest = tomllib.loads(root_toml_text)
    workspace = root_manifest.get("workspace", {})
    member_patterns: list[str] = list(workspace.get("members", []))
    exclude_patterns: list[str] = [e.strip("/") for e in workspace.get("exclude", [])]

    manifest_paths: list[str] = []
    for path in tree.sorted_paths:
        if not path.endswith("/Cargo.toml"):
            continue
        crate_dir = path[: -len("/Cargo.toml")]
        if any(_path_glob_match(crate_dir, ex) or crate_dir == ex for ex in exclude_patterns):
            continue
        if any(_path_glob_match(crate_dir, pat) for pat in member_patterns):
            manifest_paths.append(path)

    blobs = tree.read_blobs(manifest_paths)
    crate_dirs: dict[str, str] = {}
    deps_by_crate: dict[str, set[str]] = {}
    for mpath in manifest_paths:
        parsed = tomllib.loads(blobs[mpath].decode("utf-8", "replace"))
        name = parsed.get("package", {}).get("name")
        if not name:
            continue
        crate_dir = mpath[: -len("/Cargo.toml")]
        crate_dirs[name] = crate_dir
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
        deps_by_crate[name] = dep_names

    ws_names = set(crate_dirs)
    forward_deps: dict[str, set[str]] = {n: {d for d in deps_by_crate[n] if d in ws_names and d != n} for n in ws_names}
    rdeps: dict[str, set[str]] = {n: set() for n in ws_names}
    for pkg, deps in forward_deps.items():
        for dep in deps:
            rdeps[dep].add(pkg)

    rust_sel = _load_sibling_module("ci-select-rust-crates.py")
    for src, dst in rust_sel.IMPLICIT_REVERSE_DEPS:
        if src in ws_names and dst in ws_names:
            rdeps[src].add(dst)
    for dependent, dependency in IMPLICIT_FORWARD_DEPS:
        if dependent in ws_names and dependency in ws_names:
            forward_deps[dependent].add(dependency)

    info = {
        "crate_dirs": crate_dirs,
        "forward_deps": forward_deps,
        "rdeps": rdeps,
    }
    tree._workspace_cache = info
    return info


def expand_closure(seeds: Iterable[str], graph: dict[str, set[str]]) -> list[str]:
    seen = set(seeds)
    stack = list(seen)
    while stack:
        cur = stack.pop()
        for nxt in graph.get(cur, ()):
            if nxt not in seen:
                seen.add(nxt)
                stack.append(nxt)
    return sorted(seen)


def host_test_targets_from_tree(tree: GitTreeIndex, host_dir: str) -> list[str]:
    prefix = f"{host_dir}/tests/"
    names: set[str] = set()
    for path in tree.sorted_paths:
        if not path.startswith(prefix):
            continue
        rel = path[len(prefix) :]
        if "/" not in rel and rel.endswith(".rs"):
            names.add(rel[: -len(".rs")])
        elif rel.count("/") == 1 and rel.endswith("/main.rs"):
            names.add(rel.split("/", 1)[0])
    return sorted(names)


def host_targets_for_path_from_tree(
    rel: str, host_dir: str, targets: list[str], tree: GitTreeIndex
) -> list[str]:
    head, _, rest = rel.partition("/")
    if not rest:
        stem = head.removesuffix(".rs")
        if head.endswith(".rs"):
            return [stem] if stem in targets else []
        return list(targets)
    hit = {head} & set(targets)
    module_re = re.compile(rf"\bmod\s+{re.escape(head)}\s*;|\"{re.escape(head)}/")
    source_paths: dict[str, str] = {}
    for target in targets:
        p1 = f"{host_dir}/tests/{target}.rs"
        p2 = f"{host_dir}/tests/{target}/main.rs"
        if tree.has_path(p1):
            source_paths[target] = p1
        elif tree.has_path(p2):
            source_paths[target] = p2
    blobs = tree.read_blobs(source_paths.values())
    for target, spath in source_paths.items():
        text = blobs.get(spath, b"").decode("utf-8", "replace")
        if module_re.search(text):
            hit.add(target)
    if hit:
        return sorted(hit)
    return list(targets) if tree.has_path(f"{host_dir}/tests/{rel}") else []


def plan_pr_rust_tests_from_tree(
    changed_paths: list[str],
    tree: GitTreeIndex,
    *,
    include_host_it: bool = False,
) -> dict[str, list[str]]:
    """Mirror `ci-select-rust-crates.py:plan_pr_rust_tests` purely over a `GitTreeIndex`."""
    rust_sel = _load_sibling_module("ci-select-rust-crates.py")
    ws = load_rust_workspace_from_tree(tree)
    crate_dirs: dict[str, str] = ws["crate_dirs"]
    rdeps: dict[str, set[str]] = ws["rdeps"]
    ci_yml = tree.read_text(CI_WORKFLOW_PATH)
    if ci_yml is None:
        raise ValueError(f"{CI_WORKFLOW_PATH} missing from tree {tree.commit_sha}")
    host_it_n = rust_sel.host_it_total(ci_yml)

    touched = rust_sel.select_from_changed_paths(
        changed_paths, crate_dirs, rdeps, force_workspace=False, include_rdeps=False
    )["touched"]
    changed = [p.strip().removeprefix("./") for p in changed_paths if p.strip()]
    for prefix, companions in rust_sel.PR_TEST_PATH_COMPANIONS:
        if any(path.startswith(prefix) for path in changed):
            touched = sorted(set(touched) | {c for c in companions if c in crate_dirs})
    for key, companions in rust_sel.PR_TEST_COMPANIONS:
        if key in touched:
            touched = sorted(set(touched) | {c for c in companions if c in crate_dirs})

    buckets: dict[str, list[str]] = {}
    host_lib = False
    host_tests: set[str] = set()
    host_bin_crates: list[str] = []
    host_dir = crate_dirs.get(rust_sel.HOST_CRATE, "")
    targets = host_test_targets_from_tree(tree, host_dir) if host_dir else []
    if include_host_it:
        host_tests.update(targets)
    for prefix, it_targets in rust_sel.PR_TEST_HOST_IT_PATH_COMPANIONS:
        if any(path == prefix or path.startswith(prefix) for path in changed):
            host_tests.update(t for t in it_targets if t in targets)

    for name in touched:
        bucket = rust_sel.crate_bucket(name)
        if name in rust_sel.HOST_BIN_CRATES:
            host_bin_crates.append(name)
        elif bucket != rust_sel.HOST_CRATE:
            buckets.setdefault(bucket, []).append(name)

    if rust_sel.HOST_CRATE in touched and host_dir:
        prefix = f"{host_dir}/tests/"
        for path in changed:
            if path.startswith(prefix):
                host_tests.update(host_targets_for_path_from_tree(path[len(prefix) :], host_dir, targets, tree))
            elif path == host_dir or path.startswith(f"{host_dir}/"):
                host_lib = True
        if not any(p == host_dir or p.startswith(f"{host_dir}/") for p in changed):
            host_lib = True

    plan: dict[str, list[str]] = {}
    for shard in ("core", "engines", "host-crates"):
        if shard in buckets:
            args = " ".join(f"-p {c}" for c in sorted(buckets[shard]))
            plan[shard] = [f"cargo test --locked --no-fail-fast {args}"]
    if host_lib:
        plan["host-lib"] = [f"cargo test --locked --no-fail-fast -p {rust_sel.HOST_CRATE} --lib"]
    for i in range(1, host_it_n + 1):
        mine = [t for k, t in enumerate(targets) if k % host_it_n + 1 == i and t in host_tests]
        cmds = (
            [f"cargo test --locked --no-fail-fast -p {rust_sel.HOST_CRATE} " + " ".join(f"--test {t}" for t in mine)]
            if mine
            else []
        )
        if i == 1 and host_bin_crates:
            cmds.append(f"cargo build --locked -p {rust_sel.HOST_CRATE} --bins")
            cmds.append("cargo test --locked --no-fail-fast " + " ".join(f"-p {c}" for c in sorted(host_bin_crates)))
        if cmds:
            plan[f"host-it-{i}-of-{host_it_n}"] = cmds
    if not plan:
        plan[rust_sel.SMOKE_SHARD] = ["cargo test --locked --no-fail-fast -p goat2-contracts"]
    return plan


def scan_rust_includes(tree: GitTreeIndex, crate_dirs: list[str]) -> set[str]:
    """Scan all `.rs` files under `crate_dirs` for relative `include_str!`/`include_bytes!` paths."""
    rs_paths = [p for p in tree.matching_paths([d.rstrip("/") + "/" for d in crate_dirs]) if p.endswith(".rs")]
    blobs = tree.read_blobs(rs_paths)
    discovered: set[str] = set()
    for rs_path, raw in blobs.items():
        text = raw.decode("utf-8", "replace")
        parent = posixpath.dirname(rs_path)
        for match in RUST_INCLUDE_RE.finditer(text):
            rel = match.group(1)
            norm = posixpath.normpath(posixpath.join(parent, rel))
            if not norm.startswith("..") and tree.has_path(norm):
                discovered.add(norm)
    return discovered


def scan_web_relative_escapes(tree: GitTreeIndex) -> set[str]:
    """Include desktop modules reached by web, including re-exports and relative fixture reads."""
    exts = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")
    pending = [p for p in tree.sorted_paths if p.endswith(exts) and
               p.startswith(("apps/web/", "packages/", "apps/desktop/src/i18n/"))]
    escaped: set[str] = set()
    followed = set(pending)
    while pending:
        blobs = tree.read_blobs(pending)
        pending = []
        for path, raw in blobs.items():
            for rel in WEB_REL_ESCAPE_RE.findall(raw.decode("utf-8", "replace")):
                # Repository paths in fixtures are file data, not module imports.
                if rel.startswith("apps/desktop/"):
                    if tree.has_path(rel):
                        escaped.add(rel)
                    continue
                norm = posixpath.normpath(posixpath.join(posixpath.dirname(path), rel))
                if norm.startswith(("..", "apps/web/", "packages/")):
                    continue
                candidates = [norm + ext for ext in ("", *exts, ".json", "/index.ts", "/index.tsx", "/index.js")]
                if norm.endswith((".js", ".jsx")):
                    candidates.extend(norm.rsplit(".", 1)[0] + ext for ext in (".ts", ".tsx"))
                for candidate in candidates:
                    if not tree.has_path(candidate):
                        continue
                    escaped.add(candidate)
                    if candidate.startswith("apps/desktop/") and candidate.endswith(exts) and candidate not in followed:
                        followed.add(candidate)
                        pending.append(candidate)
    return escaped


def extract_crates_from_commands(commands: list[str]) -> list[str]:
    crates: set[str] = set()
    for cmd in commands:
        tokens = cmd.split()
        for idx, tok in enumerate(tokens):
            if tok == "-p" and idx + 1 < len(tokens):
                crates.add(tokens[idx + 1])
    return sorted(crates)


def extract_test_targets_from_commands(commands: list[str]) -> list[str]:
    targets: set[str] = set()
    for cmd in commands:
        tokens = cmd.split()
        for idx, tok in enumerate(tokens):
            if tok == "--test" and idx + 1 < len(tokens):
                targets.add(tokens[idx + 1])
    return sorted(targets)


def workspace_package_json_paths(tree: GitTreeIndex) -> list[str]:
    return [
        p
        for p in tree.sorted_paths
        if p.endswith("/package.json")
        and p.count("/") == 2
        and p.startswith(("apps/", "packages/", "tools/"))
    ]


def fast_rust_plan(changed: list[str], scope: str, parts: list[str], ci_meta: bool) -> list[str]:
    selector = _load_sibling_module("ci-select-rust-crates.py")
    valid_parts = (selector.needed_check_parts([], scope), selector.needed_check_parts([selector.CONTRACTS_CRATE], scope))
    if scope not in selector.CHECK_TARGET_SCOPES or parts not in valid_parts:
        raise ValueError("invalid Fast Rust target scope or parts")
    paths = [p for p in changed if not selector.RUST_FREE_RE.match(p)]
    return [f"scope={scope}", f"parts={parts}", f"ci_meta={ci_meta}", f"empty_diff={not changed}",
            *[f"changed={p}" for p in paths]]


def collect_slice_inputs(
    tree: GitTreeIndex,
    slice_key: str,
    *,
    mode: str = "forward",
    base_tree: GitTreeIndex | None = None,
    rust_commands: list[str] | None = None,
    rust_full: bool = False,
    fast_plan: list[str] | None = None,
    web_files: list[str] | None = None,
    web_browser_mode: str = "changed",
) -> tuple[str, set[str], list[str], dict[str, tuple[str, str]]]:
    """Return (job_id, input_paths, metadata_records, extra_base_blobs) for a slice.

    `slice_key` formats:
      - Fast Rust job keys or `wire-budget` (forward only)
      - `pr-rust-test:<shard>`
      - `pr-rust-clippy`
      - `pr-macos`
      - `pr-web:<shard>`
      - `pr-web-browser`
    """
    if mode not in ("forward", "retro"):
        raise ValueError(f"unsupported fingerprint mode: {mode!r}")

    input_paths: set[str] = set()
    meta_records: list[str] = []
    extra_base_blobs: dict[str, tuple[str, str]] = {}

    for p in COMMON_SLICE_PATHS:
        if tree.has_path(p):
            input_paths.add(p)
    if mode == "forward":
        for p in TRUST_SCRIPT_PATHS:
            if tree.has_path(p):
                input_paths.add(p)

    if slice_key.startswith("pr-rust-test:"):
        job_id = "pr-rust-test"
        shard = slice_key.split(":", 1)[1]
        if not rust_commands:
            raise ValueError(f"pr-rust-test:{shard} requires resolved cargo commands")
        ws = load_rust_workspace_from_tree(tree)
        crate_dirs: dict[str, str] = ws["crate_dirs"]
        forward_deps: dict[str, set[str]] = ws["forward_deps"]

        tested_crates = extract_crates_from_commands(rust_commands)
        seed_crates = set(tested_crates)
        if shard.startswith("host-"):
            for helper in ("goat2-screen-cell", "goat2-sandbox"):
                if helper in crate_dirs:
                    seed_crates.add(helper)
        closure = expand_closure(seed_crates, forward_deps)

        closure_dirs = [crate_dirs[c] for c in closure if c in crate_dirs]
        for d in closure_dirs:
            input_paths.update(tree.matching_paths([d.rstrip("/") + "/"]))
        input_paths.update(tree.matching_paths([*RUST_GLOBAL_PATHS, *RUST_GLOBAL_PREFIXES]))
        input_paths.update(scan_rust_includes(tree, closure_dirs))

        for crate in closure:
            ext = CRATE_EXTERNAL_INPUTS.get(crate)
            if ext:
                input_paths.update(tree.matching_paths(ext))
        for crate in tested_crates:
            scan_prefixes = CRATE_TEST_SCAN_PREFIXES.get(crate)
            if scan_prefixes:
                input_paths.update(tree.matching_paths(scan_prefixes))
        if {"goat2-engine-acp", "goat2-engine-api"}.intersection(tested_crates):
            # ACP's layer_invariants reads every manifest. Only API's own_device_tests
            # walks Rust sources in every crate, and only when testing API itself.
            crate_paths = tree.matching_paths(["crates/"])
            input_paths.update(p for p in crate_paths if p.count("/") == 2 and p.endswith("/Cargo.toml"))
            if "goat2-engine-api" in tested_crates:
                input_paths.update(p for p in crate_paths if p.endswith(".rs") and re.match(r"crates/[^/]+/src/", p))
        if shard.startswith("host-it-"):
            it_targets = extract_test_targets_from_commands(rust_commands)
            if "vault_fence_starts" in it_targets:
                input_paths.update(tree.matching_paths(["crates/"]))
        if shard.startswith("host-"):
            input_paths.update(tree.matching_paths([*PNPM_GLOBAL_PATHS, *PNPM_GLOBAL_PREFIXES]))
            input_paths.update(workspace_package_json_paths(tree))

        meta_records.append(f"shard={shard}")
        meta_records.append(f"rust_full={'true' if rust_full else 'false'}")
        if mode == "retro":
            sel_text = tree.read_text(RUST_SELECTOR_PATH)
            if sel_text is None:
                raise ValueError(f"{RUST_SELECTOR_PATH} missing from tree {tree.commit_sha}")
            sel_hash = hashlib.sha256(canonical_rust_selector_pr_section(sel_text).encode("utf-8")).hexdigest()
            meta_records.append(f"rust_selector_pr_sha256={sel_hash}")
        for cmd in rust_commands:
            meta_records.append(f"cmd={cmd}")

    elif slice_key in FAST_RUST_JOBS or slice_key == "wire-budget":
        if mode != "forward" or base_tree is None:
            raise ValueError(f"{slice_key} requires a forward proof and base tree")
        job_id = FAST_RUST_JOBS.get(slice_key, slice_key)
        input_paths.update(tree.workspace_rust_inputs)
        if slice_key == "wire-budget":
            input_paths.update(tree.matching_paths([".github/workflows/wire-budget.yml", "scripts/metrics/wire/", "package.json"]))
            extra_base_blobs[WIRE_BUDGET] = base_tree.entries.get(WIRE_BUDGET, ("000000", "missing"))
        else:
            if not fast_plan:
                raise ValueError(f"{slice_key} requires a Fast Rust plan")
            meta_records.extend([f"rust_full={rust_full}", *fast_plan])
            input_paths.update(tree.matching_paths(["scripts/ci-fast-check.sh", "scripts/ci-rustc-wrapper.sh",
                                                    "rustfmt.toml", ".rustfmt.toml"]))
            if job_id.startswith("fast-windows"):
                input_paths.update(tree.matching_paths([".github/actions/setup-cargo-xwin/"]))
                # ci-fast-check.sh decides whether to lint from both sides of the platform cfg diff.
                extra_base_blobs.update((p, base_tree.entries[p]) for p in base_tree.matching_paths(["crates/"]))
            else:
                input_paths.update(tree.matching_paths([CI_WORKFLOW_PATH, ".github/workflows/native-android.yml",
                    "scripts/ci-rust-tests.test.py", "scripts/ci-fast-check.test.py",
                    "scripts/ci-select-rust-crates.test.py", "scripts/ci-warm-dependencies.sh"]))

    elif slice_key == "pr-rust-clippy":
        job_id = "pr-rust-clippy"
        input_paths.update(tree.matching_paths(["crates/", *RUST_GLOBAL_PATHS, *RUST_GLOBAL_PREFIXES]))
        input_paths.update(tree.matching_paths(WORKSPACE_CLIPPY_EXTRA_PREFIXES))
        ws = load_rust_workspace_from_tree(tree)
        input_paths.update(scan_rust_includes(tree, list(ws["crate_dirs"].values())))

    elif slice_key == "pr-macos":
        job_id = "pr-macos"
        input_paths.update(tree.matching_paths(["crates/", *RUST_GLOBAL_PATHS, *RUST_GLOBAL_PREFIXES]))
        input_paths.update(tree.matching_paths(WORKSPACE_CLIPPY_EXTRA_PREFIXES))
        input_paths.update(tree.matching_paths(MACOS_EXTRA_PREFIXES))
        ws = load_rust_workspace_from_tree(tree)
        input_paths.update(scan_rust_includes(tree, list(ws["crate_dirs"].values())))

    elif slice_key.startswith("pr-web:"):
        job_id = "pr-web"
        shard = slice_key.split(":", 1)[1]
        input_paths.update(tree.matching_paths([*PNPM_GLOBAL_PATHS, *PNPM_GLOBAL_PREFIXES]))
        input_paths.update(workspace_package_json_paths(tree))
        input_paths.update(tree.web_relative_escapes)
        if shard == "build-desktop":
            input_paths.update(tree.matching_paths(BUILD_DESKTOP_PREFIXES))
            if base_tree is None:
                raise ValueError("pr-web:build-desktop requires base_tree to bind check:ratchets frozen baselines")
            for bpath in RATCHET_BASE_REF_FILES:
                extra_base_blobs[bpath] = base_tree.entries.get(bpath, ("000000", "missing"))
        else:
            input_paths.update(tree.matching_paths(["apps/web/", "packages/", *WEB_EXTRA_PREFIXES]))
            # Drop ephemeral directories if any were ever tracked.
            input_paths = {p for p in input_paths if not p.startswith(("apps/web/dist/", "apps/web/.vitest/", "apps/web/e2e/"))}
        meta_records.append(f"shard={shard}")
        if shard == "unit-changed":
            if not web_files:
                raise ValueError("pr-web:unit-changed requires selected unit test file list")
            for f in sorted(web_files):
                meta_records.append(f"unit_file={f}")

    elif slice_key == "pr-web-browser":
        job_id = "pr-web-browser"
        if web_browser_mode not in ("changed", "full"):
            raise ValueError(f"invalid web_browser_mode: {web_browser_mode!r}")
        input_paths.update(tree.matching_paths([*PNPM_GLOBAL_PATHS, *PNPM_GLOBAL_PREFIXES]))
        input_paths.update(workspace_package_json_paths(tree))
        input_paths.update(tree.matching_paths(["apps/web/", "packages/", "apps/desktop/src/", *WEB_EXTRA_PREFIXES]))
        input_paths.update(tree.web_relative_escapes)
        input_paths = {p for p in input_paths if not p.startswith(("apps/web/dist/", "apps/web/.vitest/", "apps/web/e2e/"))}
        meta_records.append(f"browser_mode={web_browser_mode}")
        if web_browser_mode == "changed":
            if not web_files:
                raise ValueError("pr-web-browser (changed) requires selected browser test file list")
            for f in sorted(web_files):
                meta_records.append(f"browser_file={f}")

    else:
        raise ValueError(f"unknown slice key: {slice_key!r}")

    return job_id, input_paths, meta_records, extra_base_blobs


def compute_slice_fingerprint(
    tree: GitTreeIndex,
    slice_key: str,
    *,
    repo: str,
    pr_number: int,
    base_branch: str,
    runner_class: str,
    mode: str = "forward",
    base_tree: GitTreeIndex | None = None,
    rust_commands: list[str] | None = None,
    rust_full: bool = False,
    fast_plan: list[str] | None = None,
    web_files: list[str] | None = None,
    web_browser_mode: str = "changed",
) -> dict[str, Any]:
    """Compute a deterministic SHA-256 fingerprint for one opt-in slice on `tree`."""
    ci_yml = tree.read_text(CI_WORKFLOW_PATH)
    if ci_yml is None:
        raise ValueError(f"{CI_WORKFLOW_PATH} missing from tree {tree.commit_sha}")

    job_id, input_paths, meta_records, extra_base_blobs = collect_slice_inputs(
        tree,
        slice_key,
        mode=mode,
        base_tree=base_tree,
        rust_commands=rust_commands,
        rust_full=rust_full,
        fast_plan=fast_plan,
        web_files=web_files,
        web_browser_mode=web_browser_mode,
    )

    retro = mode == "retro"
    job_canon = canonical_slice_job_text(ci_yml, job_id, strip_proof_step=retro)
    changes_canon = canonical_changes_job_text(ci_yml, retro=retro)
    preamble_canon = canonical_workflow_preamble(ci_yml)

    h = hashlib.sha256()

    def feed(tag: str, value: str) -> None:
        h.update(f"{tag}:{value}\n".encode("utf-8"))

    feed("schema", SCHEMA_VERSION)
    feed("mode", mode)
    feed("slice", slice_key)
    feed("repo", repo)
    feed("pr", str(pr_number))
    feed("base_branch", base_branch)
    feed("runner", runner_class)
    feed("ci_preamble_sha256", hashlib.sha256(preamble_canon.encode("utf-8")).hexdigest())
    feed("ci_changes_sha256", hashlib.sha256(changes_canon.encode("utf-8")).hexdigest())
    feed("ci_job_sha256", hashlib.sha256(job_canon.encode("utf-8")).hexdigest())
    for rec in meta_records:
        feed("meta", rec)

    sorted_inputs = sorted(input_paths)
    for path in sorted_inputs:
        f_mode, f_oid = tree.entries.get(path, ("000000", "missing"))
        feed("file", f"{f_mode} {f_oid} {path}")

    for bpath in sorted(extra_base_blobs):
        b_mode, b_oid = extra_base_blobs[bpath]
        feed("base_file", f"{b_mode} {b_oid} {bpath}")

    digest = h.hexdigest()
    return {
        "slice": slice_key,
        "job_id": job_id,
        "mode": mode,
        "fingerprint": digest[:FINGERPRINT_HEX_LEN],
        "sha256": digest,
        "commit": tree.commit_sha,
        "input_count": len(sorted_inputs),
        "inputs": sorted_inputs,
        "meta": meta_records,
    }


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Compute content-addressed CI slice fingerprints.")
    parser.add_argument("--repo-root", default=".", help="Git workspace root")
    parser.add_argument("--ref", default="HEAD", help="Git ref/commit to fingerprint")
    parser.add_argument("--base-ref", default="HEAD^1", help="Base git ref for diff and ratchet baselines")
    parser.add_argument("--slice", required=True, help="Slice key (e.g. pr-rust-test:core, pr-rust-clippy, pr-macos, pr-web:build-desktop, pr-web-browser)")
    parser.add_argument("--repo", default="goat-si/goat", help="GitHub owner/repo")
    parser.add_argument("--pr-number", type=int, default=0, help="Pull request number")
    parser.add_argument("--base-branch", default="goat2", help="PR target base branch name")
    parser.add_argument("--runner-class", default="hosted", help="Runner class discriminant")
    parser.add_argument("--mode", choices=("forward", "retro"), default="forward")
    parser.add_argument("--rust-full", action="store_true")
    parser.add_argument("--rust-target-scope", choices=("lib-bins", "all-targets"), default="all-targets")
    parser.add_argument("--rust-parts", type=json.loads, help="JSON array produced by the Fast Rust selector")
    parser.add_argument("--rust-ci-meta", action="store_true")
    parser.add_argument("--web-browser-mode", choices=("changed", "full"), default="changed")
    parser.add_argument("--changed-file", action="append", default=[])
    parser.add_argument("--git-diff", action="store_true", help="Read changed paths from git diff base-ref..ref")
    parser.add_argument("--format", choices=("json", "fingerprint", "inputs"), default="json")
    args = parser.parse_args(argv)

    repo_root = pathlib.Path(args.repo_root).resolve()
    tree = GitTreeIndex(repo_root, args.ref)
    base_tree: GitTreeIndex | None = None
    if args.slice in FAST_RUST_JOBS:
        if args.rust_target_scope == "all-targets" and not args.rust_parts:
            parser.error("--rust-parts is required for all-targets Fast Rust checks")
        args.git_diff = True
    if args.slice in ("pr-web:build-desktop", "wire-budget") or args.git_diff:
        base_tree = GitTreeIndex(repo_root, args.base_ref)

    changed: list[str] = list(args.changed_file)
    if args.git_diff:
        assert base_tree is not None
        diff = subprocess.run(
            ["git", "-c", "core.quotepath=false", "diff", "--name-only", base_tree.commit_sha, tree.commit_sha],
            cwd=repo_root,
            text=True,
            capture_output=True,
            check=False,
        )
        if diff.returncode != 0:
            print(f"ci-slice-fingerprint: git diff failed: {diff.stderr.strip()}", file=sys.stderr)
            return 2
        changed.extend(line.strip() for line in diff.stdout.splitlines() if line.strip())

    rust_commands: list[str] | None = None
    web_files: list[str] | None = None
    if args.slice.startswith("pr-rust-test:"):
        shard = args.slice.split(":", 1)[1]
        plan = plan_pr_rust_tests_from_tree(changed, tree, include_host_it=args.rust_full)
        rust_commands = plan.get(shard)
        if not rust_commands:
            print(f"ci-slice-fingerprint: shard {shard!r} not in PR plan {sorted(plan)}", file=sys.stderr)
            return 2
    elif args.slice == "pr-web:unit-changed":
        web_sel = _load_sibling_module("ci-select-web-tests.py")
        web_files = web_sel.select_web_tests(changed, repo_root)["unit_files"]
    elif args.slice == "pr-web-browser" and args.web_browser_mode == "changed":
        web_sel = _load_sibling_module("ci-select-web-tests.py")
        web_files = web_sel.select_web_tests(changed, repo_root)["browser_files"]

    res = compute_slice_fingerprint(
        tree,
        args.slice,
        repo=args.repo,
        pr_number=args.pr_number,
        base_branch=args.base_branch,
        runner_class=args.runner_class,
        mode=args.mode,
        base_tree=base_tree,
        rust_commands=rust_commands,
        rust_full=args.rust_full,
        fast_plan=fast_rust_plan(changed, args.rust_target_scope, args.rust_parts or [], args.rust_ci_meta)
        if args.slice in FAST_RUST_JOBS else None,
        web_files=web_files,
        web_browser_mode=args.web_browser_mode,
    )
    if args.format == "fingerprint":
        print(res["fingerprint"])
    elif args.format == "inputs":
        for p in res["inputs"]:
            print(p)
    else:
        summary = {k: v for k, v in res.items() if k != "inputs"}
        print(json.dumps(summary, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
