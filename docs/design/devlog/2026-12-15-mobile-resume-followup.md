# Mobile presence report: follow a replaced supervisor on resume

## Goal
Follow-up to the resume review of `apps/mobile/src/connection/background-activity.ts` on base `4e676e523da0`. The
review left one P2 in two parts: the lazy presence identity read sits outside the 15 s report deadline, and a report
that waits for a session keeps watching the supervisor it started with. Goal: remove stuck or lost foreground
presence work after a return to the app, keeping the one-report-per-transition design (Socket #1 only, no periodic
reports, no wake timers, no extra dials, Pen skip, offline and cancellation behavior).

## Findings
| id | sev | where (base) | finding | state |
|---|---|---|---|---|
| F1 | P2 | `apps/mobile/src/connection/background-activity.ts:151-193`, `packages/client-runtime/src/connection/registry.ts:480-517` | Proven by test. When the registry reinstalls the primary environment's entry (`installEntryLocked`: close the old supervisor scope, publish the new entry, create a new supervisor), a report waiting for a session keeps watching the closed supervisor. Its session never appears, the report ends at the 15 s deadline, and the primary id did not change, so nothing asks again: the host gets no foreground presence until the next `AppState` change. | fixed |
| F2 | P2 | `apps/mobile/src/connection/background-activity.ts:149` | The identity read (one shared keychain read, `Effect.cached`) runs before the deadline. Every report needs that id, so nothing else could be sent sooner while it is pending. After it resolves, the stale transition is dropped and the newest buffered transition is reported immediately, as the existing tests show ("keeps the debounce clock running while waiting for an ID across reconnect", "rechecks app state and primary after an ID wait"). A deadline would add a timer and either a second keychain read or a fallback id that opens a second host lease. | recorded, unchanged |
| F3 | — | `apps/mobile/src/state/foreground-resume-coordinator.ts` | Checked: re-background and `inactive` cancel the after-paint and idle phases with generation guards, an `inactive` -> `active` return resumes a paused phase without another warm-resume burst, and Android `blur` does not cancel the timers. No stuck phase found. The presence reporter keeps its own `AppState` listener and does not compete with the coordinator's phases. | no change |

## Decisions
- F1: the session wait is released by a newer transition (as before) or by a change of the primary's entry
  reference in `registry.entries`. On a change with the same transition and primary, the report asks
  `registry.run` again. `registry.run` acquires under the environment's lease lock, so it waits until
  `installEntryLocked` has created the new supervisor and then returns that one: no supervisor is created and nothing
  is dialed by the report. Each retry needs a new entry reference, so the loop cannot spin, and one 15 s deadline
  covers every attempt.
- GOAT 1 comparison: v1 `origin/dev` `apps/mobile/src/connection/background-activity.ts` at `98ff572b9c2` (lines 121-132) reports to every connected environment on every `registry.entries` change and every 25 s while
  foregrounded, so it recovered from a replaced supervisor on the next tick. GOAT 2 dropped both for battery. This
  change brings back only the "entry changed, ask the registry again" part, and only while a report is pending.

## Verification
Base `4e676e523da0`, red: the two new tests fail on the base source, the 20 existing ones pass.
- `pnpm exec vp test run --project unit --maxWorkers=2 src/connection/background-activity.test.ts` (in `apps/mobile`):
  `× follows a supervisor the registry replaces while a report waits for its session` (calledEnvs stayed
  `[primary]`), `× keeps one report deadline across supervisor replacements`.

After the fix, green:
- Same command: 22 passed (22), three runs in a row.
- `pnpm exec vp test run --project unit --project react --maxWorkers=2` on `background-activity`,
  `foreground-resume-coordinator`, `resume-freeze-regression`, `app-state-wakeups`, `background-ergonomics` and
  `foreground-handoff` tests: 6 files, 57 passed.
- Normal idle and background behavior is covered by the unchanged tests that still pass: one report per transition
  across 30 environments with no reports over 120 s idle in either state, Pen-only maps send nothing, offline waits,
  dispose cancels the debounce and the session wait, and a missing session still expires at 15 s without polling.
- `pnpm run typecheck` (in `apps/mobile`): exit 0. oxlint on both files: exit 0. `scripts/check-discipline.ts` on the
  diff: 0 findings.

NOT RUN: Release Hermes build on the `GOAT Dev iPhone` simulator and the paired `mobile-paired-e2e` run. This lane
was told not to use devices; the parent owns integration and the PR screenshot gate.
NOT RUN: full mobile unit suite and `pnpm -r typecheck` (targeted suites only, max 2 workers).
