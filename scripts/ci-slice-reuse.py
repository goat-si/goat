#!/usr/bin/env python3
"""Resolve incremental CI slice reuse for GOAT 2 pull requests.

Runs inside the `Detect changed areas` (`changes`) job BEFORE any reusable slice
job (Fast Rust, Windows, wire budget and opt-in tests)
starts, so validly reused slices spawn 0 runners (0 runner seconds).

Mechanism:
  1. Primary (Forward Proof): queries recent `ci.yml` `pull_request` runs and
     their jobs via GitHub REST API (`gh api`, requiring only `actions: read`
     on `changes`). A completed `success` job with a completed `success` step
     named `Slice proof [v1 <slice_key> <fp40>]` is accepted after verifying
     that the prior run's `head_sha` did not tamper-then-revert guarded workflow
     or reuse scripts.
  2. Secondary (Retroactive Two-Tree Verification): for pre-existing runs that
     predate `Slice proof` steps (e.g. an already-open train PR whose prior run
     passed unaffected slices before this workflow landed), fetches the prior
     `head_sha` and `HEAD^1` history (bounded), proves zero commits in
     `merge-base(HEAD^1, prev_head)..HEAD^1` touched any input of the slice
     (checking canonical per-job YAML for `ci.yml`), verifies matching dynamic
     command/file plans and escalation parity, and verifies identical content-
     addressed fingerprints directly from the git object store.

Security & fail-open invariants:
  - External fork PRs, Dependabot PRs, `workflow_dispatch`, `push`, and PRs
    with `ci:no-reuse` NEVER look up prior runs, NEVER reuse slices, and NEVER
    emit slice proofs.
  - Any GitHub API error, timeout, shallow-history limit, or fingerprint error
    emits a `::warning::` and fails open to running unresolved slices fresh.
"""

from __future__ import annotations

import argparse
import datetime as dt
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import urllib.parse
from typing import Any

MAX_PRIOR_RUNS = 12
MAX_JOB_PAGES = 5
MAX_RETRO_FETCH_DEPTH = 200
MAX_RUN_AGE_DAYS = 7
COMPARE_TRUNCATION_LIMIT = 300

FAILURE_CONCLUSIONS = frozenset({"failure", "timed_out", "startup_failure", "action_required"})
PROOF_ONLY = {
    "fast-rust": "Fast Rust check",
    "fast-rust-more": "Fast Rust check",
    "fast-windows-rust": "Fast Windows Rust check",
    "fast-windows-rust-more": "Fast Windows Rust check",
    "wire-budget": "Wire budget / Wire budget",
}

# Mirrors `train_core_re` in `.github/workflows/ci.yml` for retroactive escalation parity.
TRAIN_CORE_RE = re.compile(
    r"^(?:crates/goat2-contracts/|packages/contracts/|packages/contracts-rs/|"
    r"Cargo\.toml$|Cargo\.lock$|rust-toolchain(?:\.toml)?$|\.cargo/|"
    r"package\.json$|pnpm-lock\.yaml$|pnpm-workspace\.yaml$|"
    r"\.github/workflows/ci\.yml$|"
    r"scripts/ci-select-rust-crates\.py$|scripts/ci-select-web-tests\.py$|"
    r"scripts/ci-rust-tests\.sh$|scripts/ci-fast-check\.sh$|scripts/ci-rustc-wrapper\.sh$)"
)


