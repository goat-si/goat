# Renderer memory diet, wave 2: caches, stores and the face worker

## Goal
The desktop page holds less memory while it runs for days, and gives most of its caches back when its window is hidden or
the machine runs low. What is on screen stays as it is. Follow-up to #7150.

## Baseline & Audit Evidence
Baseline `f3d262c8ad` (2026-12-23), rebased onto `32f9729613` before delivery. Read from code at the baseline unless marked observed.

- Each mounted `useComputerUseSessions` (five callers) owns a projection with an order map of every card
  (`apps/web/src/preview-sessions/useComputerUseSessions.ts:108-190`) and watches every running local thread (`:657-669`).
- `agent_cursor` frames go out per thread subscription (`crates/goat2-host-ws/src/ws/thread_feed.rs:190`), so a thread nobody
  watches reports neither its cursor nor its running tool. The emergency stop chords arm from those two
  (`apps/web/src/preview-sessions/ComputerUseEmergencyStopCoordinator.tsx:17-19`).
- A thread left scrolled up keeps its loaded history for good (`apps/web/src/timeline/olderLinesReader.ts:19`).
- Every changed card copies two maps of all sidebar rows, and the last full cards map stays referenced beside the current one
  (`apps/web/src/sidebar/sidebarPartitionCache.ts:117-137`).
- `threadChangeRequestSnapshotsAtom` has no reader or writer in the repository (`apps/web/src/components/ThreadStatusIndicators.tsx:397`).
- Observed: 155 test files, 944 tests of the touched folders pass on the baseline.

## Decisions
"Deep pass" below is an idle reclaim pass with the reason `window-hidden` or `memory-watchdog`, or any pass that runs while the page
is hidden: a blur just before the window hides keeps the queued reason `window-blur`. Thread switches and a blur of a visible
window happen all day, so they drop nothing a person would wait for again.

1. **One controller per host client** (`WeakMap<HostClient, ...>`) owns the projection, the agent cursors and the watches. The first
   mounted hook starts it, the last one stops it and drops the projection. Its watch pass guards against re-entry, because watching
   a thread publishes state.
2. **At most 8 watches.** Order: threads whose cursor or running screen call controls a surface, threads with a live browser tab, threads
   already watched here, threads another view subscribes to, newest `updatedAt`, id. The thread on screen needs no rank: its own
   timeline watches it. A view this cap released while its run goes on is left out of the projection, because its running items
   no longer change.
3. **The emergency stop fails safe.** With more than 8 running local threads, some of them without a live, caught-up subscription in
   the client's current snapshot, the coordinator's hook reports desktop control as active. That arms `Cmd/Ctrl+.` and
   `Cmd/Ctrl+Shift+Escape` only. Bare Escape is never claimed. Preview surfaces keep the exact answer.
   A thread that was unwatched stays unknown after it gets a watch, until that watch has caught up.
   The tray feed had relied on this hook to watch what its own eight watches miss. It now shows its Stop row, counted as one, while a
   running local thread is watched by nobody (`apps/web/src/desktop/trayMenuFeed.ts`, added to the scope on 2026-12-23).
   Cost: with more than eight running threads the row usually shows although nothing controls the desktop. The desktop app also shows the
   row from the host's own activity, which covers threads the page does not watch.
4. **History of a scrolled-up thread** nobody shows is released by a `memory-watchdog` pass at once, by any other pass after five
   minutes away. While a page is loading the entry waits for the next pass. When lines were dropped, the thread opens at its end:
   the remembered row may be gone, and its pixel offset means nothing in the shorter list.
