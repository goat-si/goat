#!/usr/bin/env python3
"""Unit and live-workspace tests for scripts/ci-slice-fingerprint.py."""

from __future__ import annotations

import importlib.util
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
for name in [name for name in os.environ if name.startswith("GIT_")]:
    del os.environ[name]

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
FP_SCRIPT = REPO_ROOT / "scripts" / "ci-slice-fingerprint.py"
RUST_SEL_SCRIPT = REPO_ROOT / "scripts" / "ci-select-rust-crates.py"


def load_module(path: pathlib.Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


fp_mod = load_module(FP_SCRIPT, "_ci_slice_fingerprint_test_mod")


def git(cwd: pathlib.Path, *args: str) -> str:
    proc = subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", *args],
        cwd=cwd,
        text=True,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(f"git {' '.join(args)} failed: {proc.stderr}")
    return proc.stdout.strip()


def write_files(root: pathlib.Path, files: dict[str, str]) -> None:
    for rel, content in files.items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")


SAMPLE_CI_YML_BASE = """name: CI
permissions:
  contents: read
jobs:
  rust-tests:
    strategy:
      matrix:
        shard: [core, engines, host-crates, host-lib, host-it-1-of-3, host-it-2-of-3, host-it-3-of-3]
  rust:
    needs: [rust-tests]
  changes:
    runs-on: ubuntu-latest
    steps:
      - name: Classify changed paths and PR opt-in labels
        run: echo detect
      - name: Plan PR Rust test shards
        run: echo rust
      - name: Plan PR Web test slices
        run: echo web
  fast-rust:
    name: Fast Rust check
  fast-rust-more:
    name: Fast Rust check (${{ matrix.part }})
  fast-windows:
    name: Fast Windows Rust check
  fast-windows-more:
    name: Fast Windows Rust check (${{ matrix.part }})
  wire-budget:
    uses: ./.github/workflows/wire-budget.yml
  pr-rust-test:
    runs-on: ubuntu-latest
    steps:
      - name: Run the touched crates of this shard
        run: cargo test --locked
  pr-rust-clippy:
    runs-on: ubuntu-latest
    steps:
      - name: Check and lint workspace targets (Clippy)
        run: cargo clippy --workspace --all-targets --locked -- -D warnings
  pr-macos:
    runs-on: macos-15
    steps:
      - name: Run macOS unit tests
        run: cargo test --lib
  pr-web:
    runs-on: ubuntu-latest
    steps:
      - name: Test desktop
        run: pnpm --filter @goat2/desktop test
      - name: Build web
        run: pnpm --filter @goat2/web build
  pr-web-browser:
    runs-on: ubuntu-latest
    steps:
      - name: Test web in Chromium
        run: pnpm --filter @goat2/web test:browser
"""

SAMPLE_CI_YML_WITH_PROOF = SAMPLE_CI_YML_BASE.replace(
    "      - name: Plan PR Web test slices\n        run: echo web\n",
    "      - name: Plan PR Web test slices\n        run: echo web\n"
    "      - name: Resolve incremental slice reuse proofs\n        run: python3 scripts/ci-slice-reuse.py\n",
).replace(
    "      - name: Run the touched crates of this shard\n        run: cargo test --locked\n",
    "      - name: Run the touched crates of this shard\n        run: cargo test --locked\n"
    "      - name: Slice proof [v1 pr-rust-test:${{ matrix.shard }} abc]\n        run: echo ok\n",
)


def make_fixture_repo(root: pathlib.Path, ci_yml: str = SAMPLE_CI_YML_WITH_PROOF) -> str:
    git(root, "init", "-q")
    write_files(
        root,
        {
            ".github/workflows/ci.yml": ci_yml,
            ".github/workflows/wire-budget.yml": "name: wire budget\n",
            "scripts/metrics/wire/budgets.json": "{}\n",
            ".github/actions/prepare-runner-env/action.yml": "name: prep\n",
            "scripts/ci-runner-env.sh": "#!/bin/sh\n",
            "scripts/ci-lidge-target-cache.sh": "#!/bin/sh\n",
            "scripts/ci-select-rust-crates.py": "# pr selector\n# Fast Rust check and Fast Windows Rust check\n# fast parts v1\n",
            "scripts/ci-rust-tests.sh": "#!/bin/sh\n",
            "scripts/ci-select-web-tests.py": "# web selector\n",
            "scripts/ci-slice-fingerprint.py": "# fp\n",
            "scripts/ci-slice-reuse.py": "# reuse\n",
            "scripts/frontend-layers.json": '{"v":1}\n',
            "scripts/frontend-layer-allowlist.json": "[]\n",
            "scripts/lifted-v1-package-files.json": "[]\n",
            "scripts/react-compiler-bailouts.json": "[]\n",
            "scripts/regex-linear-baseline.json": "[]\n",
            "scripts/install-goat2-server.sh": "#!/bin/sh\n",
            "LICENSE": "MIT\n",
            "NOTICE": "GOAT\n",
            "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nexclude = ["vendor/cua-driver-contract"]\n',
            "Cargo.lock": "# lock v1\n",
            "rust-toolchain.toml": '[toolchain]\nchannel = "1.95"\n',
            "package.json": '{"name":"root"}\n',
            "pnpm-lock.yaml": "lockfileVersion: 9\n",
            "pnpm-workspace.yaml": "packages:\n  - apps/*\n  - packages/*\n",
            "tsconfig.base.json": "{}\n",
            "patches/demo.patch": "diff\n",
            "vendor/cua-driver-contract/Cargo.toml": '[package]\nname = "cua-driver-contract"\n',
            "vendor/cua-driver-contract/src/lib.rs": "pub const V: u32 = 1;\n",
            "crates/goat2-contracts/Cargo.toml": '[package]\nname = "goat2-contracts"\n',
            "crates/goat2-contracts/src/lib.rs": "pub fn c() {}\n",
            "crates/goat2-mesh/Cargo.toml": '[package]\nname = "goat2-mesh"\n[dependencies]\ngoat2-contracts = { path = "../goat2-contracts" }\n',
            "crates/goat2-mesh/src/lib.rs": 'const V: &str = include_str!("../../../docs/ext-fixture.txt");\npub fn m() { let _ = V; }\n',
            "crates/goat2-host-cua/Cargo.toml": '[package]\nname = "goat2-host-cua"\n',
            "crates/goat2-host-cua/src/lib.rs": "pub fn cua() {}\n",
            "crates/goat2-host-assets/src/assets/mod.rs": "pub const CSP: &str = \"default-src 'none'\";\n",
            "crates/goat2-host-assets/Cargo.toml": '[package]\nname = "goat2-host-assets"\n',
            "docs/ext-fixture.txt": "fixture-v1\n",
            "docs/unrelated.md": "hello\n",
            "apps/web/package.json": '{"name":"@goat2/web"}\n',
            "apps/web/src/test/exfil.ts": 'const p = "../../../../crates/goat2-host-assets/src/assets/mod.rs";\n',
            "apps/web/src/app.ts": "export const app = 1;\n",
            "apps/web/src/app.test.ts": "export const t = 1;\n",
            "apps/web/src/app.browser.test.tsx": "export const b = 1;\n",
            "apps/desktop/package.json": '{"name":"@goat2/desktop"}\n',
            "apps/desktop/src/main.ts": "export const d = 1;\n",
            "apps/desktop/native/computer-use-helper/Main.swift": "let x = 1\n",
            "packages/shared/package.json": '{"name":"@goat2/shared"}\n',
            "packages/shared/src/index.ts": "export const s = 1;\n",
        },
    )
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "base")
    return git(root, "rev-parse", "HEAD")