def _load_sibling(script_name: str) -> Any:
    path = pathlib.Path(__file__).resolve().parent / script_name
    spec = importlib.util.spec_from_file_location(f"_{script_name.replace('-', '_').replace('.', '_')}", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {path}")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def slice_job_name(slice_key: str) -> str:
    key, _, part = slice_key.partition(":")
    if key in PROOF_ONLY:
        return PROOF_ONLY[key] + (f" ({part})" if part else "")
    if slice_key.startswith("pr-rust-test:"):
        return f"PR Rust tests (opt-in) ({slice_key.split(':', 1)[1]})"
    if slice_key == "pr-rust-clippy":
        return "PR Rust clippy (opt-in)"
    if slice_key == "pr-macos":
        return "PR macOS lint & tests (opt-in)"
    if slice_key.startswith("pr-web:"):
        return f"PR Web & Desktop (opt-in) ({slice_key.split(':', 1)[1]})"
    if slice_key == "pr-web-browser":
        return "PR Web browser (opt-in)"
    raise ValueError(f"unknown slice key: {slice_key!r}")


def proof_step_name(slice_key: str, fp: str) -> str:
    return f"Slice proof [v1 {slice_key} {fp}]"


def runner_class_for_slice(slice_key: str, *, lidge_on: bool, mac_studio_on: bool) -> str:
    if slice_key in PROOF_ONLY:
        return "hosted-ubuntu"
    if slice_key == "pr-macos":
        return "self-hosted-macos" if mac_studio_on else "hosted-macos"
    return "self-hosted-linux" if lidge_on else "hosted-ubuntu"


def parse_iso_utc(ts: str) -> dt.datetime | None:
    if not ts:
        return None
    try:
        return dt.datetime.fromisoformat(ts.replace("Z", "+00:00"))
    except ValueError:
        return None


def matches_guarded_prefix(path: str, prefixes: tuple[str, ...]) -> bool:
    for pref in prefixes:
        if pref.endswith("/"):
            if path.startswith(pref):
                return True
        elif path == pref:
            return True
    return False


class GitHubApiClient:
    """Thin wrapper around `gh api` (inherits GH_TOKEN from environment, never logs it)."""

    def __init__(self, repo: str, *, timeout_sec: int = 20) -> None:
        self.repo = repo
        self.timeout_sec = timeout_sec

    def get_json(self, endpoint: str) -> Any:
        proc = subprocess.run(
            ["gh", "api", endpoint],
            text=True,
            capture_output=True,
            timeout=self.timeout_sec,
            check=False,
        )
        if proc.returncode != 0:
            err = (proc.stderr or proc.stdout).strip().splitlines()[:2]
            raise RuntimeError(f"gh api {endpoint} failed (rc={proc.returncode}): {' | '.join(err)}")
        return json.loads(proc.stdout)

    def get_content_blob_sha(self, path: str, ref: str) -> str | None:
        """Return the git blob SHA of `path` at `ref`, or None on HTTP 404."""
        qpath = urllib.parse.quote(path, safe="/")
        qref = urllib.parse.quote(ref, safe="")
        endpoint = f"repos/{self.repo}/contents/{qpath}?ref={qref}"
        proc = subprocess.run(
            ["gh", "api", endpoint],
            text=True,
            capture_output=True,
            timeout=self.timeout_sec,
            check=False,
        )
        if proc.returncode != 0:
            combined = f"{proc.stderr}\n{proc.stdout}"
            if "404" in combined or "Not Found" in combined:
                return None
            raise RuntimeError(f"gh api contents failed for {path}@{ref[:7]} (rc={proc.returncode})")
        data = json.loads(proc.stdout)
        if isinstance(data, dict) and data.get("type") == "file" and isinstance(data.get("sha"), str):
            return data["sha"]
        raise RuntimeError(f"unexpected contents payload for {path}@{ref[:7]}")

    def get_dir_listing(self, dir_path: str, ref: str) -> dict[str, str] | None:
        """Return {repo_rel_path: blob_sha} for files directly inside `dir_path` at `ref`, or None on 404."""
        qpath = urllib.parse.quote(dir_path.rstrip("/"), safe="/")
        qref = urllib.parse.quote(ref, safe="")
        endpoint = f"repos/{self.repo}/contents/{qpath}?ref={qref}"
        proc = subprocess.run(
            ["gh", "api", endpoint],
            text=True,
            capture_output=True,
            timeout=self.timeout_sec,
            check=False,
        )
        if proc.returncode != 0:
            combined = f"{proc.stderr}\n{proc.stdout}"
            if "404" in combined or "Not Found" in combined:
                return None
            raise RuntimeError(f"gh api dir contents failed for {dir_path}@{ref[:7]} (rc={proc.returncode})")
        data = json.loads(proc.stdout)
        if not isinstance(data, list):
            raise RuntimeError(f"unexpected dir contents payload for {dir_path}@{ref[:7]}")
        out: dict[str, str] = {}
        for item in data:
            if not isinstance(item, dict):
                continue
            itype = item.get("type")
            ipath = item.get("path")
            isha = item.get("sha")
            if itype == "file" and isinstance(ipath, str) and isinstance(isha, str):
                out[ipath] = isha
            elif itype == "dir" and isinstance(ipath, str):
                sub = self.get_dir_listing(ipath, ref)
                if sub:
                    out.update(sub)
        return out

    def list_pr_runs(self, head_ref: str) -> list[dict[str, Any]]:
        qbranch = urllib.parse.quote(head_ref, safe="")
        data = self.get_json(
            f"repos/{self.repo}/actions/workflows/ci.yml/runs?branch={qbranch}&event=pull_request&per_page=20"
        )
        runs = data.get("workflow_runs")
        if not isinstance(runs, list):
            raise RuntimeError("missing workflow_runs list in API response")
        return runs

    def list_run_jobs(self, run_id: int) -> tuple[list[dict[str, Any]], bool]:
        """Return (jobs, complete). `complete=False` if total_count exceeds fetched pages."""
        all_jobs: list[dict[str, Any]] = []
        total_count: int | None = None
        for page in range(1, MAX_JOB_PAGES + 1):
            data = self.get_json(
                f"repos/{self.repo}/actions/runs/{run_id}/jobs?per_page=100&filter=all&page={page}"
            )
            jobs = data.get("jobs")
            if not isinstance(jobs, list):
                raise RuntimeError(f"missing jobs list for run {run_id}")
            count = data.get("total_count")
            if not isinstance(count, int) or (total_count is not None and count != total_count):
                return [], False
            total_count = count
            all_jobs.extend(jobs)
            if len(jobs) < 100 or len(all_jobs) >= total_count:
                break
        complete = len(all_jobs) == total_count
        return all_jobs, complete

    def compare_commits(self, base_sha: str, head_sha: str) -> dict[str, Any]:
        qbase = urllib.parse.quote(base_sha, safe="")
        qhead = urllib.parse.quote(head_sha, safe="")
        data = self.get_json(f"repos/{self.repo}/compare/{qbase}...{qhead}")
        if not isinstance(data, dict):
            raise RuntimeError("unexpected compare payload")
        return data


def _git(repo_root: pathlib.Path, *args: str, use_gh_cred: bool = False) -> subprocess.CompletedProcess[str]:
    cmd = ["git"]
    if use_gh_cred and os.environ.get("GH_TOKEN"):
        cmd.extend(["-c", "credential.helper=!gh auth git-credential"])
    cmd.extend(args)
    return subprocess.run(cmd, cwd=repo_root, text=True, capture_output=True, check=False)


def get_changed_paths(repo_root: pathlib.Path, base_sha: str, head_sha: str) -> list[str]:
    proc = _git(repo_root, "-c", "core.quotepath=false", "diff", "--name-only", base_sha, head_sha)
    if proc.returncode != 0:
        raise RuntimeError(f"git diff {base_sha[:7]}..{head_sha[:7]} failed: {proc.stderr.strip()}")
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def load_shallow_oids(repo_root: pathlib.Path) -> set[str]:
    proc = _git(repo_root, "rev-parse", "--git-path", "shallow")
    if proc.returncode != 0:
        return set()
    shallow_path = pathlib.Path(proc.stdout.strip())
    if not shallow_path.is_absolute():
        shallow_path = repo_root / shallow_path
    if not shallow_path.is_file():
        return set()
    return {line.strip() for line in shallow_path.read_text(encoding="utf-8", errors="replace").splitlines() if line.strip()}


def ensure_merge_base(
    repo_root: pathlib.Path,
    base_sha: str,
    prev_head_sha: str,
    pr_commits: int,
    *,
    allow_fetch: bool = True,
) -> str | None:
    """Return merge-base(base_sha, prev_head_sha) after bounded progressive fetch, or None."""

    def try_merge_base() -> str | None:
        if _git(repo_root, "cat-file", "-e", f"{prev_head_sha}^{{commit}}").returncode != 0:
            return None
        mb = _git(repo_root, "merge-base", base_sha, prev_head_sha)
        if mb.returncode != 0:
            return None
        oid = mb.stdout.strip()
        return oid if len(oid) == 40 else None

    def is_range_complete(m_prev: str) -> bool:
        shallow = load_shallow_oids(repo_root)
        if not shallow:
            return True
        if m_prev in shallow:
            # m_prev itself is the lower boundary (excluded by M_prev..base_sha), so check commits strictly in range.
            pass
        rev = _git(repo_root, "rev-list", f"{m_prev}..{base_sha}")
        if rev.returncode != 0:
            return False
        commits = {line.strip() for line in rev.stdout.splitlines() if line.strip()}
        return commits.isdisjoint(shallow)

    mb = try_merge_base()
    if mb and is_range_complete(mb):
        return mb
    if not allow_fetch:
        return None

    depths = sorted({min(max(pr_commits, 1) + 20, MAX_RETRO_FETCH_DEPTH), MAX_RETRO_FETCH_DEPTH})
    for depth in depths:
        _git(repo_root, "fetch", "--no-tags", "--quiet", f"--depth={depth}", "origin", prev_head_sha, use_gh_cred=True)
        _git(repo_root, "fetch", "--no-tags", "--quiet", f"--deepen={depth}", "origin", base_sha, use_gh_cred=True)
        mb = try_merge_base()
        if mb and is_range_complete(mb):
            return mb
    return None


def verify_tamper_free_forward(
    api: GitHubApiClient,
    fp_mod: Any,
    base_sha: str,
    current_head_sha: str,
    head2_tree: Any,
    candidate_head_sha: str,
    cache: dict[str, bool],
) -> bool:
    """Verify candidate `run.head_sha` did not tamper-then-revert any guarded workflow/reuse file."""
    if candidate_head_sha == current_head_sha:
        return True
    cached = cache.get(candidate_head_sha)
    if cached is not None:
        return cached

    def check_all_guarded_directly() -> bool:
        for pref in fp_mod.GUARDED_TRUST_PREFIXES:
            if pref.endswith("/"):
                local_dir = {
                    p: head2_tree.entries[p][1]
                    for p in head2_tree.matching_paths([pref])
                }
                remote_dir = api.get_dir_listing(pref, candidate_head_sha) or {}
                if remote_dir != local_dir:
                    return False
            else:
                local_entry = head2_tree.entries.get(pref)
                local_sha = local_entry[1] if local_entry is not None else None
                remote_sha = api.get_content_blob_sha(pref, candidate_head_sha)
                if remote_sha != local_sha:
                    return False
        return True

    try:
        cmp_data = api.compare_commits(base_sha, candidate_head_sha)
        files = cmp_data.get("files")
        if not isinstance(files, list) or len(files) >= COMPARE_TRUNCATION_LIMIT:
            ok = check_all_guarded_directly()
        else:
            touched_guarded: list[str] = []
            for item in files:
                fname = item.get("filename") if isinstance(item, dict) else None
                prev_name = item.get("previous_filename") if isinstance(item, dict) else None
                for cand_name in (fname, prev_name):
                    if isinstance(cand_name, str) and matches_guarded_prefix(cand_name, fp_mod.GUARDED_TRUST_PREFIXES):
                        touched_guarded.append(cand_name)
            if not touched_guarded:
                ok = True
            else:
                ok = True
                for path in sorted(set(touched_guarded)):
                    local_entry = head2_tree.entries.get(path)
                    local_sha = local_entry[1] if local_entry is not None else None
                    remote_sha = api.get_content_blob_sha(path, candidate_head_sha)
                    if remote_sha != local_sha:
                        ok = False
                        break
    except Exception:
        ok = False

    cache[candidate_head_sha] = ok
    return ok


def run_matches_pr(run: dict[str, Any], *, pr_number: int, base_branch: str) -> bool:
    prs = run.get("pull_requests")
    if not isinstance(prs, list) or not prs:
        return False
    for pr in prs:
        if not isinstance(pr, dict):
            continue
        base = pr.get("base") if isinstance(pr.get("base"), dict) else {}
        if pr.get("number") == pr_number and base.get("ref") == base_branch:
            return True
    return False


def base_range_ci_yml_compatible(
    repo_root: pathlib.Path,
    fp_mod: Any,
    m_prev: str,
    base_sha: str,
    head_ci_yml: str,
    job_id: str,
) -> bool:
    """Ensure every commit in `m_prev..base_sha` touching `ci.yml` preserved slice execution."""
    log = _git(repo_root, "log", "--format=%H", f"{m_prev}..{base_sha}", "--", fp_mod.CI_WORKFLOW_PATH)
    if log.returncode != 0:
        return False
    want_job = fp_mod.canonical_slice_job_text(head_ci_yml, job_id, strip_proof_step=True)
    want_preamble = fp_mod.canonical_workflow_preamble(head_ci_yml)
    for sha in [line.strip() for line in log.stdout.splitlines() if line.strip()]:
        show = _git(repo_root, "show", f"{sha}:{fp_mod.CI_WORKFLOW_PATH}")
        if show.returncode != 0:
            return False
        text = show.stdout
        try:
            if fp_mod.canonical_workflow_preamble(text) != want_preamble:
                return False
            if fp_mod.canonical_slice_job_text(text, job_id, strip_proof_step=True) != want_job:
                return False
        except Exception:
            return False
    return True


def base_range_rust_selector_compatible(
    repo_root: pathlib.Path,
    fp_mod: Any,
    m_prev: str,
    base_sha: str,
    head_tree: Any,
) -> bool:
    """Ensure commits in `m_prev..base_sha` touching `ci-select-rust-crates.py` preserved PR shard selection."""
    head_sel = head_tree.read_text(fp_mod.RUST_SELECTOR_PATH)
    if head_sel is None:
        return False
    want_pr_section = fp_mod.canonical_rust_selector_pr_section(head_sel)
    log = _git(repo_root, "log", "--format=%H", f"{m_prev}..{base_sha}", "--", fp_mod.RUST_SELECTOR_PATH)
    if log.returncode != 0:
        return False
    for sha in [line.strip() for line in log.stdout.splitlines() if line.strip()]:
        show = _git(repo_root, "show", f"{sha}:{fp_mod.RUST_SELECTOR_PATH}")
        if show.returncode != 0:
            return False
        if fp_mod.canonical_rust_selector_pr_section(show.stdout) != want_pr_section:
            return False
    return True


def verify_retroactive_slice(
    repo_root: pathlib.Path,
    fp_mod: Any,
    web_mod: Any,
    *,
    slice_key: str,
    run: dict[str, Any],
    jobs_by_name: dict[str, dict[str, Any]],
    head_tree: Any,
    base_tree: Any,
    head_ci_yml: str,
    now_changed_paths: list[str],
    now_rust_plan: dict[str, list[str]],
    now_web_plan: dict[str, Any] | None,
    repo: str,
    pr_number: int,
    base_branch: str,
    runner_class: str,
    rust_full: bool,
    web_browser_mode: str,
    pr_commits: int,
    retro_cache: dict[str, Any],
    allow_fetch: bool = True,
) -> tuple[bool, str | None]:
    """Soundly verify a pre-existing `success` job without a `Slice proof` step.

    Returns (reusable, short_fingerprint_or_None).
    """
    if not run_matches_pr(run, pr_number=pr_number, base_branch=base_branch):
        return False, None

    # P1-1: For host-it-* when rust_full=true, require pr-rust-clippy to have been non-skipped in prior run.
    if slice_key.startswith("pr-rust-test:host-it-") and rust_full:
        clippy_job = jobs_by_name.get("PR Rust clippy (opt-in)")
        if not clippy_job or clippy_job.get("conclusion") == "skipped":
            return False, None

    prev_head_sha = run.get("head_sha")
    if not isinstance(prev_head_sha, str) or len(prev_head_sha) != 40:
        return False, None

    cached_ctx = retro_cache.get(prev_head_sha)
    if cached_ctx is None:
        m_prev = ensure_merge_base(
            repo_root,
            base_tree.commit_sha,
            prev_head_sha,
            pr_commits,
            allow_fetch=allow_fetch,
        )
        if not m_prev:
            retro_cache[prev_head_sha] = False
            return False, None
        log = _git(repo_root, "-c", "core.quotepath=false", "log", "--name-only", "--format=", f"{m_prev}..{base_tree.commit_sha}")
        if log.returncode != 0:
            retro_cache[prev_head_sha] = False
            return False, None
        base_touched = {line.strip() for line in log.stdout.splitlines() if line.strip()}
        try:
            prev_pr_diff = get_changed_paths(repo_root, m_prev, prev_head_sha)
            prev_tree = fp_mod.GitTreeIndex(repo_root, prev_head_sha)
            m_prev_tree = fp_mod.GitTreeIndex(repo_root, m_prev)
        except Exception:
            retro_cache[prev_head_sha] = False
            return False, None
        cached_ctx = {
            "m_prev": m_prev,
            "base_touched": base_touched,
            "prev_pr_diff": prev_pr_diff,
            "prev_tree": prev_tree,
            "m_prev_tree": m_prev_tree,
        }
        retro_cache[prev_head_sha] = cached_ctx

    if cached_ctx is False:
        return False, None

    m_prev: str = cached_ctx["m_prev"]
    base_touched: set[str] = cached_ctx["base_touched"]
    prev_pr_diff: list[str] = cached_ctx["prev_pr_diff"]
    prev_tree = cached_ctx["prev_tree"]
    m_prev_tree = cached_ctx["m_prev_tree"]

    # Security: never retroactively reuse a run whose own PR diff modified guarded workflow/selector/runner files.
    if any(matches_guarded_prefix(p, fp_mod.GUARDED_TRUST_PREFIXES) for p in prev_pr_diff):
        return False, None

    # P1-1: For pr-web-browser in `full` mode, only allow retroactive match when `prev_pr_diff` itself
    # triggered pure-tree escalation (`TRAIN_CORE_RE` or `WEB_INFRA_RE`).
    if slice_key == "pr-web-browser" and web_browser_mode == "full":
        if not any(TRAIN_CORE_RE.match(p) or web_mod.WEB_INFRA_RE.match(p) for p in prev_pr_diff):
            return False, None

    rust_cmds_now: list[str] | None = None
    rust_cmds_prev: list[str] | None = None
    web_files_now: list[str] | None = None
    web_files_prev: list[str] | None = None

    if slice_key.startswith("pr-rust-test:"):
        shard = slice_key.split(":", 1)[1]
        rust_cmds_now = now_rust_plan.get(shard)
        prev_plan = fp_mod.plan_pr_rust_tests_from_tree(prev_pr_diff, prev_tree, include_host_it=rust_full)
        rust_cmds_prev = prev_plan.get(shard)
        if not rust_cmds_now or rust_cmds_prev != rust_cmds_now:
            return False, None
    elif slice_key == "pr-web:unit-changed":
        if not now_web_plan or not now_web_plan.get("unit_files"):
            return False, None
        now_web_diff = sorted(p for p in now_changed_paths if web_mod.is_web_ui_path(p) or web_mod.WEB_INFRA_RE.match(p))
        prev_web_diff = sorted(p for p in prev_pr_diff if web_mod.is_web_ui_path(p) or web_mod.WEB_INFRA_RE.match(p))
        if prev_web_diff != now_web_diff:
            return False, None
        web_files_now = list(now_web_plan["unit_files"])
        web_files_prev = list(now_web_plan["unit_files"])
    elif slice_key == "pr-web-browser" and web_browser_mode == "changed":
        if not now_web_plan or not now_web_plan.get("browser_files"):
            return False, None
        now_web_diff = sorted(p for p in now_changed_paths if web_mod.is_web_ui_path(p) or web_mod.WEB_INFRA_RE.match(p))
        prev_web_diff = sorted(p for p in prev_pr_diff if web_mod.is_web_ui_path(p) or web_mod.WEB_INFRA_RE.match(p))
        if prev_web_diff != now_web_diff:
            return False, None
        web_files_now = list(now_web_plan["browser_files"])
        web_files_prev = list(now_web_plan["browser_files"])

    try:
        now_retro = fp_mod.compute_slice_fingerprint(
            head_tree,
            slice_key,
            repo=repo,
            pr_number=pr_number,
            base_branch=base_branch,
            runner_class=runner_class,
            mode="retro",
            base_tree=base_tree,
            rust_commands=rust_cmds_now,
            rust_full=rust_full,
            web_files=web_files_now,
            web_browser_mode=web_browser_mode,
        )
        prev_retro = fp_mod.compute_slice_fingerprint(
            prev_tree,
            slice_key,
            repo=repo,
            pr_number=pr_number,
            base_branch=base_branch,
            runner_class=runner_class,
            mode="retro",
            base_tree=m_prev_tree,
            rust_commands=rust_cmds_prev,
            rust_full=rust_full,
            web_files=web_files_prev,
            web_browser_mode=web_browser_mode,
        )
    except Exception:
        return False, None

    if prev_retro["fingerprint"] != now_retro["fingerprint"]:
        return False, None

    # P0-2: Ensure NO commit in `m_prev..HEAD^1` touched any input file of this slice,
    # any file in `prev_pr_diff` (prevents cherry-pick diff omission), or ratchet base files.
    protected = set(now_retro["inputs"]) | set(prev_pr_diff)
    if slice_key == "pr-web:build-desktop":
        protected.update(fp_mod.RATCHET_BASE_REF_FILES)

    special_checked = {fp_mod.CI_WORKFLOW_PATH}
    if slice_key.startswith("pr-rust-test:"):
        special_checked.add(fp_mod.RUST_SELECTOR_PATH)

    non_special_overlap = (base_touched - special_checked) & protected
    if non_special_overlap:
        return False, None

    if fp_mod.CI_WORKFLOW_PATH in base_touched:
        if not base_range_ci_yml_compatible(
            repo_root, fp_mod, m_prev, base_tree.commit_sha, head_ci_yml, now_retro["job_id"]
        ):
            return False, None

    if slice_key.startswith("pr-rust-test:") and fp_mod.RUST_SELECTOR_PATH in base_touched:
        if not base_range_rust_selector_compatible(
            repo_root, fp_mod, m_prev, base_tree.commit_sha, head_tree
        ):
            return False, None

    return True, now_retro["fingerprint"]


def latest_jobs(jobs: list[dict[str, Any]]) -> dict[str, dict[str, Any]]:
    # A failed-jobs rerun leaves passing siblings on earlier attempts. API order is not chronological.
    latest: dict[str, dict[str, Any]] = {}
    for job in jobs:
        name, attempt = job["name"], job.get("run_attempt", 1)
        if not isinstance(name, str) or type(attempt) is not int or attempt < 1:
            raise ValueError("invalid job name or attempt")
        prev = latest.get(name)
        if prev and ("run_attempt" not in job or "run_attempt" not in prev or attempt == prev["run_attempt"]):
            raise ValueError("ambiguous job attempts")
        if prev is None or attempt > prev["run_attempt"]:
            latest[name] = job
    return latest


def proof_outputs(reused: set[str], fingerprints: dict[str, str]) -> dict[str, Any]:
    outputs: dict[str, Any] = {}
    for key in PROOF_ONLY:
        suffix = key.replace("-", "_")
        outputs["reused_" + suffix] = key in reused
        outputs["fp_" + suffix] = fingerprints.get(key, "")
    return outputs


def resolve_reuse(
    *,
    repo_root: pathlib.Path,
    repo: str,
    pr_number: int,
    base_branch: str,
    head_ref: str,
    head_sha: str,
    pr_created_at: str,
    pr_commits: int,
    current_run_id: int,
    lidge_on: bool,
    mac_studio_on: bool,
    pr_rust_test: bool,
    pr_rust_shards: list[str],
    rust_full: bool,
    pr_rust_clippy: bool,
    pr_macos: bool,
    pr_web: bool,
    pr_web_shards: list[str],
    pr_web_browser: bool,
    pr_web_browser_mode: str,
    rust: bool = False,
    rust_more: bool = False,
    windows_rust: bool = False,
    windows_rust_more: bool = False,
    wire: bool = False,
    rust_parts: list[str] | None = None,
    rust_target_scope: str = "",
    rust_ci_meta: bool = False,
    reuse_disabled_reason: str = "",
    api: GitHubApiClient | None = None,
    allow_fetch: bool = True,
    now_utc: dt.datetime | None = None,
) -> dict[str, Any]:
    fp_mod = _load_sibling("ci-slice-fingerprint.py")
    web_mod = _load_sibling("ci-select-web-tests.py")

    active_slices = [key for key, enabled in (
        ("fast-rust", rust), ("fast-rust-more", rust and rust_more),
        ("fast-windows-rust", windows_rust), ("fast-windows-rust-more", windows_rust and windows_rust_more),
        ("wire-budget", wire),
    ) if enabled]
    if pr_rust_test:
        active_slices.extend(f"pr-rust-test:{s}" for s in pr_rust_shards)
    if pr_rust_clippy:
        active_slices.append("pr-rust-clippy")
    if pr_macos:
        active_slices.append("pr-macos")
    if pr_web:
        active_slices.extend(f"pr-web:{s}" for s in pr_web_shards)
    if pr_web_browser:
        active_slices.append("pr-web-browser")

    def passthrough(reason: str, warning: str | None = None) -> dict[str, Any]:
        decisions = [
            {"slice": s, "action": "RUN", "reason": reason, "fingerprint": "", "prior_run": "", "mode": ""}
            for s in active_slices
        ]
        return {
            **proof_outputs(set(), {}),
            "reuse_enabled": False,
            "pr_rust_test": pr_rust_test,
            "pr_rust_shards": list(pr_rust_shards) if pr_rust_test else ["smoke"],
            "pr_rust_clippy": pr_rust_clippy,
            "pr_macos": pr_macos,
            "pr_web": pr_web,
            "pr_web_shards": list(pr_web_shards) if pr_web else ["build-desktop"],
            "pr_web_browser": pr_web_browser,
            "slice_fingerprints": {},
            "fp_pr_rust_clippy": "",
            "fp_pr_macos": "",
            "fp_pr_web_browser": "",
            "reused_summary": "none",
            "decisions": decisions,
            "warning": warning,
        }

    if not active_slices:
        return passthrough("no_active_slices")

    if reuse_disabled_reason:
        return passthrough(f"no_reuse ({reuse_disabled_reason})")

    try:
        head_tree = fp_mod.GitTreeIndex(repo_root, "HEAD")
        base_tree = fp_mod.GitTreeIndex(repo_root, "HEAD^1")
        head2_tree = fp_mod.GitTreeIndex(repo_root, "HEAD^2")
        head_ci_yml = head_tree.read_text(fp_mod.CI_WORKFLOW_PATH)
        if head_ci_yml is None:
            raise RuntimeError(f"{fp_mod.CI_WORKFLOW_PATH} missing from HEAD")
        now_changed_paths = get_changed_paths(repo_root, base_tree.commit_sha, head_tree.commit_sha)

        rust_parts = rust_parts or []
        fast_plan = None
        if rust or windows_rust:
            multi = rust_target_scope == "all-targets"
            if (rust and rust_more != multi) or (windows_rust and windows_rust_more != multi):
                raise ValueError("inconsistent Fast Rust scope and matrix flags")
            fast_plan = fp_mod.fast_rust_plan(now_changed_paths, rust_target_scope, rust_parts if multi else [], rust_ci_meta)
        now_rust_plan: dict[str, list[str]] = {}
        if pr_rust_test:
            now_rust_plan = fp_mod.plan_pr_rust_tests_from_tree(now_changed_paths, head_tree, include_host_it=rust_full)

        now_web_plan: dict[str, Any] | None = None
        if (pr_web and "unit-changed" in pr_web_shards) or (pr_web_browser and pr_web_browser_mode == "changed"):
            now_web_plan = web_mod.select_web_tests(now_changed_paths, repo_root)

        forward_fps: dict[str, str] = {}
        runner_classes: dict[str, str] = {}
        for s in active_slices:
            # Waivers can come from PR text or commit messages. Only prove an unchanged ratchet.
            if s == "wire-budget" and (not head_tree.has_path(fp_mod.WIRE_BUDGET) or
                    head_tree.entries[fp_mod.WIRE_BUDGET] != base_tree.entries.get(fp_mod.WIRE_BUDGET)):
                forward_fps[s] = ""
                continue
            rc = runner_class_for_slice(s, lidge_on=lidge_on, mac_studio_on=mac_studio_on)
            runner_classes[s] = rc
            rust_cmds = now_rust_plan.get(s.split(":", 1)[1]) if s.startswith("pr-rust-test:") else None
            web_files: list[str] | None = None
            if s == "pr-web:unit-changed":
                web_files = list((now_web_plan or {}).get("unit_files") or [])
            elif s == "pr-web-browser" and pr_web_browser_mode == "changed":
                web_files = list((now_web_plan or {}).get("browser_files") or [])
            fp_info = fp_mod.compute_slice_fingerprint(
                head_tree,
                s,
                repo=repo,
                pr_number=pr_number,
                base_branch=base_branch,
                runner_class=rc,
                mode="forward",
                base_tree=base_tree,
                rust_commands=rust_cmds,
                fast_plan=fast_plan,
                rust_full=rust_full,
                web_files=web_files,
                web_browser_mode=pr_web_browser_mode,
            )
            forward_fps[s] = fp_info["fingerprint"]
    except Exception as exc:
        return passthrough("no_reuse", warning=f"fingerprint computation failed (fail-open): {exc}")

    # Lookup prior runs via GitHub REST API (fail-open on error, still keeping `reuse_enabled=True`
    # so this run emits forward proof steps for the next push!).
    decisions_map: dict[str, dict[str, Any]] = {}
    saw_mismatch: set[str] = set()
    lookup_warning: str | None = None

    client = api or GitHubApiClient(repo)
    now_dt = now_utc or dt.datetime.now(dt.timezone.utc)
    cutoff = now_dt - dt.timedelta(days=MAX_RUN_AGE_DAYS)
    pr_dt = parse_iso_utc(pr_created_at)
    if pr_dt is not None and pr_dt > cutoff:
        cutoff = pr_dt

    try:
        raw_runs = client.list_pr_runs(head_ref)
        candidates: list[dict[str, Any]] = []
        for run in raw_runs:
            if not isinstance(run, dict):
                continue
            rid = run.get("id")
            if not isinstance(rid, int) or rid >= current_run_id:
                continue
            if run.get("event") != "pull_request":
                continue
            if run.get("path") != fp_mod.CI_WORKFLOW_PATH:
                continue
            head_repo = run.get("head_repository") if isinstance(run.get("head_repository"), dict) else {}
            if head_repo.get("full_name") != repo:
                continue
            actor = run.get("actor") if isinstance(run.get("actor"), dict) else {}
            if actor.get("login") == "dependabot[bot]":
                continue
            created = parse_iso_utc(str(run.get("created_at") or ""))
            if created is None or created < cutoff or not re.fullmatch("[0-9a-f]{40}", str(run.get("head_sha", ""))):
                continue
            if not run_matches_pr(run, pr_number=pr_number, base_branch=base_branch):
                continue
            candidates.append(run)

        candidates.sort(key=lambda r: int(r["id"]), reverse=True)
        candidates = candidates[:MAX_PRIOR_RUNS]

        tamper_cache: dict[str, bool] = {}
        retro_cache: dict[str, Any] = {}
        unresolved = [s for s in active_slices if forward_fps[s]]

        for run in candidates:
            if not unresolved:
                break
            rid = int(run["id"])
            r_head_sha = str(run.get("head_sha") or "")
            jobs, complete = client.list_run_jobs(rid)
            if not complete:
                # Never skip past a newer truncated run to accept an older pass (may hide a failure on unreturned page).
                break
            jobs_by_name = latest_jobs(jobs)
            cancelled_run = run.get("conclusion") == "cancelled"
            # A cancelled retry neither clears a failure nor supplies a proof.
            prior_results = latest_jobs([j for j in jobs if j.get("conclusion") != "cancelled"])
            failed = {name for name, job in prior_results.items() if job.get("conclusion") in FAILURE_CONCLUSIONS}

            still_unresolved: list[str] = []
            for s in unresolved:
                members = [f"{s}:{p}" for p in rust_parts] if s.endswith("-more") else [s]
                group = {key: jobs_by_name.get(slice_job_name(key), {}) for key in members}
                if any(j.get("name") in failed for j in group.values()):
                    decisions_map[s] = {
                        "slice": s,
                        "action": "RUN",
                        "reason": "failed_prev",
                        "fingerprint": forward_fps[s],
                        "prior_run": f"{rid}/{r_head_sha[:7]}",
                        "mode": "",
                    }
                    continue
                if cancelled_run or any(j.get("conclusion") == "cancelled" for j in group.values()):
                    if not verify_tamper_free_forward(client, fp_mod, base_tree.commit_sha, head_sha,
                                                      head2_tree, r_head_sha, tamper_cache):
                        saw_mismatch.add(s)
                        continue
                    still_unresolved.append(s)
                    continue
                if not group or any(j.get("status") != "completed" or j.get("conclusion") != "success"
                                    for j in group.values()):
                    still_unresolved.append(s)
                    continue

                proofs = [(key, step) for key, job in group.items() for step in job.get("steps", [])
                          if isinstance(step, dict) and str(step.get("name")).startswith(fp_mod.SLICE_PROOF_STEP_PREFIX)]
                if proofs or s in PROOF_ONLY:
                    if ([key for key, _ in proofs] == members and
                            all(step["name"] == proof_step_name(key, forward_fps[s])
                                and step.get("status") == "completed" and step.get("conclusion") == "success"
                                for key, step in proofs) and
                            verify_tamper_free_forward(client, fp_mod, base_tree.commit_sha, head_sha,
                                                       head2_tree, r_head_sha, tamper_cache)):
                        decisions_map[s] = {
                            "slice": s,
                            "action": "REUSE",
                            "reason": "matched_forward_proof",
                            "fingerprint": forward_fps[s],
                            "prior_run": f"{rid}/{r_head_sha[:7]}",
                            "mode": "forward",
                        }
                    else:
                        saw_mismatch.add(s)
                        still_unresolved.append(s)
                else:
                    ok_retro, _retro_fp = verify_retroactive_slice(
                        repo_root,
                        fp_mod,
                        web_mod,
                        slice_key=s,
                        run=run,
                        jobs_by_name=jobs_by_name,
                        head_tree=head_tree,
                        base_tree=base_tree,
                        head_ci_yml=head_ci_yml,
                        now_changed_paths=now_changed_paths,
                        now_rust_plan=now_rust_plan,
                        now_web_plan=now_web_plan,
                        repo=repo,
                        pr_number=pr_number,
                        base_branch=base_branch,
                        runner_class=runner_classes[s],
                        rust_full=rust_full,
                        web_browser_mode=pr_web_browser_mode,
                        pr_commits=pr_commits,
                        retro_cache=retro_cache,
                        allow_fetch=allow_fetch,
                    )
                    if ok_retro:
                        decisions_map[s] = {
                            "slice": s,
                            "action": "REUSE",
                            "reason": "matched_retro_tree",
                            "fingerprint": forward_fps[s],
                            "prior_run": f"{rid}/{r_head_sha[:7]}",
                            "mode": "retro",
                        }
                    else:
                        saw_mismatch.add(s)
                        still_unresolved.append(s)

            unresolved = still_unresolved
    except Exception as exc:
        lookup_warning = f"prior-run API lookup failed (fail-open): {exc}"

    decisions: list[dict[str, Any]] = []
    for s in active_slices:
        if s in decisions_map:
            decisions.append(decisions_map[s])
        else:
            reason = "input_changed" if s in saw_mismatch else ("no_reuse" if lookup_warning else "no_prior_pass")
            if not forward_fps[s]:
                reason = "wire_budget_diff"
            decisions.append(
                {
                    "slice": s,
                    "action": "RUN",
                    "reason": reason,
                    "fingerprint": forward_fps[s],
                    "prior_run": "",
                    "mode": "",
                }
            )

    reused_set = {d["slice"] for d in decisions if d["action"] == "REUSE"}
    remaining_rust_shards = [s for s in pr_rust_shards if f"pr-rust-test:{s}" not in reused_set] if pr_rust_test else []
    remaining_web_shards = [s for s in pr_web_shards if f"pr-web:{s}" not in reused_set] if pr_web else []
    out_pr_rust_test = bool(remaining_rust_shards)
    out_pr_rust_clippy = pr_rust_clippy and ("pr-rust-clippy" not in reused_set)
    out_pr_macos = pr_macos and ("pr-macos" not in reused_set)
    out_pr_web = bool(remaining_web_shards)
    out_pr_web_browser = pr_web_browser and ("pr-web-browser" not in reused_set)

    # Emit forward fingerprints for every slice that will RUN so passing jobs record proofs.
    run_fingerprints = {d["slice"]: d["fingerprint"] for d in decisions if d["action"] == "RUN" and d["fingerprint"]}
    reused_items = [f"{d['slice']}@{d['fingerprint'][:12]}" for d in decisions if d["action"] == "REUSE"]

    return {
        **proof_outputs(reused_set, run_fingerprints),
        "reuse_enabled": True,
        "pr_rust_test": out_pr_rust_test,
        "pr_rust_shards": remaining_rust_shards if out_pr_rust_test else ["smoke"],
        "pr_rust_clippy": out_pr_rust_clippy,
        "pr_macos": out_pr_macos,
        "pr_web": out_pr_web,
        "pr_web_shards": remaining_web_shards if out_pr_web else ["build-desktop"],
        "pr_web_browser": out_pr_web_browser,
        "slice_fingerprints": run_fingerprints,
        "fp_pr_rust_clippy": run_fingerprints.get("pr-rust-clippy", ""),
        "fp_pr_macos": run_fingerprints.get("pr-macos", ""),
        "fp_pr_web_browser": run_fingerprints.get("pr-web-browser", ""),
        "reused_summary": ",".join(reused_items) if reused_items else "none",
        "decisions": decisions,
        "warning": lookup_warning,
    }


def format_summary_lines(result: dict[str, Any]) -> tuple[str, str]:
    decisions = result["decisions"]
    if not decisions:
        return "slice-reuse: no slices activated", ""

    plain_lines = ["Incremental slice reuse decisions:"]
    md_lines = [
        "### Incremental Slice Reuse",
        "",
        "| Slice | Decision | Detail |",
        "| --- | --- | --- |",
    ]
    for d in decisions:
        s = d["slice"]
        fp_short = (d["fingerprint"] or "")[:12]
        if d["action"] == "REUSE":
            detail = f"REUSE (fingerprint={fp_short}, prior_run={d['prior_run']}, mode={d['mode']})"
            plain_lines.append(f"  - {s}: {detail}")
            md_lines.append(f"| `{s}` | **REUSE** | `fingerprint={fp_short}`, `prior_run={d['prior_run']}` ({d['mode']}) |")
        else:
            fp_part = f", fingerprint={fp_short}" if fp_short else ""
            detail = f"RUN (reason: {d['reason']}{fp_part})"
            plain_lines.append(f"  - {s}: {detail}")
            md_lines.append(f"| `{s}` | **RUN** | `reason: {d['reason']}`{fp_part} |")
    return "\n".join(plain_lines), "\n".join(md_lines) + "\n"


def write_github_outputs(path: pathlib.Path, result: dict[str, Any]) -> None:
    lines = [
        f"reuse_enabled={'true' if result['reuse_enabled'] else 'false'}",
        f"pr_rust_test={'true' if result['pr_rust_test'] else 'false'}",
        f"pr_rust_shards={json.dumps(result['pr_rust_shards'], separators=(',', ':'))}",
        f"pr_rust_clippy={'true' if result['pr_rust_clippy'] else 'false'}",
        f"pr_macos={'true' if result['pr_macos'] else 'false'}",
        f"pr_web={'true' if result['pr_web'] else 'false'}",
        f"pr_web_shards={json.dumps(result['pr_web_shards'], separators=(',', ':'))}",
        f"pr_web_browser={'true' if result['pr_web_browser'] else 'false'}",
        f"slice_fingerprints={json.dumps(result['slice_fingerprints'], sort_keys=True, separators=(',', ':'))}",
        f"fp_pr_rust_clippy={result['fp_pr_rust_clippy']}",
        f"fp_pr_macos={result['fp_pr_macos']}",
        f"fp_pr_web_browser={result['fp_pr_web_browser']}",
        f"reused_summary={result['reused_summary']}",
    ]
    for key in PROOF_ONLY:
        suffix = key.replace("-", "_")
        lines.append(f"reused_{suffix}={str(result['reused_' + suffix]).lower()}")
        lines.append(f"fp_{suffix}={result['fp_' + suffix]}")
    with path.open("a", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")


def _parse_bool(raw: str) -> bool:
    return raw.strip().lower() == "true"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Resolve incremental CI slice reuse for pull requests.")
    parser.add_argument("--repo-root", default=".")
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    parser.add_argument("--pr-number", type=int, default=int(os.environ.get("PR_NUMBER", "0") or "0"))
    parser.add_argument("--base-branch", default=os.environ.get("PR_BASE_REF", "goat2"))
    parser.add_argument("--head-ref", default=os.environ.get("PR_HEAD_REF", ""))
    parser.add_argument("--head-sha", default=os.environ.get("PR_HEAD_SHA", ""))
    parser.add_argument("--pr-created-at", default=os.environ.get("PR_CREATED_AT", ""))
    parser.add_argument("--pr-commits", type=int, default=int(os.environ.get("PR_COMMITS", "1") or "1"))
    parser.add_argument("--current-run-id", type=int, default=int(os.environ.get("GITHUB_RUN_ID", "0") or "0"))
    parser.add_argument("--lidge-runners", default=os.environ.get("LIDGE_RUNNERS", ""))
    parser.add_argument("--mac-studio-runners", default=os.environ.get("MAC_STUDIO_RUNNERS", ""))
    parser.add_argument("--pr-rust-test", default=os.environ.get("PR_RUST_TEST", "false"))
    parser.add_argument("--pr-rust-shards", default=os.environ.get("PR_RUST_SHARDS", '["smoke"]'))
    for name in ("RUST", "RUST_MORE", "WINDOWS_RUST", "WINDOWS_RUST_MORE", "WIRE", "RUST_CI_META",
                 "RUST_TARGET_SCOPE", "RUST_PARTS"):
        parser.add_argument("--" + name.lower().replace("_", "-"), default=os.environ.get(name, ""))
    parser.add_argument("--rust-full", default=os.environ.get("RUST_FULL", "false"))
    parser.add_argument("--pr-rust-clippy", default=os.environ.get("PR_RUST_CLIPPY", "false"))
    parser.add_argument("--pr-macos", default=os.environ.get("PR_MACOS", "false"))
    parser.add_argument("--pr-web", default=os.environ.get("PR_WEB", "false"))
    parser.add_argument("--pr-web-shards", default=os.environ.get("PR_WEB_SHARDS", '["build-desktop"]'))
    parser.add_argument("--pr-web-browser", default=os.environ.get("PR_WEB_BROWSER", "false"))
    parser.add_argument("--pr-web-browser-mode", default=os.environ.get("PR_WEB_BROWSER_MODE", "changed"))
    parser.add_argument("--reuse-disabled-reason", default=os.environ.get("REUSE_DISABLED_REASON", ""))
    parser.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT", ""))
    parser.add_argument("--step-summary", default=os.environ.get("GITHUB_STEP_SUMMARY", ""))
    parser.add_argument("--no-fetch", action="store_true")
    parser.add_argument("--format", choices=("summary", "json"), default="summary")
    args = parser.parse_args(argv)

    pr_rust_test = _parse_bool(args.pr_rust_test)
    pr_rust_clippy = _parse_bool(args.pr_rust_clippy)
    pr_macos = _parse_bool(args.pr_macos)
    pr_web = _parse_bool(args.pr_web)
    pr_web_browser = _parse_bool(args.pr_web_browser)
    rust_full = _parse_bool(args.rust_full)

    try:
        pr_rust_shards = json.loads(args.pr_rust_shards) if args.pr_rust_shards else ["smoke"]
        pr_web_shards = json.loads(args.pr_web_shards) if args.pr_web_shards else ["build-desktop"]
        if not isinstance(pr_rust_shards, list) or not isinstance(pr_web_shards, list):
            raise ValueError("shard matrices must be JSON arrays")
    except Exception as exc:
        print(f"::warning::ci-slice-reuse: invalid shard JSON ({exc}); failing open")
        pr_rust_shards = ["smoke"]
        pr_web_shards = ["build-desktop"]
        args.reuse_disabled_reason = args.reuse_disabled_reason or "invalid_shards"

    try:
        rust_parts = json.loads(args.rust_parts or "[]")
        if not isinstance(rust_parts, list):
            raise ValueError("rust_parts must be a JSON array")
    except ValueError as exc:
        print(f"::warning::ci-slice-reuse: invalid Fast Rust matrix ({exc})")
        rust_parts = []
        args.reuse_disabled_reason = args.reuse_disabled_reason or "invalid_parts"

    result = resolve_reuse(
        repo_root=pathlib.Path(args.repo_root).resolve(),
        repo=args.repo,
        pr_number=args.pr_number,
        base_branch=args.base_branch,
        head_ref=args.head_ref,
        head_sha=args.head_sha,
        pr_created_at=args.pr_created_at,
        pr_commits=args.pr_commits,
        current_run_id=args.current_run_id,
        lidge_on=(args.lidge_runners == "on"),
        mac_studio_on=(args.mac_studio_runners == "on"),
        pr_rust_test=pr_rust_test,
        pr_rust_shards=[str(s) for s in pr_rust_shards],
        rust_full=rust_full,
        rust=_parse_bool(args.rust),
        rust_more=_parse_bool(args.rust_more),
        windows_rust=_parse_bool(args.windows_rust),
        windows_rust_more=_parse_bool(args.windows_rust_more),
        wire=_parse_bool(args.wire),
        rust_target_scope=args.rust_target_scope,
        rust_ci_meta=_parse_bool(args.rust_ci_meta),
        rust_parts=rust_parts,
        pr_rust_clippy=pr_rust_clippy,
        pr_macos=pr_macos,
        pr_web=pr_web,
        pr_web_shards=[str(s) for s in pr_web_shards],
        pr_web_browser=pr_web_browser,
        pr_web_browser_mode=args.pr_web_browser_mode,
        reuse_disabled_reason=args.reuse_disabled_reason,
        allow_fetch=not args.no_fetch,
    )

    if result.get("warning"):
        print(f"::warning::ci-slice-reuse: {result['warning']}")

    plain, md = format_summary_lines(result)
    if args.format == "json":
        print(json.dumps(result, sort_keys=True))
    else:
        print(plain)

    if args.github_output:
        write_github_outputs(pathlib.Path(args.github_output), result)
    if args.step_summary and md:
        with pathlib.Path(args.step_summary).open("a", encoding="utf-8") as fh:
            fh.write(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
