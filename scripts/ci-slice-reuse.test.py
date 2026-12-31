#!/usr/bin/env python3
"""Unit tests for scripts/ci-slice-reuse.py (forward proofs, tamper guards, and retroactive two-tree reuse)."""

from __future__ import annotations

import datetime as dt
import importlib.util
import pathlib
import subprocess
import tempfile
import unittest
from typing import Any

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
FP_SCRIPT = REPO_ROOT / "scripts" / "ci-slice-fingerprint.py"
REUSE_SCRIPT = REPO_ROOT / "scripts" / "ci-slice-reuse.py"
FP_TEST_SCRIPT = REPO_ROOT / "scripts" / "ci-slice-fingerprint.test.py"


def load_module(path: pathlib.Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


fp_mod = load_module(FP_SCRIPT, "_fp_mod_for_reuse_tests")
reuse_mod = load_module(REUSE_SCRIPT, "_reuse_mod_for_tests")
fp_test_mod = load_module(FP_TEST_SCRIPT, "_fp_test_helpers")


def git(cwd: pathlib.Path, *args: str) -> str:
    return fp_test_mod.git(cwd, *args)


def write_files(root: pathlib.Path, files: dict[str, str]) -> None:
    fp_test_mod.write_files(root, files)


class FakeGitHubApi:
    """In-memory fake of GitHubApiClient for deterministic, zero-network reuse tests."""

    def __init__(
        self,
        *,
        runs: list[dict[str, Any]] | None = None,
        jobs_by_run: dict[int, tuple[list[dict[str, Any]], bool]] | None = None,
        compare_by_head: dict[str, dict[str, Any]] | None = None,
        contents_by_ref_path: dict[tuple[str, str], str | None] | None = None,
        dirs_by_ref_path: dict[tuple[str, str], dict[str, str] | None] | None = None,
        raise_on_list: Exception | None = None,
    ) -> None:
        self.runs = runs or []
        self.jobs_by_run = jobs_by_run or {}
        self.compare_by_head = compare_by_head or {}
        self.contents_by_ref_path = contents_by_ref_path or {}
        self.dirs_by_ref_path = dirs_by_ref_path or {}
        self.raise_on_list = raise_on_list
        self.calls: list[str] = []

    def list_pr_runs(self, head_ref: str) -> list[dict[str, Any]]:
        self.calls.append(f"list_pr_runs:{head_ref}")
        if self.raise_on_list:
            raise self.raise_on_list
        return list(self.runs)

    def list_run_jobs(self, run_id: int) -> tuple[list[dict[str, Any]], bool]:
        self.calls.append(f"list_run_jobs:{run_id}")
        return self.jobs_by_run.get(run_id, ([], True))

    def compare_commits(self, base_sha: str, head_sha: str) -> dict[str, Any]:
        self.calls.append(f"compare:{base_sha[:7]}...{head_sha[:7]}")
        return self.compare_by_head.get(head_sha, {"files": []})

    def get_content_blob_sha(self, path: str, ref: str) -> str | None:
        self.calls.append(f"contents:{path}@{ref[:7]}")
        return self.contents_by_ref_path.get((ref, path))

    def get_dir_listing(self, dir_path: str, ref: str) -> dict[str, str] | None:
        self.calls.append(f"dir:{dir_path}@{ref[:7]}")
        return self.dirs_by_ref_path.get((ref, dir_path))


def make_pr_merge_repo(
    root: pathlib.Path,
    *,
    base_ci_yml: str = fp_test_mod.SAMPLE_CI_YML_WITH_PROOF,
    base_advance_files: dict[str, str] | None = None,
    p1_files: dict[str, str] | None = None,
    p2_files: dict[str, str] | None = None,
) -> dict[str, str]:
    """Build a synthetic PR merge checkout (`HEAD^1` = base tip, `HEAD^2` = PR tip `P2`)."""
    b0 = fp_test_mod.make_fixture_repo(root, ci_yml=base_ci_yml)
    git(root, "branch", "-M", "goat2")

    # PR branch from b0: commit P1, then commit P2.
    git(root, "checkout", "-q", "-b", "pr-branch", b0)
    write_files(root, p1_files or {"crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n"})
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "PR commit 1")
    p1 = git(root, "rev-parse", "HEAD")

    if p2_files:
        write_files(root, p2_files)
        git(root, "add", "-A")
        git(root, "commit", "-q", "-m", "PR commit 2")
    p2 = git(root, "rev-parse", "HEAD")

    # Optionally advance base branch `goat2`.
    git(root, "checkout", "-q", "goat2")
    if base_advance_files:
        write_files(root, base_advance_files)
        git(root, "add", "-A")
        git(root, "commit", "-q", "-m", "advance goat2")
    b_now = git(root, "rev-parse", "HEAD")

    # Synthetic PR merge commit: HEAD^1 = b_now, HEAD^2 = p2.
    git(root, "checkout", "-q", "--detach", b_now)
    git(root, "merge", "--no-ff", "--no-edit", p2)
    merge_sha = git(root, "rev-parse", "HEAD")
    return {"b0": b0, "b_now": b_now, "p1": p1, "p2": p2, "merge": merge_sha}


