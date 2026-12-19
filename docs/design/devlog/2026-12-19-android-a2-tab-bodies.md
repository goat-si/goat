# Android lane A2: the four tab bodies (Bots, Threads, Inbox, Library)

Lane lead: Opus 5.5 high (GOAT thread on the Mac Studio). Base `origin/goat2_native_android_trunk` 627b50bee6.
Spec: RN at `origin/goat2` `apps/mobile/src/**`, Android variant. Charter: Native Port Charter 2026-12-19.

## Scope

| Slice | Branch | Pass 1 | Pass 2 |
|---|---|---|---|
| Bots | `goat2_nt_android_a2_bots_tab` | TICKET-07, TICKET-12 (bot tap leaves the coding thread screen) | U2-01..U2-06 |
| Threads | `goat2_nt_android_a2_threads_tab` | TICKET-08, TICKET-09 | U2-07..U2-19, U2-33, U1-37 (Threads filter half) |
| Inbox | `goat2_nt_android_a2_inbox_tab` | TICKET-10 | U2-21..U2-25 |
| Library | `goat2_nt_android_a2_library_tab` | TICKET-11, TICKET-14 | U2-26..U2-32 |

U2-20 folds into U1-37. The shell half of U1-37 (`WorkspaceShell.kt` clearing the open thread) is lane A1.
U2-30 (Artifacts browser) is listed under 11e in pass 2, but 11e has no pushed commits and the brief puts the
artifacts browser in this lane, so Library ports it.

## Shared pieces (built once, in the Bots branch, pushed early)

- `ui/features/fleet/`: `MachinePill` (RN `features/fleet/MachinePill.tsx`), `FleetSwitcherSheet` as a Material 3
  `ModalBottomSheet` (RN `features/fleet/FleetSwitcherSheet.tsx`), and `FleetSelectionStore` (selected machine,
  pinned and recent ids, persisted like RN `goat.fleet.ui.v1`, `features/fleet/fleetModel.ts:20,523-812`).
  Threads and Inbox use the global selection. Library keeps its own pick (RN `LibraryTabScreen.tsx:262-272,421-447`).
- Tab header content: RN draws each tab's header inside the tab screen (`WorkspaceTabHeader` with a title node and a
  trailing node). Native keeps the shell's `WorkspaceTabHeader` (lane A1) and gains one hook, a composable title
  slot. Each tab ships `<Tab>TabHeaderTitle` and `<Tab>TabHeaderTrailing` composables in its own feature folder.
- Navigation: until lane A1's `GoatNavigator` is on the trunk, every destination is a lambda parameter of the tab
  screen. The shell passes existing destinations only (Pairing overlay for RN `SettingsEnvironmentNew`, the thread
  overlay for a thread). Destinations with no native screen yet stay lambdas the shell does not wire; READY lists them.

## Client seams

The live app runs `UnboundGoatCoreClient` (no hosts), so on device every tab shows RN's no-machine state. New data
and actions go behind small per-tab interfaces in `core/` that `PreviewGoatCoreClient` implements with fixtures
(debug demo launch) and the unbound client does not. A tab whose seam is missing shows RN's own answer for a
session without that method, never an invented one. READY lists each missing call with its RN call site.

## Rules kept from RN that the tests pin

- Bots: roster split (main leads, saved pins or first three, max 6, 6 rows before Show more), pins per machine
  persisted and an empty list stays empty (`modules/goat-bot-roster/src/layout.ts:32-58`,
  `features/goat-bot/mobileBotPinned.ts`), status line (`BotsTabScreen.rosterStatus.ts:105-133`).
- Threads: shelf order and collapse, filter persistence (machine and project saved, Terminals for the session),
  action sets by row state.
- Inbox: kind chips hide zero counts except All, one open row in Grouped, Grouped default, Focus only when non-empty.
- Library: Memory is the default segment, machine control for zero, one or several machines.

## Process

PABCD per slice. Workers: `task.create` codex `gpt-6.1-terra` high. Audit and review: fresh codex `gpt-6.1-terra`
xhigh. At most two subagents at once. One Gradle build on the machine at a time (`/tmp/goat2-gradle.lock`).
Evidence: headless Robolectric renders on the demo launch, Light and Dark, uploaded with
`scripts/pr-evidence-upload.sh` from each PR head.

