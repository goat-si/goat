# Desktop updater: active-work confirmation and stale host core

## Goal
An update started by a person never leaves `goat2-host` behind silently. While work runs it always asks, with
explicit choices. A host older than the app is visible in the Update dialog and on the rail, with a control that
really restarts it.

## Baseline & Audit Evidence
Baseline `90432ec904` (`goat2`, 2026-12-24). All findings read from code unless labelled.
1. `apps/desktop/src/updates/DesktopUpdates.ts:703` asks for a retained host for every interactive install, also at
   `runningWork === 0`. A compatible idle host is kept and only the UI restarts.
2. `DesktopUpdates.ts:710` defers whenever `liveHostForUpdate` exists (always, `desktopUpdateBackend.ts:792`), so
   `restarting_confirm_active` and `askInstall()` (`:716`) are unreachable. `handleWorkIncrease` (`:829`) and the two
   work rechecks (`:864`, `:903`) have the same condition.
3. `hostSupervisor.ts:168-176` queues the replacement for the next idle moment, which a busy machine never reaches.
4. New: `HostSupervisor.stop()` only disconnects from an attached host. After one UI-only update the host is attached,
   so "Stop and force restart" restarts the UI and leaves the same old host running.
5. New: `mainSubsystemInstall.ts:362` `stopIfIdle` only reads `busyThreads === 0` for an attached host and never stops it.
6. New: `goat2-host-service/src/app_host_lifecycle.rs` `stop_if_owned` refuses `ReleasedForUpdate` (409). The test
   fake accepts it. A forced stop of a released host therefore needs `POST /lifecycle/stop` (accepted in every state,
   UI token), sent only after `proveReplaceable` has proven that this app install started that exact process.
7. `askInstall()` answering "now" reached the backend without `force`, whose idle check would then refuse busy work.

## Decisions
- **D1 Idle is always a full update.** `liveHostForUpdate` is consulted only for an interactive install with work running.
- **D2 Busy and interactive always asks.** Live window: `restarting_confirm_active`. No live window: `askInstall`. New
  field `restart.uiOnlyAvailable` is true only with a compatibility proof. A failed probe means false.
- **D3 Modes.** `force` = stop work, update app and host. `when-work-finishes` = defer, then full update. New `ui-only` =
  keep the host, only from the confirmation (or the native dialog), with a fresh proof. No proof: back to the
  confirmation with the option unavailable. Work ended meanwhile: full update (D1). `cancel`.
- **D4 A full update stops the host, whoever started it.** hostHandoff.stop(version, force) answers
  stopped, none, busy(n) or refused(reason). Idle uses the host's own admission fence (stop-if-idle), force uses
  /lifecycle/stop, for the host this app started as well (a lost release reply leaves it released while the app thinks
  it owns it). busy asks again with the host's count. refused keeps the app open and says why. No live host, or an idle
  host this app may never stop (background service, another install), does not hold the update back. On Windows the
  update helper ends the host of the install folder itself, so an agreed stop goes ahead there without the POSIX proof.
- **D4a Way back.** A stop is taken back when the update does not go on (resumeAfterUpdateStop): the app never stays
  open without a host.
- **D4b Lost replies and loaded machines.** A stop without an answer counts once the host says it is stopping or is gone.
  A proof that got no answer is retried and never read as "not ours".
- **D4c Install on quit.** A quit that would install an update first stops an idle attached host of this app. With work
  running, app and host both stay until a later quit.
- **D5 Stale host is published on the updater state.** `DesktopUpdateState.hostCore = { runningVersion, shippedVersion,
  replaceQueued, busyThreads }`, or absent. Set only when attached, versions differ and `canReplaceHost` proves the
  shipped one is newer. The count is polled only while the host is stale.
- **D6 Restart host now.** IPC `goat2:update-restart-host { force }` -> `replaced | busy | refused(reason)`. The first click
  never forces: idle replaces at once, busy opens a confirmation, confirming sends `force`. A refusal shows its
  reason and queues the idle replacement again. It is refused while an update is already restarting.
- **D7 UI.** The confirmation lists the choices as 2-line rows (title and what happens to the host), initial focus on
  the wait row, Cancel in the footer. Without a compatible host the app-only row stays in place, dimmed, and says why
  (PHIL-04). The Update dialog shows the notice above the rows on App & servers, opens on
  that tab, and the rail control counts it, names it and opens that dialog instead of installing at once.
- **D8 Automatic installs** keep deferring while work runs and become a full update once idle.
- **D9** A scheduled check never closes the open question, and a chosen wait looks again when the host refuses while no
  thread is counted.
- Loaded only when needed (boot chunk budget): hostReplacement.ts (stopping an attached host), hostUpdateStop.ts (the host's
  part of an update). hostReplaceQueue.ts holds the wait for idle.

