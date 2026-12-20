# Devlog: Browser Presence Lease + Unpainted-Tab Guard & Cancellable `git push` + Reversible 60 s Archive Teardown Grace

- **Date:** 2026-12-21
- **Branch:** `feat/ade-browser-presence-lease-and-cancellable-git-push`
- **Base SHA:** `64ab4253c5dbc42fca9cfd2486c6388e0a4d552d`
- **Work Class:** C3 (Shared Screen-Control Presence/Readiness Contract + Cooperative Process-Group Git Cancellation & Reversible Archive Teardown Grace)

## Summary

Implemented two disjoint P1 Rust backend upgrades with zero UI changes, zero new Cargo dependencies, and zero changes to `crates/goat2-host/`:

1. **Browser Presence Lease & Unpainted-Tab Guard (`crates/goat2-host-screen`)**
   - Added a bounded, deterministic-clock **`BrowserPresenceLeaseRegistry`** (`direct_cdp/presence_lease.rs`) tracking exclusive interactive presence per `(thread_id, tab_id)` with clamped TTLs (`1 s..=120 s`, default `30 s`), bounded capacity (`4096` live entries with automatic expired-entry pruning and idempotent same-holder renewal at capacity), explicit renew/release, and conflict refusal (`user_in_control` for live `HumanLocal`/`HumanRemote` leases; `presence_lease_conflict` for conflicting non-human leases).
   - Wired `BrowserPresenceLeaseRegistry` into `DirectCdpTabPort` (`direct_cdp/port.rs`), gating `close` and all effecting agent ops (`op == "close" || (outcome::is_effecting(op) && op != "keep")`) before dispatch, releasing tab leases on close, and clearing all leases on `DirectCdpTabPort::shutdown()`.
   - Added the **Unpainted-Tab Guard** (`direct_cdp/paint_guard.rs`) with typed diagnostics (`UnpaintedTabError` / `UnpaintedReason`: `TabDiscarded`, `TabHidden`, `ZeroViewport`, `NotPainted`; wire refusal reason `unpainted_tab` via open enum `ScreenTabRefusalReason`).
   - Tracked live paint, visibility, discard, and viewport state on `TabEntry` across CDP lifecycle events (`events.rs`: `firstPaint` / `firstContentfulPaint` / `firstMeaningfulPaint`, cross-document navigation & `frameStartedLoading`), external tab summaries (`browser_external.rs`), live `TransportEvent::TabUpdated { discarded, minimized, .. }` (`events_transport.rs`), and crash recovery re-attach (`stability_recovery.rs`).
   - Enforced fail-closed `unpainted_tab` checks ahead of action witness reads for interactive input (`ops.rs`), ahead of screenshot freeze/capture + zero-viewport checks (`ops_screenshot.rs`), ahead of live-frame capture + zero-viewport checks without silent `DEFAULT_VIEWPORT` fallback (`ops_live.rs`), and ahead of `human_input` (exempting `Mouse::Up`, `Key::Up`, `Reload`, and `History` so held keys never stick and users can reload/navigate out of discarded/unpainted tabs). Avoids stalling on isolated-world probes when a modal JS dialog pauses the renderer (`t.dialog.is_some()`).