## Progress

- 2026-12-19: plan written. Bots and Library dispatched first.
- 2026-12-19: Bots worker started the shared fleet selection store and a persistence test. The test
  first failed on missing types, then on revision persistence, and passed after implementation with
  `:app:testPreviewDebugUnitTest --tests si.goat.mobile.core.FleetSelectionStoreTest` (1 test). The
  shared fleet components and the Bots tab remain unfinished; these changes are not committed.
  NOT RUN: full Debug/Release unit suites, assemble, discipline check and headless visual evidence.


- 2026-12-19: shared-fleet plan: port the RN list ordering/filtering and persistent selection in
  `core/`, add the Material 3 pill and switcher under `ui/components/fleet/`, and add only the
  approved title slot to the workspace header. Verify red-first model/UI tests, both preview unit
  suites and Debug assembly under the shared Gradle lock, then inspect headless Light/Dark renders.
  RN counts connecting machines in its Online filter but not in its online count
  (`apps/mobile/src/features/fleet/fleetModel.ts:102-160`).
- 2026-12-19: BLOCKED while the shared Gradle lock was held by another worker. The new
  `FleetListModelTest` first failed to compile because the fleet list types did not exist; the
  list model and host count fields are now drafted but have not been verified. New component,
  header and cap tests are also unverified and refer to APIs not implemented yet. The waiting
  Gradle invocation was cancelled without touching the other worker's lock. Changes are uncommitted.
  NOT RUN: post-implementation focused tests, full Debug/Release suites, assemble, visual renders,
  discipline check, and Gradle daemon stop (the other worker still holds the machine-wide lock).
- 2026-12-19: shared fleet audit: RN keeps pinned/recent duplicates in the All section and
  treats connecting as online for filtering but not the online count (`apps/mobile/src/features/fleet/fleetModel.ts:102-310`).
  The sheet uses an Android Material bottom sheet; selection and pairing remain callback seams.
  The machine-wide Gradle lock is held by another lane; a focused test is queued and owns no lock yet.
  NOT RUN: current UI tests, headless captures, full suites and assembly; no completion claim.
- 2026-12-19: red-first gate `:app:testPreviewDebugUnitTest --tests si.goat.mobile.contactsheet.FleetComponentsTest`
  reached Kotlin compilation and failed on the missing `recordRecent`, pill presentation rules,
  and preview hub API. Implemented those boundaries; the full preview Debug/Release unit and Debug
  assembly gate is queued behind the next holder of the shared lock.
  NOT RUN: post-fix tests and visual inspection.
- 2026-12-19: the first full Debug suite ran 263 tests with five fleet UI harness failures;
  Debug assembly completed. The harness was rendering the app's existing activity, so its initial
  PNGs were invalid. A focused rerun with a plain Compose activity ran seven tests, two failed:
  replacing activity content in a test and opening the hub confirmation. Its sheet render also
  exposed a partially expanded sheet hiding the footer. Changed the test activity handling,
  placed the confirmation within the sheet, and requested a fully expanded Material sheet.
  NOT RUN: the post-fix rerun, Release suite, and final image inspection.
- 2026-12-19: the focused Compose suite passed with an explicitly driven frame clock; the
  prior failure also reproduced in a standalone state probe, isolating it to headless scheduling.
  The Korean empty-pill regression first failed, then passed after importing the RN translations
  for all Android locales. The full Gradle gate passed with 265 Debug and 255 Release tests,
  zero failures or skips, and Debug assembly. The evidence harness now uses a separate activity
  and driven clock for the sheet, after image inspection caught stale or blank renders.
  NOT RUN: emulator/device UI (coordinator forbids an emulator on this machine); live hub service
  (the unbound client has no fleet hub implementation).
- 2026-12-19: Bots roster rules: added red-first tests for default versus explicit-empty pins,
  six-pin and six-row limits, persistence and eviction, status precedence, new-bot tap order,
  and member-error navigation. `:app:testPreviewDebugUnitTest --tests si.goat.mobile.core.BotRosterRulesTest
  --tests si.goat.mobile.core.BotRosterActionTest` passed after the initial missing-type compile failure.
  NOT RUN: full suites, assembly, shell rendering and visual evidence; the Bots screen is unfinished.
