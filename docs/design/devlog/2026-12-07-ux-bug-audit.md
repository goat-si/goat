# UX bug audit (goat2_ux_bug_audit)

## Goal
A severity-ordered ledger of UX bugs a person sees in the GOAT 2 web and desktop renderer, with the safe UI-only
ones fixed in small PRs and the rest handed to the coordinator. Plan: [ux-bug-audit-plan.md](../ux-bug-audit-plan.md)
(terra plan review: round 1 FAIL on four P1s, round 2 PASS at `974cb6807d`).

## Baseline & Audit Evidence
Baseline `48779df28a` (goat2), 2026-12-07. Observed: fake-host captures (`/?fake=<scene>`) with Playwright 1.65
chromium in Light and Dark at 1440, 1024, 768 and 390 px, English and Korean (Korean chosen in Settings > General >
Language; a `ko-KR` browser alone stays English, see R2), axe-core 4 (WCAG 2.2 A/AA tags) per scene. Lead audit of
sidebar, rail and topbar; terra audits per surface: U2 composer and thread, U3 Settings, Update dialog and onboarding,
U4 panels, terminal and Fleet, U5 copy and states. Every unit returned a partial matrix (listed under NOT RUN).
Screenshots stay outside the repository; PR screenshots are on `pr-assets` under `pr/<number>/`.

Dropped as fake-host artifacts: the "Demo" tag contrast; three spinning-looking rings in the project popover (static
CPU / memory / disk load rings, `ThreadDetailsTelemetry.tsx:299-325`); "Project details unavailable" on `1NEM-1`
(scene names a project the fake fleet does not seed); "Working for 48h" (fixed test clock).

## Ledger
Severity: S1 blocks a task or fails WCAG 2.2 A/AA, S2 clearly wrong and common, S3 minor, S4 polish.
Disposition: fixed (PR, squash), open (fix in progress), report (product decision or not UI, for the coordinator).

