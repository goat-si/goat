#!/usr/bin/env python3
"""Unit tests for scripts/ci-select-web-tests.py."""

from __future__ import annotations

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
SCRIPT = REPO_ROOT / "scripts" / "ci-select-web-tests.py"


def write_files(root: pathlib.Path, files: dict[str, str]) -> None:
    for rel, content in files.items():
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")


def run_selector(repo_root: pathlib.Path, *args: str, stdin_text: str | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--repo-root", str(repo_root), *args],
        input=stdin_text,
        text=True,
        capture_output=True,
        check=False,
    )


class SelectWebTestsUnit(unittest.TestCase):
    def make_fixture_repo(self, tmp: pathlib.Path) -> None:
        write_files(
            tmp,
            {
                "packages/goat2-client/package.json": '{"name": "@goat2/client"}\n',
                "packages/goat2-client/src/store.ts": "export const store = 1;\n",
                "apps/web/package.json": '{"name": "@goat2/web"}\n',
                "apps/web/vitest.config.ts": "export default {};\n",
                "apps/web/src/app.css": "body { color: black; }\n",
                "apps/web/src/appCssTokens.test.ts": "// reads app.css via fs\n",
                "apps/web/src/__tests__/recessedPrecisionGate.test.ts": "// guard\n",
                "apps/web/src/__tests__/recessedPrecisionGate.browser.test.tsx": "// guard\n",
                "apps/web/src/themeCss.browser.test.tsx": "// guard\n",
                "apps/web/src/composer/editor.ts": "import { helper } from './helper';\nexport const ed = helper;\n",
                "apps/web/src/composer/helper.ts": "export const helper = 1;\n",
                "apps/web/src/composer/editor.test.ts": "import { ed } from './editor';\n",
                "apps/web/src/composer/editor.browser.test.tsx": "import { ed } from './editor';\n",
                "apps/web/src/composer/PastedTextViewer.performance.browser.test.tsx": "import { ed } from './editor';\n",
                "apps/web/src/composer/scroll.perf.test.ts": "import { ed } from './editor';\n",
                "apps/web/src/RootComposerHost.browser.test.tsx": "import { ed } from '~/composer/editor';\n",
                "apps/web/src/UnrelatedRoot.browser.test.tsx": "import { x } from '~/sidebar/item';\n",
                "apps/web/src/RootWidget.tsx": "export const w = 1;\n",
                "apps/web/src/RootWidget.browser.test.tsx": "// stem match\n",
                "apps/web/src/sidebar/item.ts": "import { store } from '@goat2/client';\nexport const x = store;\n",
                "apps/web/src/sidebar/item.test.ts": "import { x } from './item';\n",
                "apps/web/src/sidebar/item.browser.test.tsx": "import { x } from './item';\n",
                "apps/web/src/components/chat/Message.tsx": "export const M = 1;\n",
                "apps/web/src/components/chat/Message.browser.test.tsx": "export const t = 1;\n",
                "apps/web/src/components/files/Tree.browser.test.tsx": "export const t = 1;\n",
                "apps/desktop/src/main.ts": "export const m = 1;\n",
            },
        )

    def test_feature_edit_selects_dir_and_reverse_importers_and_excludes_perf(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/web/src/composer/helper.ts")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertTrue(data["web_ui"])
            self.assertEqual(data["unit_mode"], "changed")
            self.assertEqual(data["pr_web_shards"], ["build-desktop", "unit-changed"])
            self.assertEqual(data["unit_files"], ["src/composer/editor.test.ts"])
            self.assertTrue(data["pr_web_browser"])
            self.assertEqual(data["pr_web_browser_mode"], "changed")
            # Includes same-dir browser test AND root-level browser test via 2-hop ~/ import!
            # Excludes *.performance.browser.test.tsx, *.perf.test.ts, and unrelated root browser tests.
            self.assertEqual(
                data["browser_files"],
                ["src/RootComposerHost.browser.test.tsx", "src/composer/editor.browser.test.tsx"],
            )

    def test_two_level_components_feature_isolation(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/web/src/components/chat/Message.tsx")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertEqual(data["browser_files"], ["src/components/chat/Message.browser.test.tsx"])
            self.assertNotIn("src/components/files/Tree.browser.test.tsx", data["browser_files"])

    def test_root_file_does_not_wildcard_all_root_tests(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/web/src/RootWidget.tsx")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertEqual(data["browser_files"], ["src/RootWidget.browser.test.tsx"])
            self.assertNotIn("src/UnrelatedRoot.browser.test.tsx", data["browser_files"])

    def test_css_change_selects_fs_read_token_guards(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/web/src/app.css")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertIn("src/appCssTokens.test.ts", data["unit_files"])
            self.assertIn("src/__tests__/recessedPrecisionGate.test.ts", data["unit_files"])
            self.assertIn("src/__tests__/recessedPrecisionGate.browser.test.tsx", data["browser_files"])
            self.assertIn("src/themeCss.browser.test.tsx", data["browser_files"])

    def test_workspace_package_change_follows_importers(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "packages/goat2-client/src/store.ts")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertEqual(data["unit_files"], ["src/sidebar/item.test.ts"])
            self.assertEqual(
                data["browser_files"],
                ["src/UnrelatedRoot.browser.test.tsx", "src/sidebar/item.browser.test.tsx"],
            )

    def test_desktop_only_runs_build_desktop_and_skips_browser(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/desktop/src/main.ts")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertTrue(data["web_ui"])
            self.assertTrue(data["desktop_changed"])
            self.assertEqual(data["pr_web_shards"], ["build-desktop"])
            self.assertFalse(data["pr_web_browser"])

    def test_rust_or_swift_helper_only_skips_web(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            for path in ("crates/goat2-mesh/src/lib.rs", "apps/desktop/native/computer-use-helper/WindowSettle.swift"):
                proc = run_selector(root, "--changed-file", path)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                data = json.loads(proc.stdout)
                self.assertFalse(data["web_ui"], path)
                self.assertFalse(data["pr_web_browser"], path)

    def test_infra_change_escalates_to_full_suites(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            for path in (
                "apps/web/vitest.config.ts",
                "apps/web/package.json",
                "apps/web/src/test/isolateBrowserStorage.ts",
                "apps/web/src/test/exfilTrapCommands.ts",
                "tsconfig.base.json",
                "pnpm-lock.yaml",
            ):
                proc = run_selector(root, "--changed-file", path)
                self.assertEqual(proc.returncode, 0, proc.stderr)
                data = json.loads(proc.stdout)
                self.assertEqual(data["unit_mode"], "full", path)
                self.assertEqual(data["browser_mode"], "full", path)
                self.assertEqual(data["pr_web_shards"], ["build-desktop", "unit-1-of-3", "unit-2-of-3", "unit-3-of-3"], path)
                self.assertTrue(data["pr_web_browser"], path)
                self.assertEqual(data["pr_web_browser_mode"], "full", path)

    def test_caps_browser_tests_by_tier_and_escalates_unit_over_cap(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            extra = {
                f"apps/web/src/composer/extra_{i:02d}.browser.test.tsx": "export const x = 1;\n"
                for i in range(10)
            }
            extra.update(
                {f"apps/web/src/composer/unit_{i:02d}.test.ts": "export const x = 1;\n" for i in range(5)}
            )
            write_files(root, extra)
            proc = run_selector(
                root,
                "--max-unit",
                "3",
                "--max-browser",
                "3",
                "--changed-file",
                "apps/web/src/composer/editor.browser.test.tsx",
                "--changed-file",
                "apps/web/src/composer/editor.ts",
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertEqual(data["unit_mode"], "full")
            self.assertEqual(data["pr_web_shards"], ["build-desktop", "unit-1-of-3", "unit-2-of-3", "unit-3-of-3"])
            self.assertEqual(len(data["browser_files"]), 3)
            # Direct changed test (tier 1) must be first, followed by 1-hop importer (tier 2).
            self.assertEqual(data["browser_files"][0], "src/composer/editor.browser.test.tsx")
            self.assertEqual(data["browser_files"][1], "src/RootComposerHost.browser.test.tsx")

    def test_deleted_test_file_is_not_emitted(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            proc = run_selector(root, "--changed-file", "apps/web/src/deleted/Gone.browser.test.tsx")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            data = json.loads(proc.stdout)
            self.assertEqual(data["browser_files"], [])
            self.assertFalse(data["pr_web_browser"])

    def test_git_diff_and_github_output_and_file_lists(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            self.make_fixture_repo(root)
            git = lambda *args: subprocess.run(
                ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", *args],
                cwd=root,
                check=True,
                capture_output=True,
                text=True,
            )
            git("init", "-q")
            git("add", "-A")
            git("commit", "-q", "-m", "base")
            (root / "apps/web/src/composer/helper.ts").write_text("export const helper = 2;\n", encoding="utf-8")
            git("add", "-A")
            git("commit", "-q", "-m", "head")

            out = run_selector(root, "--git-diff", "--event", "pull_request", "--format", "github-output")
            self.assertEqual(out.returncode, 0, out.stderr)
            kv = dict(line.split("=", 1) for line in out.stdout.strip().splitlines())
            self.assertEqual(kv["shards"], '["build-desktop","unit-changed"]')
            self.assertEqual(kv["pr_web_browser"], "true")
            self.assertEqual(kv["pr_web_browser_mode"], "changed")

            ufiles = run_selector(root, "--git-diff", "--event", "pull_request", "--unit-files")
            self.assertEqual(ufiles.returncode, 0, ufiles.stderr)
            self.assertEqual(ufiles.stdout.strip().splitlines(), ["src/composer/editor.test.ts"])

            bfiles = run_selector(root, "--git-diff", "--event", "pull_request", "--browser-files")
            self.assertEqual(bfiles.returncode, 0, bfiles.stderr)
            self.assertEqual(
                bfiles.stdout.strip().splitlines(),
                ["src/RootComposerHost.browser.test.tsx", "src/composer/editor.browser.test.tsx"],
            )

    def test_live_repo_smoke(self) -> None:
        proc = run_selector(REPO_ROOT, "--changed-file", "apps/web/src/composer/composerTriggers.ts")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        data = json.loads(proc.stdout)
        self.assertTrue(data["web_ui"])
        self.assertIn("src/composer/composerTriggers.test.ts", data["unit_files"])
        self.assertTrue(data["pr_web_browser"])
        self.assertLessEqual(len(data["browser_files"]), 30)
        self.assertFalse(any(".performance.browser.test." in p for p in data["browser_files"]))


if __name__ == "__main__":
    unittest.main()