- 2026-12-19: added the preview roster fixture and create/retry seam, and ported New bot's
  unavailable-reason precedence including unknown member capability. The red-first unavailable
  tests failed on the missing rule and unknown-capability field before implementation. Focused
  Debug gate passed seven tests, no failures or skips. NOT RUN: full suites, final assembly,
  discipline check, UI and screenshots; the seam is not yet mounted by the Bots screen.
- 2026-12-19: Bots body follow-on: red-first Debug test compilation failed on absent
  `BotsRosterController` and header composables; both are drafted. Additional red-first checks
  cover creation names, selection and sheet content. Shared roster surfaces, avatar rendering and
  state components are under construction. NOT RUN: post-change test gate, full Debug/Release
  suites, final assembly, discipline check and shell screenshots. The prior seven-test focused
  result predates this follow-on; it does not prove the current worktree.
- 2026-12-19: the Bots body is mounted through `WorkspaceTabContent.kt`; the synthetic bot-thread
  dispatch and Quick prompt path were removed. Focused Debug runs passed 16 tests and later 21
  tests including a Korean locale check and an 18-image demo render. Inspection found the
  headless dialog placement did not honor its centered window gravity, and the first capture
  sequence stacked sheets; the capture harness now places centered windows by their reported
  gravity and dismisses each sheet before opening the next. The refreshed-roster and offline
  create regressions are written and awaiting their red-first run. NOT RUN: current-worktree
  full suites, final assembly, discipline check, final-head visual inspection or device UI.
- Remaining live integration seams: roster subscription and retry (`apps/mobile/src/features/workspace/BotsTabScreen.tsx:406,433-444`),
  bot creation with idempotency and model (`apps/mobile/src/features/goat-bot/MobileBotCreationForm.tsx:43-68`),
  creation machine and avatar actions (`apps/mobile/src/features/workspace/BotsTabNewBotSheet.tsx:17-20`),
  server model configuration (`apps/mobile/src/features/goat-bot/MobileNewBotModel.tsx:152`), and
  the GoatBot/SettingsEnvironments destinations (`apps/mobile/src/features/workspace/BotsTabScreen.tsx:444-445,495-510`).
  The native trunk has no Rust client-core binding, so the rules here are Kotlin rather than the
  charter's Rust location. The preview implementation is not evidence of a live host implementation.
- 2026-12-19: red-first Debug compilation exposed missing refresh, refusal/deadline,
  create availability/idempotency, and avatar-state boundaries; they were implemented. The
  subsequent focused run found three regressions (offline Create, catalog-loading precedence,
  and opening after a machine disconnected), each fixed. The next focused run passed 33 tests
  with no failures or skips. The demo capture harness produced 18 Light/Dark images; inspection
  found sheet stacking, clipping, and Robolectric's incorrect centered-dialog origin, and the
  harness was corrected. UI copy was sourced from RN locale catalogs; Kotlin owns these rules
  because this native trunk has no Rust client-core binding.
  NOT RUN: full Debug/Release suites, Debug assembly, discipline check on the final commit,
  final-head screenshot inspection, live host, and device UI.
- 2026-12-19: focused acceptance run passed 33 tests, then a 19-test follow-up passed after
  accessibility and capture fixes. A new catalog-loading test reproduced the missing skeleton;
  after the fix the catalog and avatar-color tests passed (3 tests, no failures or skips).
  The headless capture positions centered dialogs using their window gravity because Robolectric
  reports their origin as zero. No PNG is committed.
  NOT RUN: full Debug/Release suites, Debug assembly, discipline check on the final head,
  final-head image inspection, live host, and device UI.
- 2026-12-19: the moving Android trunk had advanced to `0d2ff0bfb3e802a3b111ddaaeef0947cc7265af9`.
  The prior full Debug gate ran 299 tests and failed two headless screen walks after the shared
  Compose clock stopped; that trunk moves contact-sheet tests into a fresh-JVM task. Merged the
  trunk, kept lane A1's navigator, and applied the Bots header and state hook to its extracted
  rail layout. The adaptive test harness was updated for the new Bots screen API. The focused
  `:app:testPreviewDebugUnitTest --tests si.goat.mobile.ui.features.bots.BotsTabStateTest` passed.
  NOT RUN: the full integrated Debug/Release suites, Debug assembly, separate contact-sheet task,
  final-head discipline check, and final-head screenshot inspection.
