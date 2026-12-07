# R-FP-8a: Forge+Projects cross-OS pitfalls (batch 8a)

Branch `goat2_r_fp_8a_forge_projects`, base `53d7ff0c72`. Owned: `crates/goat2-host-forge/`, `crates/goat2-host-projects/`.

## Plan (P)

1. **child-env-missing-systemroot.** `forge/host.rs` runs `gh` for PR actions after `env_clear()` with
   `GH_ENV_ALLOWLIST` (13 Unix keys only): on Windows gh (Go: winsock, crypto, DNS) runs without `SystemRoot`,
   `windir`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`, `TEMP`/`TMP`, `PATHEXT`, `ProgramData`, `HOMEDRIVE`/`HOMEPATH`,
   `COMSPEC`. Fix: one shared `forge::child_env::WINDOWS_BASE_ENV` list, used by the gh allowlist; a test checks
   every env_clear allowlist in forge (gh actions, gh credentials, az credentials, forge helper) carries the
   Windows base keys (case-insensitive). Red first: gh env builder test without the keys.
2. **canonicalize-verbatim-path.** Windows `fs::canonicalize` returns `\\?\C:\...`; reuse
   `goat2_engine_api::verbatim::plain_path` where a canonical path leaves the host's own comparisons:
   - `projects/paths.rs` `normalize_workspace_root` (stored project root, shown and handed to git/terminals);
   - `projects/clone.rs` `ProjectCloneResult.cwd` (published destination);
   - `projects/repository_identity.rs` card checkout `main_root`;
   - `forge/git_actions/text_context.rs` `GIT_ALTERNATE_OBJECT_DIRECTORIES` (`physical.join(objects)`).
   Comparison-only canonical uses (locks, caches, policy checks, `same_root`) stay canonical on both sides.
   Red first: `#[cfg(windows)]` tests run on a Windows host on base, then green.
3. **python-isolated-mode-ignores-utf8-env.** `forge/azure_credentials.rs` runs `python.exe -IBm azure.cli` on
   Windows; `-I` implies `-E`, so `PYTHONUTF8`/`PYTHONIOENCODING` are ignored and stdio uses the ANSI code page.
   Fix: `-X utf8 -IBm azure.cli` (one const), cross-OS test on the const plus the Windows find_az test.
4. **macos-nonatomic-cloexec-spawn-race.** `projects/clone.rs` Unix `spawn_git_on_path` makes the stderr pipe
   with `std::io::pipe()` (macOS: pipe + separate FD_CLOEXEC) and calls posix_spawn / the fork fallback (which
   itself does pipe + fcntl off Linux) outside `goat2_engine_api::spawn_guard` (4 allowlisted ratchet sites). A
   host thread spawning in that window inherits the pipe's write end, so our stderr reader waits for that
   unrelated child; and the git child inherits every descriptor another thread has not yet marked CLOEXEC.
   Fix: pipe under `create_locked`, each spawn attempt under `spawn_locked`, macOS posix_spawn adds
   `POSIX_SPAWN_CLOEXEC_DEFAULT` (only fds 0/1/2 set by file actions survive exec), drop the clone.rs entry from
   `scripts/lib/spawn-guard-allowlist.ts`. Red first: a test holding the spawn lock proves spawn_git waits for it;
   a macOS test proves a non-CLOEXEC descriptor does not reach git.

## Verification floor

`cargo test -p goat2-host-forge -p goat2-host-projects`, `cargo clippy -p goat2-host-forge -p goat2-host-projects --tests -- -D warnings`,
`pnpm check:ratchets`, Windows tests on a Windows host, macOS tests on a Mac host, Terra xhigh APPROVE.

## Audit (A) — Terra xhigh P/A round 1: REQUEST_CHANGES, folded in

- P1 `same_folder` (paths.rs) rejected a stored verbatim root against a new plain one before asking the file
  system: it now compares plain forms first, so legacy `\\?\C:\...` rows still block duplicates (also when gone).
- P1 the Windows clone publish stored the canonical verbatim path (`service.rs` create-with-publish): stored and
  returned plain after `stage_op`'s canonical checks.
- P2 gh/az credential allowlists gained `windir` and `SystemDrive`.
- P2 `vcs_broadcaster` canonical cwd: left canonical. It is a map key shared with eight raw-canonicalize lookups,
  git gets a plain cwd from `goat2-host-worktree` `Git::run`, and the upstream fetch converts at
  `git_actions/isolated_fetch.rs`.

## Build (B) — local commit `080c2b6b68`

## Check (C) — evidence

- Linux (cc-05): red before the fix for `spawn_git_waits_for_the_spawn_lock`,
  `every_cleared_forge_child_keeps_the_windows_base_environment`,
  `the_windows_interpreter_runs_az_isolated_in_utf8_mode`; after: `cargo test -p goat2-host-forge -p goat2-host-projects`
  forge 380 passed, projects 126 passed / 1 ignored; clippy `--tests -D warnings` clean; `pnpm check:ratchets` pass.
- macOS 26.6.2 (Mac Studio, review worktree at `080c2b6b68`): forge 378 passed, projects 127 passed / 1 ignored,
  clippy clean; with the `POSIX_SPAWN_CLOEXEC_DEFAULT` line reverted `git_inherits_only_stdio_descriptors_on_macos`
  fails (`"inherited"` vs `"closed"`), green with it.

- Windows 11 Pro 10.0.26200 (DESKTOP-7ITA50E, rustc 1.95.0, review worktree): with the tests alone,
  `windows_verbatim_tests` (2) and `checkout_placement_for_worktrees` failed (`\\?\` roots); with the fix they pass.
  The first full projects run then surfaced Windows-only test fallout: three `tests.rs` expectations built from raw
  `canonicalize`, and `clone_race_tests`, whose hook key and final string compare assumed the verbatim form
  (`PathBuf::push` rewrites `/` only under a verbatim root). The tests were fixed to compare plain forms and paths. Final:
  `cargo test -p goat2-host-projects` 97 passed, 0 failed, 2 ignored. Forge: `child_env`, the az UTF-8 test and the
  text_context commit-context tests passed. The full forge run stalls at
  `cli_credentials::tests::a_gh_that_overruns_its_deadline_is_killed_and_reported_on_windows` (>60 s), and that test stalls
  the same way on clean base `53d7ff0c72`. Windows clippy stops at pre-existing `goat2-host-store` warnings (clean base too).
- Terra xhigh C review of `080c2b6b68`: APPROVE (no P0/P1). P2s fixed forward: spawn-lock test waits for its spawner
  before the window and claims only that spawn_git takes the lock; the macOS test owns its leaked fds.

## Done (D)

Rebased onto `origin/goat2` `07877c98a5` (owner directive 2026-12-07); local gate re-run on the rebased head.
NOT RUN: full workspace CI lanes; forge `cargo test` to completion on Windows (pre-existing stall above).

`pnpm check:ratchets` on the rebased head: every ratchet passes except `rust-file-lines-over-1000` 251 / 250, which fails identically on clean base `07877c98a5` (no file in this branch crosses 1000 lines).
