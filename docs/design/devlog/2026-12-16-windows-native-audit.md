# Native Windows release audit, 2026-12-16

Audited `de5ec10b87c869a47bafe06c7725a2497289ba5c` on NTFS with Rust 1.95.
Line references below refer to the base unless marked as new. The plan was to
reproduce Windows-only failures before editing, verify recovery and ordinary use,
and preserve Unix behavior, credentials, persisted formats and the release freeze.

## Release findings

- **P1, Auto Hub.** Under `crates/goat2-host-bot/src/bot/auto_hub/`,
  `transfer/store.rs:26-59` grew an unrelated empty file to 20,480 bytes when
  linked as the spool. `archive/publication.rs:78-98` read a three-name receipt
  and `archive/channels.rs:118-136` exported linked channel state. All three
  Windows regressions failed before the fix. The same three and the valid
  channel receipt test passed after it. Coverage includes journal, WAL and SHM.
  The new `crates/goat2-host-kit/src/durable_fs/windows_links.rs:49-96`
  checks opened files, rejects reparse points, pins existing SQLite files
  through open and deletes a matching publication sibling by handle. Recovery
  rechecks the volume, 128-bit ID and link count. An attribute-only handle
  failed the rename test at line 98. A read handle passed. This guards existing
  names through open, not sidecars created later by SQLite.
- **Scheduler.** `crates/goat2-host-scheduler/src/gate_script.rs:222,244-248,461`
  treated a missing command as an intentional skip. A trailing cmd exit preserves
  error 9009 for simple invocations. Review of `a7b5b9a2c402a7302210b59c34909d212893695c`
  found that applying this to all scripts let a failed input redirection proceed.
  The added regression reproduced that result. Keep compound commands, quoting
  and redirection unchanged. All seven native gate tests then passed, including
  deliberate exit 1, timeout, missing input and successful fallback.
  The exit-code preflight ranked `cmd-command-not-found-exit-9009` first at
  `b12beba70cd0cfca0aae5de7409f48b8644ab4f7`.
- **Windows test parity.** `crates/goat2-control/tests/failover.rs:187,325`
  used a colon in a fixture directory (OS error 123). Escaping the directory
  component fixed restart without changing lineage. Real automatic clusters use
  UUIDs (`crates/goat2-host-mesh/src/control_plane/handle/auto.rs:66,121`).
  Three external Pen tests timed out at `crates/goat2-host/src/pen_supervisor/tests.rs:160`.
  They expected the host to stop an external node even though
  `crates/goat2-host/src/pen_supervisor/external.rs:68-75` explicitly leaves that
  to the Windows owner. Check the report, zero replacements and manual stop.
  The Chromium fixture at `crates/goat2-host-kit/src/chromium.rs:308-330` expected
  a root without a drive. Using a full path passed all five native Chromium tests.

## Onboarding and storage

- Windows PowerShell 5.1 passed the installer argument test and all five trust
  tests. A scratch binary install from the installed Nightly with explicit SHA-256
  and a Korean prefix passed `-SelfCheckShim` (`scripts/install-goat2-server.ps1:49-72`).
  The probe returned before user PATH mutation at line 458. Desktop channel tests
  passed (10). Nightly started a scratch host and created Desktop storage despite
  requesting cache warmup. The probe was stopped and its host exited.
- Native Rust probes verified USERPROFILE over HOME and the GOAT2_HOME alias
  (`crates/goat2-engine-api/src/home.rs:16-30,55-59`). Fleet reported 10.8% CPU,
  no load average, available/total RAM and disk
  (`crates/goat2-fleet/src/probe.rs:523,562,577`). Codex CMD, Claude and Git
  version probes exited 0. Antigravity, Pi and pwsh were absent from PATH.
  Bundled hc ran cmd in an isolated PTY, returned the expected marker and stopped.
- `crates/goat2-host-kit/src/durable_fs.rs:143` preserved the old target under
  a deny-delete lock and replaced it after release. Board, worktree and thread
  store tests ran on NTFS, including pinned WAL readers and restart.

## Verification

The nine-crate `cargo test --locked --no-fail-fast` run covered Board, control,
host bot, kit, scheduler, terminal, worktree, worktree runtime and thread store.
It passed 1,441 tests and exposed the Chromium fixture above as its only failure.
Two existing thread-store timing benchmarks were ignored. The separate native
Chromium rerun passed 5/5. `cargo test --locked -p goat2-host --lib` passed
62/62 after consolidating the external-node cases. `pnpm check:ratchets` passed
with 14,314 host facade lines against the 14,339 limit.
The workspace-wide rustfmt invocation hit Windows error 206. Per-package
`cargo fmt --check` covered all 67 packages. Layer checks found zero violations.

NOT RUN: persistent service registration, user PATH changes, interactive sign-in,
full Desktop UI verification, or a packaged release build of this commit.