- 2026-12-19: after the integrated gate, Android trunk advanced through the pairing lane to
  `77e359b447f569468f4af588540a9e7e85d7c788`. A read-only merge check found conflicts in the
  preview client and workspace shell. Resolved them by retaining the pairing host and navigator,
  keeping the Bots roster seam, and using the pairing lane's Add Environment route. The previous
  integrated gate on `43bd09b6c24d32db6a25cd1572657d80fb06ce66` passed Debug and Release with
  634 tests each (0 failed, 1 existing opt-in Wave 12G render skipped), Debug assembly, and 9
  selected headless tests; all 18 rendered Bots images were inspected.
  NOT RUN: the final merged head's full suites, assembly, discipline check and captures.
- 2026-12-19: after merging the pairing trunk, the full Gradle command passed Debug and Release
  with 689 tests each (0 failures, 1 existing opt-in Wave 12G render skipped), plus Debug assembly.
  The isolated headless task passed 11 selected tests, including the Bots, adaptive workspace,
  demo walk and pairing captures. All 18 Bots captures were inspected. The visual pass found the
  shared fleet sheet still used stock filter and field shapes, so its shared controls were replaced
  with concentric search, pill and row components; the focused fleet and Bots captures passed.
  NOT RUN: the final shared-control head's full suites, discipline check and final capture inspection.
- 2026-12-19: final code verification at `0f174d439e434df5da6e38da25d85542dea2b45d`:
  `:app:testPreviewDebugUnitTest :app:testPreviewReleaseUnitTest :app:assemblePreviewDebug`
  exited 0; Debug and Release each ran 689 tests, 0 failures, 1 existing opt-in Wave 12G render
  skipped. The separate `:app:contactSheetPreviewDebug` run for Bots, Fleet, adaptive workspace,
  demo walk and pairing ran 20 tests, 0 failures or skips. The 18 Light/Dark Bots PNGs under
  `apps/mobile-android/app/build/outputs/a2-bots/` were each inspected. The headless renderer
  applies the reported centered-window gravity because Robolectric reports the dialog origin as zero.
  `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` exited 0 with 0 findings.
  The shared controls used are `MachinePill`, `FleetSwitcherSheet`, `FleetSearchField`,
  `FleetFilterPill`, `FleetMachineRow`, `WorkspaceHeaderIconButton`, and the `GoatRoster*` and
  `GoatFaceChoice` primitives. The compact shell and A1 rail use the Bots title and state hooks;
  the adaptive test harness mounts the new screen API. The pairing hook uses A5's Add Environment route.
  The GoatBot and Manage Machines callbacks remain intentionally unwired per the worker brief.
  The live unbound client still lacks roster subscription/selection/retry/create, avatar actions,
  and model configuration (`apps/mobile/src/features/workspace/BotsTabScreen.tsx:406,433-444`,
  `apps/mobile/src/features/goat-bot/MobileBotCreationForm.tsx:60`,
  `apps/mobile/src/features/workspace/BotsTabNewBotSheet.tsx:17-20`,
  `apps/mobile/src/features/goat-bot/MobileNewBotModel.tsx:152`). Avatar-photo retrieval is not
  exposed by this shape-oriented seam (`apps/mobile/src/features/goat-bot/MobileBotRosterNativeView.tsx:128-181`).
  NOT RUN: emulator/device UI (forbidden by the worker brief), live-host behavior (unbound client),
  independent review (reserved to the lead), and the opt-in Wave 12G headless render.
