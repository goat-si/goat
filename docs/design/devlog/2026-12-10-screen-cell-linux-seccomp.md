# Screen cell Linux seccomp: every thread, no executable memory

## Goal

The screen cell's Linux syscall filter holds for the whole child process and leaves no way to
create executable memory after `isolation::apply()`, matching the Windows child's dynamic code
prohibition. Part 6 CU-ENGINE cross-OS audit lane.

## Baseline & Audit Evidence

Baseline `origin/goat2` `ad347e3bba3` (2026-12-10).

- Inferred from code: Linux and Windows computer use are wired. `serves_for_os` accepts
  `linux` and `windows` since `d64c998e3e1` (`crates/goat2-host-cua/src/cua/status.rs:43`),
  `crates/goat2-host/src/server.rs:487` installs `CuaAppEngine` as `app_engine` whenever
  `serves()` holds, and #4860 (`156b4864ad1`) landed the Linux/Windows human input monitor and
  `app.hover`. The CU-ENGINE row in `docs/structure/90_gaps.md` still said Linux and Windows
  keep `app_engine` `None`; it is corrected.
- Inferred from code: the Linux filter was installed with `prctl(PR_SET_SECCOMP)`, which filters
  only the calling thread (`crates/goat2-screen-cell/src/isolation.rs` at the baseline). The child
  is single-threaded on Unix today (`protocol::run` uses the poll-based stdin/stdout paths), so
  the contract held only by convention.
- Inferred from code: `SYS_mmap` and `SYS_mprotect` were allowed with any protection.
- Observed now: the two new probes in `crates/goat2-screen-cell/tests/isolation.rs` failed on the
  baseline filter: a thread spawned before `apply()` got its real parent pid from `getppid`, and
  an RWX anonymous mapping succeeded.

## Decisions

- Install the filter with `seccomp(SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC)`: all
  threads or none, and any non-zero result fails `apply()` closed.
- Deny `mmap` and `mprotect` when `args[2]` has `PROT_EXEC` (BPF `JSET`). QuickJS has no
  JIT and `open` is already denied, so nothing legitimate maps code after `apply()`.
  `pkey_mprotect` and `remap_file_pages` stay outside the allowlist; `mremap` keeps the
  existing protection.
- Out of scope: macOS (Seatbelt, no executable memory rule here) and Windows (unchanged; already
  prohibits dynamic code).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_cu_screen_cell_seccomp` | Part 6 CU-ENGINE lane | Linux seccomp TSYNC + no PROT_EXEC, docs | see PR (2026-12-10) |

## Verification Proofs

Recorded in the pull request for the exact head.

NOT RUN: aarch64 Linux build and run (target not installed on the lane machine); the filter code
is shared and uses only syscall numbers defined on both architectures.

## Open Gaps

- macOS has no executable memory restriction in the cell; the Seatbelt profile cannot express it.
- `goat2-screen-cell` and `goat2-host-screen` Windows tests are still outside CI's Windows unit
  test list (`docs/gaps/screen-cell-isolation.md`).