5. **`evictClosedThreads(keep)`** drops the oldest closed transcripts past `keep`, never a watched one, never one with loaded history
   (decision 4 releases that first and settles the reader's place), and nothing while disconnected (the host could not send them again). The controller calls it on a deep pass: two are kept when hidden, none on the watchdog.
   Cost: the local cache is written from the same state, so a later cold start shows fewer closed transcripts before the host answers.
6. **Sidebar.** The delta base keeps the cards that name another card (launcher, parent, organizer, side chat), every card one of them names,
   and one card per machine (the launcher lookup asks which machines are held). Row maps become a shared base with a small patch,
   copied per derivation and folded into a new base once it passes an eighth of the rows. A deep pass drops the base, the per-map
   cache and the projects.
7. **Caches.** Decoded timelines 8 to 5. A deep pass drops decoded timelines (by reference, a mounted timeline keeps its own), highlighted
   code, typeset formulas, tool images and asset URLs that nothing on screen holds. The asset epoch stays, so reads in flight land.
   A tool image read looks its cache up again after its await. A code block on screen keeps the HTML it shows, so a render after a pass
   does not fall back to plain text.
8. **Bounds.** Pull request subscribers 256 per map, least recently used first, never one with a live subscription or one a render asked for
   in the last ten seconds (React subscribes after the commit); a deep pass drops the rest. `checkpointsByThread`, `diffEpochByThread` and `dismissedUndoByThread` 32 threads, never one on screen. The persisted
   revert maps and the in-flight flags are not touched. Thread change request snapshots 256. Browser posters 16 and 4 MiB.
9. **Dismissals and refresh counters stay on a deep pass.** A dropped dismissal would bring back an Undo strip the person closed, and a
   dropped counter reads as 0 and could match a file list cached before a rollback. Both are a few bytes per thread and stay under
   the cap. A counter that comes back after eviction starts above every evicted one.
10. **Posters** shrink to the four newest when hidden and go completely on the watchdog. An older hibernated tab then wakes without one.
11. **Face worker.** One 1x1 measuring canvas. The worker ends 30 s after its last face left, or in a deep pass once it has been idle for
    one second (a face that hands back fades for 150 ms). The idle clock starts with the worker, so a face that fails to start strands
    nothing. The next face starts a new one.

### Plan audit
Independent review, 2026-12-23: PASS-WITH-FIXES, four P1. Folded: the sidebar base keeps children, passes on a hidden page count as deep,
the persisted revert maps are out of scope, and the tray row fails safe. Decision 9 keeps the cap on the counters although
the review would exempt them, because the bound was asked for and a stale match needs more than 32 rolled-back threads.

### Code review
Same reviewer, 2026-12-23, on `50624b28e7`: PASS-WITH-FIXES, no P0 or P1. Fixed: the stop disarmed between a run's end and the catch-up of the freed
watch; eviction could drop a scrolled-up thread before its place was settled; a first history page in flight was reported as nothing to
release; an idle pull request subscriber could be evicted between render and commit; a rollback in flight could lose its thread's
checkpoint list; the watch order read cached times. Kept as asked for: the tray row with its cost above.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `perf/renderer-diet-wave2-web-caches-and-leaks` | this entry | see the pull request |

## Verification Proofs
On this machine (Linux, 4 cores, Node 22 where the repository asks for 26), 2026-12-23. The full unit run, the client suite and the entry
bundle check ran on the branch over `5c364f6c00`. After the last rebase, over `32f9729613`: web and client typecheck, ratchets, lint, parity, the
client suite, the face tests and the unit tests of every touched folder.

- Full web unit suite (`unit` and `unit-compiled`): 10,515 passed, 13 failed in 5 files this branch does not touch. Alone, 6 of them fail
  the same way on `5c364f6c00` (`liveVoiceV2`, `developerSettings` four times, `ProofTimelineCard`); the other 7 are timeouts under load and pass.
- `@goat2/client` suite and typecheck, web typecheck, `check:ratchets`, `lint:oxlint`, `check:parity`, entry bundle check: pass.
- Touched folders after the last rebase: 3,255 unit tests pass, 1 fails (`ProofTimelineCard`, as on the base).
- Face tests in a real Chromium: 65 pass. One of them now expects the idle worker's own 30 s timer.
- Ten deliberate breakages of the riskiest rules (sidebar base without children or without machines, both stop fail-safes, both catch-up rules,
  stale views, the tool image read across a pass, the shown code block, subscribers between render and commit): each fails a test.

NOT RUN: a memory measurement in the packaged app, a live desktop, tray or emergency stop check, the rest of the browser suite, Node 26, CI.

## Open Gaps
- `threadChangeRequestSnapshotsAtom` is still unused. Its cap saves nothing until something writes it.