class SliceFingerprintSyntheticTests(unittest.TestCase):
    def _fp(self, root: pathlib.Path, slice_key: str, **kwargs) -> dict:
        tree = fp_mod.GitTreeIndex(root, kwargs.pop("ref", "HEAD"))
        base_ref = kwargs.pop("base_ref", None)
        base_tree = fp_mod.GitTreeIndex(root, base_ref) if base_ref else None
        defaults = dict(
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            runner_class="self-hosted-linux",
            mode="forward",
            base_tree=base_tree,
        )
        defaults.update(kwargs)
        return fp_mod.compute_slice_fingerprint(tree, slice_key, **defaults)

    def test_policy_ceiling_changes_invalidate_every_slice(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            base = make_fixture_repo(root)
            write_files(root, {"scripts/ratchets.json": '{"ratchets":{}}'})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "policy")
            for mode in ("forward", "retro"):
                for key in ("pr-rust-test:core", "pr-rust-clippy", "pr-macos", "pr-web:build-desktop",
                            "pr-web:unit-1-of-3", "pr-web-browser"):
                    with self.subTest(mode=mode, key=key):
                        opts = dict(mode=mode, base_ref=base, web_browser_mode="full",
                                    rust_commands=["cargo test -p goat2-mesh"])
                        self.assertNotEqual(self._fp(root, key, ref=base, **opts)["fingerprint"],
                                            self._fp(root, key, **opts)["fingerprint"])

    def test_rebase_unrelated_files_preserves_rust_and_web_fingerprints(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_fixture_repo(root)
            cmds = ["cargo test --locked --no-fail-fast -p goat2-mesh"]
            rust_before = self._fp(root, "pr-rust-test:core", rust_commands=cmds)
            web_before = self._fp(root, "pr-web:unit-1-of-3")
            browser_before = self._fp(root, "pr-web-browser", web_browser_mode="full")

            # Unrelated docs + web edit must NOT change Rust core shard; unrelated Rust edit must NOT change web unit/browser.
            write_files(root, {"docs/unrelated.md": "updated docs\n", "apps/web/src/app.ts": "export const app = 2;\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "unrelated docs and web")
            rust_after_web = self._fp(root, "pr-rust-test:core", rust_commands=cmds)
            self.assertEqual(rust_before["fingerprint"], rust_after_web["fingerprint"])
            # Web fingerprint DID change because apps/web/src/app.ts changed.
            self.assertNotEqual(web_before["fingerprint"], self._fp(root, "pr-web:unit-1-of-3")["fingerprint"])

            web_mid = self._fp(root, "pr-web:unit-1-of-3")
            browser_mid = self._fp(root, "pr-web-browser", web_browser_mode="full")
            write_files(root, {"crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 2; }\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "rust mesh edit")
            self.assertEqual(web_mid["fingerprint"], self._fp(root, "pr-web:unit-1-of-3")["fingerprint"])
            self.assertEqual(browser_mid["fingerprint"], self._fp(root, "pr-web-browser", web_browser_mode="full")["fingerprint"])
            self.assertNotEqual(rust_before["fingerprint"], self._fp(root, "pr-rust-test:core", rust_commands=cmds)["fingerprint"])

    def test_rust_transitive_dep_include_str_vendor_and_dynamic_cmds_invalidate(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_fixture_repo(root)
            cmds = ["cargo test --locked --no-fail-fast -p goat2-mesh"]
            fp0 = self._fp(root, "pr-rust-test:core", rust_commands=cmds)["fingerprint"]

            # Changing command list invalidates immediately.
            fp_cmd = self._fp(
                root,
                "pr-rust-test:core",
                rust_commands=["cargo test --locked --no-fail-fast -p goat2-contracts -p goat2-mesh"],
            )["fingerprint"]
            self.assertNotEqual(fp0, fp_cmd)

            # Changing auto-scanned include_str! target (docs/ext-fixture.txt) invalidates.
            write_files(root, {"docs/ext-fixture.txt": "fixture-v2\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit include_str fixture")
            fp1 = self._fp(root, "pr-rust-test:core", rust_commands=cmds)["fingerprint"]
            self.assertNotEqual(fp0, fp1)

            # Changing transitive dep goat2-contracts invalidates goat2-mesh shard.
            write_files(root, {"crates/goat2-contracts/src/lib.rs": "pub fn c() { let _ = 1; }\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit transitive dep")
            fp2 = self._fp(root, "pr-rust-test:core", rust_commands=cmds)["fingerprint"]
            self.assertNotEqual(fp1, fp2)

            # Changing vendor/cua-driver-contract invalidates goat2-host-cua shard, pr-rust-clippy, and pr-macos.
            cua_cmds = ["cargo test --locked --no-fail-fast -p goat2-host-cua"]
            cua0 = self._fp(root, "pr-rust-test:host-crates", rust_commands=cua_cmds)["fingerprint"]
            clippy0 = self._fp(root, "pr-rust-clippy")["fingerprint"]
            mac0 = self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"]
            write_files(root, {"vendor/cua-driver-contract/src/lib.rs": "pub const V: u32 = 2;\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit vendor contract")
            self.assertNotEqual(cua0, self._fp(root, "pr-rust-test:host-crates", rust_commands=cua_cmds)["fingerprint"])
            self.assertNotEqual(clippy0, self._fp(root, "pr-rust-clippy")["fingerprint"])
            self.assertNotEqual(mac0, self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"])

    def test_macos_workspace_clippy_and_license_and_swift_invalidate(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_fixture_repo(root)
            mac0 = self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"]

            # Any Rust crate edit invalidates pr-macos because pr-macos runs workspace Clippy.
            write_files(root, {"crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 99; }\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "rust edit")
            mac1 = self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"]
            self.assertNotEqual(mac0, mac1)

            # LICENSE edit invalidates pr-macos (pen-install-trust.test.ts).
            write_files(root, {"LICENSE": "MIT v2\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "license edit")
            mac2 = self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"]
            self.assertNotEqual(mac1, mac2)

            # Swift helper edit invalidates pr-macos.
            write_files(root, {"apps/desktop/native/computer-use-helper/Main.swift": "let x = 2\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "swift edit")
            mac3 = self._fp(root, "pr-macos", runner_class="self-hosted-macos")["fingerprint"]
            self.assertNotEqual(mac2, mac3)

    def test_web_relative_escape_patches_and_build_desktop_base_ref_baselines(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            b0 = make_fixture_repo(root)

            # Auto-scanned relative escape (crates/goat2-host-assets/src/assets/mod.rs) invalidates web unit & browser.
            u0 = self._fp(root, "pr-web:unit-changed", web_files=["src/app.test.ts"])["fingerprint"]
            br0 = self._fp(root, "pr-web-browser", web_browser_mode="changed", web_files=["src/app.browser.test.tsx"])["fingerprint"]
            write_files(root, {"crates/goat2-host-assets/src/assets/mod.rs": "pub const CSP: &str = \"strict\";\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit host assets csp")
            self.assertNotEqual(u0, self._fp(root, "pr-web:unit-changed", web_files=["src/app.test.ts"])["fingerprint"])
            self.assertNotEqual(br0, self._fp(root, "pr-web-browser", web_browser_mode="changed", web_files=["src/app.browser.test.tsx"])["fingerprint"])

            # patches/ edit invalidates web.
            u1 = self._fp(root, "pr-web:unit-changed", web_files=["src/app.test.ts"])["fingerprint"]
            write_files(root, {"patches/demo.patch": "diff2\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit patch")
            self.assertNotEqual(u1, self._fp(root, "pr-web:unit-changed", web_files=["src/app.test.ts"])["fingerprint"])

            # build-desktop binds base_tree frozen ratchet baselines: changing base_ref changes fingerprint on same HEAD!
            write_files(root, {"scripts/frontend-layers.json": '{"v":2}\n'})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "tighten baseline")
            b1 = git(root, "rev-parse", "HEAD")
            bd_base0 = self._fp(root, "pr-web:build-desktop", ref=b1, base_ref=b0)["fingerprint"]
            bd_base1 = self._fp(root, "pr-web:build-desktop", ref=b1, base_ref=b1)["fingerprint"]
            self.assertNotEqual(bd_base0, bd_base1)

    def test_screen_source_is_independent_of_desktop_and_acp_but_not_engine_api(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            base = make_fixture_repo(root)
            screen = "crates/goat2-host-screen/src/direct_cdp/"
            write_files(root, {
                "crates/goat2-engine-acp/Cargo.toml": '[package]\nname="goat2-engine-acp"\n[dependencies]\ngoat2-engine-api={path="../goat2-engine-api"}\n',
                "crates/goat2-engine-api/Cargo.toml": '[package]\nname="goat2-engine-api"\n',
                "crates/goat2-host-screen/Cargo.toml": '[package]\nname="goat2-host-screen"\n',
            })
            git(root, "add", "-A")
            git(root, "commit", "-qm", "engine manifests")

            def fingerprints(mode):
                return {name: self._fp(root, key, mode=mode, base_ref=base, rust_commands=[cmd])["fingerprint"]
                        for name, key, cmd in (("desktop", "pr-web:build-desktop", ""),
                                               ("acp", "pr-rust-test:engines", "cargo test -p goat2-engine-acp"),
                                               ("api", "pr-rust-test:engines", "cargo test -p goat2-engine-api"))}

            before = {mode: fingerprints(mode) for mode in ("forward", "retro")}
            for path, content, invalidates in (
                (screen + "ops.rs", "pub fn op() {}", {"api"}),
                (screen + "testdata/pdf/fixture.pdf", "fixture", {"desktop"}),
                ("crates/goat2-host-screen/Cargo.toml", '[package]\nname="goat2-host-screen"\nversion="1.0.0"', {"acp", "api"}),
                ("crates/goat2-engine-api/src/lib.rs", "pub fn api() {}", {"acp", "api"}),
                ("apps/desktop/src/main.ts", "export const d = 2;", {"desktop"}),
            ):
                write_files(root, {path: content})
                git(root, "add", "-A")
                git(root, "commit", "-qm", path)
                for mode, old in before.items():
                    with self.subTest(path=path, mode=mode):
                        current = fingerprints(mode)
                        self.assertEqual({k for k in old if old[k] != current[k]}, invalidates)
                        before[mode] = current

    def test_fast_proofs_bind_rust_windows_and_wire_inputs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            base = make_fixture_repo(root)
            plan = fp_mod.fast_rust_plan(["crates/goat2-mesh/src/lib.rs"], "all-targets", ["other", "host-1", "host-2"], False)

            def fingerprints():
                return {key: self._fp(root, key, base_ref=base, fast_plan=plan)["fingerprint"]
                        for key in [*fp_mod.FAST_RUST_JOBS, "wire-budget"]}
            prev = fingerprints()
            for path, affected in (
                (".github/actions/setup-cargo-xwin/action.yml", {"fast-windows-rust", "fast-windows-rust-more"}),
                ("scripts/ci-rustc-wrapper.sh", set(fp_mod.FAST_RUST_JOBS)),
                (".github/workflows/wire-budget.yml", {"wire-budget"}),
                ("scripts/metrics/wire/diff.ts", {"wire-budget"}),
                ("crates/goat2-contracts/src/lib.rs", set(prev)),
            ):
                write_files(root, {path: "changed"})
                git(root, "add", "-A")
                git(root, "commit", "-qm", "modify " + path)
                current = fingerprints()
                self.assertEqual({k for k in prev if prev[k] != current[k]}, affected, path)
                prev = current

    def test_unit_inputs_follow_desktop_imports_and_selected_tests(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_fixture_repo(root)
            write_files(root, {"apps/web/src/app.test.ts": 'import "../../desktop/src/shared.ts"',
                               "apps/desktop/src/shared.ts": 'export * from "./helper.ts"',
                               "apps/desktop/src/helper.ts": "export const x = 1"})
            git(root, "add", "-A")
            git(root, "commit", "-qm", "web reads desktop")
            unit = self._fp(root, "pr-web:unit-changed", web_files=["src/app.test.ts"])
            self.assertIn("apps/desktop/src/helper.ts", unit["inputs"])
            self.assertNotIn("apps/desktop/src/main.ts", unit["inputs"])
            other = self._fp(root, "pr-web:unit-changed", web_files=["src/other.test.ts"])
            self.assertNotEqual(unit["fingerprint"], other["fingerprint"])

    def test_retro_mode_matches_across_proof_and_reuse_step_addition_but_not_command_change(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            c_old = make_fixture_repo(root, ci_yml=SAMPLE_CI_YML_BASE)
            write_files(root, {".github/workflows/ci.yml": SAMPLE_CI_YML_WITH_PROOF})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "add reuse and proof steps")
            c_new = git(root, "rev-parse", "HEAD")

            cmds = ["cargo test --locked --no-fail-fast -p goat2-mesh"]
            retro_old = self._fp(root, "pr-rust-test:core", ref=c_old, mode="retro", rust_commands=cmds)["fingerprint"]
            retro_new = self._fp(root, "pr-rust-test:core", ref=c_new, mode="retro", rust_commands=cmds)["fingerprint"]
            self.assertEqual(retro_old, retro_new)

            # Forward fingerprints MUST differ because ci.yml's changes + proof step changed.
            fwd_old = self._fp(root, "pr-rust-test:core", ref=c_old, mode="forward", rust_commands=cmds)["fingerprint"]
            fwd_new = self._fp(root, "pr-rust-test:core", ref=c_new, mode="forward", rust_commands=cmds)["fingerprint"]
            self.assertNotEqual(fwd_old, fwd_new)

            # Modifying an actual test command MUST invalidate retro mode too.
            mutated = SAMPLE_CI_YML_WITH_PROOF.replace("run: cargo test --locked", "run: cargo test --locked --all-features")
            write_files(root, {".github/workflows/ci.yml": mutated})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "change test command")
            c_mut = git(root, "rev-parse", "HEAD")
            self.assertNotEqual(
                retro_old,
                self._fp(root, "pr-rust-test:core", ref=c_mut, mode="retro", rust_commands=cmds)["fingerprint"],
            )

    def test_pr_number_repo_base_branch_and_runner_class_isolate_fingerprints(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_fixture_repo(root)
            base = self._fp(root, "pr-rust-clippy")["fingerprint"]
            self.assertNotEqual(base, self._fp(root, "pr-rust-clippy", pr_number=7772)["fingerprint"])
            self.assertNotEqual(base, self._fp(root, "pr-rust-clippy", repo="other/goat")["fingerprint"])
            self.assertNotEqual(base, self._fp(root, "pr-rust-clippy", base_branch="main")["fingerprint"])
            self.assertNotEqual(base, self._fp(root, "pr-rust-clippy", runner_class="hosted-ubuntu")["fingerprint"])


class SliceFingerprintLiveRepoTests(unittest.TestCase):
    def test_live_plan_pr_rust_tests_from_tree_matches_ci_select_rust_crates(self) -> None:
        tree = fp_mod.GitTreeIndex(REPO_ROOT, "HEAD")
        for changed, include_it in [
            (["crates/goat2-mesh/src/lib.rs"], False),
            (["crates/goat2-host-ws/src/lib.rs"], False),
            (["crates/goat2-host/src/lib.rs"], False),
            (["crates/goat2-contracts/src/lib.rs"], True),
            (["Cargo.lock"], False),
        ]:
            tree_plan = fp_mod.plan_pr_rust_tests_from_tree(changed, tree, include_host_it=include_it)
            args = [sys.executable, str(RUST_SEL_SCRIPT), "--repo-root", str(REPO_ROOT), "--pr-shards"]
            for p in changed:
                args.extend(["--changed-file", p])
            if include_it:
                args.append("--include-host-it")
            proc = subprocess.run(args, text=True, capture_output=True, check=True)
            expected_shards = json.loads(proc.stdout)
            self.assertEqual(list(tree_plan), expected_shards, f"shards mismatch for {changed}")
            for shard in expected_shards:
                sproc = subprocess.run(
                    [
                        sys.executable,
                        str(RUST_SEL_SCRIPT),
                        "--repo-root",
                        str(REPO_ROOT),
                        "--pr-shard",
                        shard,
                        *(["--include-host-it"] if include_it else []),
                        *[x for p in changed for x in ("--changed-file", p)],
                    ],
                    text=True,
                    capture_output=True,
                    check=True,
                )
                expected_cmds = [line for line in sproc.stdout.splitlines() if line.strip()]
                self.assertEqual(tree_plan[shard], expected_cmds, f"cmds mismatch for {changed} {shard}")

    def test_live_all_slice_types_fingerprint_cleanly(self) -> None:
        tree = fp_mod.GitTreeIndex(REPO_ROOT, "HEAD")
        cases = [
            ("pr-rust-test:core", dict(rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"])),
            ("pr-rust-test:host-crates", dict(rust_commands=["cargo test --locked --no-fail-fast -p goat2-host-ws"])),
            ("pr-rust-test:smoke", dict(rust_commands=["cargo test --locked --no-fail-fast -p goat2-contracts"])),
            ("pr-rust-clippy", {}),
            ("pr-macos", dict(runner_class="self-hosted-macos")),
            ("pr-web:build-desktop", dict(base_tree=tree)),
            ("pr-web:unit-1-of-3", {}),
            ("pr-web:unit-changed", dict(web_files=["src/coreParity.test.ts"])),
            ("pr-web-browser", dict(web_browser_mode="full")),
            ("pr-web-browser", dict(web_browser_mode="changed", web_files=["src/themeCss.browser.test.tsx"])),
        ]
        for slice_key, extra in cases:
            res = fp_mod.compute_slice_fingerprint(
                tree,
                slice_key,
                repo="goat-si/goat",
                pr_number=7771,
                base_branch="goat2",
                runner_class=extra.pop("runner_class", "self-hosted-linux"),
                **extra,
            )
            self.assertEqual(len(res["fingerprint"]), 40, slice_key)
            self.assertGreater(res["input_count"], 5, slice_key)
            if slice_key == "pr-web:unit-changed":
                self.assertNotIn("apps/desktop/src/mainReady.ts", res["inputs"])
                self.assertIn("apps/desktop/src/snapShot/shortcut.ts", res["inputs"])
                self.assertIn("apps/desktop/src/i18n/desktopText.ts", res["inputs"])

    def test_live_every_crate_scan_prefix_and_extra_input_matches_real_files(self) -> None:
        tree = fp_mod.GitTreeIndex(REPO_ROOT, "HEAD")
        for crate, prefixes in fp_mod.CRATE_TEST_SCAN_PREFIXES.items():
            for pref in prefixes:
                matched = tree.matching_paths([pref])
                self.assertGreater(len(matched), 0, f"CRATE_TEST_SCAN_PREFIXES[{crate!r}] entry {pref!r} matched 0 files")
        # Regression (P1-1): goat2-host-ws must include crates/goat2-host/src/lib.rs.
        ws_res = fp_mod.compute_slice_fingerprint(
            tree,
            "pr-rust-test:host-crates",
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            runner_class="self-hosted-linux",
            rust_commands=["cargo test --locked --no-fail-fast -p goat2-host-ws"],
        )
        self.assertIn("crates/goat2-host/src/lib.rs", ws_res["inputs"])

        # Regression (P2-1, P2-2): pen/ in build-desktop, and cross-boundary web test files in web inputs.
        bd_res = fp_mod.compute_slice_fingerprint(
            tree,
            "pr-web:build-desktop",
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            runner_class="self-hosted-linux",
            base_tree=tree,
        )
        self.assertTrue(any(p.startswith("pen/") for p in bd_res["inputs"]))
        for path in ("crates/goat2-contracts/src/connector.rs",
                     "crates/goat2-host-screen/src/direct_cdp/testdata/wait_cases.json",
                     "crates/goat2-host-service/src/update/release-mldsa65-public-key.pem",
                     "crates/goat2-client-wire/tests/fixtures/priority-rows.json"):
            self.assertIn(path, bd_res["inputs"])
        web_res = fp_mod.compute_slice_fingerprint(
            tree,
            "pr-web:unit-1-of-3",
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            runner_class="self-hosted-linux",
        )
        for req in ("scripts/paper-parts.py", "crates/goat2-host-ports/src/core/engine_start.rs", ".github/workflows/web-app-deploy.yml"):
            self.assertIn(req, web_res["inputs"])


if __name__ == "__main__":
    unittest.main()
