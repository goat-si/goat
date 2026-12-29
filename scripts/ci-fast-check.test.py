#!/usr/bin/env python3
"""Tests of the Fast Rust check parts: ci-select-rust-crates.py, ci-fast-check.sh, ci-rustc-wrapper.sh, ci-warm-dependencies.sh."""

from __future__ import annotations

import importlib.util
import json
import os
import pathlib
import subprocess
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
SELECTOR = REPO_ROOT / "scripts" / "ci-select-rust-crates.py"
RUNNER = REPO_ROOT / "scripts" / "ci-fast-check.sh"
WRAPPER = REPO_ROOT / "scripts" / "ci-rustc-wrapper.sh"
WARM = REPO_ROOT / "scripts" / "ci-warm-dependencies.sh"

spec = importlib.util.spec_from_file_location("ci_select_rust_crates", SELECTOR)
assert spec and spec.loader
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


def values(args: str, flag: str) -> set[str]:
    words = args.split()
    return {words[i + 1] for i, word in enumerate(words) if word == flag}


class PlanTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        raw = subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=REPO_ROOT, text=True
        )
        cls.meta = json.loads(raw)
        cls.packages = {p["name"]: p for p in cls.meta["packages"]}
        cls.crate_dirs, cls.rdeps = selector.build_workspace_graph(cls.meta)

    def wanted(self, crates: list[str]) -> set[tuple[str, str, str, str]]:
        """What cargo check --all-targets checks: (crate, kind, target, with or without cfg(test))."""
        wanted = set()
        for crate in crates:
            for target in self.packages[crate]["targets"]:
                kinds = set(target["kind"])
                if "custom-build" in kinds:
                    continue
                if kinds & selector.LIB_KINDS:
                    wanted |= {(crate, "lib", target["name"], mode) for mode in ("plain", "test")}
                elif "bin" in kinds:
                    wanted |= {(crate, "bin", target["name"], mode) for mode in ("plain", "test")}
                else:
                    wanted.add((crate, target["kind"][0], target["name"], "any"))
        return wanted

    def covered(self, parts: dict[str, dict[str, str]]) -> set[tuple[str, str, str, str]]:
        """What the commands of the parts check, by Cargo's rules for the target flags."""
        covered = set()
        for part in parts.values():
            for args in part.values():
                flags = set(args.split())
                mode = "test" if "--profile test" in args else "plain"
                for crate in values(args, "-p"):
                    if "--all-targets" in flags:
                        covered |= self.wanted([crate])
                        continue
                    for target in self.packages[crate]["targets"]:
                        kinds, name = set(target["kind"]), target["name"]
                        if kinds & selector.LIB_KINDS and "--lib" in flags:
                            covered.add((crate, "lib", name, mode))
                        if "bin" in kinds and "--bins" in flags:
                            covered.add((crate, "bin", name, mode))
                        if "test" in kinds and name in values(args, "--test"):
                            covered.add((crate, "test", name, "any"))
                        for kind in ("example", "bench"):
                            if kind in kinds and f"--{kind}{'es' if kind == 'bench' else 's'}" in flags:
                                covered.add((crate, kind, name, "any"))
        return covered

    def test_the_parts_check_every_target_of_every_selection(self) -> None:
        selections = {"workspace": sorted(self.packages)}
        for crate in self.packages:
            selections[crate] = selector.expand_rdeps({crate}, self.rdeps)
            selections[f"only {crate}"] = [crate]
        for label, crates in selections.items():
            with self.subTest(selection=label):
                parts = selector.plan_check_parts(crates, self.meta)
                self.assertEqual(tuple(parts), selector.CHECK_PARTS)
                self.assertEqual(self.wanted(crates) - self.covered(parts), set())
                planned = {c for part in parts.values() for args in part.values() for c in values(args, "-p")}
                self.assertEqual(planned, set(crates), "no crate outside the selection")

    def test_only_goat2_host_is_in_two_parts(self) -> None:
        parts = selector.plan_check_parts(sorted(self.packages), self.meta)
        seen: dict[str, set[str]] = {}
        for name, part in parts.items():
            for crate in values(" ".join(part.values()), "-p"):
                seen.setdefault(crate, set()).add(name)
        self.assertEqual({c: p for c, p in seen.items() if len(p) > 1}, {"goat2-host": {"host-1", "host-2"}})
        split = [len(values(parts[name]["first_args"], "--test")) for name in selector.CHECK_HOST_PARTS]
        self.assertEqual(sum(split), sum(t["kind"] == ["test"] for t in self.packages["goat2-host"]["targets"]))
        self.assertGreater(min(split), sum(split) // 4, f"one part has nearly all goat2-host tests: {split}")

    def test_only_the_host_parts_wait_for_goat2_host(self) -> None:
        parts = selector.plan_check_parts(sorted(self.packages), self.meta)
        deps = {
            name: {d["name"] for d in p["dependencies"] if d["name"] in self.packages} for name, p in self.packages.items()
        }
        for name, late in (("crates", {"goat2-host", "goat2-host-mcp-dispatch"}), ("other", {"goat2-host"})):
            needed = set(selector.expand_rdeps(values(" ".join(parts[name].values()), "-p"), deps))
            self.assertFalse(needed & late, name)

    def test_the_contracts_library_is_checked_before_its_unit_tests(self) -> None:
        part = selector.plan_check_parts(sorted(self.packages), self.meta)["contracts"]
        self.assertRegex(part["first_args"], "^-p goat2-contracts --test [a-z0-9_]+$")
        self.assertEqual(part["second_args"], "--all-targets -p goat2-contracts")

    def test_every_part_with_work_is_started(self) -> None:
        """--check-parts knows no dependencies, so it must still start whatever the selection with dependencies plans."""
        for path in [f"{d}/src/lib.rs" for d in self.crate_dirs.values()] + ["Cargo.lock", "scripts/unknown.sh"]:
            with self.subTest(path=path):
                proc = subprocess.run(
                    ["python3", str(SELECTOR), "--check-parts", "--changed-file", path],
                    cwd=REPO_ROOT, capture_output=True, text=True, check=True,
                )
                started = {"crates", *json.loads(proc.stdout)}
                result = selector.select_from_changed_paths([path], self.crate_dirs, self.rdeps, False, True)
                parts = selector.plan_check_parts(result["crates"], self.meta)
                self.assertLessEqual({name for name, part in parts.items() if part["first_args"]}, started)
        self.assertNotIn("contracts", selector.needed_check_parts(["goat2-host-ws"]))

    def test_lib_bins_target_scope_uses_single_crates_part(self) -> None:
        all_crates = sorted(self.packages)
        ws_parts = selector.plan_check_parts(all_crates, self.meta, target_scope="lib-bins")
        self.assertEqual(ws_parts["crates"]["first_args"], "--workspace --lib --bins")
        self.assertEqual(ws_parts["crates"]["second_args"], "")
        for other in selector.CHECK_PARTS[1:]:
            self.assertEqual(ws_parts[other], {"first_args": "", "second_args": ""}, other)
        self.assertEqual(selector.needed_check_parts(all_crates, target_scope="lib-bins"), [])

        scoped = ["goat2-host-ws", "goat2-host"]
        scoped_parts = selector.plan_check_parts(scoped, self.meta, target_scope="lib-bins")
        self.assertEqual(scoped_parts["crates"]["first_args"], "--lib --bins -p goat2-host-ws -p goat2-host")
        self.assertEqual(scoped_parts["crates"]["second_args"], "")
        self.assertEqual(selector.needed_check_parts(scoped, target_scope="lib-bins"), [])

    def test_a_part_without_a_crate_list_fails(self) -> None:
        with tempfile.TemporaryDirectory() as empty:
            proc = subprocess.run(
                ["python3", str(SELECTOR), "--repo-root", empty, "--force-workspace", "--check-part", "host-1"],
                capture_output=True, text=True, check=False,
            )
        self.assertEqual(proc.returncode, 2, proc.stdout)


class SelectTests(unittest.TestCase):
    """ci-fast-check.sh select, in a repository of two commits like the merge commit of a pull request."""

    def select(self, diff: dict[str, str], **env: str) -> dict[str, str]:
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            (repo / "scripts").mkdir()
            for script in (SELECTOR, RUNNER):
                target = repo / "scripts" / script.name
                target.write_bytes(script.read_bytes())
                target.chmod(0o755)
            members = {"alpha": "", "beta": 'alpha = { path = "../alpha" }\n'}
            (repo / "Cargo.toml").write_text('[workspace]\nresolver = "2"\nmembers = ["crates/*"]\n')
            for name, deps in members.items():
                (repo / "crates" / name / "src").mkdir(parents=True)
                (repo / "crates" / name / "src" / "lib.rs").write_text("pub fn a() {}\n")
                (repo / "crates" / name / "Cargo.toml").write_text(
                    f'[package]\nname = "{name}"\nversion = "0.0.0"\nedition = "2021"\n\n[dependencies]\n{deps}'
                )
            git_env = {
                "PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", tmp), "GIT_CONFIG_GLOBAL": os.devnull,
                **{f"GIT_{who}_{what}": "t@example.com" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")},
                **{k: os.environ[k] for k in ("CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN") if k in os.environ},
            }
            run = lambda *args: subprocess.run(args, cwd=repo, env=git_env, check=True, capture_output=True, text=True)
            run("cargo", "generate-lockfile", "--offline")
            run("git", "init", "-q")
            run("git", "add", "-A")
            run("git", "commit", "-qm", "base")
            for path, text in diff.items():
                (repo / path).write_text(text)
            run("git", "add", "-A")
            run("git", "commit", "-qm", "change", "--allow-empty")
            proc = subprocess.run(
                ["scripts/ci-fast-check.sh", "select", "crates"], cwd=repo, env={**git_env, **env},
                check=True, capture_output=True, text=True,
            )
            return dict(line.split("=", 1) for line in proc.stdout.splitlines())

    def test_a_platform_cfg_turns_the_lints_on(self) -> None:
        for line in ("#[cfg(windows)]", "#[cfg(not(unix))]", '#[cfg_attr(target_os = "macos", allow(dead_code))]'):
            out = self.select({"crates/alpha/src/lib.rs": f"{line}\npub fn a() {{}}\n"}, EVENT_NAME="pull_request")
            self.assertEqual((out["crates"], out["clippy"]), ("alpha beta", "true"), line)

    def test_other_changes_lint_nothing(self) -> None:
        change = {"crates/alpha/src/lib.rs": "pub fn b() {}\n"}
        self.assertEqual(self.select(change, EVENT_NAME="pull_request", FORCE_WORKSPACE="false")["clippy"], "false")

    def test_the_rust_full_label_checks_and_lints_every_crate(self) -> None:
        out = self.select({"crates/beta/src/lib.rs": "pub fn b() {}\n"}, EVENT_NAME="pull_request", FORCE_WORKSPACE="true")
        self.assertEqual((out["mode"], out["crates"], out["clippy"]), ("workspace", "alpha beta", "true"))

    def test_a_dispatch_without_crates_checks_every_crate(self) -> None:
        out = self.select({}, EVENT_NAME="workflow_dispatch")
        self.assertEqual((out["mode"], out["crates"], out["clippy"]), ("workspace", "alpha beta", "false"))

    def test_lib_bins_target_scope_selects_lib_bins_args(self) -> None:
        out = self.select({"crates/beta/src/lib.rs": "pub fn b() {}\n"}, EVENT_NAME="pull_request", TARGET_SCOPE="lib-bins")
        self.assertEqual((out["mode"], out["crates"], out["first_args"], out["second_args"]), ("scoped", "beta", "--lib --bins -p beta", ""))
        full = self.select({"crates/beta/src/lib.rs": "pub fn b() {}\n"}, EVENT_NAME="pull_request", FORCE_WORKSPACE="true", TARGET_SCOPE="lib-bins")
        self.assertEqual((full["mode"], full["first_args"], full["second_args"]), ("workspace", "--workspace --lib --bins", ""))

    def test_a_failed_selection_fails_the_step(self) -> None:
        with self.assertRaises(subprocess.CalledProcessError):
            self.select({}, EVENT_NAME="workflow_dispatch", INPUT_CRATES="missing")


class WarmTests(unittest.TestCase):
    """ci-warm-dependencies.sh with a cargo stand-in: it passes, and the job saves, only with every dependency built."""

    def warm(self, cargo: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as tmp:
            stub = pathlib.Path(tmp) / "cargo"
            count = f"n=$(cat {tmp}/n 2>/dev/null || echo 1); echo $((n + 1)) >{tmp}/n"
            stub.write_text(f"#!/usr/bin/env bash\n{count}\n{cargo}\n")
            stub.chmod(0o755)
            return subprocess.run(
                [str(WARM), "linux"], cwd=tmp, env={"PATH": f"{tmp}:{os.environ['PATH']}"},
                capture_output=True, text=True, check=False,
            )

    def test_only_a_run_with_every_dependency_passes(self) -> None:
        crate = 'echo "    Checking alpha v0.0.0 ($PWD/crates/alpha)" >&2; '
        failed = "echo 'error: could not compile `alpha` (lib) due to 1 previous error' >&2; exit 101"
        ring = 'echo "   Compiling ring v0.17.0" >&2; '
        build_script = 'echo "error: failed to run custom build command for \\`{}\\`" >&2; exit 101'
        for label, cargo, code in (
            ("green", "exit 0", 0),
            ("a workspace crate is broken", crate + failed, 0),
            # rust-cache removes it before it saves, like the workspace crates.
            ("a vendored crate is broken", crate.replace("crates/", "vendor/") + failed, 0),
            ("a workspace build script fails", crate + build_script.format("alpha v0.0.0 ($PWD/crates/alpha)"), 0),
            ("a dependency's build script fails", ring + build_script.format("ring v0.17.0"), 1),
            ("a dependency is missing", ring + crate + failed, 1),
            ("no crates.io", 'echo "error: failed to download from index.crates.io" >&2; exit 101', 1),
            ("only the first run failed", crate + '[ "$n" != 1 ] || exit 101', 0),
        ):
            proc = self.warm(cargo)
            self.assertEqual(proc.returncode, code, f"{label}: {proc.stdout}{proc.stderr}")


class WrapperTests(unittest.TestCase):
    """ci-rustc-wrapper.sh with stand-ins for rustc and clippy-driver that log how they were called."""

    def wrap(self, compiler: str, *args: str, **env: str) -> tuple[subprocess.CompletedProcess[str], list[str], str]:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for name in ("rustc", "clippy-driver"):
                # stable: this call has no -Zthreads.
                (root / name).write_text(
                    f'#!/usr/bin/env bash\necho "{name} bootstrap=${{RUSTC_BOOTSTRAP:-}} $*" >>"{tmp}/calls"\n'
                    f'stable=true; case "$*" in *-Zthreads=*) stable=false ;; esac\n{compiler}\n'
                )
                (root / name).chmod(0o755)
            (root / "calls").touch()
            (root / "fallbacks").touch()
            proc = subprocess.run(
                [str(WRAPPER), str(root / "rustc"), *(args or ("--crate-name", "alpha", "src/lib.rs"))],
                env={
                    "PATH": f"{tmp}:{os.environ['PATH']}", "CI_RUSTC_THREADS": "4", "CARGO_PKG_NAME": "alpha",
                    "CI_RUSTC_FALLBACK_LOG": str(root / "fallbacks"), **env,
                },
                capture_output=True, text=True, check=False,
            )
            calls = (root / "calls").read_text().replace(tmp + "/", "").splitlines()
            return proc, calls, (root / "fallbacks").read_text()

    def test_a_crate_that_passes_is_checked_once_with_the_parallel_front_end(self) -> None:
        proc, calls, fallbacks = self.wrap("echo '{\"note\"}' >&2")
        self.assertEqual((proc.returncode, proc.stderr, fallbacks), (0, '{"note"}\n', ""))
        self.assertEqual(calls, ["rustc bootstrap=1 --crate-name alpha src/lib.rs -Zthreads=4 -Zallow-features="])

    def test_only_the_plain_compiler_can_fail_a_crate(self) -> None:
        proc, calls, fallbacks = self.wrap('echo "stable=$stable" >&2; exit 1')
        self.assertEqual((proc.returncode, proc.stderr, fallbacks), (1, "stable=true\n", ""))
        self.assertEqual(calls[1:], ["rustc bootstrap= --crate-name alpha src/lib.rs"])

    def test_a_front_end_that_crashes_or_hangs_falls_back_and_is_reported(self) -> None:
        for broken in ("$stable || exit 101", "$stable || exec sleep 60"):
            proc, calls, fallbacks = self.wrap(broken, CI_RUSTC_PARALLEL_TIMEOUT="1")
            self.assertEqual((proc.returncode, proc.stderr, fallbacks, len(calls)), (0, "", "alpha\n", 2), broken)

    def test_questions_build_scripts_and_the_off_switch_use_the_plain_compiler(self) -> None:
        for args, env in (
            (("-vV",), {}),
            (("--crate-name", "build_script_build", "build.rs"), {}),
            ((), {"CI_RUSTC_THREADS": "0"}),
            ((), {"CI_RUSTC_THREADS": ""}),
        ):
            _, calls, _ = self.wrap("", *args, **env)
            self.assertEqual(calls, ["rustc bootstrap= " + " ".join(args or ("--crate-name", "alpha", "src/lib.rs"))])

    def test_lints_run_on_the_selected_crates(self) -> None:
        for env, driver, denied in (
            ({"CI_CLIPPY": "true", "CARGO_PRIMARY_PACKAGE": "1"}, "clippy-driver", True),
            ({"CI_CLIPPY": "true"}, "rustc", False),  # built as a dependency: another part selects it
            ({"CI_CLIPPY": "false", "CARGO_PRIMARY_PACKAGE": "1"}, "rustc", False),
        ):
            _, calls, _ = self.wrap("", **env)
            self.assertEqual((calls[0].split()[0], "-Dwarnings" in calls[0]), (driver, denied), str(env))

    def test_an_unstable_feature_still_fails_with_the_real_compiler(self) -> None:
        rustc = subprocess.check_output(["rustc", "--print", "sysroot"], cwd=REPO_ROOT, text=True).strip() + "/bin/rustc"
        with tempfile.TemporaryDirectory() as tmp:
            source = pathlib.Path(tmp) / "lib.rs"
            for text, code in (("#![feature(never_type)]\n", 1), ("pub fn a() {}\n", 0)):
                source.write_text(text)
                proc = subprocess.run(
                    [str(WRAPPER), rustc, "--crate-name", "a", "--crate-type", "lib", "--emit=metadata", "--out-dir", tmp, str(source)],
                    env={**os.environ, "CI_RUSTC_THREADS": "4"}, capture_output=True, text=True, check=False,
                )
                self.assertEqual(proc.returncode, code, proc.stderr)


if __name__ == "__main__":
    unittest.main()
