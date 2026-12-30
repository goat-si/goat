# Engine Deduplication: Bounded Stdio Readers, `ProbeChildGuard`, and CLI Version Parsing

## Goal
Consolidate duplicated bounded stdout/JSONL readers, `ProbeChildGuard`, and 128-line verbatim `strip_ansi` + `parse_cli_version` copies across `goat2-engine-api`, `goat2-engine-codex`, `goat2-engine-claude`, and `goat2-engine-sdk`, while fixing two C3/C4 defects:
1. Permanent 16–80 MiB `Vec<u8>` buffer retention and silently dropped unterminated EOF lines in `crates/goat2-engine-sdk/src/jsonl.rs`.
2. Unconditional `libc::kill(-pgid, SIGKILL)` after child reap (PGID reuse hazard) in `crates/goat2-engine-claude/src/probe/child.rs`.

## Baseline & Audit Evidence
- Baseline commit: `52ab93e2ca` (`origin/goat2`, Train #2 including `#7780` `process::read_capped_line` and `#7782` `supports_adaptive_thinking` offline manifest capabilities).
- Observed now: `scripts/disk-preflight.sh` -> OK (86 GB free), `dev-machine-check` OK (kache 2.4.0).
- Code audit (`52ab93e2ca`):
  - `crates/goat2-engine-codex/src/transport.rs:130-197` and `crates/goat2-engine-claude/src/engine/io.rs:8-75`: verbatim 67-line duplicates of `MAX_RECORD_BYTES`, `READER_BUF_CAPACITY`, and `read_bounded_lines`.
  - `crates/goat2-engine-sdk/src/jsonl.rs:36-37,304-350`: 3rd copy of `MAX_RECORD_BYTES` and LF-delimited bounded reader; omitted `line.shrink_to(64 KiB)` (retaining up to 80 MiB heap capacity after large/oversized records) and returned immediately on EOF without delivering an unterminated trailing line or reporting an oversized EOF line.
  - `crates/goat2-engine-claude/src/probe/child.rs:8-30` and `crates/goat2-engine-sdk/src/pi/probe.rs:206-222`: duplicated bounded stdout-to-EOF drainers.
  - `crates/goat2-engine-claude/src/probe/child.rs:215-262`: `ProbeChildGuard` duplicated `goat2_engine_api::GroupGuard` with raw `libc::kill(-pgid, SIGKILL)` and fired unconditionally even after `guard.child.wait().await` reaped the leader (`crates/goat2-engine-claude/src/probe/control.rs:384`), creating a PGID reuse hazard.
  - `crates/goat2-engine-claude/src/probe/child.rs:266-311`: local `read_capped_line` duplicating `goat2_engine_api::process::read_capped_line` (merged in `#7780`).
  - `crates/goat2-engine-claude/src/probe/version.rs:5-136` and `crates/goat2-engine-sdk/src/pi/probe.rs:25-162`: verbatim 128-line copies of CSI-only `strip_ansi` + `parse_version` / `parse_cli_version`, duplicating `goat2_engine_api::terminal_text::strip_ansi`.

## Decisions
- **Engine-API placement**:
  - Added `MAX_RECORD_BYTES`, `READER_BUF_CAPACITY`, `read_bounded_lines`, `read_bounded_stdout_bytes`, and `read_bounded_stdout` in `crates/goat2-engine-api/src/output_cap.rs` (composing `crate::process::drain_to_eof` for excess stdout draining).
  - Added `MAX_VERSION_SCAN_BYTES` and `parse_cli_version` in `crates/goat2-engine-api/src/terminal_text.rs`, and unified `strip_ansi` and `TypedInput::mask` (`printable()`) onto one shared `skip_escape` scanner covering CSI, OSC, DCS/SOS/PM/APC, ECMA-48 nF charset designations (`ESC ( B` emitted by `tput sgr0`), and newline/ESC-safe termination.
  - Kept `crates/goat2-engine-api/src/lib.rs`, `private_fs.rs`, `home.rs`, `process.rs`, `spawn_guard.rs`, `windows_shim.rs`, `tool_redaction.rs`, `tool_media.rs`, `lib/*`, and `crates/goat2-host-core/src` completely untouched (0 lines).
- **Minimal parent-module unused-import cleanup**:
  - Removing duplicate `BufReader`/`fill_buf`/`read` code from `crates/goat2-engine-claude/src/engine/io.rs` and `crates/goat2-engine-claude/src/probe/child.rs` made parent-module `tokio::io` imports unused in `--lib`. Gated `AsyncBufReadExt`/`BufReader` in `engine.rs:62` and `AsyncReadExt` in `probe.rs:23` under `#[cfg(all(test, unix))]` (matching their Unix-only test callers `await_initialize_tests` and `probe::tests::rotation`, expected to pass Windows `cargo xwin clippy --all-targets -D warnings`). Verified 0 open PRs touch either file.
- **`ProbeChildGuard` PGID reuse fix**:
  - Backed `ProbeChildGuard` with `goat2_engine_api::GroupGuard`. `kill_or_disarm()` checks `self.child.id().is_some()`: if still unreaped, calls `self.group.kill_now()` + `self.tree.kill(&mut self.child)`; if already reaped (`id().is_none()`), calls `self.group.disarm()` + `self.tree.close()` so neither `cleanup()` nor `Drop` can ever signal a reused PGID.
- **`probe/child.rs::read_capped_line`**:
  - Composed `goat2_engine_api::process::read_capped_line` with cumulative `total_read` / `max_total` enforcement.
- **Preserved `#7782`**:
  - `crates/goat2-engine-claude/src/probe/version.rs` `manifest_models` (`supports_adaptive_thinking` offline inference) and tests left 100% intact.

## Cross-Model Pre-PR C4 Review (Codex `anthropic/claude-opus-5-6` high, `full-access`)
- **Round 1 (`dc92ed65ad`)**: `REQUEST_CHANGES` — 0 P0, 1 P1, 2 P2, 6 P3.
  - **P1 fixed**: Tightened `#[cfg(test)]` import gates in `engine.rs:62` and `probe.rs:23` to `#[cfg(all(test, unix))]` (expected to pass Windows Clippy; verify in Windows CI lane).
  - **P2 #3 fixed**: Hardened `terminal_text::strip_ansi` for ECMA-48 nF (`ESC ( B`), DCS/SOS/PM/APC, and newline-bounded unterminated escapes.
  - **P2 #2 addressed within scope**: Updated `ProbeChildGuard` doc comment accurately; recorded `control.rs:384` `waitid(WNOWAIT)` follow-up (outside write scope).
  - **P3 #5 & #8b fixed**: Stripped trailing `\r` before EOF delivery in `output_cap::read_bounded_lines_into`; disarmed `bystander_cleanup` when already reaped in `guard_tests`.
- **Round 2 (`7a19b11c80`)**: **`APPROVE`** — **0 P0, 0 P1**, 2 P2 (non-blocking), 3 P3.
  - **P2 #1 fixed post-approval**: Unified `strip_ansi` and `TypedInput::mask` (`printable()`) onto shared `skip_escape`, leaving bare `\x1b\n` and `\x1b\x1b` unconsumed (also fixing P3 #3), with unit tests for all 3 mask+strip cases and bare ESC cases.
  - **P3 #4 & #5 fixed post-approval**: Removed unreachable EOF length branch in `output_cap.rs` and updated devlog wording.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/engine-dedup-stdio-and-version` | current lane | engine-api, codex, claude, sdk dedup + C3/C4 fixes | R1 `dc92ed65ad` -> R2 APPROVE `7a19b11c80` -> final polish commit (base `52ab93e2ca`, 2026-12-29) |

## Verification Proofs
- **Red-first regression proofs (before fixes, observed now)**:
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-sdk unterminated_trailing_eof_record_is_delivered_before_close` -> FAILED RED (`expected trailing unterminated EOF record before close, got Closed("engine closed its output")`).
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-claude --lib probe_child_guard_does_not_signal_reused_pgid_after_child_reaped` -> FAILED RED (`reaped ProbeChildGuard signalled reused PGID ...: bystander exited with Ok(Ok(ExitStatus(unix_wait_status(9))))`).
- **Fresh green proofs on final head (observed now)**:
  - `cargo fmt --all -- --check` -> PASS.
  - `cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-engine-codex -p goat2-engine-claude -p goat2-engine-sdk -- -D warnings` -> PASS (0 warnings).
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-api --lib -- output_cap terminal_text` -> 24 passed, 0 failed.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-codex --lib transport` -> 3 passed, 0 failed.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-claude --lib -- guard_tests probe::version::tests read_capped_line_rejects_oversized_stdout_without_oom parity_2026_12_06_tests` -> 21 passed, 0 failed.
  - `RUST_TEST_THREADS=4 cargo test --locked -p goat2-engine-sdk --lib -- jsonl pi::probe::tests` -> all passed, 0 failed.
  - Full 4-crate run on `dc92ed65ad`: `goat2-engine-api` (312 unit + 24 integration), `goat2-engine-codex` (all unit + integration), `goat2-engine-claude` (317 unit + all integration with isolated `CLAUDE_CONFIG_DIR` due to host `~/.claude/settings.json` `_proxy`), `goat2-engine-sdk` (310/311 unit + all 24 integration binaries; sole unit failure `muse::probe::cli_path_tests::muse_pin_auth_protocol_and_post_init_failures_are_terminal` proven pre-existing on unmodified `origin/goat2` `52ab93e2ca` with `BASELINE_EXIT=101`).
  - `pnpm check:ratchets` -> PASS (`rust-file-lines-over-1000: 113 / 118`).
  - `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 violations).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (0 findings).
  - Replacement check (`rg`), line count check (all modified files `<= 974L`), `crates/goat2-host-core/src` diff (0 lines), `.dSYM` count (`0`): PASS.
