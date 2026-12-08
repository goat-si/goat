# R4: remove the remaining host fork+exec spawn paths

## Goal
No host spawn on macOS takes std's fork+exec path where `posix_spawn` can do the job. Such a fork can be
SIGKILLed in `_notify_fork_child` when another host thread is inside a libSystem once-initializer, and that risk
grows with parallel sessions (backlog P1 "pre_exec forces fork+exec on macOS at host spawn sites",
`docs/backlog/P1.md`). Every remaining `pre_exec` site is either removed or kept on an exact allowlist with its
reason, and a ratchet stops new ones.

## Baseline & Audit Evidence
Baseline `origin/goat2` 5e589ef96 (2026-12-08).

- Observed now (`rg -n 'pre_exec' crates`): production hooks remain only at
  `crates/goat2-host/src/shell_environment.rs:365`, `crates/goat2-engine-acp/src/sign_in.rs:1695`,
  `crates/goat2-engine-claude/src/auth.rs:579` and `crates/goat2-host-cua/src/cua/driver.rs:1957` @ 5e589ef96. All
  four were already on `PRE_EXEC_ALLOWLIST` (`scripts/lib/ratchet-source.ts`). The other sites the backlog listed
  had already lost their hooks: `goat2-host-core` `sandbox.rs` (policy and status descriptors moved by `/bin/sh`)
  and `goat2-host-projects` `clone.rs` (direct `posix_spawn` with `posix_spawn_file_actions_addfchdir_np`, so
  the held folder handle is kept and nothing reopens by path). The remaining `pre_exec` matches are in tests,
  which may keep them.
- Observed now (Rust 1.95.0 `library/std/src/sys/process/unix/unix.rs`, `fn posix_spawn`, and
  `sys/process/env.rs`): besides `pre_exec`, std uses fork when `uid`, `gid`, `groups` or `chroot` is set,
  for `setsid` anywhere except Linux glibc, for a relative program with `current_dir` on Apple, and when the
  child's PATH changed (`env_clear()`, or setting or removing `PATH`) while the program name has no `/`. The
  engine crates already guard that last case (`crates/goat2-engine-*/tests/no_fork.rs`); the host crates did not.
- Inferred from code, two host paths that forked on every call:
  - `crates/goat2-host-device/src/device/actions.rs` `run_direct_command`: bare `xcrun`, `adb` and `emulator`
    with `device_host_env_overrides_os()`, which sets PATH whenever an Android SDK is found
    (`crates/goat2-host-device/src/device/android_env.rs:165`). On a Mac with the SDK installed, every
    simulator or emulator action forked.
  - `crates/goat2-host-forge/src/forge/host.rs` `GhCliPrDriver::capture_gh`: `env_clear()` and the production
    default program `gh` (`host.rs:899`), so every `gh pr` call forked.
- Checked and left alone: the other production `env_clear()` sites resolve to an absolute path first
  (`find_gh`, `find_az`, ACP `resolve_launch`, phone `curl_program`, the device `node_path`), or call
  `exec()`, which replaces the process and never forks (the terminal relay, `goat2-sandbox-exec`).

## Decisions
- Remove the fork at the two host paths by resolving the bare name the way `execvp` would in the child, then
  handing std an absolute path. New shared `goat2_engine_api::path_env::resolve_program` (same rules as
  `goat2-engine-acp` `process::resolve_program`, which the device and forge crates cannot depend on). Windows
  is unchanged: std there searches the child's PATH itself and never forks. Errors are the raw ENOENT/EACCES
  std returned before, so the messages users see read the same. The four engine copies stay as they are;
  folding them into this one is a separate refactor.
- Keep `shell_environment.rs` on the allowlist. It runs once in `main` before the runtime starts. A stalled
  account lookup makes `hydrate` return before any probe (`hydrate_with`), so at fork time the only other thread
  is `main`, blocked on a channel. The packaged desktop app sets `GOAT2_SHELL_ENV=desktop`
  (`apps/desktop/src/main.ts:418`), so it never runs there. `process_group(0)` would let an interactive shell
  stop on SIGTTIN, and `POSIX_SPAWN_SETSID` has no `libc` 0.2.191 binding on Apple.
