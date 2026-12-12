#!/usr/bin/env python3
"""Unit tests for scripts/ci-select-rust-crates.py against GOAT 2's real Cargo workspace."""

from __future__ import annotations

import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SCRIPT = REPO_ROOT / "scripts" / "ci-select-rust-crates.py"


def run_selector(
    *args: str, stdin_text: str | None = None, expect_ok: bool = True
) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(
        [sys.executable, str(SCRIPT), "--repo-root", str(REPO_ROOT), *args],
        input=stdin_text,
        text=True,
        capture_output=True,
        check=False,
    )
    if expect_ok and proc.returncode != 0:
        raise AssertionError(
            f"selector failed (rc={proc.returncode}):\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    return proc


class CiSelectRustCratesTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        meta_raw = subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
            cwd=REPO_ROOT,
            text=True,
        )
        cls.metadata = json.loads(meta_raw)
        cls.workspace_crates = {p["name"] for p in cls.metadata["packages"]}
        cls._tmp = tempfile.TemporaryDirectory()
        cls.meta_file = pathlib.Path(cls._tmp.name) / "metadata.json"
        cls.meta_file.write_text(meta_raw, encoding="utf-8")

    @classmethod
    def tearDownClass(cls) -> None:
        cls._tmp.cleanup()

    def run_cached(
        self, *args: str, stdin_text: str | None = None, expect_ok: bool = True
    ) -> subprocess.CompletedProcess[str]:
        return run_selector(
            "--metadata",
            str(self.meta_file),
            *args,
            stdin_text=stdin_text,
            expect_ok=expect_ok,
        )

    def test_live_cargo_metadata_end_to_end(self) -> None:
        proc = run_selector(
            "--changed-stdin",
            stdin_text="crates/goat2-host-ws/src/ws/push_fold.rs\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertIn("goat2-host-ws", data["crates"])
        self.assertIn("goat2-host", data["crates"])
        self.assertGreaterEqual(len(self.workspace_crates), 40)

    def test_leaf_crate_selects_minimal_reverse_dep_closure(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-host-ws/src/ws/push_fold.rs\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-host-ws"])
        # goat2-host-ws -> goat2-host -> goat2-parity (implicit wire dep) and goat2-host-core (implicit edge), whose
        # dependents goat2-host-bot and goat2-host-mcp-dispatch follow. Minimal means a small slice of the workspace.
        self.assertIn("goat2-host-ws", data["crates"])
        self.assertIn("goat2-host", data["crates"])
        self.assertIn("goat2-parity", data["crates"])
        self.assertIn("goat2-host-core", data["crates"])
        self.assertLessEqual(len(data["crates"]), len(self.workspace_crates) // 5)
        self.assertEqual(
            data["check_args"],
            [arg for c in data["crates"] for arg in ("-p", c)],
        )
        self.assertFalse(data["rust_deps_changed"])

    def test_screen_cell_includes_implicit_include_str_dependent(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-screen-cell/src/prelude.js\n",
        )
        data = json.loads(proc.stdout)
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-screen-cell"])
        # crates/goat2-host-screen/src/screen/app_port.rs embeds goat2-screen-cell/src/prelude.js
        self.assertIn("goat2-screen-cell", data["crates"])
        self.assertIn("goat2-host-screen", data["crates"])
        self.assertIn("goat2-host", data["crates"])
        self.assertLess(len(data["crates"]), len(self.workspace_crates))

    def test_core_contract_crate_includes_wide_reverse_dep_closure(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-contracts/src/lib.rs\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["touched"], ["goat2-contracts"])
        # goat2-contracts has 40+ reverse dependents including goat2-parity (include_str!)
        self.assertIn("goat2-contracts", data["crates"])
        self.assertIn("goat2-host", data["crates"])
        self.assertIn("goat2-parity", data["crates"])
        self.assertGreaterEqual(len(data["crates"]), 35)

    def test_cargo_lock_and_root_manifest_fall_back_to_workspace_and_flag_deps(self) -> None:
        for path in ("Cargo.lock", "Cargo.toml", "rust-toolchain.toml", ".cargo/config.toml"):
            with self.subTest(path=path):
                proc = self.run_cached("--changed-stdin", stdin_text=f"{path}\n")
                data = json.loads(proc.stdout)
                self.assertTrue(data["rust"])
                self.assertEqual(data["mode"], "workspace")
                self.assertEqual(data["check_args"], ["--workspace"])
                self.assertTrue(data["rust_deps_changed"])

    def test_crate_cargo_toml_flags_rust_deps_changed_while_staying_scoped(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-host-ws/Cargo.toml\n",
        )
        data = json.loads(proc.stdout)
        self.assertEqual(data["mode"], "scoped")
        self.assertTrue(data["rust_deps_changed"])
        self.assertIn("goat2-host-ws", data["crates"])

    def test_docs_only_and_rust_free_paths_skip_rust(self) -> None:
        paths = "\n".join(
            [
                "README.md",
                "AGENTS.md",
                "docs/RELEASE.md",
                ".github/PULL_REQUEST_TEMPLATE.md",
                "apps/web/src/App.tsx",
                "apps/mobile/src/App.tsx",
                "apps/desktop/src/main.ts",
                "packages/contracts/src/index.ts",
                "packages/shared/src/index.ts",
                "packages/client-runtime/src/index.ts",
                "packages/pen-protocol/src/wire.ts",
                "packages/goat2-client/src/index.ts",
            ]
        )
        proc = self.run_cached("--changed-stdin", stdin_text=paths + "\n")
        data = json.loads(proc.stdout)
        self.assertFalse(data["rust"])
        self.assertEqual(data["mode"], "none")
        self.assertEqual(data["crates"], [])
        self.assertEqual(data["check_args"], [])
        self.assertFalse(data["rust_deps_changed"])

    def test_mobile_rust_bridge_is_a_rust_crate_not_mobile_ui(self) -> None:
        # apps/mobile/modules/goat-pen-rs is a Cargo workspace member (goat2-pen-rs); the rest of apps/mobile is not.
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="apps/mobile/modules/goat-pen-rs/src/lib.rs\napps/mobile/src/App.tsx\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-pen-rs"])
        self.assertIn("goat2-pen-rs", data["crates"])
        self.assertNotIn("unmapped", data["reason"])
        manifest = json.loads(
            self.run_cached("--changed-stdin", stdin_text="apps/mobile/modules/goat-pen-rs/Cargo.toml\n").stdout
        )
        self.assertEqual(manifest["touched"], ["goat2-pen-rs"])
        self.assertTrue(manifest["rust_deps_changed"])

    def test_nested_crate_readme_is_not_treated_as_docs_only(self) -> None:
        # crates/goat2-parity/tests/compare.rs uses include_str!("../README.md")
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-parity/README.md\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-parity"])
        self.assertEqual(data["crates"], ["goat2-parity"])

    def test_cross_boundary_embedded_assets_map_to_owning_crates(self) -> None:
        cases = [
            ("packages/contracts-rs/src/generated/ThreadCard.ts", "goat2-contracts"),
            ("packages/secret-redaction/rules.json", "goat2-secret-redaction"),
            ("apps/server/src/device/deviceToolVersions.json", "goat2-host-device"),
            ("pen/protocol/vectors/service.json", "goat2-mesh"),
            ("scripts/fetch-cua-driver.sh", "goat2-host-cua"),
            ("scripts/install-goat2-server.sh", "goat2-host-service"),
        ]
        for path, expected_crate in cases:
            with self.subTest(path=path):
                proc = self.run_cached("--changed-stdin", stdin_text=f"{path}\n")
                data = json.loads(proc.stdout)
                self.assertTrue(data["rust"])
                self.assertIn(expected_crate, data["touched"])
                self.assertIn(expected_crate, data["crates"])

    def test_deleted_or_unowned_crates_path_and_unknown_path_fail_open(self) -> None:
        for path in (
            "crates/goat2-deleted-crate/src/lib.rs",
            "crates/stray-file.txt",
            ".github/workflows/ci.yml",
            "scripts/ci-select-rust-crates.py",
            "unknown-top-level/file.txt",
        ):
            with self.subTest(path=path):
                proc = self.run_cached("--changed-stdin", stdin_text=f"{path}\n")
                data = json.loads(proc.stdout)
                self.assertTrue(data["rust"])
                self.assertEqual(data["mode"], "workspace")
                self.assertEqual(data["check_args"], ["--workspace"])

    def test_empty_diff_fails_open_to_workspace(self) -> None:
        proc = self.run_cached("--changed-stdin", stdin_text="")
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "workspace")
        self.assertEqual(data["check_args"], ["--workspace"])

    def test_force_workspace_keeps_touched_for_pr_rust_test(self) -> None:
        proc = self.run_cached(
            "--force-workspace",
            "--changed-stdin",
            stdin_text="crates/goat2-host-ws/src/lib.rs\n",
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "workspace")
        self.assertEqual(data["check_args"], ["--workspace"])
        self.assertEqual(data["touched"], ["goat2-host-ws"])

    def test_explicit_crates_override_exact_and_validates_strictly(self) -> None:
        proc = self.run_cached("--crates", "goat2-host-ws, goat2-contracts")
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["crates"], ["goat2-contracts", "goat2-host-ws"])
        self.assertEqual(
            data["check_args"],
            ["-p", "goat2-contracts", "-p", "goat2-host-ws"],
        )

        # Reject empty string, shell metacharacters, flags, and unknown crate names (fail-closed)
        for bad in (
            "",
            "goat2-host-ws;whoami",
            "--workspace",
            "goat2-does-not-exist",
            " , , ",
            "$(id)",
        ):
            with self.subTest(bad=bad):
                bad_proc = self.run_cached("--crates", bad, expect_ok=False)
                self.assertNotEqual(bad_proc.returncode, 0)

    def test_github_output_format(self) -> None:
        proc = self.run_cached(
            "--format",
            "github-output",
            "--changed-stdin",
            stdin_text="crates/goat2-parity/src/lib.rs\n",
        )
        kv = dict(line.split("=", 1) for line in proc.stdout.strip().splitlines())
        self.assertEqual(kv["rust"], "true")
        self.assertEqual(kv["mode"], "scoped")
        self.assertEqual(kv["crates"], "goat2-parity")
        self.assertEqual(kv["touched"], "goat2-parity")
        self.assertEqual(kv["check_args"], "-p goat2-parity")
        self.assertEqual(kv["rust_deps_changed"], "false")


if __name__ == "__main__":
    unittest.main()