def mk_run(
    run_id: int,
    head_sha: str,
    *,
    pr_number: int = 7771,
    base_ref: str = "goat2",
    include_pr: bool = True,
    created_at: str = "2026-12-29T05:00:00Z",
) -> dict[str, Any]:
    return {
        "id": run_id,
        "event": "pull_request",
        "path": ".github/workflows/ci.yml",
        "head_sha": head_sha,
        "head_repository": {"full_name": "goat-si/goat"},
        "actor": {"login": "lidge-jun"},
        "created_at": created_at,
        "pull_requests": [{"number": pr_number, "base": {"ref": base_ref}}] if include_pr else [],
    }


def mk_job(
    name: str,
    conclusion: str,
    *,
    proof_step: str | None = None,
    status: str = "completed",
) -> dict[str, Any]:
    steps = []
    if proof_step:
        steps.append({"name": proof_step, "status": "completed", "conclusion": "success"})
    return {"name": name, "status": status, "conclusion": conclusion, "steps": steps}


NOW_UTC = dt.datetime(2026, 12, 29, 6, 30, 0, tzinfo=dt.timezone.utc)


FAST = dict(pr_rust_test=False, rust=True, rust_more=True, windows_rust=True, windows_rust_more=True,
            rust_target_scope="all-targets", rust_parts=["other", "host-1", "host-2"], wire=True)