- `NOT RUN:`
  - Windows `cargo xwin clippy --target x86_64-pc-windows-msvc` / `#[cfg(windows)]` tests (macOS host without `cargo-xwin`; verify via Windows CI lane).
  - 50-run busy-loop load proof for `guard_tests` (`AGENTS.md` forbids busy-loop load proofs on the owner's MacBook Pro; still owed on an idle lane machine).

## Refresh onto `4ce5e85045` (2026-12-31)
- Normal merge commit `d8030b3fc3` (no conflicts). No file deleted on `goat2` came back: the only file added against the base is this devlog.
- The discipline check now limits test growth, so the new tests were compacted into tables. Tests that repeated the shared
  `engine-api` reader and version parser from the Claude and SDK crates were deleted, and repeated setup in the touched test files moved into helpers.
- The `guard_tests` no longer sleep: an echo reply proves a bystander is alive, and EOF on the shared pipe proves the group is gone.
- `READER_BUF_CAPACITY` is private: nothing outside `output_cap.rs` used it.
- Fault injection: each of these made its test fail: no buffer shrink after a kept or a dropped line, no stdout drain, a lost last line,
  a signal after the leader was reaped, a process group left alive.
- Measured against the base: test files 7795 (equal), test lines 2717231 to 2717224, comment lines 372227 to 372214.
- Four tests fail on this machine and fail the same way on unmodified `4ce5e85045`:
  `startup_disk_cache_avoids_repeated_readlinks_and_preserves_symlink_security` (engine-api),
  `linked_worktrees_share_project_plugins_only_with_valid_backlinks` and
  `plugins_are_scoped_and_declared_paths_cannot_escape_install` (engine-claude),
  `muse_pin_auth_protocol_and_post_init_failures_are_terminal` (engine-sdk).

## Open Gaps (Out of Scope Follow-ups)
- **P2 follow-up**: Update `crates/goat2-engine-claude/src/probe/control.rs:384` (outside this PR's write scope) to observe leader exit with `waitid(WNOWAIT)` before signalling the group and reaping, matching `goat2-engine-acp/src/registry/install.rs:386-392`. Note: once `control.rs:384` reaps the leader before `cleanup()`, Unix descendants that redirected stdout now survive until `control.rs` adopts `waitid(WNOWAIT)` (trading off against the PGID reuse hazard).
- **P3 follow-ups**: Consolidate remaining out-of-scope duplicates in `crates/goat2-engine-acp/src/probe_support.rs:139` (version parser) and `crates/goat2-host-service/src/service/runtime_install_parse.rs:216` (`strip_ansi`).
