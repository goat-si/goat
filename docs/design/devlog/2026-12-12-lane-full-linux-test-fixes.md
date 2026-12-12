# lane=full Rust: four pre-existing test failures

## Goal
`cargo test` of `goat2-engine-codex`, `goat2-engine-api`, `goat2-screen-cell` and `goat2-host-kit`
passes on hosted `ubuntu-26.04`, the self-hosted Linux runners, macOS and loaded machines, so the
`lane=full` Rust shards that #5497 extends to every workspace crate stay green. No test is skipped,
ignored or weakened.

## Baseline & Audit Evidence
Baseline `origin/goat2` 74315384888c (2026-12-12). Failures from the #5497 slice runs 48956943798
and 48956945933 (runner image `ubuntu-26.04` 20261129.15.1) and the `ci:full` runs 48953278160
(macOS) and 48959029460 (self-hosted Linux), read from their job logs.

- `goat2-engine-codex` `tests/engine.rs`: `decline_and_session_allowance`,
  `session_allowance_ends_on_a_mode_round_trip`,
  `a_late_session_answer_across_a_mode_round_trip_records_nothing` fail in the Linux slice logs
  (reported by the coordinator on macOS as well; the cause is not OS-specific).
  Observed: the recorded Codex 0.167.0 request in `tests/fixtures/codex-0.167.0/approval.json`
  lists `availableDecisions` `["accept", {"acceptWithExecpolicyAmendment": ...}, "cancel"]`.
  Since #5199 (44c82674a9) `approvals::command_decision_for`
  (`crates/goat2-engine-codex/src/approvals.rs:288` at 74315384888c) refuses a decision the request
  does not offer, and `command_options` leaves it off the card. The three tests answer that recorded
  request with `AcceptForSession`, so their premise went stale with #5199; the refusal matches the
  protocol's offered decisions and is not a product bug. Reported by the reviewer: GOAT v1
  `CodexAdapterV2.ts` forwards `acceptForSession` without reading `availableDecisions` (v1 is looser).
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
- `goat2-host-kit` `net::tests::the_port_binds_again_while_the_closed_connection_lingers`
  (`src/net.rs:212` at 74315384888c): "port N is already used by another server on this machine
  (Address already in use (os error 98))" on macOS (48953278160) and self-hosted Linux
  (48959029460, `RUST_TEST_THREADS=8`). Every bind in `bind_exclusive` sets `SO_REUSEADDR`
  (`src/net.rs:41`), so a lingering connection alone does not refuse the rebind: a live socket still
  held the port. Observed: a probe that held a child of the test process between fork and exec
  (`pre_exec` sleep, which forces std's fork path) while the test body ran got exactly that error,
  and the same rebind succeeded once the child had exec'd. Not identified: which socket held the port
  in CI. Inferred candidates, all inside the library test process: other tests start children while
  this one runs (Linux: only `keep_awake`'s `sh`, through `posix_spawn` under the spawn lock, whose
  copies the kernel closes in exec just after the parent resumes; macOS adds `staging`'s `chmod`,
  and sockets tokio makes outside the lock, the client and the accepted one, get close-on-exec in a
  second call there), or a sibling test's bind after the drop (reviewer). #5042 (d49d58038f) made
  the listener and guard sockets under the spawn lock. Not reproduced naturally here (0/40 under
  16-core load, 0/60 pinned to two busy CPUs). Production binds once per host process
  (`crates/goat2-host/src/server.rs:539`); a restarted host is a new process.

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
- host-kit: the test stays a library test, and its unchanged body runs in a fresh process of the test
  binary (`--exact net::tests::the_port_binds_again_probe_child`, host env scrubbed, spawned under the
  spawn lock) that starts no child and runs no other test, so every candidate above is gone and it
  sees what a restarted host process sees. A separate integration-test binary (the PR's first
  version) was dropped: the macOS job runs only `cargo test --lib` for `goat2-host-kit`
  (`.github/workflows/ci.yml:356-427`), so it would have lost the test there (Opus C-gate P1). The
  landmine audit row (`docs/design/windows-landmine-audit.md`) keeps the test name and now points
  to the current `bind_exclusive` lines.
- CI coverage of the changed tests: the `lane=full` Linux shards run every target of every crate;
  the macOS job runs `--lib` for its crate list (`goat2-host-kit` and `goat2-screen-cell` among
  them) and the Windows job runs `--lib` for the engine crates (`goat2-engine-api`,
  `goat2-engine-codex` among them). So the host-kit test runs on Linux and macOS; the changed codex,
  spawn_guard and screen-cell tests are integration tests, run on Linux only, as before this change.
- Not in scope: the same hosted slice fails `goat2-parity` (`tests/goat2_runner.rs:27`,
  `tests/provider_matrix.rs:123`) because `cargo test -p goat2-parity` runs without
  `cargo build -p goat2-host --bins` first; that is #5497's shard wiring.
- `goat2-engine-claude` needs no change: it passes here and in the hosted slice; its two ignored
  tests need a real, signed-in `claude` CLI by design.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c8308a17` | CI-0 follow-up lane | the four fixes above | see the PR head (2026-12-12) |

## Verification Proofs
Observed on a Linux x86_64 lane machine (Ubuntu 24.04, glibc 2.39, GNU coreutils 9.4).
- RED on 74315384888c: `cargo test -p goat2-engine-codex --test engine` -> 146 passed, 3 failed (the
  three above); `cargo test -p goat2-screen-cell` under load -> `isolation_filters_threads_started_before_apply`
  FAILED; original `spawn_guard_tokio` binary with uutils 0.10.0 `head` on `PATH` -> FAILED at :143
  `Some(0)` vs `None` (passes with GNU `head`); host-kit fork-before-exec probe -> the CI error.
- GREEN on the fix: `cargo test -p goat2-engine-codex --test engine` -> 149 passed;
  `cargo test -p goat2-engine-api --test spawn_guard_tokio` -> 3 passed (also with uutils `head` on
  `PATH`); `cargo test -p goat2-screen-cell` -> all suites ok; `cargo test -p goat2-host-kit` -> 243
  library tests ok (the port test and its probe child included).
- Pinned probe (`taskset` one CPU shared with a busy loop): original 40/40 SIGSEGV, fixed 0/40.
- Load (busy loop on all 16 cores): isolation binary 0/50 failures, `spawn_guard_tokio` 0/50 (GNU
  `head`) and 0/50 (uutils `head`), the four touched codex tests 0/50 (`RUST_TEST_THREADS=4`);
  the host-kit library suite 0/100 (`RUST_TEST_THREADS=8`).
- host-kit against the failure class: a temporary library test kept children of the test process
  between fork and exec (`pre_exec` sleep) beside the port test. With 16 such threads (10 ms holds),
  a temporary copy of the old in-process body had 4/20 rebinds refused, and the new port test failed
  0/20 runs; with 4 threads (100 ms holds) under 16-core load and `RUST_TEST_THREADS=8`, it failed
  0/20. Both temporary tests were removed again.
  `strace -f` of the probe child: one `execve` (itself), no `fork`/`vfork`, no non-thread `clone`.
- `cargo test -p goat2-engine-claude` -> every suite ok (`skill_discovery` 11 passed).
- The new writer still discriminates: with the read end held it keeps running (blocked), and after
  the reader closes it dies of SIGPIPE, under `dash` and `bash`.
- Independent review (codex `xai/grok-4.7`, xhigh), round 1 on the first three fixes: PASS, one P3
  (this entry said the codex tests fail on macOS from Linux-only logs; fixed above). Round 2 on the
  host-kit move: PASS, one P2 (the guarded `posix_spawn` children do not keep the listener after
  `spawn()` returns, so the probe proves the error class, not the CI holder; reworded above) and one
  P3 (stale line references in the audit row; fixed).
- Independent C-gate review (Opus 5.5 through `aside exec`, high) on the PR head 7f508dc4: FAIL on
  one P1, the integration-test binary leaving macOS CI; fixed as above. P2: this entry overstated the
  macOS and Windows coverage (fixed: see the CI coverage decision) and the Codex approval card lacks
  session and execpolicy-amendment choices (a product gap, see Open Gaps). P3: the refusal assertion
  now checks the refusal text; the codex load proof now has 50 runs; spawn details are in the host-kit
  audit item above; a Lane trailer is not a convention of this repository's commits.

NOT RUN: macOS and Windows runs of these suites here (CI runs them as listed under Decisions).

## Open Gaps
- #5497: build `goat2-host --bins` before `goat2-parity` in its shard, or the parity tests fail by
  design.
- Codex approval choices (reported by the Opus C-gate review, inferred from `approvals::command_options`):
  for a Codex 0.167.0 command approval the card offers Allow and Cancel only. Codex offers no
  `acceptForSession` there, and the offered `acceptWithExecpolicyAmendment` ("do not ask again for
  this command") is dropped, so a person cannot reach either. Product follow-up, outside this PR.