2. **Cancellable `git push` + Reversible 60 s Archive Teardown Grace (`crates/goat2-host-kit`, `crates/goat2-host-service`, `crates/goat2-host-worktree`, `crates/goat2-host-forge`, `crates/goat2-host-core`)**
   - Added a zero-dependency cooperative **`CancellationToken`** (`goat2-host-kit/src/cancel.rs`) with lock-free `is_cancelled()`, cancel-safe `cancelled()`, dead-weak pruning, and lock-free-traversal parent-to-child propagation.
   - Added `GitFailureReason::Cancelled`, `GitOptions::cancel`, and `Git::push_cancellable` (`goat2-host-worktree/src/worktree/git.rs` + `git/cancel_push.rs`; extracted line-splitting/redaction stream helpers into `git/stream.rs` to keep `git.rs` at 813 lines). On cancel before or during execution (guarded by `exited.is_none()` so `EXIT_DRAIN` never falsely cancels a completed push), kills the entire Unix process group via `GroupGuard::kill()` (`SIGKILL` to `-pgid`), calls `child.start_kill()`, reaps the child synchronously (`child.wait()`), disarms `GroupGuard`, and returns `GitFailureReason::Cancelled` without leaking zombies.
   - Threaded `CancellationToken` through `goat2-host-forge` (`GitTextOptions::cancel`, `GitActionError::Cancelled`, `git_actions/push.rs` preserving `Cancelled` before pinned-URL error masking and cancelling pre-push `refresh_branch` fetches, and `ForgeHost::publish_repository_cancellable` skipping SSH→HTTPS fallback when cancelled while keeping `intent.stage == RemoteAdded`).
   - Added a deterministic-clock, demand-armed **`ArchiveTeardownScheduler`** (`goat2-host-kit/src/archive_teardown.rs`, re-exported from `goat2-host-service`) with default `60 s` grace (`DEFAULT_ARCHIVE_TEARDOWN_GRACE`), deduplicated scheduling (even at `max_pending = 4096`), ABA-safe monotonic generations, reverse-state cancellation on unarchive/reopen (removing pending timers or signalling in-flight teardown tokens), and bounded per-step timeout execution (`DEFAULT_ARCHIVE_TEARDOWN_STEP_TIMEOUT = 10 s`).
   - Wired `ArchiveTeardownScheduler` into `goat2-host-core` (`FilesState` in `host_files.rs` with 0 new fields/locks on `Inner`, `HostOptions::archive_teardown_grace` defaulting to `60 s`, demand-armed `WeakHost` loop in `Host::start` + shutdown cancel in `Host::shutdown`, scheduling on archive from both `archive_thread` and `peer_exec`, automatic unarchive cancellation in `Host::publish_inner` for every unarchive path, and atomic re-verification of `card.archived_at.is_some()` + `!cancel.is_cancelled()` before bounded terminal close and `devices.release_thread_if`). Also applied a 1-line merge-union test fix in `crates/goat2-host-core/src/core/genui_validation_tests.rs` (`additional_workspace_roots: None` on `EngineConfig`) so `goat2-host-core` test and clippy targets compile cleanly.

## Wiring Table

| Layer | Item 1: Browser Presence Lease & Unpainted-Tab Guard | Item 2: Cancellable `git push` & 60 s Archive Teardown Grace |
|---|---|---|
| **1. Core Primitives** | `crates/goat2-host-screen/src/direct_cdp/presence_lease.rs`, `crates/goat2-host-screen/src/direct_cdp/paint_guard.rs` | `crates/goat2-host-kit/src/cancel.rs`, `crates/goat2-host-kit/src/archive_teardown.rs`, `crates/goat2-host-service/src/lib.rs` |
| **2. Backend State & Runner** | `crates/goat2-host-screen/src/direct_cdp/{tab,browser,browser_external,events,events_transport,stability_recovery}.rs` | `crates/goat2-host-worktree/src/worktree/git.rs`, `git/cancel_push.rs`, `git/stream.rs`, `crates/goat2-host-forge/src/forge/{git_actions.rs,git_actions/stacked.rs,git_actions/push.rs,host/config.rs,host/publish.rs}` |
| **3. Port / Host Wiring** | `crates/goat2-host-screen/src/direct_cdp/{port,ops,ops_screenshot,ops_live,mod}.rs` | `crates/goat2-host-core/src/core/{host_options,host_files,host_open,host_lifecycle,host_publish,commands/thread_change}.rs` |
| **4. Deterministic Tests** | `presence_lease.rs`, `paint_guard.rs`, `presence_paint_tests.rs` | `cancel.rs`, `archive_teardown.rs`, `git/cancel_push_tests.rs`, `git_actions/push_cancel_tests.rs`, `core/commands/archive_teardown_tests.rs`, `terminal/host_tests.rs` |

## A-Gate Review Refinements Applied

