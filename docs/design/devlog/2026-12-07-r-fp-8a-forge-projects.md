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
