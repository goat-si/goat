# Wave 2 Batch 3 Web UX Craft Fix Lane (`W2-B3-WEB-UX-ESCAPE-PALETTE-SETTINGS`)

- **Date:** 2026-12-30
- **Lane:** `W2-B3-WEB-UX-ESCAPE-PALETTE-SETTINGS` (Class C2, Web-only, `+0L` Rust)
- **Base:** `origin/goat2` (`bbc8bb6a7fa98d6a9a2278fc4e06bf70691cdc0d`, Train #7)
- **Exclusions verified:** Zero overlap with `#7864`, `#7869`, `#7874`, and `crates/**`.

## Summary of Fixes (R2-4 Findings #4, #9b, #10, #12)

1. **[#4] Remote targeting & offline machine visibility**
   - `apps/web/src/threads/thread-mode/useThreadSelectionModes.ts`: Pass `{ elsewhere: targetMachine !== null, machine: targetMachine }` into `useDefaultAccounts` so remote threads read remote default/paused accounts; replace the forced `localNewChatFallback = null` gap for remote new threads so once the remote provider catalog arrives, fallback checks startability + remote pause status and falls back to `firstHealthyProviderSelection` instead of dropping to `null`.
   - `apps/web/src/NewThreadMachinePicker.tsx`: Keep offline/unavailable paired machines clearly visible with muted status styling (`data-machine-availability`, `data-machine-state`), render an explicit offline badge on the trigger (`data-machine-unavailable`, `data-machine-trigger-status`) and inline status notice (`data-machine-offline-notice`) with quick local switch, clear stale remote options (`clearRemoteNewThreadOptions`) when a selected machine disconnects, and auto-reload options when it comes back online.

2. **[#9b] Browser Find Bar & Browser Prompt Dock Escape / IME leak**
   - `apps/web/src/browser/BrowserFindBar.tsx`: Register `useEscapeLayer` (`tier: "overlayPanel"`, `enabled: open`, guarded by `escapeOwnedAbove`) so plain `Escape` closes the find bar in capture phase with `preventDefault()` + `stopImmediatePropagation()` without leaking to parent/split/stop-turn handlers; guard `Escape` and `Enter` against `isImeComposingEvent`, `key === "Process"`, and the post-`compositionend` Enter commit window.
   - `apps/web/src/browser/BrowserPromptDock.tsx`: Register `useEscapeLayer` (`tier: "overlayPanel"`) on `BrowserPromptCard` (preserving zero direct `useEffect` calls in `BrowserPromptDock.tsx`) and guard `Escape` against `isComposing`, `keyCode === 229`, and `key === "Process"`, stopping native propagation on plain `Escape`.

3. **[#10] Command Palette, Forwarded Shortcuts & Popouts**
   - `apps/web/src/components/CommandPalette.tsx`: Drop the `usage.open` hijack so `v1ShortcutsDispatch.ts` cleanly toggles Usage on and off via `Cmd/Ctrl+U`; subscribe to `window.goat2Desktop?.onMenuAction` for forwarded `commandPalette.toggle`, `filePicker.toggle`, and `projectSearch.toggle` (guarded by `openEscapeOwner()`).
   - `apps/web/src/browser/forwardedShortcuts.ts`: Add `commandPalette.toggle`, `filePicker.toggle`, and `projectSearch.toggle` to `FORWARDED_LAYOUT_COMMANDS`.
   - `apps/desktop/src/window/threadPopouts.ts`, `apps/web/src/popout/SurfacePopoutViews.tsx`, & `apps/web/src/popout/surfacePopout.ts`: Add `Cmd+W` (macOS, all surfaces) and `Ctrl+W` (non-macOS, preserving `Ctrl+W` inside non-macOS terminal popouts) close handling for standalone popout windows (`isPopoutCloseShortcut` lives in lazy `SurfacePopoutViews.tsx`, keeping first-frame `threadPopouts.ts` untouched); encode and forward `panelTab` (`encodeSurfacePopoutPanelTab`) when docking standalone File (preserving navigated file path), Diff, or Terminal popouts back to the main window, and attach renderer-side popout close shortcut via React 19 ref cleanup (0 `useEffect` hooks).

4. **[#12] Settings Scope & Unsaved Draft Protection**
   - `apps/web/src/settings/settingsScope.tsx`: Add `/settings/skills-mcp` and `/settings/projects-git` to `SETTINGS_SINGLE_ENVIRONMENT_PATHS`.
   - `apps/web/src/settings/ProjectsGitSettingsPage.tsx`: Replace borrowed Computer Use `"levels"` copy (`settings.computerUse.liveAccess.allEnvironments`) with `settings.projectsGit.allEnvironments` in lazy `settings.json` (synced across all 9 locales, keeping entry `settings.projects.json` unchanged).
   - `apps/web/src/settings/SettingsNav.tsx` + Channel/Bot settings pages (`SlackSettingsPage.tsx`, `SlackToolOptInsPanel.tsx`, `DiscordSettingsPage.tsx`, `TelegramSettingsPage.tsx`, `BotsChannelsSettingsPage.tsx`, `settings/bot/{ui,BackupModelsCard,FastRepliesCacheCard}.tsx`): Mark dirty Channel/Bot forms with `data-settings-unsaved-draft="true"` and guard bare `Escape` in `SettingsNav.tsx` with `confirmWithDialogFallback` (`initialFocus: "cancel"`) using synced 9-locale confirmation copy.

## C-Gate Review Resolutions (R1 -> R2)

Resolved all 7 findings from Independent C-Gate Review R1 (`thr_fcc1ff2e8ff44b70976f3c43d1c36502`):
- **P1 (`useThreadSelectionModes.ts`)**: Dropped leftover `?? savedDefault` fallback so a paused saved default is never resurrected when `newChatFallback` is `null`.
- **P1 (`BrowserFindBar.tsx`, `BrowserPromptDock.tsx`)**: Added modifier-key guards (`!metaKey && !ctrlKey && !altKey && !shiftKey`) to both `useEscapeLayer.claims` and React `onKeyDown` handlers, plus `escapeOwnedAbove(event.target)` guard in both React `onKeyDown` handlers.
- **P2 (`apps/desktop/src/window/threadPopouts.ts`, `apps/web/src/desktop/threadPopouts.ts`)**: Matched physical `KeyW` only for non-ASCII letters (`lower === "w" || (code === "KeyW" && !/^[a-z]$/.test(lower))`), preserving Korean `ㅈ` while never hijacking AZERTY `Cmd/Ctrl+Z`.
- **P2 (`useThreadSelectionModes.ts`)**: Filtered cross-machine `pickedNewSelection` through `canUseFallback` + `onDefaultAccount` so a paused remote account is skipped cleanly.
- **P2 (`DiscordSettingsPage.tsx`)**: Restricted `hasUnsavedDraft` to `botToken.trim().length > 0` so non-persisted `applicationId` never triggers a false-positive confirmation after saving.
- **P3 (`SlackToolOptInsPanel.tsx`, `BotsChannelsSettingsPage.tsx`)**: Included unsaved Slack user search token (`token.trim().length > 0`) and top-level Bots & Channels `unsavedIds.size > 0` in `data-settings-unsaved-draft`.

## Verification

- RED -> GREEN TDD: 13 new regression tests across 10 test files failed before fixes and passed after fixes.
- Targeted Vitest `unit`: 16 files / 141 tests PASS + i18n catalog suites (4 files / 21 tests PASS).
- Targeted Vitest `unit-compiled`: 6 files / 54 tests PASS (`skillsMcpRemote`, `skillsMcpSettings`, `shellPolish`, `modeOverlays`, `usage`, `navigationBridge`).
- Desktop popout test: `node --test apps/desktop/src/window/threadPopouts.test.ts` (2/2 PASS).
- `node scripts/react-compiler-bailouts.ts` on all 20 modified Web production files: CLEAN (0 bailouts).
- `pnpm check:i18n`: PASS (9 locales, 17,115 keys, 0 missing, 0 problems).
- `pnpm check:parity`: PASS (0 surface parity findings, 0 client parity findings).
- `pnpm check:ratchets`: PASS (all ratchets green).
- `pnpm -r typecheck`: PASS across all packages.
- `pnpm check:frontend --changed origin/goat2`: PASS (0 layer violations).
- `node apps/web/scripts/check-entry-bundle.mjs`: PASS (3,899,331 B raw / 1,201,915 B gzip; 0 lazy English keys in entry).
- `NOT RUN:` full workspace `cargo test` (Web/Desktop TS-only lane; `+0L` Rust crates).