- Keep the two sign-in PTY hooks on the allowlist: `TIOCSCTTY` has no `posix_spawn` equivalent, and they run
  only while a person signs in, where a killed child shows up as a failed sign-in they can retry.
- Leave the Computer Use hook alone (off macOS only; that crate has an open PR, #4413).
- Ratchet: `PRE_EXEC_ALLOWLIST` becomes exact. A listed file with fewer hooks than its cap, or one that is gone,
  is a `production-pre-exec` finding (`staleAllowlistFindings`), so a removed hook cannot leave room for a new
  one. `.uid(..)`, `.gid(..)`, `.groups(..)`, `.chroot(..)` and `.setsid(..)` with an argument count under the
  same ratchet, with no allowlist (0 in production today). The PATH case cannot be caught by a text ratchet. It
  is held by fork-counting tests at each site instead.
- Independent review (Codex `gpt-6.1-terra`, xhigh, read-only, on 2de6a051a): no P0/P1. Fixed forward: the
  fork-only option check no longer matches inside string literals and now catches `CommandExt::uid(&mut c, 0)`.
  It agrees that keeping the login-shell and sign-in PTY hooks is justified.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r4_preexec_eliminate` | lane R4-PREEXEC-ELIMINATE | resolver, device and forge fixes, exact ratchet, devlog | see the final report (2026-12-08) |

## Verification Proofs
On the branch tip, Linux (lane VM):

- `cargo test -p goat2-engine-api --lib path_env`: 5 passed (including `resolve_tests`).
- `cargo test -p goat2-host-device --lib no_fork`: 1 passed. With the old `Command::new(program)` put back it
  fails: "the device tool spawn forked".
- `cargo test -p goat2-host-forge --lib a_bare_gh_name`: 1 passed. With the resolve step removed it fails:
  "the gh spawn forked".
- `node --test scripts/lib/ratchets.test.ts` (Node 26.12.1): 15 passed, 0 failed. `pnpm check:ratchets`: exit 0.
- `cargo fmt --all --check`: exit 0.

NOT RUN: macOS. The fork-counting tests are Unix-wide (the fallback rule is the same on Linux), but the
`_notify_fork_child` abort itself was not reproduced, and `xcrun` on a real Mac was not driven.
NOT RUN: Windows build (the changed code is a no-op there; push CI has no Windows job).

## Open Gaps
- P2: `resolve_program` takes the first executable PATH hit without trying exec, so a script whose interpreter
  is missing fails where `execvp` would go on to later entries, and there is no ENOEXEC `/bin/sh` fallback. This
  is the same known gap as the engine copies (`goat2-engine-acp` `process.rs`).
- P2: the forge no-fork test drives a missing `gh`, because the driver reads the host's PATH and a test cannot
  change that safely. It proves the resolve step runs before any spawn (it failed on the old code), but there is
  no positive launch of a bare `gh` in a test.
- P2: conditional fork paths the review found, outside this lane's two sites: `crates/goat2-host-cli/src/cli/slot.rs`
  (a relative program with a `/` plus `current_dir`, Apple only), `crates/goat2-host-screen/src/screen/browser_helper.rs`
  (only when the node override or PATH holds relative entries) and `crates/goat2-host-forge/src/forge/cli_credentials.rs`
  (only when a configured `gh_program` is bare or relative). Next step: route each through
  `goat2_engine_api::path_env::resolve_program` with a fork-counting test.
- P3: allowlist exactness is a per-file hook count, not the identity of each hook.
- P3: four copies of `resolve_program` in the engine crates could delegate to `goat2_engine_api::path_env`.
- P2: a bare name plus a PATH change has no static guard. Each fixed site has its own fork-counting test, and a
  new site needs one too.

