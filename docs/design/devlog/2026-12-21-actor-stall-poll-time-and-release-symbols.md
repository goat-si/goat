# Actor stall poll time and macOS release symbols (lanes L2a, L2b)

- **Date:** 2026-12-21
- **Base:** `origin/goat2` (`2da68aee7d`)
- **Branch:** `perf/stall-poll-time-and-release-symbols`
- **Mode:** scoped `$cxc-loop` (PABCD), one cycle, merge not authorized

## Goal

Two blind spots kept live CPU and memory profiles from naming a root cause.

1. Actor stalls in `<dataDir>/logs/stalls.ndjson` measured the wall time of a whole actor message,
   awaits included. A message that waited on the 30 s write admission
   (`crates/goat2-host-core/src/core/actor/bot_write.rs`) or an engine start counted as a 5-14 s
   stall, and live data held 40,964 such records that hid the real blocking ones.
2. The release profile strips every shipped binary (`Cargo.toml` `[profile.release] strip = "symbols"`)
   and no workflow kept symbols, so no `sample` or `spindump` address of `goat2-host` could be symbolized.

Done means an actor stall is recorded only when the message held a runtime thread for at least
100 ms inside `poll`, and every macOS release run keeps a `.dSYM` that matches the shipped
`goat2-host` while that binary stays stripped.

## Baseline & Audit Evidence

- Inferred from reading code at `2da68aee7d`. `crates/goat2-host-core/src/core/actor/spawn.rs:204`
  took `Instant::now()` when a message arrived and `:320-327` recorded `started.elapsed()`. Between
  them sit `writes.enter(..).await`, `recover_mailbox().await`, the handler, `apply_deferred_bot_switch().await`,
  `settle_fenced().await` and `writes.leave(..).await`.
- Readers of the in-memory stall total are `crates/goat2-host-ws/src/ws/connection.rs:845` (the silence
  check subtracts `stalled_ms_since`) and `crates/goat2-host-diagnostics/src/host_diagnostics.rs:626`.
  Host pressure reads only event-loop stalls (`longest_event_loop_stall_ms_since`), so it is unchanged.
- No other code reads the `ms` of `kind: "actor"` records (`grep -rn '"actor"' crates`).
- rustc 1.95 `compiler/rustc_codegen_ssa/src/back/link.rs:990` runs `dsymutil` for
  `split-debuginfo=packed` on Darwin, and `:1021` strips afterwards. A packed build with
  `strip = "symbols"` therefore gives a stripped binary and a full `.dSYM` with the same UUID.
- The macOS release leg builds `goat2-host` inside `scripts/build-dev-app.sh` (`cargo build --release`, line 857)
  into `target/release/goat2-host` and copies it to `<app>/Contents/Resources/bin/goat2-host` (line 1098).
  `scripts/dev-machine-check.sh` rejects dev debug settings and debug rustflags only, so
  `CARGO_PROFILE_RELEASE_*` variables on that step pass it.

## Decisions

- `PollMeter` (`crates/goat2-host-kit/src/stall_poll.rs`, re-exported from `stall.rs`) wraps the whole actor task once
  (`PollMeter::run`) and the loop opens one `PollWindow` per message. Wrapping only the handler future
  would miss the synchronous work the loop does around it (`sync_runtime`, `answer_queued_start`) and
  the polls of `writes.enter`. A per-message async block was not possible because the loop body uses
  `continue` and `break`. A window opened inside a poll counts that poll from the window's start only.
- `StallRecorder::record_polled` keeps the record shape `{at, kind, ms, thread, msg, loadAvg}` and adds
  `pollMs`, `wallMs` and `maxPollMs`. `ms` is the poll time, so the in-memory stall total behind the
  WebSocket silence check no longer counts awaits that blocked nothing.
- The meter's clock is a `fn() -> Instant` (`std::time::Instant::now` in the host). Tests pass the paused
  runtime clock plus a thread-local offset that a future advances to model synchronous work inside its poll.
- Release symbols come from `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only` and
  `CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed` on the macOS build step only. Setting them in
  `[profile.release]` would also change the Linux and Windows legs, which archive no symbols, and
  `release-mobile`, which inherits the release profile.
- The archive is `goat2-host-<commit>.dSYM.zip` (made with `ditto`, always present on macOS), uploaded as the
  workflow artifact `goat2-host-<commit>-macos-arm64-dSYM` for 90 days. It is not a release asset. The step
  fails the run when the `.dSYM` is missing, its UUID differs from `target/release/goat2-host` or from the
  copy in the app, or the shipped copy still has a debug map or DWARF.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `perf/stall-poll-time-and-release-symbols` | lanes L2a + L2b | `stall.rs`, `spawn.rs`, `Cargo.toml` comment, `goat2-release.yml` | see the commit on the branch (2026-12-21) |