- 2026-12-19: follow-on navigation and fleet parity: merged Android trunk `24a069cba7` and
  cherry-picked the Library observable fleet store `ce65f47564`; its Library screen hunk belongs
  to the separate Library lane, so this branch kept the trunk screen. Bot detail, machine settings,
  and pairing use the registered RN destinations and hide unavailable entry points. Fleet rows carry
  six status values, a separate Hub badge, status colors and pin-slash, and the needs-you dot anchors
  to the face. The unbound client has no hub-promotion implementation. RN pairing calls at
  `apps/mobile/src/features/workspace/BotsTabScreen.tsx:640,771,939,966` supply no intent params.
  Red-first compilation exposed the missing navigation and recovery gates and fleet status field.
  At `16c5e3bd17`, the Debug and Release suites each ran 692 tests, 0 failures and one existing opt-in
  Wave 12G render skipped; Debug assembly and six selected headless tests passed. All 18 in-shell
  Light/Dark Bots renders were inspected. The shell was subsequently changed to obtain the navigator
  from `LocalGoatNavigator`; at `ec10a1261a` the full gate passed again: Debug and Release each
  ran 692 tests with 0 failures and the same one opt-in skip, Debug assembly passed, and six selected
  contact-sheet tests passed with 0 failures or skips. All 18 fresh Light/Dark in-shell PNGs under
  `apps/mobile-android/app/build/outputs/a2-bots/` were inspected. The changed files are under 600
  lines; `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` reported 0 findings.
  NOT RUN: emulator/device UI (worker brief forbids an emulator), live host, independent review
  (the lead owns it), and the opt-in Wave 12G render.
- 2026-12-19: review repair plan: share serialized fleet state across preference-backed consumers;
  carry create results to the Thread route on a different target machine; preserve failed-roster
  member alerts through the Compose interaction gate; close a sheet when its origin roster changes
  and reuse localized sync copy. Each finding gets a red-first regression and a separate commit.
  NOT RUN: repair tests, full gate, discipline check and refreshed headless captures.
- 2026-12-19: fleet review regression: a standalone JUnit run against the existing compiled store
  failed `expected:<one> but was:<null>` for the second consumer; compiling the updated store and
  rerunning the same test passed (1 test). Stores sharing preferences now share one flow and serialize
  writes; Bots observes the flow. NOT RUN: Gradle focused test and full integrated gate on this change.
- 2026-12-19: cross-machine creation regression failed compilation against the previous seam:
  `no parameter with name 'onOpenThread'` and `no parameter with name 'sessionThreadId'`.
  Creation now returns a bot id and session thread id, with the target route gated independently.
  NOT RUN: Android Gradle test and final integrated gate for this change.
- 2026-12-19: sheet-origin regression failed before the fix (`expected null, but was host-mac-lan`)
  and passed after it (standalone JUnit, 1 test). The localized-refresh source check failed on
  the hardcoded English notice and now passes for all existing locale resource files. The real
  Korean Compose regression remains queued. NOT RUN: Android Gradle gate and final captures.
- 2026-12-19: the failed-roster Robolectric Compose regression failed at the UI gate with
  `No clickable node labelled 'Open Helper. Member bot'`; after the fix the standalone
  Robolectric run passed (1 test). Rows are interactive outside display-only refresh, while
  members whose missing session has a roster error can alert without a GoatBot destination.
  NOT RUN: wrapper-driven Gradle gate, final headless capture and final discipline check.
- 2026-12-19: Korean localization also passed a standalone Robolectric Compose run (2 tests).
  Its focused content test renders the notice text directly; the delayed container remains
  covered by the final headless walk. NOT RUN: wrapper-driven full gate and final-head captures.
- 2026-12-19: standalone native-graphics Robolectric contact-sheet walk passed (1 test), and all
  18 Light/Dark Bots images were inspected: populated, expanded, fleet sheet, creation alert and
  sheet, offline, single bot, pairing and pending. The failed-roster UI test also verifies that
  an unrelated GoatBot tap remains unavailable while the member error alert is reachable.
  NOT RUN: wrapper-driven full gate and device/live-host tests.
- 2026-12-19: verification at `39b4b342e9`: the locked Gradle gate
  `:app:testPreviewDebugUnitTest :app:testPreviewReleaseUnitTest :app:assemblePreviewDebug`
  exited 0; Debug and Release each reported 698 tests, 0 failures, 0 errors and 1 existing opt-in
  Wave12G render skip. Focused fleet ran 7 tests; selected contact-sheet tests ran 4, all green.
  The 18 fresh `app/build/outputs/a2-bots/` Light/Dark renders were inspected. All files changed by
  the repair are below 600 lines; `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`
  exited 0 with 0 findings. The Gradle daemon was stopped. NOT RUN: the opt-in Wave12G render,
  emulator/device UI (worker brief forbids it), live host, and independent review (lead owns it).