class SliceReuseTests(unittest.TestCase):
    def _resolve(self, root: pathlib.Path, head_sha: str, api: FakeGitHubApi, **kwargs) -> dict[str, Any]:
        defaults = dict(
            repo_root=root,
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            head_ref="pr-branch",
            head_sha=head_sha,
            pr_created_at="2026-12-29T01:00:00Z",
            pr_commits=2,
            current_run_id=999,
            lidge_on=True,
            mac_studio_on=True,
            pr_rust_test=True,
            pr_rust_shards=["core", "host-crates"],
            rust_full=False,
            pr_rust_clippy=False,
            pr_macos=False,
            pr_web=False,
            pr_web_shards=["build-desktop"],
            pr_web_browser=False,
            pr_web_browser_mode="changed",
            api=api,
            allow_fetch=False,
            now_utc=NOW_UTC,
        )
        defaults.update(kwargs)
        return reuse_mod.resolve_reuse(**defaults)

    def _forward_fp(self, root: pathlib.Path, slice_key: str, **kwargs) -> str:
        tree = fp_mod.GitTreeIndex(root, "HEAD")
        base_tree = fp_mod.GitTreeIndex(root, "HEAD^1")
        return fp_mod.compute_slice_fingerprint(
            tree,
            slice_key,
            repo="goat-si/goat",
            pr_number=7771,
            base_branch="goat2",
            runner_class=kwargs.pop("runner_class", "self-hosted-linux"),
            mode="forward",
            base_tree=base_tree,
            **kwargs,
        )["fingerprint"]

    def test_train_desktop_followup_reuses_proven_groups_and_web_units(self) -> None:
        with tempfile.TemporaryDirectory() as td, tempfile.TemporaryDirectory() as prior:
            root = pathlib.Path(td)
            changes = {"crates/goat2-mesh/src/lib.rs": "pub fn m() {}", "apps/web/src/app.test.ts": "test()"}
            first = make_pr_merge_repo(pathlib.Path(prior), p1_files=changes)
            shas = make_pr_merge_repo(root, p1_files=changes, p2_files={"apps/desktop/src/mainReady.ts": "ready()"})
            opts = dict(FAST, pr_web=True, pr_web_shards=["build-desktop", "unit-changed"],
                        pr_rust_test=True, pr_rust_shards=["core"])
            before = self._resolve(pathlib.Path(prior), first["p1"], FakeGitHubApi(), **opts)
            jobs = []
            for key, fp in before["slice_fingerprints"].items():
                for part in (FAST["rust_parts"] if key.endswith("-more") else [""]):
                    member = key + (":" + part if part else "")
                    jobs.append(mk_job(reuse_mod.slice_job_name(member), "success",
                                       proof_step=reuse_mod.proof_step_name(member, fp)))
            api = FakeGitHubApi(runs=[mk_run(500, shas["p1"])], jobs_by_run={500: (jobs, True)})
            after = self._resolve(root, shas["p2"], api, **opts)
            self.assertEqual(after["pr_web_shards"], ["build-desktop"])
            self.assertFalse(after["pr_rust_test"])
            self.assertEqual(list(after["slice_fingerprints"]), ["pr-web:build-desktop"])
            for key in ("fast_rust", "fast_rust_more", "fast_windows_rust", "fast_windows_rust_more", "wire_budget"):
                self.assertTrue(before["fp_" + key])
                self.assertTrue(after["reused_" + key])
                self.assertEqual(after["fp_" + key], "")
            api.runs = [mk_run(500, shas["p1"], include_pr=False)]
            unbound = self._resolve(root, shas["p2"], api, **opts)
            self.assertFalse(unbound["reused_fast_rust"] or unbound["reused_wire_budget"])

    def test_matrix_requires_every_latest_proof_from_one_run(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root)
            fp = self._resolve(root, shas["p2"], FakeGitHubApi(), **FAST)["fp_fast_rust_more"]
            jobs = [dict(mk_job(f"Fast Rust check ({part})", "success",
                                proof_step=f"Slice proof [v1 fast-rust-more:{part} {fp}]"), run_attempt=1)
                    for part in FAST["rust_parts"]]
            def reused(rows, older=()):
                api = FakeGitHubApi(runs=[mk_run(501, shas["p1"]), mk_run(500, shas["p1"])],
                                    jobs_by_run={501: (rows, True), 500: (list(older), True)})
                return self._resolve(root, shas["p2"], api, **FAST)["reused_fast_rust_more"]
            self.assertFalse(reused(jobs[1:], jobs[:1]))
            for bad in (dict(jobs[0], steps=[]), dict(jobs[0], steps=jobs[1]["steps"]),
                        dict(jobs[0], status="queued"), dict(jobs[0], conclusion="cancelled")):
                self.assertFalse(reused([bad, *jobs[1:]]))
            self.assertFalse(reused([*jobs, jobs[0]]))
            cancelled = [dict(jobs[0], conclusion="cancelled"), *jobs[1:]]
            self.assertFalse(reused(cancelled, jobs[:1]))
            self.assertTrue(reused(cancelled, jobs))
            self.assertFalse(reused([*cancelled, dict(jobs[1], run_attempt=2, conclusion="failure")], jobs))
            self.assertFalse(reused([dict(cancelled[0], run_attempt=2), dict(jobs[0], conclusion="failure"), *jobs[1:]], jobs))
            self.assertTrue(reused([dict(cancelled[0], run_attempt=3), dict(jobs[0], run_attempt=2),
                                    dict(jobs[0], conclusion="failure"), *jobs[1:]], jobs))
            self.assertFalse(reused([dict(jobs[0], run_attempt=2, conclusion="failure"), *jobs], jobs))
            self.assertTrue(reused([dict(jobs[0], run_attempt=2), dict(jobs[0], conclusion="failure"), *jobs[1:]]))

    def test_fast_inputs_and_wire_waivers(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root, p2_files={"scripts/metrics/wire/budgets.json": '{"changed":true}'})
            def resolve(**opts):
                return self._resolve(root, shas["p2"], FakeGitHubApi(), **{**FAST, **opts})
            initial = resolve()
            self.assertEqual(initial["fp_wire_budget"], "")
            for opts in (dict(rust_full=True), dict(rust_more=False, windows_rust_more=False,
                                                    rust_target_scope="lib-bins")):
                self.assertNotEqual(initial["fp_fast_rust"], resolve(**opts)["fp_fast_rust"])
            self.assertFalse(resolve(rust_parts=[])["reuse_enabled"])
            self.assertNotEqual(initial["fp_fast_windows_rust_more"],
                                resolve(rust_parts=[*FAST["rust_parts"], "contracts"])["fp_fast_windows_rust_more"])

    def test_forward_partial_and_full_matrix_reuse(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(
                root,
                p1_files={
                    "crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n",
                    "crates/goat2-host-cua/src/lib.rs": "pub fn cua() { let _ = 1; }\n",
                },
                p2_files={"crates/goat2-host-cua/src/lib.rs": "pub fn cua() { let _ = 2; }\n"},
            )
            core_fp = self._forward_fp(
                root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
            )
            cua_fp = self._forward_fp(
                root, "pr-rust-test:host-crates", rust_commands=["cargo test --locked --no-fail-fast -p goat2-host-cua"]
            )

            # Partial reuse: core passed with matching proof, host-crates failed.
            api = FakeGitHubApi(
                runs=[mk_run(500, shas["p1"])],
                jobs_by_run={
                    500: (
                        [
                            mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp)),
                            mk_job("PR Rust tests (opt-in) (host-crates)", "failure"),
                        ],
                        True,
                    )
                },
            )
            res = self._resolve(root, shas["p2"], api)
            self.assertTrue(res["reuse_enabled"])
            self.assertTrue(res["pr_rust_test"])
            self.assertEqual(res["pr_rust_shards"], ["host-crates"])
            self.assertIn(f"pr-rust-test:core@{core_fp[:12]}", res["reused_summary"])
            by_slice = {d["slice"]: d for d in res["decisions"]}
            self.assertEqual(by_slice["pr-rust-test:core"]["action"], "REUSE")
            self.assertEqual(by_slice["pr-rust-test:host-crates"]["action"], "RUN")
            self.assertEqual(by_slice["pr-rust-test:host-crates"]["reason"], "failed_prev")

            # Full reuse: both shards match -> pr_rust_test=False, dummy shards=["smoke"].
            api_all = FakeGitHubApi(
                runs=[mk_run(501, shas["p2"])],
                jobs_by_run={
                    501: (
                        [
                            mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp)),
                            mk_job("PR Rust tests (opt-in) (host-crates)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:host-crates", cua_fp)),
                        ],
                        True,
                    )
                },
            )
            res_all = self._resolve(root, shas["p2"], api_all)
            self.assertFalse(res_all["pr_rust_test"])
            self.assertEqual(res_all["pr_rust_shards"], ["smoke"])

    def test_multi_run_accumulation_and_cancelled_run_completed_job(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(
                root,
                p1_files={
                    "crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n",
                    "crates/goat2-host-cua/src/lib.rs": "pub fn cua() { let _ = 1; }\n",
                },
                p2_files={"docs/unrelated.md": "note\n"},
            )
            core_fp = self._forward_fp(
                root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
            )
            cua_fp = self._forward_fp(
                root, "pr-rust-test:host-crates", rust_commands=["cargo test --locked --no-fail-fast -p goat2-host-cua"]
            )
            # Run 501 (newer): core was skipped (reused), host-crates succeeded.
            # Run 500 (older): core completed success while host-crates was cancelled.
            api = FakeGitHubApi(
                runs=[mk_run(501, shas["p1"]), mk_run(500, shas["p1"])],
                jobs_by_run={
                    501: (
                        [
                            mk_job("PR Rust tests (opt-in) (core)", "skipped"),
                            mk_job("PR Rust tests (opt-in) (host-crates)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:host-crates", cua_fp)),
                        ],
                        True,
                    ),
                    500: (
                        [
                            mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp)),
                            mk_job("PR Rust tests (opt-in) (host-crates)", "cancelled"),
                        ],
                        True,
                    ),
                },
            )
            res = self._resolve(root, shas["p2"], api)
            self.assertFalse(res["pr_rust_test"])
            by_slice = {d["slice"]: d for d in res["decisions"]}
            self.assertEqual(by_slice["pr-rust-test:core"]["prior_run"], f"500/{shas['p1'][:7]}")
            self.assertEqual(by_slice["pr-rust-test:host-crates"]["prior_run"], f"501/{shas['p1'][:7]}")

    def test_cancellation_skips_to_older_pass_but_failure_blocks_it(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root, p2_files={"docs/unrelated.md": "push after body edit"})
            core_fp = self._forward_fp(
                root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
            )
            name = "PR Rust tests (opt-in) (core)"
            passed = mk_job(name, "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp))
            api = FakeGitHubApi(
                runs=[dict(mk_run(502, shas["p1"]), conclusion="cancelled"), mk_run(500, shas["p1"])],
                jobs_by_run={500: ([passed], True)},
            )
            for conclusion in ("failure", "timed_out", "startup_failure", "action_required"):
                with self.subTest(conclusion=conclusion):
                    api.jobs_by_run[502] = ([mk_job(name, conclusion)], True)
                    res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"])
                    self.assertTrue(res["pr_rust_test"])
                    self.assertEqual(res["pr_rust_shards"], ["core"])
                    self.assertEqual(res["decisions"][0]["reason"], "failed_prev")
            for job in (mk_job(name, "cancelled"), passed):
                with self.subTest(cancelled_run_job=job["conclusion"]):
                    api.jobs_by_run[502] = ([job], True)
                    res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"])
                    self.assertFalse(res["pr_rust_test"])
                    self.assertEqual(res["decisions"][0]["prior_run"], f"500/{shas['p1'][:7]}")

    def test_tamper_then_revert_rejected_including_truncated_compare_dir_check(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(
                root,
                p1_files={
                    "crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n",
                    "scripts/ci-slice-reuse.py": "# tampered\n",
                },
                p2_files={"scripts/ci-slice-reuse.py": "# reuse\n"},
            )
            core_fp = self._forward_fp(
                root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
            )
            p1_reuse_sha = fp_mod.GitTreeIndex(root, shas["p1"]).entries["scripts/ci-slice-reuse.py"][1]
            api = FakeGitHubApi(
                runs=[mk_run(500, shas["p1"])],
                jobs_by_run={
                    500: ([mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp))], True),
                },
                compare_by_head={shas["p1"]: {"files": [{"filename": "scripts/ci-slice-reuse.py"}]}},
                contents_by_ref_path={(shas["p1"], "scripts/ci-slice-reuse.py"): p1_reuse_sha},
            )
            res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"])
            self.assertTrue(res["pr_rust_test"])
            self.assertEqual(res["decisions"][0]["action"], "RUN")
            self.assertEqual(res["decisions"][0]["reason"], "input_changed")

            # A cancelled intermediate head must not conceal a guarded file change.
            api.runs = [dict(mk_run(501, shas["p1"]), conclusion="cancelled"), mk_run(500, shas["b0"])]
            api.jobs_by_run[501] = ([mk_job("PR Rust tests (opt-in) (core)", "cancelled")], True)
            res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"])
            self.assertEqual(res["decisions"][0]["reason"], "input_changed")

            # Truncated compare (>=300 files): added-then-deleted file in .github/actions/prepare-runner-env/ is caught.
            head2_entries = fp_mod.GitTreeIndex(root, "HEAD^2").entries
            contents = {
                (shas["p1"], p): head2_entries[p][1]
                for p in (
                    ".github/workflows/ci.yml",
                    "scripts/ci-select-rust-crates.py",
                    "scripts/ci-select-web-tests.py",
                    "scripts/ci-slice-fingerprint.py",
                    "scripts/ci-slice-reuse.py",
                    "scripts/ci-runner-env.sh",
                    "scripts/ci-lidge-target-cache.sh",
                )
            }
            api_trunc = FakeGitHubApi(
                runs=[mk_run(500, shas["p1"])],
                jobs_by_run={
                    500: ([mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp))], True),
                },
                compare_by_head={shas["p1"]: {"files": [{"filename": f"f{i}.txt"} for i in range(300)]}},
                contents_by_ref_path=contents,
                dirs_by_ref_path={
                    (shas["p1"], ".github/actions/prepare-runner-env/"): {
                        ".github/actions/prepare-runner-env/action.yml": head2_entries[".github/actions/prepare-runner-env/action.yml"][1],
                        ".github/actions/prepare-runner-env/injected.sh": "deadbeef" * 5,
                    }
                },
            )
            res_trunc = self._resolve(root, shas["p2"], api_trunc, pr_rust_shards=["core"])
            self.assertTrue(res_trunc["pr_rust_test"])
            self.assertEqual(res_trunc["decisions"][0]["action"], "RUN")

        # Regression (P0-1): tamper-then-revert of scripts/ci-select-web-tests.py or ci-select-rust-crates.py MUST be rejected.
        for selector_path in ("scripts/ci-select-web-tests.py", "scripts/ci-select-rust-crates.py"):
            with tempfile.TemporaryDirectory() as td:
                root = pathlib.Path(td)
                shas = make_pr_merge_repo(
                    root,
                    p1_files={
                        "crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n",
                        selector_path: "# forged selector\n",
                    },
                    p2_files={selector_path: "# reverted selector\n"},
                )
                core_fp = self._forward_fp(
                    root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
                )
                p1_sel_sha = fp_mod.GitTreeIndex(root, shas["p1"]).entries[selector_path][1]
                api_sel = FakeGitHubApi(
                    runs=[mk_run(500, shas["p1"])],
                    jobs_by_run={
                        500: ([mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp))], True),
                    },
                    compare_by_head={shas["p1"]: {"files": [{"filename": selector_path}]}},
                    contents_by_ref_path={(shas["p1"], selector_path): p1_sel_sha},
                )
                res_sel = self._resolve(root, shas["p2"], api_sel, pr_rust_shards=["core"])
                self.assertTrue(res_sel["pr_rust_test"], selector_path)
                self.assertEqual(res_sel["decisions"][0]["action"], "RUN", selector_path)

    def test_truncated_jobs_pagination_stops_scanning_older_runs(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root)
            core_fp = self._forward_fp(
                root, "pr-rust-test:core", rust_commands=["cargo test --locked --no-fail-fast -p goat2-mesh"]
            )
            # Newer run 502 has truncated job pages (complete=False); must NOT skip past it to reuse run 500!
            api = FakeGitHubApi(
                runs=[mk_run(502, shas["p1"]), mk_run(500, shas["p1"])],
                jobs_by_run={
                    502: ([], False),
                    500: ([mk_job("PR Rust tests (opt-in) (core)", "success", proof_step=reuse_mod.proof_step_name("pr-rust-test:core", core_fp))], True),
                },
            )
            res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"])
            self.assertTrue(res["pr_rust_test"])
            self.assertEqual(res["decisions"][0]["action"], "RUN")
            self.assertEqual(res["decisions"][0]["reason"], "no_prior_pass")

    def test_retroactive_reuse_works_for_preexisting_run_like_pr_7771(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            # Base B0 predates incremental reuse AND Stage 1 PR #7776 fast-CI edits; base advances to B_now adding
            # Stage 1 detect edits, Stage 1 --target-scope below the check-parts marker in ci-select-rust-crates.py,
            # plus our reuse + proof steps + scripts.
            ci_with_stage1_and_proof = fp_test_mod.SAMPLE_CI_YML_WITH_PROOF.replace(
                "run: echo detect", "run: echo detect-stage1-fast"
            )
            shas = make_pr_merge_repo(
                root,
                base_ci_yml=fp_test_mod.SAMPLE_CI_YML_BASE,
                base_advance_files={
                    ".github/workflows/ci.yml": ci_with_stage1_and_proof,
                    "scripts/ci-select-rust-crates.py": "# pr selector\n# Fast Rust check and Fast Windows Rust check\n# fast parts v2 --target-scope\n",
                    "scripts/ci-slice-fingerprint.py": "# new fp\n",
                    "scripts/ci-slice-reuse.py": "# new reuse\n",
                    "docs/design/devlog/new.md": "devlog\n",
                },
                p1_files={
                    "crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n",
                    "crates/goat2-host-cua/src/lib.rs": "pub fn cua() { let _ = 1; }\n",
                },
                p2_files={"crates/goat2-host-cua/src/lib.rs": "pub fn cua() { let _ = 2; }\n"},
            )
            # Pre-existing run 52459509082 has NO Slice proof steps: core passed, host-crates failed.
            api = FakeGitHubApi(
                runs=[mk_run(52459509082, shas["p1"], include_pr=True)],
                jobs_by_run={
                    52459509082: (
                        [
                            mk_job("PR Rust tests (opt-in) (core)", "success"),
                            mk_job("PR Rust tests (opt-in) (host-crates)", "failure"),
                        ],
                        True,
                    )
                },
            )
            res = self._resolve(root, shas["p2"], api, current_run_id=60000000000)
            by_slice = {d["slice"]: d for d in res["decisions"]}
            self.assertEqual(by_slice["pr-rust-test:core"]["action"], "REUSE")
            self.assertEqual(by_slice["pr-rust-test:core"]["mode"], "retro")
            self.assertEqual(by_slice["pr-rust-test:host-crates"]["action"], "RUN")
            self.assertEqual(by_slice["pr-rust-test:host-crates"]["reason"], "failed_prev")
            self.assertEqual(res["pr_rust_shards"], ["host-crates"])

    def test_retroactive_rejects_base_branch_revert_empty_prs_and_escalation_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            b0 = fp_test_mod.make_fixture_repo(root, ci_yml=fp_test_mod.SAMPLE_CI_YML_BASE)
            git(root, "branch", "-M", "goat2")
            git(root, "checkout", "-q", "-b", "pr-branch", b0)
            write_files(root, {"crates/goat2-mesh/src/lib.rs": "pub fn m() { let _ = 1; }\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "PR commit 1")
            p1 = git(root, "rev-parse", "HEAD")

            # Advance goat2 with edit to transitive dep goat2-contracts, then revert it!
            git(root, "checkout", "-q", "goat2")
            write_files(root, {"crates/goat2-contracts/src/lib.rs": "pub fn c() { let _ = 999; }\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "edit contracts on goat2")
            write_files(root, {"crates/goat2-contracts/src/lib.rs": "pub fn c() {}\n"})
            git(root, "add", "-A")
            git(root, "commit", "-q", "-m", "revert contracts on goat2")
            b_now = git(root, "rev-parse", "HEAD")

            git(root, "checkout", "-q", "--detach", b_now)
            git(root, "merge", "--no-ff", "--no-edit", p1)

            api = FakeGitHubApi(
                runs=[mk_run(500, p1, include_pr=True)],
                jobs_by_run={500: ([mk_job("PR Rust tests (opt-in) (core)", "success")], True)},
            )
            res = self._resolve(root, p1, api, pr_rust_shards=["core"])
            self.assertTrue(res["pr_rust_test"])
            self.assertEqual(res["decisions"][0]["action"], "RUN")
            self.assertEqual(res["decisions"][0]["reason"], "input_changed")

        # Empty pull_requests array MUST block retroactive reuse (P0-3).
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root, base_ci_yml=fp_test_mod.SAMPLE_CI_YML_BASE)
            api_empty = FakeGitHubApi(
                runs=[mk_run(500, shas["p1"], include_pr=False)],
                jobs_by_run={500: ([mk_job("PR Rust tests (opt-in) (core)", "success")], True)},
            )
            res_empty = self._resolve(root, shas["p2"], api_empty, pr_rust_shards=["core"])
            self.assertTrue(res_empty["pr_rust_test"])
            self.assertEqual(res_empty["decisions"][0]["action"], "RUN")

        # Escalation parity (P1-1): pr-web-browser full rejected retroactively if diff didn't trigger pure-tree escalation.
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(
                root,
                base_ci_yml=fp_test_mod.SAMPLE_CI_YML_BASE,
                p1_files={"apps/web/src/app.ts": "export const app = 2;\n"},
            )
            api_esc = FakeGitHubApi(
                runs=[mk_run(500, shas["p1"], include_pr=True)],
                jobs_by_run={500: ([mk_job("PR Web browser (opt-in)", "success")], True)},
            )
            res_esc = self._resolve(
                root,
                shas["p2"],
                api_esc,
                pr_rust_test=False,
                pr_web_browser=True,
                pr_web_browser_mode="full",
            )
            self.assertTrue(res_esc["pr_web_browser"])
            self.assertEqual(res_esc["decisions"][0]["action"], "RUN")

    def test_disabled_reasons_and_api_failure_fail_open(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            shas = make_pr_merge_repo(root)

            for disabled in ("fork", "dependabot", "ci:no-reuse"):
                api = FakeGitHubApi(raise_on_list=AssertionError("API must not be called when disabled"))
                res = self._resolve(root, shas["p2"], api, pr_rust_shards=["core"], reuse_disabled_reason=disabled,
                                    **{**FAST, "pr_rust_test": True})
                self.assertFalse(res["reused_fast_rust"])
                self.assertFalse(res["fp_wire_budget"])
                self.assertEqual(res["slice_fingerprints"], {})
                self.assertFalse(res["reuse_enabled"])
                self.assertTrue(res["pr_rust_test"])
                self.assertEqual(res["pr_rust_shards"], ["core"])
                self.assertEqual(api.calls, [])
                self.assertIn("no_reuse", res["decisions"][0]["reason"])

            # API failure fails open gracefully while keeping reuse_enabled=True so next push gets proofs.
            api_err = FakeGitHubApi(raise_on_list=RuntimeError("HTTP 503"))
            res_err = self._resolve(root, shas["p2"], api_err, pr_rust_shards=["core"])
            self.assertTrue(res_err["reuse_enabled"])
            self.assertTrue(res_err["pr_rust_test"])
            self.assertEqual(res_err["pr_rust_shards"], ["core"])
            self.assertEqual(res_err["decisions"][0]["reason"], "no_reuse")
            self.assertIn("HTTP 503", res_err["warning"])


if __name__ == "__main__":
    unittest.main()
