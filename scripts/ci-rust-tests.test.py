#!/usr/bin/env python3
"""Tests for scripts/ci-rust-tests.sh: every Cargo workspace crate runs in a lane=full Rust test shard.

    python3 scripts/ci-rust-tests.test.py

The live tests read the real workspace (cargo metadata) and the real rust-tests matrix in .github/workflows/ci.yml;
the fixture tests feed metadata and a workflow through CI_RUST_TESTS_METADATA and CI_RUST_TESTS_WORKFLOW.
"""

from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "ci-rust-tests.sh"
WORKFLOW = REPO_ROOT / ".github" / "workflows" / "ci.yml"
HAS_CARGO = shutil.which("cargo") is not None


def matrix_shards(workflow_text: str) -> list[str]:
    """The shard list of the rust-tests job's matrix."""
    job = workflow_text.split("\n  rust-tests:\n", 1)[1].split("\n  rust:\n", 1)[0]
    match = re.search(r"^\s+shard:\s*\[([^\]]*)\]", job, re.MULTILINE)
    assert match, "rust-tests matrix has no shard list"
    return [s.strip() for s in match.group(1).split(",") if s.strip()]


def run(*args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", str(SCRIPT), *args],
        cwd=REPO_ROOT,
        env={**os.environ, **(env or {})},
        text=True,
        capture_output=True,
        check=False,
    )


def tested_packages(printed: str) -> set[str]:
    """Package names the printed cargo commands test (-p <name>)."""
    return set(re.findall(r"(?:^|\s)-p\s+(\S+)", printed))


def package(name: str, tests: tuple[str, ...] = ()) -> dict[str, object]:
    targets = [{"name": name.replace("-", "_"), "kind": ["lib"]}] + [{"name": t, "kind": ["test"]} for t in tests]
    return {"name": name, "targets": targets, "manifest_path": f"/ws/crates/{name}/Cargo.toml"}


FIXTURE_CORE = ["goat2-contracts", "goat2-memory", "goat2-mesh", "goat2-control", "goat2-thread-store", "goat2-repo-map"]
FULL_MATRIX = "core, engines, host-crates, host-lib, host-it-1-of-2, host-it-2-of-2"


class Fixture:
    """A temporary metadata file and workflow for one fixture case."""

    def __init__(self, names: list[str], matrix: str = FULL_MATRIX) -> None:
        self.dir = tempfile.TemporaryDirectory()
        root = pathlib.Path(self.dir.name)
        packages = [package(n) for n in names] + [package("goat2-host", ("alpha", "beta"))]
        (root / "metadata.json").write_text(json.dumps({"packages": packages, "workspace_root": "/ws"}))
        (root / "ci.yml").write_text(
            "jobs:\n  rust-tests:\n    strategy:\n      matrix:\n        shard: [" + matrix + "]\n  rust:\n    name: Rust\n"
        )
        self.env = {"CI_RUST_TESTS_METADATA": str(root / "metadata.json"), "CI_RUST_TESTS_WORKFLOW": str(root / "ci.yml")}

    def __enter__(self) -> "Fixture":
        return self

    def __exit__(self, *_: object) -> None:
        self.dir.cleanup()


class LiveWorkspaceTests(unittest.TestCase):
    def test_the_script_is_committed_executable(self) -> None:
        # ci.yml runs scripts/ci-rust-tests.sh as a command (not through bash): without the bit every shard exits 126.
        mode = subprocess.check_output(["git", "ls-files", "-s", "scripts/ci-rust-tests.sh"], cwd=REPO_ROOT, text=True).split()[0]
        self.assertEqual(mode, "100755")
        self.assertTrue(os.access(SCRIPT, os.X_OK))

    @unittest.skipUnless(HAS_CARGO, "needs cargo for cargo metadata")
    def test_the_ci_matrix_tests_every_workspace_crate(self) -> None:
        meta = json.loads(
            subprocess.check_output(
                ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=REPO_ROOT, text=True
            )
        )
        workspace = {p["name"] for p in meta["packages"]}
        covered: set[str] = set()
        for shard in matrix_shards(WORKFLOW.read_text()):
            proc = run(shard, "--print")
            self.assertEqual(proc.returncode, 0, f"{shard}: {proc.stderr}")
            covered |= tested_packages(proc.stdout)
        # Spot-check the crates this check was written for.
        for name in ("goat2-client-core", "goat2-client-markdown", "goat2-client-cache", "goat2-client-ffi"):
            self.assertIn(name, workspace)
        self.assertEqual(sorted(workspace - covered), [], "workspace crates no rust-tests shard runs")

    @unittest.skipUnless(HAS_CARGO, "needs cargo for cargo metadata")
    def test_coverage_mode_passes_on_the_real_workspace_and_matrix(self) -> None:
        proc = run("coverage")
        self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
        self.assertIn("every workspace crate", proc.stdout)