- 2026-12-19: review follow-up plan: register each preview-created bot session with its
  target machine and title, then keep fleet selection holders alive for their storage identity.
  Verify each regression red-first, commit each fix separately, merge the Android trunk while
  retaining its shell, and rerun the full preview gate, discipline check and in-shell renders.
  The Thread destination currently discards the environment ID when opening its detail screen;
  that cross-lane limitation remains for the destination owner.
  NOT RUN: follow-up regression runs, merged-head gate and screenshots.
- 2026-12-19: preview cross-machine regression first failed with
  `expected:<Remote helper> but was:<New thread>`; the focused rerun passed after session
  registration in `181ab71770`. Fleet flow retention first failed with
  `expected:<new-machine> but was:<null>` after GC; the focused suite passed after `4d7f922848`.
  Merged Android trunk `c711dea5a4` in `feb1c23a34`, keeping the trunk usage store and Bots seam.
  The merged-tree `:app:contactSheetPreviewDebug --tests si.goat.mobile.contactsheet.BotsContactSheetTest`
  passed (1 test); all 18 in-shell Light/Dark Bots images were inspected. The discipline check
  reported 0 findings and changed Kotlin files are below 600 lines (maximum 571).
  NOT RUN: merged-tree full Debug/Release unit suites, Debug assembly, device and live-host UI.
- 2026-12-19: merged-tree full gate `:app:testPreviewDebugUnitTest
  :app:testPreviewReleaseUnitTest :app:assemblePreviewDebug` exited 0. Each unit task reported
  760 tests, 0 failures, 0 errors and 1 existing opt-in Wave12G render skip. The separate
  Bots contact-sheet task passed 1 test with no skips and generated 18 inspected images.
  NOT RUN: the opt-in Wave12G render, emulator/device UI (worker brief forbids it), live-host
  behavior (unbound client) and independent review (lead owns it).
- 2026-12-19: trunk advanced during verification; merged `d8123ac490` in `6f6f05bc65`,
  preserving its shared component changes. The locked full gate exited 0: Debug and Release
  each reported 756 tests, 0 failures, 0 errors and 1 existing opt-in Wave12G skip; Debug
  assembly succeeded. `:app:contactSheetPreviewDebug --tests
  si.goat.mobile.contactsheet.BotsContactSheetTest` passed 1 test with no skips, and all 18
  regenerated Light/Dark in-shell images were inspected. Changed Kotlin files peak at 571 lines.
  NOT RUN: the opt-in Wave12G render, emulator/device UI, live host, and independent review.
- 2026-12-19: merged subsequent trunk `d540490afb` in `f67087326b`; the full locked gate
  exited 0 with 799 tests per Debug/Release suite, 0 failures, 0 errors and 1 existing opt-in
  Wave12G skip per suite, plus successful Debug assembly. The Bots contact-sheet task passed
  1 test with 0 skips; all 18 regenerated Light/Dark in-shell images were inspected. The
  discipline check against the merged trunk reported 0 findings. NOT RUN: the opt-in Wave12G
  render, emulator/device UI, live host, and independent review.
- 2026-12-19: merge plan: integrate Android trunk `866c382c38`, retain the trunk's
  registered GOAT Bot and pull-request destinations, and preserve the Bots roster and fleet seams.
  A demo-shell contact-sheet test taps a bot, checks the route and rendered GOAT Bot screen, and
  captures Light and Dark. The three Debug flavor suites, contact sheets, assembly and discipline
  check are the final gates. NOT RUN: those gates and the new capture at the time of this entry.
