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
| D3 | `fleet/FleetSwitcherSheet.tsx` | selected machine and "All machines": border, fill and checkmark | one selected-row fill, `bg-thread-selected` (`#ffffff` light, `#2c3038` dark in the stock palette), the fill the thread list, model picker, file tree and PR list use for a selected row. No border, no checkmark. `bg-subtle-strong` (the C-Gate suggestion) is `#eff1f5` on the `#f1f2f4` light sheet and vanished on the simulator. |
| D4 | `settings/MemoryV2Screen.tsx`, new `settings/components/SettingsMenuChoiceRow.tsx` | switch, segmented pill, switch in "Memory & retention" | "Keep daily notes" is a row with the current value that opens the native menu (the flat menu carries the checkmark, `DESIGN.md` §5.1). Read-only hosts get the same row without a tap target. |
| D5 | `threads/git/GitBranchesSheet.tsx` | Android override `sheetAllowedDetents: "fitToContents"` and a `maxHeight` style, so the sheet grew as branches loaded | the override is gone; the route's `formSheetDetents(0.55)` (Android `[0.55, 0.92]`, corner radius 28 from `ANDROID_FORM_SHEET_OPTIONS`) size the sheet and the branch list scrolls inside it. iOS layout is unchanged. |
| D6 | `workspace/InboxTabScreen.tsx` | approval detail in a bordered `rounded-2xl` card inside the machine group card | borderless recessed tray (`rounded-xl bg-screen`), still selectable mono text |
| D7 | `home/MobileThreadGroupsSection.tsx` | raised member cards and a bordered Board pill inside the group card | flat member rows with a rounded pressed tint on the open-thread target, Board and Force stop borderless at rest with the pressed tint, Board keeps its filled open state |
| D8 | `library/HostMemoryBrowser.tsx` | a rule under every folder and file row | spacing and a rounded pressed tint, no per-row rule |

## Decisions

- `Failed` stays danger red on the thread list. The audit row D2 and `DESIGN.md` §1.2 item 1 ask for neutral ink,
  but the lane brief keeps red where a real failure needs it, Bundle A kept web failures red the same way, and the
  mobile `failed` row status exists only while the failure is unread (a seen failure becomes `ready`), which is the
  GOAT 1 destructive "Failed" mark that reading clears (`docs/parity/failed-marks.md`). Owner decision left open: whether
  §1.2 item 1 should name the unread-failure mark as an exception.
- `text-focus` is the theme accent. In the stock palette it equals `--signal-needs`, but other palettes tint it
  (Grove green, Ember rust, Iris purple), so in Grove `Input`/`Request` read green. Accepted for this bundle: mobile has no
  separate needs-you token and already uses `text-focus` for needs-you (`board/MobileBoardOverview.tsx`,
  `workspace/ThreadsTabDemoView.tsx`). A dedicated token is a follow-up.
- `Approval` keeps its warning hue. D2 names only `Input` and `Request`, approval is a permission prompt, and
  Bundle A kept the composer approval shield on `--signal-warning`.
- The retention menu row lives in its own small component so `MemoryV2Screen.tsx` gets shorter. It uses a plain
  `Pressable` with `ListRowLayout`, the pattern of `SelectRow` in `ScheduledTaskFormFields.tsx`.
- The memory route tests that render Settings > Memory stub `AppSymbol` locally, because the new row draws a native chevron.
  A stub in the shared `src/testing/memoryNativeHarness.tsx` was tried first and overrode the `AppSymbol` mocks of 3 other test
  files (thread work log, subagent row, browser float), so it was removed.

## Differences from GOAT 1 (`916b5ccc1b2`)

- Unread finished rows showed a "Done" word and green check-circle (`apps/mobile/src/features/threads/thread-list-v2-row-meta.tsx:62-67`,
  `thread-list-v2-items.tsx:474`) and no title weight change. GOAT 2 shows only the weight-600 title, as `INV-08` intends.
- `Input` and `Request` had distinct hues (`:28-35`). They now share the needs-you hue and differ by word and icon.
- The Android branch sheet sized itself to its content up to 92% (`git/GitBranchesSheet.tsx:84-109`). It now opens at the
  route's 55% detent and can be pulled to 92%; a short list gets a sheet with empty space below it.
- The Fleet switcher, Memory settings, Inbox, home thread groups and host memory browser do not exist in GOAT 1.

## Verification

App code is final at `d6845799a6d`. The commit that adds this section changes only this file.

- Red first: on the base source, the new and changed assertions fail in all 8 touched test files: thread list Done/hues,
  Fleet border/checkmark, thread groups, Library rows, Inbox tray, Git sheet `fitToContents`, Memory segmented
  control, route retention button. With the change they pass. The retention busy-guard test is a pin, and the base passes it
  too.
- `vp test run --project unit --project react --maxWorkers=4` in `apps/mobile` (the whole mobile suite, which includes
  `colorClassCoverage.test.ts` and `nativeHeaderTopInset.test.ts`): 1225 files, 12185 passed, 1 skipped, exit 0.
- `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`: exit 0.
- `node scripts/check-discipline.ts 0bf5b9d895d HEAD` (the merge base): 0 findings. `origin/goat2` moved during the run, and the
  branch merges into the new tip without conflict (`git merge-tree`).
- Release Hermes simulator build of the Dev variant (`main.jsbundle`: Hermes bytecode v99) with the dev-channel Pen
  framework and the goat-pen-rs iOS artifacts, `-jobs 3`, on `iPhone 17e`. The phone was paired to a scratch seeded GOAT Dev
  host (`scripts/mobile-paired-e2e.ts --udid … --host-bin <GOAT 2 Nightly 20261218.1 goat2-host>`). The installed
  `~/.local/bin/goat2-host` was older than the harness and refused the `lanConnections` setting. Past splash into the live UI.
  Light and Dark screenshots at the untouched resting position: thread list (D1), Fleet switcher (D3), Settings > Memory > Configure
  and its retention menu (D4), and Library memory (D8). They are attached to the PR, and none is committed.
- Phone Use drove every step. Files were saved with `xcrun simctl io … screenshot` as a reported fallback, because
  `device.screenshot` returns the image without a file. Raw-coordinate swipes were refused by the phone policy guard, so the
  list was not scrolled.
- Seen on the simulator and outside this PR: after switching Light to Dark inside the running app, the thread list header,
  chips and folder labels kept Light ink until the app restarted.
- NOT RUN: Android emulator (D5 is Android-only; Android builds run on lidge only). D5 is covered by
  `GitBranchesSheet.test.tsx` on the Android path. NOT RUN on the simulator: D2 (the seeded host has no `Input`/`Request`
  rows), D6 (no pending approval in the seed) and D7 (no thread groups in the seed). Their unit tests cover them.

## Review

Independent C-Gate of `66613b42c9d`: Codex `gpt-6.3-astra` (high) `VERDICT: PASS` and Codex `anthropic/claude-opus-5-5` (high)
`VERDICT: PASS`, 0 P0, 0 P1. Fixed forward in later commits: the Fleet selected fill contrast (P2, with `bg-thread-selected` after the
simulator showed the suggested `bg-subtle-strong` invisible in Light), the Android menu row's disabled
state for TalkBack (P2), a read-only retention assertion, scroll-container and busy-guard tests, and the group row pressed tint
(P3). Recorded above instead of changed: the theme-accent tint of `text-focus`, the red `Failed` decision, and the trailing value
position of the menu row on Android (it matches the read-only row in the same section).
