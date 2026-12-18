# Wave 6A Bundle D — mobile status hues, single marks, flat inner layers and one control grammar (`PHIL-01`..`PHIL-05`, `INV-08`)

## Goal

Fix rows D1-D8 of `docs/design/devlog/2026-12-18-goat-design-philosophy-full-audit.md` on the phone: the main thread list
stops shouting status in green, indigo and fuchsia, chosen rows are marked once, inner layers stop being second
bordered cards, a Settings section keeps one control grammar, and the Android branch sheet keeps its shape while
branches load.

## Baseline

- Base: `origin/goat2` `0bf5b9d895d` (observed with `git rev-parse origin/goat2` on 2026-12-18).
- Four files live in neighbouring folders, not where the lane brief named them:
  `apps/mobile/src/features/threads/thread-list-v2-row-meta.tsx` (and `thread-list-v2-items.tsx`),
  `features/settings/MemoryV2Screen.tsx`, `features/workspace/InboxTabScreen.tsx` and
  `features/library/HostMemoryBrowser.tsx`. `row-meta.tsx` in the brief is `thread-list-v2-row-meta.tsx`.

## Changes

| Row | File | Before | After |
|---|---|---|---|
| D1 (P1) | `threads/thread-list-v2-row-meta.tsx`, `thread-list-v2-items.tsx` | unread finished rows show a green check-circle "Done" | `DONE_STATUS_LABEL` removed. An unread finished row has a weight-600 title (`font-goat-semibold`) and nothing else, like the web sidebar (`apps/web/src/components/sidebar/SidebarThreadRow.test.tsx` unread case). VoiceOver still hears "Unread" in the row label. |
| D2 (P1) | `threads/thread-list-v2-row-meta.tsx` | `Input` indigo, `Request` fuchsia | both use `text-focus` / `accent-focus`, the mobile token with the stock values of `--signal-needs` (`#115EA6` / `#83C1FF`, `DESIGN.md` §2.2). `Approval`/`Limited` keep warning, `Failed` keeps danger red. |
| D3 | `fleet/FleetSwitcherSheet.tsx` | selected machine and "All machines": border, fill and checkmark | fill only (`bg-grouped-card`), no border, no checkmark |
| D4 | `settings/MemoryV2Screen.tsx`, new `settings/components/SettingsMenuChoiceRow.tsx` | switch, segmented pill, switch in "Memory & retention" | "Keep daily notes" is a row with the current value that opens the native menu (the flat menu carries the checkmark, `DESIGN.md` §5.1). Read-only hosts get the same row without a tap target. |
| D5 | `threads/git/GitBranchesSheet.tsx` | Android override `sheetAllowedDetents: "fitToContents"` and a `maxHeight` style, so the sheet grew as branches loaded | the override is gone; the route's `formSheetDetents(0.55)` (Android `[0.55, 0.92]`, corner radius 28 from `ANDROID_FORM_SHEET_OPTIONS`) size the sheet and the branch list scrolls inside it. iOS layout is unchanged. |
| D6 | `workspace/InboxTabScreen.tsx` | approval detail in a bordered `rounded-2xl` card inside the machine group card | borderless recessed tray (`rounded-xl bg-screen`), still selectable mono text |
| D7 | `home/MobileThreadGroupsSection.tsx` | raised member cards and a bordered Board pill inside the group card | flat member rows, Board and Force stop borderless at rest with the pressed tint, Board keeps its filled open state |
| D8 | `library/HostMemoryBrowser.tsx` | a rule under every folder and file row | spacing and a rounded pressed tint, no per-row rule |

## Decisions

- `Failed` stays danger red on the thread list. The audit row D2 asks for neutral ink, but the lane brief keeps red
  where a real failure needs it, and Bundle A (`2026-12-18-wave6a-bundle-a-status-hues.md`) kept web failures red the same way.
- `Approval` keeps its warning hue. D2 names only `Input` and `Request`, approval is a permission prompt, and
  Bundle A kept the composer approval shield on `--signal-warning`.
- The retention menu row lives in its own small component so `MemoryV2Screen.tsx` gets shorter. It uses a plain
  `Pressable` with `ListRowLayout`, the pattern of `SelectRow` in `ScheduledTaskFormFields.tsx`.
- The memory test harness (`src/testing/memoryNativeHarness.tsx`) now stubs `AppSymbol`, because the new row draws a
  native chevron.

## Verification

Filled in on the final head; see the PR description for the run on that head.
