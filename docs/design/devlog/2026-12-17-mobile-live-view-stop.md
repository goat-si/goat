# Mobile live view Stop: stop browser control, never the thread

## Goal
In the mobile app's live view, `Stop` on a browser tab halts only the agent's browser control and leaves the
thread's conversation running, for threads on the paired machine and on other Pen-linked machines. Desktop
(computer use) `Stop` keeps working locally and remotely. A failed stop never shows "stopped", and the copy in
all 9 mobile locales says what Stop really does.

## Baseline & Audit Evidence
Baseline `origin/goat2` e75a058c83 (2026-12-17).

- Observed (code, e75a058c83): `apps/mobile/src/features/browser/BrowserPreviewRouteScreen.tsx:413-428` called
  `threadEnvironment.interruptTurn` (`stop_thread`) for `surface === "browser"` and `stopHostComputerUseCommand`
  (`stop_computer_use`) only for desktop. The browser choice dates from the R3 entry
  ([2026-12-08-r3-mobile-live-browser-view.md](./2026-12-08-r3-mobile-live-browser-view.md), item 5); the owner
  reported on 2026-12-17 that it ends the whole turn.
- Inferred from reading code (e75a058c83): `Host::emergency_stop_computer_use`
  (`crates/goat2-host-core/src/core/host_screen.rs:269`) cancels every screen cell, the app engine's sessions and phone
  sessions on that host and publishes `emergencyStopped`; it never stops a thread run. Tab calls refuse or abort with
  `computer_use_emergency_stopped` (`crates/goat2-host-screen/src/screen/child/tab_call.rs:155-380`), and
  `Supervisor::run_with_secret_policy` refuses new screen cells while stopped. Person takeover
  (`crates/goat2-host-screen/src/screen/live_control.rs`) is not gated by the stop.
- Observed (existing tests): a phone may send `stop_computer_use` (`crates/goat2-host/tests/support/phone_ws_host_test.rs:175`);
  emergency stop aborts an already dispatched tab call
  (`crates/goat2-host-screen/src/screen/tabs/tests.rs:5935`).
- GOAT web's browser card Stop (`apps/web/src/preview-sessions/surfaceStopControls.ts` `stopBrowserCard`) also leaves
  the turn running; it marks the Electron tab person-held, which a phone cannot reach without a new host command.

## Decisions
- Browser Stop uses `stop_computer_use` like desktop (with `machine` and `threadId` for another machine's thread). It
  is the host's real stop for browser automation, needs no host or contract change, and keeps the turn alive. It is
  machine-wide, so the disclosure says "all agent control of browsers, screens and devices on <machine>", and
  resuming stays on desktop. A per-thread browser pause would need a new host command (C4); not taken here.
- Stop is shown only when the host advertises `computer_use_stop`; an older host gets no Stop instead of a thread
  interrupt.
- The stopped browser keeps its frames and Take control: only the agent stops.
- A local thread follows this host's `computer_use_state`. The stop settles against the host state known when Stop
  was pressed, so a resume that lands while the stop is pending or while the app is backgrounded still clears it, and a
  replayed pre-stop state does not. Another machine's state is not streamed, so a remote browser keeps its stopped note
  until the person holds the page (a refused takeover keeps it).
- The remote machine's name comes from the thread card (`source.remoteMachine`, same node id) or the node id, never
  from the browser owners stream, which carries the paired machine's label (review round 1 P1).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/7298d9ab` | mobile live view Stop lane | apps/mobile live view Stop, 9 catalogs, this entry | red tests 15835a7b05, fix d47009b378, review fixes 67cd08a2e1, c48b84b7db, bb7c69bbf6 (2026-12-17) |

## Verification Proofs
- Fail-first, on 15835a7b05 (tests) with the e75a058c83 component: the two browser Stop tests failed with
  `interruptTurn` "called 1 times".
- Review fixes fail-first: the tests at 67cd08a2e1 against the d47009b378 component failed 4 (remote machine name,
  missed resume, copy); the pending-stop test at c48b84b7db against the 67cd08a2e1 component failed 1.
- `pnpm exec vp test run src/reactCompilerCoverage.test.ts src/features/browser/BrowserPreviewRouteScreen.goat2.test.tsx src/i18n/catalogs.test.ts`
  in `apps/mobile` on bb7c69bbf6: 3 files, 2148 tests passed. The full mobile run on 67cd08a2e1 caught the React
  Compiler bailout (refs read during render) fixed in bb7c69bbf6.
- On bb7c69bbf6: `apps/mobile` `pnpm typecheck` exit 0; `pnpm lint:oxlint` on the changed files exit 0;
  `pnpm check:i18n` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `git diff --check` clean.
- Full `@goat/mobile` `pnpm test` and `pnpm check:ratchets` on d47009b378: 1184 files, 11689 passed, 1 skipped;
  ratchets exit 0. Re-run on bb7c69bbf6: 1184 files, 11691 passed, 1 skipped.
- Independent review (Codex `gpt-6.3-astra`, high): round 1 CHANGES (1 P1, 3 P2), round 2 APPROVE 67cd08a2e1 with 0 P0 /
  0 P1 and two P2 ordering cases, fixed in c48b84b7db with a test.
- NOT RUN: cargo tests, clippy and fmt (no Rust change); live remote-peer stop on real machines; iOS Release Hermes
  simulator capture (no native iOS project generated on the lane machine); CI.

## Open Gaps
1. PR evidence: a maintainer boots the head's Release Hermes Dev build on `GOAT Dev iPhone`, pairs it to
   `node scripts/mobile-paired-e2e.ts`, opens a thread's browser live view, and uploads the Stop notice and the stopped
   note with `scripts/pr-evidence-upload.sh`.
2. A per-thread browser pause (stop one thread's tab without stopping the machine) needs a host command and a phone
   capability; open only if the owner wants it.
