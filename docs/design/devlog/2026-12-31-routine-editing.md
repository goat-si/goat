# Editing an existing routine

## Goal and audit

Issue #8123 reported that an existing routine could only be run, paused or deleted.
At `bb7743ebc17a5aca5dfbb3517fb565afcf903f06`, the grouped list and selected detail
both use `apps/web/src/settings/RoutinesSettingsPage.tsx:240-276`.
The update adapter at `apps/web/src/settings/routines/hostAdapter.ts:458-496`
sent bot, notification and pre-check fields only.

| Layer | Evidence at the base | Decision |
|---|---|---|
| Storage | `crates/goat2-host-ports/src/scheduled_tasks/edit.rs:215-238,426-484` | Updating one record preserves run history. Omit enabled, untouched triggers and run windows. |
| Host | `crates/goat2-contracts/src/subscribe/client_frame_remote_access.rs:84-140`, `crates/goat2-host-core/src/core/commands/execute_11_13.rs:130-218` | Use the existing partial update. The remote guard in `crates/goat2-host-peer/src/remote_settings.rs:470-483` keeps event configuration local. |
| Client | `packages/goat2-client/src/wire.ts:23-25`, `apps/web/src/settings/routines/computerRoutines.ts:75-79,117-120` | Keep the task’s machine and ID, encode changed fields and read the returned task. |
| Web and desktop | `apps/web/src/settings/routines/RoutineRowCard.tsx:309-346`, `apps/web/src/slot-features/bot-inspector/BotOverviewRoutines.tsx:285-349` | Open the same form from either row. Keep the edit separate from unfinished creation. Cancel discards it, a failed save leaves it open. |

GOAT 1 evidence and the adapted behavior are in [Provenance](../../PROVENANCE.md#routine-editing-2026-12-31).
The Bot inspector defers its Routines section to stay within the existing feature budget.
The editor uses the app dialog, monochrome actions, the row's original action order, the shared
trigger controls and a single column at phone width. Its signing key field never receives stored values.

## Observed checks on the working tree

- Red on the base with the regression edits. `pnpm --filter @goat2/web test src/settings/routines/RoutinesComputers.test.tsx` failed on two missing Edit buttons (23 passed).
  `pnpm --filter @goat2/web test src/slot-features/bot-inspector/BotOverviewRoutines.test.tsx` failed on the missing bot action (20 passed).
- Green after wiring. The affected routine, bot inspector, draft and entry isolation suites passed 351 tests.
  The two routine browser suites passed 5 tests. The desktop boot and preload suite passed 6 tests.
- Built `goat2-host` and used a scratch data directory and the scripted engine. Through the web client,
  changed a paused, previously run task from a two-hour interval to Friday at 16:30, with a new title and prompt.
  Reopening the SQLite store after a host restart returned the same task ID, successful run ID, count of one and disabled state.
  Changing a bot's weekday time to 08:30 from its inspector preserved the enabled state and notification policy.
- The exact-head review, final gate results and Light and Dark captures belong to the Stage 1 PR.

## Review and follow-up verification

Review of `6de474d45d1` found two ways to lose data when editing and two webhook round-trip bugs.
The regression cases failed before repair. The page now owns the editor independently of the list,
and the original account stays attached to an unchanged event source. A webhook edit preserves
conditions outside the text builder and the exact custom signature prefix. The workspace supplies
the deferred editor through the inspector slot. No feature boundary, compilation or size limit changed.

Review of `648805dfe9f` found that a host disconnect remounted the page, comma-bearing
webhook list items changed during an unrelated edit and existing email file rules needed an
exception to the new-sender requirement. All three failed in the focused run (3 failed, 37 passed).
The page now resets on computer selection, holds the draft through reconnect and blocks offline writes.
The editor retains non-representable filters unchanged and permits a file rule only for its existing source.
Two additional failures covered offline saves in the bot inspector and sidecar or connector filters.
After those fixes the three affected suites passed 61 tests. The permission and transport contracts are unchanged.

Review of `266361205ca` reproduced a failed reconnect read that removed the bot editor and a
file-backed email source accepting inline changes the host would ignore. The dialog now outlives
list refreshes and completed rows, with retry and a check that the task still belongs to this bot.
The email form requires senders to replace a file rule. The focused edit suites went from two
failures to 61 passes, including a separate regression for webhook paths outside the text builder.
The retained tests extend three suites for distinct UI entry points, trigger validation and host responses.
At this revision Web UI testing also confirmed that interrupting the link disabled Save, reconnecting
restored it with the draft intact and saving preserved the paused routine's original run.

At `fc9c9857d81` the independent review found two remaining app-event cases. The editor now
shows one item per line for lists containing literal commas. Switching a source with payload
filters requires choosing whether to keep or remove the displayed filters. A real interrupted
WebSocket connection also replaced the entire bot inspector. Its open task ID and non-secret
form fields now survive in the owner's existing memory-only draft store, scoped by machine,
bot thread and task. Cancel and save clear the draft. The credential field is component state only.
A failing remount regression and filter tests now pass in the focused run (63 tests across three suites).

The production build of `d8fbdf33a9a` kept the bot edit across a WebSocket interruption.
Saving the recovered draft changed the weekday time to 09:15 with notifications and enabled
state intact. The review found an app event race while loading the connection catalog.
The new pending-read test failed before repair and passed with the trigger fields disabled until
the catalog is ready. Selecting the original connection restores its event type.

## Native follow-up

At the same base, scheduled tasks already edit through
`apps/mobile-ios/Sources/Features/Settings/LiveGoatCoreClient+ScheduledTasks.swift:176-217`
and `apps/mobile-android/app/src/main/java/si/goat/mobile/features/settings/LiveSettingsSuiteTasksAndDetail.kt:346-361`.
Native bot shortcuts still need a direct handoff to the selected task. The iOS shortcut opens the list,
and Android's live bot rows can lack the edit context. App-event and webhook authoring also has native limits.
Keep those changes with paired iOS and Android verification and screenshots in a separate native change.

NOT RUN: Native builds and device tests, packaged Electron, cross-machine live testing and release CI.