class FixtureTests(unittest.TestCase):
    def test_a_new_crate_lands_in_a_shard_by_itself(self) -> None:
        names = FIXTURE_CORE + ["goat2-client-foo", "goat2-engine-x", "goat2-host-kit", "goat2-client-bar", "goat2-parity"]
        with Fixture(names) as fx:
            core = run("core", "--print", env=fx.env)
            self.assertEqual(core.returncode, 0, core.stderr)
            self.assertEqual(
                tested_packages(core.stdout), set(FIXTURE_CORE) | {"goat2-client-foo", "goat2-client-bar"}
            )
            engines = run("engines", "--print", env=fx.env)
            self.assertEqual(engines.returncode, 0, engines.stderr)
            self.assertEqual(tested_packages(engines.stdout), {"goat2-engine-x"})
            host_crates = run("host-crates", "--print", env=fx.env)
            self.assertEqual(tested_packages(host_crates.stdout), {"goat2-host-kit"})
            self.assertEqual(run("coverage", env=fx.env).returncode, 0)

    def test_crates_that_run_the_host_binary_follow_the_host_build(self) -> None:
        with Fixture(FIXTURE_CORE + ["goat2-engine-x", "goat2-host-kit", "goat2-parity"]) as fx:
            first = run("host-it-1-of-2", "--print", env=fx.env)
            self.assertEqual(first.returncode, 0, first.stderr)
            lines = [l.removeprefix("+ ") for l in first.stdout.splitlines()]
            build = lines.index("cargo build --locked -p goat2-host --bins")
            self.assertEqual(lines[build + 1], "cargo test --locked --no-fail-fast -p goat2-parity")
            self.assertNotIn("goat2-parity", run("core", "--print", env=fx.env).stdout)
            self.assertNotIn("goat2-parity", run("host-it-2-of-2", "--print", env=fx.env).stdout)
        with Fixture(FIXTURE_CORE + ["goat2-engine-x", "goat2-host-kit"]) as fx:
            # A renamed or removed goat2-parity fails the coverage check instead of silently dropping its tests.
            proc = run("coverage", env=fx.env)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("goat2-parity", proc.stdout + proc.stderr)

    def test_coverage_fails_when_the_matrix_drops_a_shard(self) -> None:
        with Fixture(FIXTURE_CORE + ["goat2-engine-x", "goat2-host-kit"], "core, host-crates, host-lib, host-it-1-of-2, host-it-2-of-2") as fx:
            proc = run("coverage", env=fx.env)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("engines", proc.stdout + proc.stderr)

    def test_coverage_fails_when_host_integration_shards_skip_an_index(self) -> None:
        with Fixture(FIXTURE_CORE + ["goat2-engine-x", "goat2-host-kit"], "core, engines, host-crates, host-lib, host-it-1-of-3, host-it-3-of-3") as fx:
            proc = run("coverage", env=fx.env)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("host-it", proc.stdout + proc.stderr)

    def test_coverage_fails_when_a_core_crate_is_missing(self) -> None:
        with Fixture(["goat2-contracts", "goat2-engine-x", "goat2-host-kit"]) as fx:
            proc = run("coverage", env=fx.env)
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("goat2-memory", proc.stdout + proc.stderr)

    def test_without_engine_crates_the_engines_shard_fails_instead_of_testing_nothing(self) -> None:
        with Fixture(FIXTURE_CORE + ["goat2-host-kit"]) as fx:
            proc = run("engines", "--print", env=fx.env)
            self.assertNotEqual(proc.returncode, 0)


if __name__ == "__main__":
    unittest.main(verbosity=2)
