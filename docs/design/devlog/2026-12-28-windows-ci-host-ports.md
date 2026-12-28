# Windows CI runs the unit tests of goat2-host-ports

## Goal

The MCP key store is private on Windows by its ACL. The tests of that ACL and of files another program holds run in CI, so a
change that breaks them turns the full suite red.

## Baseline & Audit Evidence

Base `404f735b8169`, 2026-12-28.

- Observed: the job "Windows unit tests" (`windows-tests` in `.github/workflows/ci.yml`) tested the four engine crates only.
  `mcp::keys::windows_tests` in `goat2-host-ports` is `#[cfg(windows)]`, so it ran in no CI job, `lane=full` included. This is
  Open Gap 1 of [2026-12-22-windows-mcp-keys-wal-acl-recovery](./2026-12-22-windows-mcp-keys-wal-acl-recovery.md).
- Observed: no script or test read `WINDOWS_TEST_CRATES`, so nothing noticed the missing crate.
- Observed: `windows-tests` runs only on `workflow_dispatch` (lanes full, rust and windows). A pull request does not start it.
- Observed in the hosted full run 52300888436 (`14b7f8f9d9a6`): "Windows unit tests" took 8 of its 60 minutes and "Windows Pen
  tests", which also builds host crates, 25 of 60. `owner_acl::tests::a_held_file_and_a_wrong_object_are_told_apart` passes there, so
  its corrected setup (Open Gap 1 of the entry above) works on the elevated runner.

## Decisions

1. The crate joins `WINDOWS_TEST_CRATES` with its whole lib suite, without a filter (lane brief). The suite passes on Windows, so no
   test needed a change.
2. `scripts/ci-windows-tests.test.ts` runs in Repo Hygiene. It runs the job's own script with a stand-in cargo and checks the crate,
   the exact command, the lanes, that a failing test fails the job, and that Cross-platform fails without it.
3. The stand-in is a shell function and PATH is empty. The first version put a fake cargo on PATH. Node gives bash a socket as
   stdin, bash then reads `~/.bashrc`, and a line there put the real cargo first and started a build.
4. The limit stays 60 minutes. The hosted time with the new crate is unknown until the first dispatched run.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/p0-02-ci-windows-host-ports` | JUN | `ci.yml`, contract test, devlog | see the pull request |

## Verification Proofs

| Check | Result |
|---|---|
| `node --test scripts/ci-windows-tests.test.ts` before the `ci.yml` entry | 1 failed: "WINDOWS_TEST_CRATES must list goat2-host-ports" |
| The same after it | 5 passed |
| Fourteen edits of `ci.yml` that drop, filter, skip or silence the job | the contract test fails for each |
| Windows 11, standard user, base commit: `cargo test --locked --no-fail-fast --lib -p goat2-host-ports` | 756 passed, three runs, one from Git Bash with TEMP as an 8.3 short path |
| Windows 11, the job's exact five-crate command | `goat2-host-ports` 756 passed, the engine crates 1432 passed and 1 failed |
| Linux: `cargo test --locked -p goat2-host-ports` | 790 passed |

The one engine failure is `probe::antigravity::tests::resolution_prefers_custom_then_runtime_then_agy`. It finds the Antigravity CLI
installed on that machine, also when its crate runs alone, and passes on the hosted runner (run 52300888436).

NOT RUN: the job on the GitHub runner, so no elevated run. NOT RUN: a Windows build of a changed Rust file, because no Rust file
changed.

## Open Gaps

1. The elevated run. `a_log_left_by_an_elevated_host_is_taken_over` skips its body in a standard process, and the GitHub runner is the
   only elevated Windows machine available. Dispatch `lane=windows` on the branch before the merge. Watch also
   `the_hosts_own_folder_is_reused_and_its_side_files_secured`: the older entry expected it to fail there. #7257 accepts a side file
   that Administrators own and makes it exact, so it should pass now (inferred from the code).
2. Other crates with `#[cfg(windows)]` ACL, lock or credential tests that no Windows job runs. Each needs a native run first, as
   here: `goat2-host-kit` (data folder, owner-only log, staging), `goat2-host-secrets`, `goat2-host-service` (SSH pins, home lock),
   `goat2-thread-store`, `goat2-host-projects`, `goat2-host-screen` (sandbox), `goat2-sandbox`, `goat2-host-core` (key status)
   and `goat2-host-mesh` outside the filters of the Pen job. The comment above `windows-tests` lists more, with known failures.
3. `mcp::keys::tests::a_shared_folder_gets_a_rollback_journal` looks at `<dir>/mcp-keys.sqlite`, but the store is `<dir>/mcp-keys/mcp-keys.sqlite`.
   SQLite makes an empty file there, so the test passes whatever journal the store uses. It is wrong on every system.
