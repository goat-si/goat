# Perf-R7: host idle timers and battery diet

Lane: `goat2_perf-r7-host-idle-timers`. Base: `origin/goat2` @ `ed6cc456f9`.
Builds on Perf-R5 ([adaptive scan loop](./2026-12-11-perf-r5-mcp-lazy-scan-loop.md)). `crates/goat2-host-core` is
unchanged.

## Problem

Perf-R5 added `AdaptiveScanLoop` (`crates/goat2-host-kit/src/scan_loop.rs`) but wired it into three loops only.
Several other host background loops still woke on a fixed `tokio::time::interval` while nobody watched, nothing was
linked and nothing changed: the live-frames hub, the mesh session loops, the degraded VCS watchers, the Pen
supervisor and the remote card-hold reconcile.

## Audit and change

Each loop now arms a timer only while it has timed work, or backs off through `AdaptiveScanLoop` while its polls find
nothing. Every wake source that existed before still wakes the loop at once.

| Loop | Before | After | Wakes at once on |
|---|---|---|---|
| live-frames hub `run_loop` (`goat2-host-cua/.../hub/tasks.rs`) | 1 s retry tick + 5 s reconcile tick, always | retry tick only while `needs_retry`; reconcile tick only while a viewer watches | subscribe / unsubscribe (`wake`), a failed capture (`retry_wake`, new), helper frames |
| mesh idle reaper (`goat2-host-mesh/src/pen_links/tasks.rs`) | `min(idle_evict_after, 30 s)`, always | tick only while `reaper_has_work`: a card link, a status task, a pooled mux stream or a working machine | `work_wake` (now also on `attach_link` and a mux pool insert), subscriber and observer changes |
| mesh unlinked probe loop | 15 s, always (skipped its sweep with no observer) | 15 s only while an observer exists (or `client_gated` is off) | probe wake, subscriber change, observer change (new), state change while unarmed (a host hold) |
| mesh relay sampler | 2 min, always | 2 min only while an observer exists | observer, subscriber or state change; an observer that arrives after a skipped sample gets one at once |
| mesh status monitor | 15 s per wanted member, connected or not | 15 s only while the member is connected | `state_tx` (a connect already fetches the status itself, so the next refresh is 15 s after it) |
| forge status / branch debouncer, degraded watcher (`vcs_broadcaster_loops.rs`) | `git status` every `degraded_resync_interval` (5 s) | 5 s while polls find changes; 30 s (`DEGRADED_RESYNC_IDLE_FACTOR` 6) after 3 quiet polls | watcher events, host Git mutations (`notify_mutation`), a poll that finds a change |
| Pen supervisor probes (`goat2-host/src/pen_supervisor.rs`): attached external Pen, both standby waits, managed child | every `health_probe_interval` (5 s) | 5 s; 30 s (`HEALTH_PROBE_IDLE_FACTOR` 6) after 3 probes in a row found nothing new | a failed probe (back to 5 s), `PenSupervisor::probe_now` (new), child exit (unchanged) |
| remote card-hold reconcile (`goat2-host/src/pen_service.rs`, through the new `scan_loop::run_on_changes`) | every 60 s | on a binding change (at most once a minute) and hourly | `Bindings::watch_changes` (new, bumped after every saved binding change) |

Contracts kept:

- Pen health: the unhealthy threshold still counts consecutive failed probes, and after the first failure probes are
  one interval apart again, so a wedged child is still confirmed two failures 5 s apart. A child exit is still seen at
  once through `child.wait()`. The host's Pen service now calls `probe_now` when a session registers and when it
  ends, so a Pen that comes back from standby or drops a session is probed at once. The worst-case time to notice a
  silent wedge while healthy grows from about 10 s to about 35 s (one idle wait plus one interval).
- Live frames: the 1 s capture retry and the 5 s reconcile while watched are unchanged.
- Client-Gated Star: every observer source already signals (`notify_observer_change` from phones, fleet observers and
  guards; the hub subscriber watch), so an observer restores the 15 s sweep and the relay figure at once. The relay
  figure is only served on fleet feeds (`goat2-host-ws/src/ws/feeds_fleet.rs`), which hold an observer; the existing
  relay test now holds one.