An independent `antigravity/gemini-4-neon` (high reasoning, `full-access`) A-Gate review returned `REVISE` with 5 concrete P1 findings, all resolved before implementation:
1. **P1-1 (`host-core-src-lines` 28 L headroom):** Replaced the 32-line immediate teardown helpers in `thread_change.rs` with compact scheduler delegation (`host-core-src-lines` finished at `91488 / 91495`), kept `run_loop` in `goat2-host-kit`, and placed `cancel` on `GitTextOptions` (`Default`) so `goat2-host-core` stacked-action call sites stayed `+0L`.
2. **P1-2 (Presence lease gate completeness):** Gated `op == "close" || (outcome::is_effecting(op) && op != "keep")` in `direct_cdp/port.rs` and cleared leases in `DirectCdpTabPort::shutdown()`.
3. **P1-3 (Unpainted-tab edge cases):** Wired live `TransportEvent::TabUpdated { discarded, minimized }` updates in `events_transport.rs` and crash-recovery reset in `stability_recovery.rs`; skipped isolated-world probes when `t.dialog.is_some()`; exempted `Mouse::Up`, `Key::Up`, `Reload`, and `History` in `ops_live::human_input`; checked raw `Page.getLayoutMetrics` for `<= 0` before any fallback defaults and checked `verify_tab_painted` before `ops_screenshot` freezes scripts.
4. **P1-4 (Cancellable `git push` races & error mapping):** Checked `GitFailureReason::Cancelled` before pinned-URL error masking in `push.rs`; threaded `cancel` into pre-push `refresh_branch`; guarded the `git.rs` cancel arm with `if exited.is_none()` and checked cancel in the `ETXTBSY` retry loop; skipped SSH→HTTPS fallback on cancel in `publish.rs`.
5. **P1-5 (Archive teardown completeness & shutdown safety):** Routed both `thread_change.rs` and `peer_exec.rs` through the shared scheduler; cancelled pending teardowns for every unarchive path in `Host::publish_inner`; used `WeakHost` + `shutdown()` before draining `self.inner.tasks`; used atomic `devices.release_thread_if` with `!cancel.is_cancelled() && card.archived_at.is_some()`.

## C-Gate Review Fixes Applied

An independent `antigravity/gemini-4-neon` (high reasoning, `full-access`) C-Gate audit (`thr_2adae68b1d44bc66661b4444ddb6b69f`) found 0 P0 and 2 P1 bugs (plus P2 refinements), all fixed with regression tests:
1. **P1-1 — Transient `ZeroViewport` and probe-recorded `TabHidden` latch (`paint_guard.rs`):** Separated authoritative `window_minimized: bool` from DOM-probed `hidden: Option<bool>`, cleared stale viewport/DOM-hidden on `mark_unpainted()`, re-queried `Page.getLayoutMetrics` on `ZeroViewport` and re-probed `PAINT_READINESS_FN` on non-minimized `TabHidden` so recovered tabs pass cleanly, and added a `doc_generation` / `nav_phase` / `discarded` / `window_minimized` TOCTOU guard across `.await` (P2-1). Verified with viewport & visibility recovery assertions in `presence_paint_tests.rs`.
2. **P1-2 — `ArchiveTeardownScheduler::cancel` skipping in-flight token when `pending` also exists (`archive_teardown.rs`):** Updated `cancel()` to remove any pending entry AND unconditionally cancel any in-flight `CancellationToken` under the same lock, plus drained remaining `in_flight` entries on early `run_loop` shutdown (P2-4). Verified with `cancel_signals_in_flight_even_when_target_was_also_rearchived_into_pending`.
3. **P2-2 — Immediate post-`refresh_branch` cancel exit (`push.rs`):** Short-circuited `push::execute` with `GitActionError::Cancelled` right after `refresh_branch` when cancelled so no extra git spawns or `.git/config` writes run.

## Verification

- `cargo fmt --check` — pass
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-service -p goat2-host-screen -p goat2-host-worktree -p goat2-host-forge -p goat2-host-core --all-targets -- -D warnings` — pass (0 warnings)
- `cargo test --locked -p goat2-host-screen --lib -- direct_cdp::presence_lease:: direct_cdp::paint_guard:: direct_cdp::presence_paint_tests:: direct_cdp::e1_abstraction_tests:: direct_cdp::stability_transport_tests::` — 27 passed, 0 failed
- `cargo test --locked -p goat2-host-kit --lib -- cancel:: archive_teardown::` — 7 passed, 0 failed
- `cargo test --locked -p goat2-host-worktree --lib -- worktree::git::cancel_push_tests:: worktree::git::tests::` — 5 passed, 0 failed (proves hung child + grandchild terminated promptly with 0 zombies)
- `cargo test --locked -p goat2-host-forge --lib -- forge::git_actions::push::cancel_tests:: forge::git_actions::push::pinned_url_tests::` — 6 passed, 0 failed
- `cargo test --locked -p goat2-host-core --lib -- core::commands::thread_change::archive_teardown_tests:: terminal::host_tests::archiving_a_thread_via_host_closes_its_terminals_and_leaves_others_running terminal::host_tests::wedged_terminal_daemon_never_blocks_archive_or_delete_or_following_commands` — 3 passed, 0 failed
- `pnpm check:ratchets` — pass (`host-core-src-lines: 91488 / 91495`, `host-core-inner-fields: 50 / 50`, `rust-file-lines-over-1000: 133 / 134`, `rust-production-unwrap-expect: 1901 / 1943`, `goat2-host-src-lines: 14326 / 14339` untouched)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — pass (0 findings)