| ID | Sev | Where | What a person sees | Why wrong | Source | Disposition |
|---|---|---|---|---|---|---|
| F1 | S1 | Sidebar and right-panel splitters while typing (owner report) | The split stops following the pointer until typing stops | Each drag frame rewrote an inherited custom property, restyling the whole app (594 of 602 elements per frame) while keystrokes compete for the main thread | `SidebarResizeHandle.tsx:50`, `useResizableWidth.ts:82` | fixed #4137 `285ce85b28` |
| F2 | S1 | Thread timeline, Light and Dark | "Working for …" and tool lines at 3.69:1 / 4.26:1 | WCAG 1.4.3 | `WorkLog.tsx:81`, `TimelineWorkGroupRows.tsx:362` (85% opacity, as GOAT 1) | fixed #4132 `1b19b5160e` |
| F3 | S1 | Planned badge (Machines, Files, right panel) | 10.5px text at 4.48:1 | WCAG 1.4.3, DESIGN.md 12px floor | `planned/Planned.tsx:38` | fixed #4138 `3038d135f1` |
| F4 | S1 | Decision card in the composer dock | Dismiss (x) is a button nested inside the collapse button | WCAG 4.1.2 (axe nested-interactive) | `ComposerPendingUserInputPanel.tsx:203-258` (as GOAT 1) | fixed #4144 `6cffaba40a` |
| F5 | S1 | Right panel tabs | Close button nested inside role=tab | WCAG 4.1.2 (nested-interactive, aria-required-children) | `RightPanelTab.tsx:501,523`, `RightPanelTabs.tsx:832` | fixed #4144 (close and audio are aria-hidden mouse controls; Delete closes, see R14) |
| F6 | S1 | Terminal floating actions and sidebar header | Split / new / close / move are 21x21 px | WCAG 2.5.8 | `ThreadTerminalDrawer.tsx:1678-1792`, `terminalMove.tsx:129-135` | fixed #4140 `e1d54d086d` |
| F7 | S1 | Settings > Providers refresh | Shows "Checked just now", named "Check all providers again" | WCAG 2.5.3 | `ProvidersMode.tsx:195-199` | fixed #4140 |
| F8 | S2 | Worktree restore banner at 390 / 768 | Explanation squeezed to a 38 px column (245 px at 768) | Unreadable recovery state (UX-STATE-01) | `WorkspaceRestoreBanner.tsx:157` | fixed #4140 |
| F9 | S2 | Thread timeline in any non-English language | "Working for", "Compacting for", "Setting up worktree…" in English | Untranslated UI | `TimelineWorkGroupRows.tsx:349-424` | fixed #4132 |
| F10 | S2 | Settings > General > Snooze, Korean | "This evening", "Tomorrow", "Next week" in English | Regression from GOAT 1 (`useSnoozePresetLabel.ts:40-56`) | `generalSnoozePrefs.ts:289-303` | fixed #4139 `d5d5abdb4d` |
| F11 | S2 | Decision dock, sidebar header, background banner, Korean | "Submit answer", "New chat", "Priority (5)", "Show", "Stop" in English | Untranslated UI | `ComposerPrimaryActions.tsx:69-84`, `SidebarThreadHeader.tsx:51`, `SidebarPriorityHeader.tsx:23`, `ThreadActivityBanners.tsx:278-301` | fixed #4139 |
| F12 | S1 | Settings > Storage > Worktree cleanup preview on a busy host (owner report) | "Clean up now" shows stacked "Could not start worktree cleanup — No answer from the host yet" toasts; each click queues another full run | The host answers a confirm after the whole run, past the client's 15 s bound; the button stays enabled | `host/client.ts` (`respondWorktreeCleanupPreview`), `components/settings/WorktreeCleanupPreviewPanel.tsx:53-64` | fixed #4166 `046485fd11` (confirm kept pending while connected, "Cleaning up…" disabled across remounts); host follow-up H1 |
| F13 | S2 | Settings > Storage > Cleanup > Delete now on a busy host | After 15 s the run reports a failure and the button comes back mid-run; another click queues another run | Same as F12 for `run_storage_cleanup` | `seam/goat2/storageSettingsHost.ts:99` | fixed #4171 `f7428782b9` (also the #4166 review P2: a late answer from a replaced client no longer clears a newer "Cleaning up…"); leaving and reopening Storage mid-run still forgets "Deleting…" (component state, as GOAT 1 `StorageSettings.tsx:388`), covered by H1's run feed |
| H1 | S2 | Worktree cleanup confirm, every client | A confirm blocks its command slot for the whole run and reports nothing until the end | The host runs scan and moves inside the confirm's reply | `crates/goat2-host-core` `worktree/cleanup_run.rs` (`respond_and_publish`) | owned by lane WC (`goat2_worktree_cleanup_async`, 2026-12-07): the host answers within ~1 s with a run id and streams `storage_cleanup_run` progress; WC also wires the run state into the client, fake host, seam and both buttons ("Cleaning up… N of M checked") |
| R1 | S2 | Thread timeline, any non-English language | Work summaries ("Used 1 tool, changed 1 file, and ran 2 commands", "Running bun") stay English | Untranslated, but built as English grammar by GOAT 1's client runtime | `client-runtime/src/work-log/presentation.ts:726,902`, `goatToolSummary.ts:564-567` | report: needs a localization design for the phrase builder |
| R2 | S2 | First run with a Korean (or other) OS language | UI stays English; the Language row says "System default follows your browser or OS language" while showing English | Default `language: "en"` (same in GOAT 1) | `v1/packages/contracts/src/settings.ts:428` (GOAT 1 `:429`) | report: product decision on the default |
| R3 | S2 | Bot home in Korean | Was English: decision placeholder, "Details", "Yesterday" / "3:41 PM"; still English: "Waiting · …", "Asked: … · waiting", "Routine … ran" | Untranslated UI | `seam/goat2/dock/useRequestDock.tsx:889` (decodeMsg), `BackgroundWorkDetails.tsx:21-38`, `lib/format.ts:2-12`; remaining wording in `client-runtime/src/goatBot/activity.ts:77-190` and `seam/goat2/timeline/projectThread.ts:357` | first part fixed #4149 `1da163d250`; dialog title and "Started" fixed #4176 `aac9b2e43b`; rest report: client-runtime wording needs keys; the background dialog's "Background work" and "Started" also stay English (`BackgroundWorkDetails.tsx:25,42`, review P3) |
| R4 | S1 | Settings > Providers at 390 px and at 768 px (the DESIGN.md pre-ship width) | 280 px non-shrinking provider list leaves the detail a few characters wide; at 768 Dark the account email wraps one character per line and the label column squeezes the values | No narrow layout; unreadable at a required width | `ProvidersMode.tsx:118-136,192` | report: narrow Providers layout (list/detail drill-down) is a design decision; a container-width fallback (label above value under ~520 px) would fix 768 without one |
| R5 | S2 | Sidebar rows at 236 px and at 768 | Titles cut to 4-6 characters ("Revie…", "Fix fl…") beside status chips ("Needs you", "Approval") | Chip wins over the title | `SidebarThreadRow.tsx:239,635` and the bot sidebar row | report: chip vs title priority (GOAT 1 parity to check) |
| R6 | S3 | Settings > Machines, "Let other devices connect" (Planned) | "Reachable from" and route chips at 2.2-2.5:1 (60% opacity) | Contrast, but the dimming marks a not-yet-available control (WCAG exempts inactive controls) | `settings/machines/MachineControls.tsx:305-309` | report: keep dimming or show availability another way |
| R7 | S3 | Thread rows and composer | Amber "Approval" chip, amber "Full access" chip, amber restore banner fill | Hue outside FE-COLOR-RESTRAINT-01's allowed signals (needs blue, danger red) | `SidebarThreadRow.tsx` (`text-warning`), `runtimeModeConfig.ts`, `WorkspaceRestoreBanner.tsx` | report: confirm a warning signal is allowed |
| R8 | S3 | Composer while running | Filled red Stop button | DESIGN.md: primary controls are neutral ink; red is for destructive / needs repair | `ComposerPrimaryActions.tsx:172` (`bg-composer-stop`) | report |
| R9 | S3 | Terminal list with two or more terminals | Per-row close buttons are 16 px in 22 px rows | WCAG 2.5.8 | `ThreadTerminalDrawer.tsx:1247` | report: enlarging changes the row height |
| R10 | S2 | Settings > Machines at 768 | Settings nav, the 280 px machine list and the detail sit side by side; the detail is about 220 px, so labels break mid-word ("machin e", "device s") and the stat cards stack | Same three-column squeeze as R4, at the DESIGN.md pre-ship width | `settings/MachinesSettingsPage.tsx` (list column), Settings shell | report with R4: layout decision for list/detail Settings pages below ~1000 px (suggest: list above detail or a drill-down when the detail is under ~520 px) |
| R11 | S4 | Settings > General > Snooze, Korean | Time inputs read "06:00 PM" beside the preview "오후 6:00" | Mixed time formats | native time input in `GeneralSettingsScreen.tsx` | report |
| R12 | S4 | Thread header at 390, Light and Dark | A stray "/" after the logo | The project and title shrink to zero width but the `shrink-0` separator stays | `seam/goat2/ThreadHeaderBreadcrumb.tsx:19-31` | fixed #4177 `346412ca6d` (under 4rem the breadcrumb turns transparent, keeping its heading for screen readers); review P2: a parent thread button in a header that narrow is focusable but barely usable, fix forward if child threads need it there |
| R13 | S2 | Bot home at 768 with the sidebar and the right inspector both open | The chat column shrinks to about 350 px: bot names vanish beside "Needs you", the background banner loses its label, "Submit answer" overlaps the composer icons | Three panes inline at the DESIGN.md pre-ship width | bot home layout (`bot-home/`, App shell split) | report: at 768 the inspector should overlay or the sidebar collapse; layout policy decision |
| R14 | S3 | Right-panel tabs, keyboard and screen reader | Mute / unmute a playing tab has no keyboard or screen-reader path (close has Delete) | WCAG 2.1.1 for that one action; same in GOAT 1 | `seam/components/RightPanelTab.tsx` (audio button) | report: a keyboard shortcut or a menu item for mute |
| D1 | S2 | Windows (Devin sweep, nightly 20261207.2) | "Run context: This Mac", "Usage (⌘U)", "Toggle main sidebar (⌘B)" | Mac wording on Windows | `seam/goat2/environment.ts:6`, catalogs `nav.usageShortcut`, `sidebar.topBar.toggleMainSidebarTooltip`, `nav.searchCommands` | fixed #4152 `7a7400f1c9` |
| D1b | S3 | Windows and Linux | 34 catalog strings in 9 languages (onboarding, providers, storage, quit dialog, "Not found on this Mac") and 6 code strings (`host/phones.ts:17`, `seam/goat2/timeline/hostItems.ts:171,212`, `timeline/commandOutput.ts:98`, `threads/remoteReadSync.ts:117`, `DeviceSetup.tsx:136`) still say "this Mac" | Mac wording off macOS | `apps/web/src/i18n/translations/*.json` and the files listed | fixed #4162 `0f74259c97`: coordinator decision 2026-12-07 (Mac / PC / computer by the described host's platform, shortcuts by the viewer's OS); `DeviceSetup.tsx:136` is phone setup copy, left for the mobile pairing owner |
| R15 | S4 | Settings > Providers detail header after a language change | "Ready · v0.167.0 · checked just now" stays in the old language until the next render (selecting another provider shows "준비됨 · … · 방금 확인함") | Stale until re-render; changing language in Settings remounts the page, so rarely seen | `providers/view.ts:74-80` (`headerLine` via `webT`), `ProviderDetail.tsx:91` | report |
| D2 | S2 | Windows terminal (Devin) | The prompt reads `PS Microsoft.PowerShell.Core\FileSystem::\\?\C:\probe\proj>` | A `\\?\` verbatim path reaches the shell's cwd | host-side path canonicalization (not UI) | report: host / lane W |
| D3 | S2 | macOS Settings > permissions (Devin) | After "Don't Allow", Notifications shows "Granted" | The page reads the renderer's `Notification.permission` (Electron's session handler), not macOS authorization | `settings/PermissionsPage.tsx:167`, `NotificationSettingsScreen.tsx:294` | owned by lane MF (agreed 2026-12-07): needs the main process to read UNUserNotificationCenter over IPC |
| D4 | S3 | First run (Devin) | New threads start in Full access and no first-run screen says so | Full access is the decided default (docs/DECISIONS.md); only the explanation is missing | onboarding / welcome copy | report: add one line to first-run copy |
| D5 | S3 | First-run sign-in (Devin) | "GitHub sign-in is not enabled on this server yet" | Auth server configuration | auth server | report |

## Decisions
- Lead model renders and triages; terra audits per surface (read-only) and implements disjoint fix slices; each PR
  gets a light terra check on its exact head; only P0/P1 block (AGENTS.md review rules).
- Landing per the coordinator brief: PR to goat2, light check without open P0/P1 on the exact head, fast CI green on
  that head, `gh pr merge --squash --match-head-commit`.
- Lifted GOAT 1 files changed by a fix are recorded as adaptations in `scripts/v1-lift.d` and `docs/PROVENANCE.md`.
- New catalog keys instead of borrowing other screens' keys (a borrowed key read "저장하는 중..." / "Saving" for
  "Submitting").
- The reviewer host reached load ~79 on 18 cores during the audit; reviews there ran source-only and heavy runs moved to the lane machine.
- #4149 also repairs the provenance table this lane added: #4140's row had ended in a literal `\n` and a blank line split
  the table (`docs/PROVENANCE.md`, section "UX audit fixes").

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_ux_bug_audit | lane UX | plan, devlog, ledger | this branch |
| goat2_ux_fix_resize_typing | lane UX | F1 | landed `285ce85b28` (#4137, 2026-12-07) |
| goat2_ux_fix_worklog | lane UX | F2, F9 | landed `1b19b5160e` (#4132, 2026-12-07) |
| goat2_ux_fix_planned_badge | lane UX | F3 | landed `3038d135f1` (#4138, 2026-12-07) |
| goat2_ux_fix_i18n | lane UX (terra + lead) | F10, F11 | landed `d5d5abdb4d` (#4139, 2026-12-07) |
| goat2_ux_fix_targets_labels | lane UX | F6, F7, F8 | landed `e1d54d086d` (#4140, 2026-12-07) |
| goat2_ux_fix_nested_controls | lane UX (terra + lead) | F4, F5 | landed `6cffaba40a` (#4144, 2026-12-07) |
| goat2_ux_fix_i18n_2 | lane UX | R3 first part | landed `1da163d250` (#4149, 2026-12-07; Fast Rust waived: private agent-iphone deps, run 47766803719) |
| goat2_ux_fix_platform_labels | lane UX | D1 | landed `7a7400f1c9` (#4152, 2026-12-07) |
| goat2_ux_fix_machine_copy | lane UX | D1b | landed `0f74259c97` (#4162, 2026-12-07; Fast Rust waived, run 47772767323) |
| goat2_ux_fix_cleanup_run | lane UX | F12 | landed `046485fd11` (#4166, 2026-12-07; Fast Rust waived, run 47774725118) |
| goat2_ux_fix_storage_run | lane UX | F13 | landed `f7428782b9` (#4171, 2026-12-07) |
| goat2_ux_fix_i18n_3 | lane UX | R3 dialog | landed `aac9b2e43b` (#4176, 2026-12-07; Fast Rust waived, run 47777414523) |
| goat2_ux_fix_header_narrow | lane UX | R12 | landed `346412ca6d` (#4177, 2026-12-07) |

## Verification Proofs
Each fix PR carries a regression test that failed before the fix and passes after, on that PR's head:
`e2e/resize-while-typing.spec.ts` (3 failed / 3 passed), `e2e/timeline-worklog-contrast.spec.ts` (2/2) and
`threadView.i18n.test.tsx` (2 new), `e2e/planned-badge-contrast.spec.ts` (4/4), `uxLabels.i18n.test.tsx` (4) and
the snooze preview test, `e2e/ux-targets-labels.spec.ts` (4 failed / 5 passed), `e2e/nested-controls.spec.ts` (2, then 2 more for the review P2s, failed / 3 passed), `e2e/bot-home-korean.spec.ts` (1 failed / 2 passed), `e2e/platform-labels.spec.ts` (#4152: 3; #4162: Windows and Linux provider-row cases failed before, 6 passed after) and `src/i18n/machine.test.ts` (18; every machine string in 9 languages on Windows and Linux), `worktreeCleanup.browser.test.tsx` (#4166: slow host held past the command bound; failed on the owner's toast before, 6 passed after), `storageSettings.test.tsx` and `worktreeCleanup.test.ts` (#4171), `BackgroundWorkDetails.i18n.browser.test.tsx` (#4176), `e2e/thread-header-narrow.spec.ts` (#4177: 2 failed before, 4 passed after). Local gate on each head:
`pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `scripts/v1-lift.py --check`,
`scripts/check-discipline.ts`. Fast CI green on every landed head.