## Scope
Desktop: `updates/DesktopUpdates.ts`, `desktopUpdatesHelpers.ts`, `updateMachine.ts`, `DesktopUpdaterIpc.ts`,
`desktopUpdateBackend.ts`, `desktopUpdateBackendTypes.ts`, new `updates/hostCoreStatus.ts`, `hostSupervisor.ts`,
`hostSupervisorContract.ts`, new `hostReplacement.ts`, `hostLifecycleClient.ts`, `mainSubsystemInstall.ts`, `main.ts`,
`preload.cts`, `ipcChannels.ts`, `i18n/desktopText.ts`, `test-fixtures/fake-host.mjs`.
Web: `updates/RestartCoordinators.tsx`, new `updates/HostCoreNotice.tsx`, `UpdateEverythingDialog.tsx`,
`ProviderUpdatesTrigger.tsx`, `desktop/desktopUpdates.ts`, `env.d.ts`, 9 locales, e2e.
Out: Rust host, mobile, fleet updates of other machines, stopping a detached background service.

## Plan audit
Independent Opus 5.6 (high), 2026-12-24: 0 P0, 5 P1, 8 P2, all accepted. P1: a yes/no stop result hid its reason, a
chosen wait could be lost, no way back after an accepted stop, force on an owned host after a lost release reply,
install-on-quit skipped every attached host. They are D4 to D4c and D9.

## Final review
Round 1, independent Opus 5.6 (high) on f2372c4c7e: 0 P0, 2 P1, 8 P2, all fixed.
- P1: a chosen wait ended in an error when the host refused once. The request now carries `waited`, a refusal defers it
  again, and the health probe of an owned host is retried.
- P1: "Stop work" could run after Cancel, because the answer waited for a work refresh. Answers skip that refresh, and
  `force` counts only while the question is open.
- P2: a wait takes back an answer in flight; Cancel holds during the feed check and the compatibility proof; the automatic
  install is armed again after Cancel; a last-moment busy host asks through the native dialog too; taking a host stop
  back holds the restart lock; one refusal reason was not translated.

Round 2, a fresh Opus 5.6 (high) on 2ade2caa2b: PASS, 0 P0, 0 P1, 6 P2. Both P1 confirmed fixed. The P2 are fixed too:
a chosen wait looks again when a check held its second look; a wait chosen in the native dialog stays a wait when the work
ends at once; a host that refuses a chosen wait five times shows its reason; an idle host newer than the update does not hold
the app back; a forced stop checks the owner of an owned host as well; a host still being looked up is waited for.

## Tests written first
- `DesktopUpdates.hostCore.test.ts`: idle never asks for or passes `preserveHost`; busy always confirms with a compatible
  host, an incompatible host and a failing probe; `force` passes `force`; `ui-only` passes `preserveHost`, loses its proof
  back to the confirmation, and becomes a full update when idle; `when-work-finishes` defers then installs without
  `preserveHost`; work that appears mid-install confirms; `askInstall` answers map the same way; automatic never asks.
- `desktopUpdateBackend.leftovers.test.ts`: real handoff per choice, force stop refused keeps the app open.
- `hostAttach.test.ts` and `hostReplacement.test.ts`: forced replacement of a busy released host, refusal of unproven hosts
  with nothing sent, attached stop before an update, idle and forced.
- `preload.updates.test.ts`, `DesktopUpdaterIpc.test.ts`: payload validation and trust for the new field, mode and channel.
- `UpdateEverythingDialog.hostCore.test.tsx`, `RestartCoordinators.test.tsx`, `ProviderUpdatesAction.desktop.test.tsx`.
- Playwright `update-restart-ux.spec.ts` in Light and Dark.

## Verification Proofs
On the final code, macOS arm64, 2026-12-24:
- Desktop: 2422 tests, 2412 pass, 7 skipped, 3 fail. Two of the three also fail on the baseline copy: the updater redirect test
  expects the Linux manifest name, and a real-Chrome click test. The third reads dist/node_modules, which only a desktop
  build writes and this worktree did not have.
- Web unit suite: 10969 pass, 3 skipped. Run on 2ade2caa2b. No web file changed after it.
- Playwright update-restart-ux.spec.ts: 6 of 6 in Light and Dark, also on 2ade2caa2b.
- Typecheck of apps/desktop and apps/web, check:i18n (9 languages, 0 problems), check:ratchets, check:frontend, check:parity
  and check-discipline.ts pass. Boot chunk 199,721 of 200,000 bytes.
- The regression tests of both review rounds failed before their fixes.

NOT RUN: a packaged app updating a real goat2-host, Windows, Linux, load runs, Rust (no Rust change).

## Open Gaps
- Windows cannot prove who started an attached host. An agreed stop is left to the update helper, which ends the host of
  its own install folder.
- The boot chunk has 279 bytes left, so the next static import in main.ts needs a lazy module.
- The six fixes of review round 2 have tests but no third review round.
