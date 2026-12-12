# lane=full Rust: three pre-existing Linux test failures

## Goal
`cargo test` of `goat2-engine-codex`, `goat2-engine-api` and `goat2-screen-cell` passes on hosted
`ubuntu-26.04` and on loaded machines, so the `lane=full` Rust shards that #5497 extends to every
workspace crate stay green. No test is skipped, ignored or weakened.

## Baseline & Audit Evidence
Baseline `origin/goat2` 74315384888c (2026-12-12). Failures reported by the #5497 slice runs
48956943798 and 48956945933 (runner image `ubuntu-26.04` 20261129.15.1), read from their job logs.

- `goat2-engine-codex` `tests/engine.rs`: `decline_and_session_allowance`,
  `session_allowance_ends_on_a_mode_round_trip`,
  `a_late_session_answer_across_a_mode_round_trip_records_nothing` fail on Linux and macOS.
  Observed: the recorded Codex 0.167.0 request in `tests/fixtures/codex-0.167.0/approval.json`
  lists `availableDecisions` `["accept", {"acceptWithExecpolicyAmendment": ...}, "cancel"]`.
  Since #5199 (44c82674a9) `approvals::command_decision_for`
  (`crates/goat2-engine-codex/src/approvals.rs:288` at 74315384888c) refuses a decision the request
  does not offer, and `command_options` leaves it off the card. The three tests answer that recorded
  request with `AcceptForSession`, so their premise went stale with #5199; the refusal matches the
  protocol's offered decisions and is not a product bug.
- `goat2-engine-api` `tests/spawn_guard_tokio.rs:143`: `left: Some(0)`, expected a signal.
  Observed: uutils `head` (0.10.0 and 0.13.0, what `ubuntu-26.04` ships as `head`) raises its
  stdout pipe from 64 KiB to 256 KiB, so `head -c 200000` finishes and exits 0 while the parent still
  holds the read end (tokio drops it at the first poll, after the ready file). GNU `head` blocks at
  64 KiB and dies of SIGPIPE when the reader goes. Reproduced the exact CI assertion with the
  original test binary and uutils `head` first on `PATH`.
- `goat2-screen-cell` `isolation_filters_threads_started_before_apply`: the probe child dies with no
  output. Observed with `strace -f` (probe pinned to one busy CPU): the early thread's glibc start-up
  ran after `apply()`; the filter refuses `rseq`, glibc 2.39 aborts the thread ("rseq registration
  failed", its `writev` and `tgkill` are refused too) and the process dies of SIGSEGV. Pinned:
  40/40 failures. Production is single-threaded at `apply()` on unix (the thread-based channels in
  `src/protocol/transport.rs` are `cfg(any(not(unix), test))`), so only the test raced.

## Decisions
- Codex: the three tests start from `session_approval_prefix()`, the recorded request with
  `acceptForSession` also offered; their assertions are unchanged. `command_approval_round_trip`
  now also pins #5199 on the real recording: no `AcceptForSession` option on the card, and such an
  answer is refused with the request left open for `Accept`.
- spawn_guard: the writer is the shell itself (a `printf` builtin loop without end), so no external
  program's pipe resizing or SIGPIPE handling decides the result; the assertion is tightened from
  `code() == None` to `signal() == Some(SIGPIPE)`.
- screen-cell: the early thread proves it started (bounded 10 s wait) before `apply()`; the filter,
  TSYNC and the `EPERM` assertion are unchanged.
- Not in scope: the same hosted slice fails `goat2-parity` (`tests/goat2_runner.rs:27`,
  `tests/provider_matrix.rs:123`) because `cargo test -p goat2-parity` runs without
  `cargo build -p goat2-host --bins` first; that is #5497's shard wiring.
- `goat2-engine-claude` needs no change: it passes here and in the hosted slice; its two ignored
  tests need a real, signed-in `claude` CLI by design.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c8308a17` | CI-0 follow-up lane | the three fixes above | see the PR head (2026-12-12) |

## Verification Proofs
Observed on a Linux x86_64 lane machine (Ubuntu 24.04, glibc 2.39, GNU coreutils 9.4).
- RED on 74315384888c: `cargo test -p goat2-engine-codex --test engine` -> 146 passed, 3 failed (the
  three above); `cargo test -p goat2-screen-cell` under load -> `isolation_filters_threads_started_before_apply`
  FAILED; original `spawn_guard_tokio` binary with uutils 0.10.0 `head` on `PATH` -> FAILED at :143
  `Some(0)` vs `None` (passes with GNU `head`).
- GREEN on the fix: `cargo test -p goat2-engine-codex --test engine` -> 149 passed;
  `cargo test -p goat2-engine-api --test spawn_guard_tokio` -> 3 passed (also with uutils `head` on
  `PATH`); `cargo test -p goat2-screen-cell` -> all suites ok.
- Pinned probe (`taskset` one CPU shared with a busy loop): original 40/40 SIGSEGV, fixed 0/40.
- Load (busy loop on all 16 cores, `RUST_TEST_THREADS=4`): isolation binary 0/50 failures,
  `spawn_guard_tokio` 0/50 (GNU `head`) and 0/50 (uutils `head`), the four touched codex tests 0/10.
- `cargo test -p goat2-engine-claude` -> every suite ok (`skill_discovery` 11 passed).
- The new writer still discriminates: with the read end held it keeps running (blocked), and after
  the reader closes it dies of SIGPIPE, under `dash` and `bash`.

NOT RUN: macOS run of the three suites (hosted macOS jobs run them in `lane=full`).

## Open Gaps
- #5497: build `goat2-host --bins` before `goat2-parity` in its shard, or the parity tests fail by
  design.
