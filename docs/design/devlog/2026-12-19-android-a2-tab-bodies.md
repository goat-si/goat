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
