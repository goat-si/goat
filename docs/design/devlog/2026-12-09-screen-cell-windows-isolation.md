# Screen cell Windows isolation (child side)

## Goal
The Windows `goat2-screen-cell` child enforces its own fail-closed isolation floor in
`isolation::apply()`, matching the Linux and macOS contract in
[screen-cell-isolation.md](../../gaps/screen-cell-isolation.md), on top of the AppContainer, Job
Object, handle list and creation-time mitigations its parent sets.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `b3a2e624ee` (2026-12-09).
- Inferred from reading code: the parent (`crates/goat2-host-screen/src/screen/win_sandbox.rs`,
  `create_job_object` and `spawn_sandboxed`) already set every job limit the task listed (one active
  process, 512 MiB per process, 60 s CPU, die on unhandled exception, UI limits 0xFF, no breakaway),
  a three-handle `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, a zero-capability AppContainer and
  creation-time mitigations. The child only checked the env allowlist, the token, job membership
  and two mitigations, and never emptied its environment. The gap doc still said "unsupported".
- Research (Microsoft Learn): `SetProcessMitigationPolicy` does not document
  `ProcessChildProcessPolicy`; `AssignProcessToJobObject` refuses a nested job when UI limits are
  involved; `QueryInformationJobObject` with a null job handle reads the caller's job.

## Decisions
- Verify the inherited job (`QueryInformationJobObject(NULL)`) and never nest a job: the parent's job
  has UI limits, so a nested job would fail.
- Verify the child-process mitigation only; check-or-enable dynamic code (no opt-out), permanent
  strict handle checks and extension point disabling; leave win32k disabling to the parent's opt-out.
- Close inheritable handles except stdio and the console and current-directory handles from the
  process parameters (the loader may open the current directory handle inheritable); clear the
  inherit flag on the rest and require none left.
- Rules live in a pure `windows_policy` module, unit-tested on every platform. The Windows code is in
  `crates/goat2-screen-cell/src/isolation/` to keep files under the 1000-line ratchet.

## Branch & commits
- Branch `goat2_part6_screen_cell_windows_isolation`: `65c1e03e05` (implementation, tests, gap doc),
  `41b5ae6ad8` (file split, no code change), `ad37298d79` (this entry), `268a5fa67e` (review fixes).

## Review
- Grok 4.7 read-only review of `65c1e03e05`: no P0/P1. Fixed forward in `268a5fa67e`: require
  `KILL_ON_JOB_CLOSE` (P2), prove the spawn refusal comes from the job (P2), refuse an
  active-process limit of 0 (P3), scope the gap doc intro's Unix-only wording (P3).

## Verification
- Observed: `cargo fmt --check` exit 0; `cargo clippy -p goat2-screen-cell --all-targets --locked -- -D warnings`
  exit 0; `cargo test --locked -p goat2-screen-cell` 169 passed, 0 failed (Linux x86_64).
- Observed: Windows clippy for `x86_64-pc-windows-msvc` with `-D warnings` exit 0 over the
  isolation module, its unit tests and `tests/isolation.rs`. It ran in a scratch crate against a
  private sysroot built from the official `rust-std-1.95.0-x86_64-pc-windows-msvc` component (the
  shared toolchain was not changed), with a type-only stand-in for rquickjs; the test's rquickjs
  calls were compiled and run against the real crate on Linux.
- Observed: `pnpm check:ratchets` exit 0 (rust-file-lines-over-1000 at 230 / 230).
- Observed: `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: native Windows run of `tests/isolation.rs` and of goat2-host-screen's
`windows_first_run_probe_passes_with_the_built_helper` (no Windows build here; neither crate is in
CI's `WINDOWS_TEST_CRATES`). NOT RUN: CI's `cargo xwin clippy --workspace` (no cargo-xwin here; the
workspace's other crates were not cross-linted).

## Open
- Add `goat2-screen-cell` (and goat2-host-screen once its Windows tests are green) to CI's Windows
  unit test list, or run them natively, to prove the child's floor inside the real AppContainer.