Pre-existing failures on this lane's Mac, identical on unmodified goat2: `e2e/baseline.spec.ts` (darwin snapshots
are mac-studio only), 20 tests in `e2e/providers.spec.ts`, `terminal-drawer.spec.ts` :94 and :424,
`boards.spec.ts` :1271 (looks for "New thread"; the button says "New chat"), `agents-panel-render.spec.ts` :39, and 14 tests across
`shared-topbar`, `thread-header`, `side-chat`, `settings-nav-persistence`.

NOT RUN: Aside research (Aside on the lane Mac: account u0 signed out; with `-m opencodex/anthropic/claude-opus-5-5`
"Model ... is not available for this account"; the OpenCodex client integration must be enabled on the Home);
the packaged desktop app with a real host; the full audit matrix per unit (every unit reported partial coverage:
loading, offline, permission and error-with-input states in Settings, full keyboard traversal, Update dialog at 390,
real Korean IME); mobile (out of scope, Phase 2); full CI.

## Open Gaps
1. Every UI-only fix with a clear answer has landed. R4 and R10 wait on one layout decision.
2. R10, R12: trace and fix if UI-only.
3. R1, R2, R3 rest, R4-R9, R11, R13, R14, D2, D4, D5: coordinator decisions; D3 is lane MF's; R4 now also fails at 768 px and is the strongest next UI fix once its layout is decided.
4. Aside research: blocked until the OpenCodex client integration for Aside is enabled on the Home.
