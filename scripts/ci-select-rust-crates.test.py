#!/usr/bin/env python3
"""Unit tests for scripts/ci-select-rust-crates.py against GOAT 2's real Cargo workspace."""

from __future__ import annotations

import json
import pathlib
import re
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

    def test_prompt_budget_reaches_the_cli_that_embeds_it(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text="crates/goat2-host-core/src/core/prompt_budget.json\n",
        )
        # crates/goat2-host-cli/src/cli/domains/doctor_audits.rs embeds it, and Cargo.toml does not say so.
        self.assertIn("goat2-host-cli", json.loads(proc.stdout)["crates"])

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
                "apps/mobile-ios/Sources/App/GoatAppBootstrap.swift",
                "apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt",
                "apps/mobile-android/gradle/libs.versions.toml",
                "apps/desktop/src/main.ts",
                "packages/contracts/src/index.ts",
                "packages/shared/src/index.ts",
                "packages/pen-protocol/src/index.ts",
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

    def test_mixed_native_mobile_and_leaf_rust_crate_stays_scoped(self) -> None:
        proc = self.run_cached(
            "--changed-stdin",
            stdin_text=(
                "apps/mobile-ios/Sources/Features/Bots/BotsTabView.swift\n"
                "apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt\n"
                "crates/goat2-host-ws/src/ws/push_fold.rs\n"
            ),
        )
        data = json.loads(proc.stdout)
        self.assertTrue(data["rust"])
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-host-ws"])
        self.assertNotIn("unmapped", data["reason"])

    def test_ci_yml_changes_job_classifies_native_mobile_paths(self) -> None:
        ci_text = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        # Extract the exact bash classifier block from the `changes` job so workflow drift fails this test.
        start = ci_text.index("          docs_only_re='")
        end = ci_text.index("          if [ \"$HAS_CI_RUST_FULL\" = \"true\" ]; then", start)
        classifier_block = "\n".join(line[10:] for line in ci_text[start:end].splitlines())
        script = (
            "set -euo pipefail\n"
            "diff_files=\"$(cat)\"\n"
            + classifier_block
            + "\nprintf 'ts=%s rust=%s rust_deps=%s\\n' \"$need_ts\" \"$need_rust\" \"$rust_deps_changed\"\n"
        )

        def classify(*paths: str) -> dict[str, str]:
            proc = subprocess.run(
                ["bash", "-c", script],
                input="\n".join(paths) + "\n",
                text=True,
                capture_output=True,
                check=True,
            )
            return dict(tok.split("=", 1) for tok in proc.stdout.strip().split())

        cases = [
            # Pure Native iOS PR: skips both Fast TS and Fast Rust/Windows Rust.
            (
                ("apps/mobile-ios/Sources/App/GoatAppBootstrap.swift", "apps/mobile-ios/project.yml", "apps/mobile-ios/Resources/Assets.xcassets/Contents.json"),
                {"ts": "false", "rust": "false", "rust_deps": "false"},
            ),
            # Pure Native Android PR: skips both Fast TS and Fast Rust/Windows Rust.
            (
                ("apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt", "apps/mobile-android/app/build.gradle.kts", "apps/mobile-android/gradle/libs.versions.toml"),
                {"ts": "false", "rust": "false", "rust_deps": "false"},
            ),
            # Native Android JS asset (oxlint/ratchets inspect .js under apps/): keeps Fast TS on, skips Rust.
            (
                ("apps/mobile-android/app/src/main/assets/live_visual/chart_runtime.js",),
                {"ts": "true", "rust": "false", "rust_deps": "false"},
            ),
            # Native mobile .sql or package.json: keeps Fast TS on, skips Rust.
            (
                ("apps/mobile-ios/schema.sql",),
                {"ts": "true", "rust": "false", "rust_deps": "false"},
            ),
            (
                ("apps/mobile-android/package.json",),
                {"ts": "true", "rust": "false", "rust_deps": "false"},
            ),
            # Non-package.json JSON asset under native mobile still skips Fast TS.
            (
                ("apps/mobile-android/app/src/main/assets/my_package.json",),
                {"ts": "false", "rust": "false", "rust_deps": "false"},
            ),
            # Mixed native mobile + web triggers Fast TS only.
            (
                ("apps/mobile-ios/Sources/App/GoatAppBootstrap.swift", "apps/web/src/App.tsx"),
                {"ts": "true", "rust": "false", "rust_deps": "false"},
            ),
            # Mixed native mobile + Rust triggers both Fast TS (ratchets scan Rust) and Fast Rust.
            (
                ("apps/mobile-android/app/src/main/java/si/goat/mobile/MainActivity.kt", "crates/goat2-host-ws/src/lib.rs"),
                {"ts": "true", "rust": "true", "rust_deps": "false"},
            ),
        ]
        for paths, expected in cases:
            with self.subTest(paths=paths):
                self.assertEqual(classify(*paths), expected)

    def test_native_android_push_paths_match_cache_key_files(self) -> None:
        wf = (REPO_ROOT / ".github" / "workflows" / "native-android.yml").read_text(encoding="utf-8")
        pr_section = wf.split("\n  pull_request:\n", 1)[1].split("\n  push:\n", 1)[0]
        push_section = wf.split("\n  push:\n", 1)[1].split("\n  workflow_dispatch:", 1)[0]
        pr_paths = re.findall(r"^\s*-\s+'([^']+)'\s*$", pr_section, re.MULTILINE)
        push_paths = re.findall(r"^\s*-\s+'([^']+)'\s*$", push_section, re.MULTILINE)
        self.assertEqual(
            pr_paths,
            [
                "apps/mobile-android/**",
                "native/android/libs/**",
                "scripts/check-native-mobile-ratchets.ts",
                "scripts/lib/ratchet-native-mobile.ts",
                ".github/workflows/native-android.yml",
            ],
        )
        self.assertEqual(
            push_paths,
            [
                "apps/mobile-android/**/*.gradle.kts",
                "apps/mobile-android/gradle/libs.versions.toml",
                "apps/mobile-android/gradle/wrapper/gradle-wrapper.properties",
                ".github/workflows/native-android.yml",
            ],
        )
        # Every cache-key hashFiles(...) argument in the workflow must appear in push_paths.
        for call in re.findall(r"hashFiles\(([^)]+)\)", wf):
            for arg in re.findall(r"'([^']+)'", call):
                self.assertIn(arg, push_paths)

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
            ("packages/contracts-rs/schema/ClientFrame.schema.json", "goat2-host-cli"),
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

    def test_the_shared_bot_face_data_selects_the_rust_face(self) -> None:
        for path in ("packages/bot-face/rig/face-rig.json", "packages/bot-face/fixtures/face-frames.json"):
            with self.subTest(path=path):
                data = json.loads(self.run_cached("--changed-stdin", stdin_text=f"{path}\n").stdout)
                self.assertEqual(data["mode"], "scoped")
                self.assertEqual(set(data["touched"]), {"goat2-bot-face", "goat2-client-ffi"})

    def test_pen_transport_packages_also_select_the_phone_transport(self) -> None:
        for path in (
            "pen/internal/relayserver/relayserver.go",
            "pen/internal/daemon/clients.go",
            "pen/internal/session/session.go",
            "pen/internal/phoneoracle/responder.go",
            "pen/internal/interoptest/main.go",
            "pen/conformance-vectors/01-noise-handshake.json",
            # Go's copy of the relay lists goat2-pen-proto has (re-exported by goat2-mobile-transport).
            "pen/internal/relays/release.txt",
        ):
            with self.subTest(path=path):
                data = json.loads(self.run_cached("--changed-stdin", stdin_text=f"{path}\n").stdout)
                for crate in ("goat2-mobile-transport", "goat2-client-ffi", "goat2-host-mesh", "goat2-host"):
                    self.assertIn(crate, data["touched"])
        # Other pen/ paths keep the host-only mapping.
        data = json.loads(self.run_cached("--changed-stdin", stdin_text="pen/internal/mdns/mdns.go\n").stdout)
        self.assertNotIn("goat2-client-ffi", data["touched"])
        self.assertIn("goat2-host-mesh", data["touched"])

    PEN_RUST_CRATES = {
        "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net", "goat2-pen-discovery", "goat2-pen-node", "goat2-pen-relay",
        "goat2-pen-cli",
    }
    # The test peers build on goat2-pen-proto, so every change of it reaches them.
    PEN_TEST_CRATES = {"goat2-pen-testkit"}

    def test_pen_go_packages_select_the_rust_crates_that_port_them(self) -> None:
        # docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md, "Target architecture": the crate that ports
        # each Go package, plus goat2-pen-cli for Go compiled into the oracle binary its harness runs (D8).
        cases = {
            "pen/internal/wire/wire.go": {"goat2-pen-proto", "goat2-pen-cli"},
            "pen/internal/session/pq.go": {"goat2-pen-proto", "goat2-pen-cli"},
            "pen/internal/ident/ident.go": {"goat2-pen-proto", "goat2-pen-cli"},
            "pen/internal/login/login.go": {"goat2-pen-proto", "goat2-pen-cli"},
            "pen/internal/strictjson/strictjson.go": {"goat2-pen-proto", "goat2-pen-cli"},
            "pen/internal/mesh/store.go": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-cli"},
            "pen/internal/state/lock_windows.go": {"goat2-pen-store", "goat2-pen-cli"},
            "pen/internal/stream/stream.go": {"goat2-pen-proto", "goat2-pen-net", "goat2-pen-cli"},
            "pen/internal/relay/uplink.go": {"goat2-pen-proto", "goat2-pen-net", "goat2-pen-cli"},
            "pen/internal/traffic/meter.go": {"goat2-pen-net", "goat2-pen-cli"},
            "pen/internal/pathrace/pathrace.go": {"goat2-pen-net", "goat2-pen-cli"},
            # goat2-pen-relay ports the relay server (P3-0).
            "pen/internal/relayserver/relayserver.go": {
                "goat2-pen-net", "goat2-pen-node", "goat2-pen-relay", "goat2-pen-cli",
            },
            "pen/internal/relayserver/push_apns.go": {
                "goat2-pen-net", "goat2-pen-node", "goat2-pen-relay", "goat2-pen-cli",
            },
            "pen/internal/daemon/control.go": {
                "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net", "goat2-pen-node", "goat2-pen-cli",
            },
            "pen/internal/daemon/pending.go": {
                "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net", "goat2-pen-node", "goat2-pen-cli",
            },
            # goat2-pen-node has a copy of the dashboard's files (src/dashboard/assets/).
            "pen/internal/daemon/dashboard/app.js": {
                "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net", "goat2-pen-node", "goat2-pen-cli",
            },
            "pen/internal/mdns/wire.go": {"goat2-pen-discovery", "goat2-pen-cli"},
            "pen/internal/magicdns/dial.go": {"goat2-pen-discovery", "goat2-pen-cli"},
            "pen/internal/directaddrs/directaddrs.go": {"goat2-pen-discovery", "goat2-pen-cli"},
            "pen/internal/cli/pqflag.go": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-cli"},
            # relay serve's library half is ported in goat2-pen-relay (P3-0); relay check is in goat2-pen-cli.
            "pen/internal/cli/relaycmd.go": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-relay", "goat2-pen-cli"},
            "pen/internal/cli/relaycmd_security.go": {
                "goat2-pen-proto", "goat2-pen-store", "goat2-pen-relay", "goat2-pen-cli",
            },
            "pen/internal/cli/relaypush.go": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-relay", "goat2-pen-cli"},
            "pen/internal/cli/relaycmd_sighup_unix.go": {
                "goat2-pen-proto", "goat2-pen-store", "goat2-pen-relay", "goat2-pen-cli",
            },
            "pen/internal/cli/relaycheck.go": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-cli"},
            "pen/main.go": {"goat2-pen-cli"},
            "pen/conformance-vectors/04-pathrace-selection.json": {"goat2-pen-proto", "goat2-pen-net"},
            "pen/protocol/vectors/mesh.json": {"goat2-pen-proto", "goat2-pen-store", "goat2-pen-net"},
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                data = json.loads(self.run_cached("--no-rdeps", "--changed-stdin", stdin_text=f"{path}\n").stdout)
                self.assertEqual(data["mode"], "scoped")
                self.assertEqual(set(data["touched"]) & self.PEN_RUST_CRATES, expected)
                # The host consumers of the Go binary keep their selection.
                self.assertLessEqual({"goat2-host-mesh", "goat2-host", "goat2-mesh"}, set(data["touched"]))

    def test_the_host_vector_package_selects_only_the_crates_that_read_its_vectors(self) -> None:
        # pen/conformance-vectors/host is test-only Go: the phone and host crates neither read nor build it.
        data = json.loads(
            self.run_cached("--changed-stdin", stdin_text="pen/conformance-vectors/host/flags_test.go\n").stdout
        )
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-pen-discovery", "goat2-pen-net", "goat2-pen-proto", "goat2-pen-store"])
        # The check set adds reverse dependencies: since gate X-1 the phone transport depends on goat2-pen-proto, and
        # goat2-host-mesh does for sealed secret answers (secret_seal), so both and everything above them are checked too.
        phone = json.loads(
            self.run_cached("--changed-stdin", stdin_text="crates/goat2-mobile-transport/src/lib.rs\n").stdout
        )
        self.assertIn("goat2-client-ffi", phone["crates"])
        mesh = json.loads(
            self.run_cached("--changed-stdin", stdin_text="crates/goat2-host-mesh/src/lib.rs\n").stdout
        )
        self.assertIn("goat2-host", mesh["crates"])
        self.assertEqual(
            set(data["crates"]),
            self.PEN_RUST_CRATES | self.PEN_TEST_CRATES | set(phone["crates"]) | set(mesh["crates"]),
        )

    def test_the_node_crate_selects_itself_and_the_cli_only(self) -> None:
        # goat2-pen-node (layer 3, P2-0) is used only by goat2-pen-cli; no host or phone crate depends on it (D10).
        data = json.loads(
            self.run_cached("--changed-stdin", stdin_text="crates/goat2-pen-node/src/runtime/mod.rs\n").stdout
        )
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-pen-node"])
        self.assertEqual(set(data["crates"]), {"goat2-pen-node", "goat2-pen-cli"})

    def test_the_relay_crate_selects_itself_and_the_cli_only(self) -> None:
        # goat2-pen-relay (layer 3, P3-0) is used only by goat2-pen-cli; no host or phone crate depends on it (D10).
        data = json.loads(
            self.run_cached("--changed-stdin", stdin_text="crates/goat2-pen-relay/src/room/mod.rs\n").stdout
        )
        self.assertEqual(data["mode"], "scoped")
        self.assertEqual(data["touched"], ["goat2-pen-relay"])
        self.assertEqual(set(data["crates"]), {"goat2-pen-relay", "goat2-pen-cli"})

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



def load_selector_module():
    import importlib.util

    spec = importlib.util.spec_from_file_location("ci_select_rust_crates", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class PrRustTestShardTests(unittest.TestCase):
    """--pr-shards / --pr-shard: the ci:rust-test opt-in runs touched crates in the lane=full rust-tests buckets."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.mod = load_selector_module()
        cls.metadata = json.loads(
            subprocess.check_output(
                ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=REPO_ROOT, text=True
            )
        )
        workflow = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        cls.n = cls.mod.host_it_total(workflow)
        cls.crate_dirs, cls.rdeps = cls.mod.build_workspace_graph(cls.mod.load_toml_workspace(REPO_ROOT))
        # What lane=full runs in each rust-tests shard (scripts/ci-rust-tests.sh --print).
        job = workflow.split("\n  rust-tests:\n", 1)[1].split("\n  rust:\n", 1)[0]
        matrix = re.search(r"^\s+shard:\s*\[([^\]]*)\]", job, re.MULTILINE)
        assert matrix
        cls.full_shards = {}
        for shard in (s.strip() for s in matrix.group(1).split(",") if s.strip()):
            cls.full_shards[shard] = subprocess.check_output(
                ["bash", str(REPO_ROOT / "scripts" / "ci-rust-tests.sh"), shard, "--print"], cwd=REPO_ROOT, text=True
            )

    def plan(self, *paths: str) -> dict[str, list[str]]:
        return self.mod.plan_pr_rust_tests(list(paths), self.crate_dirs, self.rdeps, REPO_ROOT, self.n)

    @staticmethod
    def targets_of(plan: dict[str, list[str]]) -> list[str]:
        return sorted(re.findall(r"--test (\S+)", " ".join(c for cmds in plan.values() for c in cmds)))

    def test_the_cargo_toml_workspace_matches_cargo_metadata(self) -> None:
        toml_ws = self.mod.load_toml_workspace(REPO_ROOT)
        self.assertEqual(
            {p["name"]: p["manifest_path"] for p in toml_ws["packages"]},
            {p["name"]: p["manifest_path"] for p in self.metadata["packages"]},
        )
        host = next(p for p in self.metadata["packages"] if p["name"] == "goat2-host")
        self.assertEqual(
            self.mod.host_test_targets(REPO_ROOT / "crates" / "goat2-host" / "tests"),
            sorted(t["name"] for t in host["targets"] if "test" in t["kind"]),
        )

    def test_every_crate_lands_in_the_lane_full_shard_that_tests_it(self) -> None:
        for name, rel_dir in sorted(self.crate_dirs.items()):
            with self.subTest(crate=name):
                plan = self.plan(f"{rel_dir}/src/lib.rs")
                self.assertEqual(len(plan), 1, plan)
                (shard,) = plan
                if name == "goat2-host":
                    self.assertEqual(shard, "host-lib")
                    self.assertIn("-p goat2-host --lib", self.full_shards[shard])
                    continue
                self.assertIn(shard, self.full_shards, f"{name} planned into {shard}, not a lane=full shard")
                self.assertRegex(self.full_shards[shard], rf"(?:^|\s)-p {re.escape(name)}(?:\s|$)")
                self.assertRegex(" ".join(plan[shard]), rf"(?:^|\s)-p {re.escape(name)}(?:\s|$)")

    def test_every_host_test_target_runs_in_its_lane_full_host_it_shard(self) -> None:
        for target in self.mod.host_test_targets(REPO_ROOT / "crates" / "goat2-host" / "tests"):
            with self.subTest(target=target):
                plan = self.plan(f"crates/goat2-host/tests/{target}.rs")
                full = [s for s, out in self.full_shards.items() if re.search(rf"--test {re.escape(target)}(?:\s|$)", out)]
                self.assertEqual(list(plan), full)
                self.assertEqual(plan[full[0]], [f"cargo test --locked --no-fail-fast -p goat2-host --test {target}"])

    def test_only_the_touched_crates_of_a_shard_run(self) -> None:
        plan = self.plan("crates/goat2-host-ws/src/lib.rs", "crates/goat2-memory/src/lib.rs", "docs/x.md")
        self.assertEqual(plan, {
            "core": ["cargo test --locked --no-fail-fast -p goat2-memory"],
            "host-crates": ["cargo test --locked --no-fail-fast -p goat2-host-ws"],
        })

    def test_a_transport_change_also_runs_the_ffi_harness(self) -> None:
        self.assertEqual(self.plan("crates/goat2-mobile-transport/src/pen/failback.rs"), {
            "core": ["cargo test --locked --no-fail-fast -p goat2-client-ffi -p goat2-mobile-transport"],
        })

    def test_a_shared_proto_change_also_runs_the_phone_tests_that_pin_it(self) -> None:
        # Gate X-1 moved the phone's identity, noise, wire, stream and login modules into goat2-pen-proto.
        self.assertEqual(self.plan("crates/goat2-pen-proto/src/pen/noise.rs"), {
            "core": ["cargo test --locked --no-fail-fast -p goat2-client-ffi -p goat2-mobile-transport -p goat2-pen-proto"],
        })
        # Its host-only modules do not reach the phone.
        self.assertEqual(self.plan("crates/goat2-pen-proto/src/control.rs"), {
            "core": ["cargo test --locked --no-fail-fast -p goat2-pen-proto"],
        })

    def test_a_host_vector_change_runs_the_pen_rust_crates_that_read_it(self) -> None:
        self.assertEqual(self.plan("pen/conformance-vectors/host/doc.go"), {
            "core": [
                "cargo test --locked --no-fail-fast -p goat2-pen-discovery -p goat2-pen-net -p goat2-pen-proto"
                " -p goat2-pen-store"
            ],
        })

    def test_a_go_pq_flag_change_runs_the_crates_that_port_its_policy_and_marker(self) -> None:
        # pen/internal/cli/pqflag.go: PQ policy (goat2-pen-proto), saved marker (goat2-pen-store), global flag
        # (goat2-pen-cli); the phone and host crates keep their shards.
        core = self.plan("pen/internal/cli/pqflag.go")["core"]
        self.assertEqual(len(core), 1)
        for crate in ("goat2-pen-cli", "goat2-pen-proto", "goat2-pen-store", "goat2-mobile-transport"):
            self.assertRegex(core[0], rf"(?:^|\s)-p {crate}(?:\s|$)")
        self.assertNotIn("goat2-pen-discovery", core[0])

    def test_a_go_daemon_change_runs_the_node_that_ports_it(self) -> None:
        # pen/internal/daemon is ported by goat2-pen-node (P2-0); its tests run in the core shard with the other ports.
        core = self.plan("pen/internal/daemon/control.go")["core"]
        self.assertEqual(len(core), 1)
        for crate in ("goat2-pen-node", "goat2-pen-cli", "goat2-pen-proto", "goat2-pen-store", "goat2-pen-net"):
            self.assertRegex(core[0], rf"(?:^|\s)-p {crate}(?:\s|$)")

    def test_a_node_change_also_runs_the_harnesses_that_drive_it(self) -> None:
        # D8: the process-level harness that exercises the node lives in goat2-pen-cli; the phone's runs goat2-pen-rust.
        self.assertEqual(self.plan("crates/goat2-pen-node/src/runtime/mod.rs"), {
            "core": [
                "cargo test --locked --no-fail-fast -p goat2-client-ffi -p goat2-mobile-transport -p goat2-pen-cli"
                " -p goat2-pen-node"
            ],
        })

    def test_a_relay_change_also_runs_the_harnesses_that_drive_it(self) -> None:
        # relay serve and the P3-E load harness live in goat2-pen-cli; the net, node and phone tests dial goat2-pen-rust.
        self.assertEqual(self.plan("crates/goat2-pen-relay/src/tunnel/mod.rs"), {
            "core": [
                "cargo test --locked --no-fail-fast -p goat2-client-ffi -p goat2-mobile-transport -p goat2-pen-cli"
                " -p goat2-pen-net -p goat2-pen-node -p goat2-pen-relay"
            ],
        })

    def test_a_cli_change_also_runs_the_phone_harness(self) -> None:
        self.assertEqual(self.plan("crates/goat2-pen-cli/src/verbs/up.rs"), {
            "core": [
                "cargo test --locked --no-fail-fast -p goat2-client-ffi -p goat2-mobile-transport -p goat2-pen-cli"
            ],
        })

    def test_a_go_relay_server_change_runs_the_relay_that_ports_it(self) -> None:
        core = self.plan("pen/internal/relayserver/tunnel.go")["core"]
        self.assertEqual(len(core), 1)
        for crate in ("goat2-pen-relay", "goat2-pen-cli", "goat2-pen-net", "goat2-pen-node"):
            self.assertRegex(core[0], rf"(?:^|\s)-p {crate}(?:\s|$)")

    def test_lockfile_or_ci_only_changes_run_the_smoke_shard(self) -> None:
        for paths in (("Cargo.lock",), (".github/workflows/ci.yml",), ("rust-toolchain.toml", "docs/a.md")):
            with self.subTest(paths=paths):
                self.assertEqual(self.plan(*paths), {"smoke": ["cargo test --locked --no-fail-fast -p goat2-contracts"]})

    def test_host_source_runs_library_tests_and_never_the_integration_shards(self) -> None:
        self.assertEqual(list(self.plan("crates/goat2-host/src/lib.rs", "crates/goat2-host/Cargo.toml")), ["host-lib"])
        # pen/ maps to goat2-host with no path inside it: its library tests.
        self.assertIn("host-lib", self.plan("pen/go.mod"))

    def test_shared_test_folders_run_only_the_targets_that_use_them(self) -> None:
        self.assertEqual(self.targets_of(self.plan("crates/goat2-host/tests/support/vcs_ready.rs")), ["forge_wiring", "remote_panels"])
        self.assertIn("code_mode", self.targets_of(self.plan("crates/goat2-host/tests/fixtures/legacy_plan_runtime.jsonl")))
        self.assertEqual(self.targets_of(self.plan("crates/goat2-host/tests/core_behaviour/cross_thread.rs")), ["core_behaviour"])

    def test_a_deleted_test_target_runs_nothing_for_the_host(self) -> None:
        self.assertEqual(list(self.plan("crates/goat2-host/tests/no_such_target_any_more.rs")), ["smoke"])

    def test_host_binary_crates_follow_the_host_build_in_host_it_1(self) -> None:
        self.assertEqual(self.plan("crates/goat2-parity/src/lib.rs"), {f"host-it-1-of-{self.n}": [
            "cargo build --locked -p goat2-host --bins",
            "cargo test --locked --no-fail-fast -p goat2-parity",
        ]})

    def test_the_cli_plans_without_cargo_and_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory() as empty_bin:
            def cli(*args: str) -> subprocess.CompletedProcess[str]:
                return subprocess.run(
                    [sys.executable, str(SCRIPT), "--repo-root", str(REPO_ROOT), *args],
                    env={"PATH": empty_bin}, text=True, capture_output=True, check=False,
                )

            shards = cli("--pr-shards", "--changed-file", "crates/goat2-host-ws/src/lib.rs", "--changed-file", "crates/goat2-host/src/lib.rs")
            self.assertEqual(shards.returncode, 0, shards.stderr)
            self.assertEqual(shards.stdout.strip(), '["host-crates","host-lib"]')
            one = cli("--pr-shard", "host-lib", "--changed-file", "crates/goat2-host/src/lib.rs")
            self.assertEqual(one.stdout.strip(), "cargo test --locked --no-fail-fast -p goat2-host --lib")
            self.assertEqual(cli("--pr-shard", "core", "--changed-file", "crates/goat2-host/src/lib.rs").returncode, 2)
            workflow = pathlib.Path(empty_bin) / "ci.yml"
            workflow.write_text("jobs:\n  rust-tests:\n    x: 1\n  rust:\n    y: 2\n", encoding="utf-8")
            self.assertEqual(cli("--pr-shards", "--workflow", str(workflow), "--changed-file", "Cargo.lock").returncode, 2)

            # #6675: touching control_extended.rs pulls in mcp_control_extended integration target automatically,
            # and --include-host-it (ci:rust-full) includes all host-it-<i>-of-<n> shards.
            ctrl_shards = cli(
                "--pr-shards",
                "--changed-file",
                "crates/goat2-host-ports/src/mcp/control_extended.rs",
            )
            self.assertEqual(ctrl_shards.returncode, 0, ctrl_shards.stderr)
            ctrl_list = json.loads(ctrl_shards.stdout)
            self.assertIn("host-crates", ctrl_list)
            host_it_shards = [s for s in ctrl_list if s.startswith("host-it-")]
            self.assertEqual(len(host_it_shards), 1, ctrl_list)
            ctrl_cmd = cli(
                "--pr-shard",
                host_it_shards[0],
                "--changed-file",
                "crates/goat2-host-ports/src/mcp/control_extended.rs",
            )
            self.assertEqual(ctrl_cmd.returncode, 0, ctrl_cmd.stderr)
            self.assertIn("--test mcp_control_extended", ctrl_cmd.stdout)

            full_shards = cli(
                "--pr-shards",
                "--include-host-it",
                "--changed-file",
                "crates/goat2-contracts/src/lib.rs",
            )
            self.assertEqual(full_shards.returncode, 0, full_shards.stderr)
            full_list = json.loads(full_shards.stdout)
            self.assertIn("core", full_list)
            self.assertIn("host-it-1-of-3", full_list)
            self.assertIn("host-it-2-of-3", full_list)
            self.assertIn("host-it-3-of-3", full_list)


if __name__ == "__main__":
    unittest.main()