2026-12-21, PR #6991 fix: `Fast TypeScript checks` failed the `rust-file-lines-over-1000` ratchet (135 / 134) because
`stall.rs` reached 1,022 lines. The meter moved to `stall_poll.rs` (141 lines), leaving `stall.rs` at 891, with the
tests still inside it. Moving the tests out instead would have made the discipline check read every existing
test line as new and flag 20 `test-fixed-sleep` lines in old ticker tests, so that move was reverted.

## Verification Proofs

On the branch head, Linux x86_64:

- `cargo test --locked -p goat2-host-kit --lib stall::` before the implementation failed to compile with
  7 errors (`PollMeter`, `PollTimes` and `record_polled` not found). After it, 15 passed, 0 failed.
- `cargo test --locked -p goat2-host-kit` gave 400 + 3 passed, 0 failed.
- `cargo fmt --all -- --check` passed.
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-core --all-targets -- -D warnings` exited 0 with 0 warnings.
- `cargo test --locked -p goat2-host-core --lib core::actor` (the actor loop now runs inside the meter) gave 77 passed, 0 failed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings.
- `node --test` on `scripts/goat2-release.test.ts` and four `scripts/release/*.test.ts` files that read the workflow
  gave 35 passed and 2 failed. The same 2 fail with the base `goat2-release.yml`, because this VM's Node 22 has no
  `ml-dsa-65` key type and its rustup has no default toolchain for a test that runs cargo in a scratch folder.
- The workflow YAML parses (`python3 -c 'import yaml; yaml.safe_load(...)'`) and the new step's script passes `bash -n`.

NOT RUN: a macOS release build. The `.dSYM`, the UUID match and the stripped size of `goat2-host` are checked by
the new workflow step on the next `goat2-release.yml` run (a dry run is enough). The origin asked to skip the
`mac-studio` proof build.
NOT RUN: `scripts/disk-preflight.sh` passed its disk check (198 GB free) but its machine check refused this VM
(kache not installed, no OpenSSL headers). That is owner setup, and the crate-scoped checks above ran without it.

## Open Gaps

1. Confirm on the first macOS release run that the step summary shows the same `goat2-host` size as the
   previous release and that `atos` resolves an address from the archive.
2. Older `stalls.ndjson` files still hold wall-time actor records without `pollMs`. Tools that read them should
   treat a record without `pollMs` as the old measure.

## 2026-12-22: nightly 20261222.1 lost the goat2-host symbols

Reported by the origin lane from the macOS runner log of release run 50949157428: `Archive goat2-host debug symbols`
failed with "the release build wrote no goat2-host debug symbols (target/release/goat2-host.dSYM is missing)" although
cargo built with debug info. The 2026-12-21 audit missed this cleanup in `scripts/build-dev-app.sh`, which ran
`find target/release -maxdepth 2 -name '*.dSYM' -type d -prune -exec rm -rf` right after the cargo build.

- Inferred from source: cargo 0.96 copies a binary's `.dSYM` up to `target/release/goat2-host.dSYM` as a relative
  symlink to `deps/goat2_host-<hash>.dSYM` (cargo-util `paths.rs:624-637`, `compilation_files.rs:452-498`, with or
  without `strip`). The cleanup's `-type d` deleted the real folder in `deps/` and left the link dangling, so
  excluding only the link path would not have kept the symbols either. rustc 1.95 runs `dsymutil` before it strips
  (`link.rs:985-1003`, then `:1018-1035`), so the package-level `strip="symbols"` in `build-dev-app.sh` does not stop it.
- Fix on `fix/release-keep-host-dsym-for-archive`: the cleanup is now `remove_release_dsyms` in `build-dev-app.sh`.
  With `GOAT2_KEEP_HOST_DSYM=1`, which only the release workflow's macOS build step sets, it keeps
  `target/release/goat2-host.dSYM` and the folder it resolves to. It removes every other `.dSYM`, links included. The
  app check that refuses any `.dSYM` in the bundle is unchanged. The archive step zips the resolved folder as
  `goat2-host.dSYM` and then deletes the link and the folder.
- Proof: `bash scripts/test-release-dsym-cleanup.sh`, added to the Repo Hygiene job in `.github/workflows/ci.yml`,
  passes 18 checks. It fails on the base `build-dev-app.sh` and on a variant that keeps only the link path. The archive
  step ran on Linux with stand-ins for `dwarfdump`, `nm`, `otool`, `ditto` and `stat`, on a cargo-shaped fixture. It
  exited 0, the zip held `goat2-host.dSYM/Contents/Resources/DWARF/goat2_host-1a2b`, and the link and folder were gone.
- NOT RUN: a macOS release build. The next `goat2-release.yml` run (a dry run is enough) is the proof on the real runner.