- 2026-12-19: merged trunk `866c382c38cb080acd097bc4e2a77d7525885acb` as `d4f496ae40`;
  the preview client keeps the roster/fleet seam plus the trunk's pull-request, settings and GOAT Bot
  services. Demo shell contact-sheet test taps Android Release Bot and verifies `GoatRoute.GoatBot`
  with the existing-session null environment, then displays its chat. An initial assertion expected a
  machine ID and failed; `23d1dc5c26` corrected the expected RN route. The initial parallel gate also
  hit Kotlin compiler `OutOfMemoryError`; the `--no-parallel` retry succeeded on `23d1dc5c26`:
  Dev, Preview and Production Debug each reported 1034 tests, 0 failures/errors, 6 opt-in render skips;
  `contactSheetPreviewDebug` reported 39 tests, 0 failures/errors/skips; preview assembly succeeded.
  All 20 Light/Dark Bots renders, including the opened GOAT Bot chat pair, were inspected.
  `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD` reported 0 findings;
  changed Kotlin files peak at 586 lines. NOT RUN: the six opt-in render tests per flavor, emulator UI,
  live host and independent review (lead owns it).
- 2026-12-19: N10-103/104 follow-up: test a shared fleet selection cleared by a second
  consumer, and compare the final roster row and pin against the shell's floating control.
  The N10-104 Robolectric baseline failed: row bottom 797 dp and pin bottom 783 dp exceeded
  the floating control top at 739 dp. The compact shell reserves its bottom bar separately;
  its 56 dp floating button and 16 dp gap require scroll clearance above that bar.
  N10-103 red run: expected the default roster machine after another consumer chose All,
  but the roster still reported the previously selected machine (1 test failed).
  The first combined gate's contact-sheet task ran 40 tests with 1 failure: a prior test's
  Threads window remained visible in the new geometry test. Clearing old windows did not
  resolve the full-suite failure, so the geometry assertion now runs in the existing in-shell
  render test after expanding and fully scrolling the roster. The gate is rerun with `--no-parallel`.
  The focused Bots state suite passed 14 tests with no failures or skips. The in-shell render
  test passed in Light and Dark, including the last-row and pin clearance assertion; all 20
  generated Bots images were inspected. The discipline check reported 0 findings.
  The final locked `--no-parallel` gate exited 0: Dev, Preview and Production Debug each
  reported 1,035 tests, 0 failures, 0 errors and 6 opt-in skips; Dev and Production were
  up-to-date from the preceding run. Contact sheets ran 39 tests with no failures or skips,
  and Preview Debug assembly succeeded. All 20 regenerated images were inspected.
  NOT RUN: the six opt-in render tests per flavor, emulator/device and live-host tests.
- 2026-12-20: merged Android trunk `e04c94bd3f` as `def950f6d8`, retaining its voice and
  artifact overlays and delegated preview services while reapplying Bots hooks. Removed obsolete
  quick-prompt overrides from the live and cutover clients; their integration test now checks bot
  thread creation. Added a shell-scoped composition local for the fleet store in `29f6a11e0e`.
  A red-first New bot capability test is queued through the lane Gradle wrapper.
  NOT RUN: merged-head compilation, capability implementation, final flavor gates, discipline
  check, refreshed screenshots, and live-host/device tests.
- 2026-12-20: N18-304 now supplies a single shell-scoped `LocalFleetSelectionStore` and Bots
  consumes it; a Robolectric test checks the provider across recomposition. N10-102 adds
  capability-gated profile options, a preview model and avatar service, image bytes via the
  client seam, and RN locale strings. A standalone red compile against prior build outputs
  failed on unresolved `BotCreationCapabilities`, `BotCreationProfile`, `botCreationModels`,
  `generateBotAvatar` and `avatarImageUrl`. A subsequent standalone Compose/Kotlin compile of
  the changed UI and core seams succeeded against prior build outputs; it is not a merged-tree gate.
  NOT RUN: wrapper-driven merged-tree tests, all-flavor gate, final renders and inspection,
  discipline check, emulator/device, live-host behavior, and independent review.
- 2026-12-20: standalone `PreviewBotCreationTest` compiled and ran two JUnit tests with zero
  failures, checking the generated PNG and upload validation. A standalone compile of the
  changed Compose and core seam files succeeded against previous build outputs. An attempted
  standalone compile of the merged preview client could not resolve newer trunk-only classes
  absent from those outputs; it does not establish whether the merged client compiles.
  The wrapper-driven test and final flavor gate remain pending. NOT RUN: merged-tree Gradle
  verification, complete UI test/captures, final discipline check, device and live-host checks.