- Card holds: a launch still takes its hold at once (`record_card_hold_for_node` in host-core); the loop only covers
  late bindings (now immediate instead of within a minute) and the seven-day expiry (now within an hour).
- Degraded VCS: the rotating dirty-fingerprint sweep still covers every bucket; with the idle cadence a same-size
  edit deep in a large dirty set that no watcher saw is found within 30 s per bucket instead of 5 s.

Kept as they are, by audit:

- `goat2-host-forge/src/forge/git_actions/trace2.rs` polls every 40 ms only while a commit or push runs and stops in
  `finish()`: active work, not idle.
- The Windows 30 s status resync (non-degraded) is a slow safety net for dropped change notifications; it stays fixed.
- The Pen service's own `RETRY` loops in `pen_service.rs` (session retry and the managed loop) were outside this
  lane's list and are unchanged.

Facade budget (`goat2-host-src-lines`): the card-hold cadence is the generic `run_on_changes` in
`goat2-host-kit/src/scan_loop.rs`, `BackoffPolicy` moved unchanged to `goat2-host-kit/src/backoff.rs` (re-exported
from `goat2_host::pen_supervisor`), and the supervisor idle tests use only the public API, so they live in
`crates/goat2-host/tests/pen_supervisor_idle.rs`.

## Verification

Regression tests (each counts timer wakeups or polls; "before" is the same test run on the base code where noted):

| Test | Before | After |
|---|---|---|
| `goat2-host-cua` `live_frames::idle_timer_tests` (paused time) | 72 timer wakeups in an idle minute, 71 in a watched one (measured on base) | 0 idle; 11-12 watched; a new viewer is served at 0 ms; a failed capture retries after exactly 1 s |
| `goat2-host-mesh` `pen_links::tasks::idle_timer_tests` (paused time) | 5 timer wakeups in an unobserved minute (measured on base) | 0; an observer gets a relay sample at 0 ms; 3-4 sweeps in an observed minute; at most one wakeup after the observer leaves, then 0 |
| `goat2-host-forge` `vcs_broadcaster::idle_tests` (real time, degraded watcher) | 12 polls in 12 quiet periods of 300 ms (measured on base) | at most 3, and polling goes on; with a 60 s period a host mutation is published with 0 polls |
| `goat2-host` `tests/pen_supervisor_idle.rs` (paused time, production 5 s interval) | 12 probes a healthy minute, 24 in two standby minutes (fixed 5 s interval; not run on base, the test uses the new `probe_now`) | 4-5 in the first healthy minute, then 2 a minute; 5-6 in two standby minutes; `probe_now` attaches a returning Pen at 0 ms; a wedge falls through 5 s after the first failure |
| `goat2-host-kit` `scan_loop::tests::run_on_changes_*` (paused time, the card-hold cadence) | 120 reconciles in two quiet hours (fixed 60 s interval; arithmetic) | 2; a new binding reconciles at 0 ms; a second within a minute is coalesced |

Gate commands and their results on the final head are in the PR body.

Load proof for the real-time forge tests (they spawn real `git`): 50 of 50 runs of
`vcs_broadcaster::idle_tests` passed with `RUST_TEST_THREADS=4` and four busy loops on a 16-core Linux lane
machine. The paused-clock tests use no wall time.

## Review

Round 1 (Codex `gpt-6.1-terra`, high): APPROVE, no P0/P1. Its three P2s were fixed before the PR: the card-hold loop
subscribes to binding changes before its first reconcile (`run_on_changes_sees_a_change_made_before_it_started`); a
host hold that makes the session observed sweeps unlinked peers at once
(`a_host_hold_alone_makes_the_session_observed_and_sweeps_at_once`); the forge mutation test no longer depends on
timing. Also fixed: a managed child healthy since before `stable_run_threshold` counts as a stable run at exit, since
healthy probes can now be 30 s apart.

