# Keyboard Shortcuts Alignment (Web & Desktop)

## Scope & Goals
Align GOAT 2 Web and Desktop keyboard shortcuts across macOS (`Cmd`) and Windows/Linux (`Ctrl`) while preserving focus boundaries (xterm/Ghostty terminal, browser preview, text inputs, dialogs/menus, keybinding recorder, and macOS `Ctrl+F/B/P/N/A/E/K` Emacs editing), coordinating cleanly with PR #4883 (`chat.find` on `Cmd/Ctrl+F`, `projectSearch.toggle` on `Cmd/Ctrl+Shift+F`), and ensuring Settings > Shortcuts and an in-app Keyboard Shortcuts cheatsheet accurately reflect every active binding across all 9 locales with zero conflicting default chords.

## Baseline & Audit Evidence
Baseline `origin/goat2` `5444802c056` (2026-12-10). Observed on baseline:
- `navigation.back` (`mod+[`) and `navigation.forward` (`mod+]`) existed in `DEFAULT_KEYBINDINGS` and `HistoryNavigationButtons` tooltips, but had no keyboard dispatcher in `apps/web/src/ui-state/shortcuts.ts` / `v1ShortcutsDispatch.ts`. `apps/web/src/ui-state/history.ts` tracked `canGoBackInUiHistory()` with no forward bound.
- `Cmd/Ctrl+,` (open Settings) was hardcoded as a fallback inside `resolveDailyShortcut`, absent from `STATIC_KEYBINDING_COMMANDS`, `DEFAULT_KEYBINDINGS`, Settings > Shortcuts, Command Palette (`action:settings`), and `DesktopApplicationMenu.ts`. `RailAccountMenu.tsx` hardcoded `⌘,` / `Ctrl+,`.
- `resolveDailyShortcut` kept unguarded hardcoded fallbacks for `mod+,` and `mod+u` inside `if (lookup)`, so unassigning or rebinding `settings.open` / `usage.open` still triggered the old chord.
- `thread.stop` existed in `STATIC_KEYBINDING_COMMANDS` but was unhandled in `resolveDailyShortcut` when custom-bound.
- On Windows/Linux, `sidebar.toggle` (`Ctrl+B`), `editor.openFavorite` (`Ctrl+O`), and the `mod+\` right-panel fallback did not yield when `event.ctrlKey && ctx.inTerminal`, hijacking shell/tmux control chords in focused terminals.
- `composer.stash` was hardcoded to `Mod+S` in `ComposerPromptEditor.tsx` and `useThreadComposerState.ts`, ignoring custom rebinds and unassigns.
- `CommandPalette.tsx`'s window listener lacked explicit `[data-keybinding-capture]` and non-mod IME composition guards.
- GOAT 2 had no global in-app Keyboard Shortcuts cheatsheet dialog displaying all active bindings and built-in/desktop shortcuts.

## Decisions
- **A-Gate (codex `xai/grok-4.7` `xhigh`, rounds 1–2)** caught 9 pre-build constraints, all incorporated before implementation:
  1. Pin `expect(core.size).toBe(43)` in `defaultKeybindings.test.ts` (explicitly naming `settings.open` and `shortcuts.help`).
  2. Refresh all affected `scripts/v1-lift.d/*.txt` adapted/split SHA-256 hashes (`contracts.txt`, `shortcuts.txt`, `branchtoolbar.txt`, `scripts.txt`, `palette.txt`) and `docs/v1-lift-inventory.md`, leaving verbatim `apps/web/src/v1/keybindings.ts` untouched.
  3. Use `history.ts` (`canGoBackInUiHistory()` / `canGoForwardInUiHistory()`, truncating `maxHistoryIndex` on pushState) instead of `window.navigation` so `Mod+[/]` can never leave the app; yield only on `<webview>` / `[data-goat2-browser-tab]` / `[data-browser-surface-overlay]` (not the entire right panel); do not forward `navigation.*` through preview layout forwarding.
  4. Keep `useKeybindingDisplayLabel.ts` free of outward imports (`web-v1-lift-outward-imports` max 0) by placing the pure `webT()` lookup in seam helper `apps/web/src/v1/seam/goat2/keybindingExtraLabels.ts` (avoiding redundant per-row `useSyncExternalStore` subscriptions); use `useWebT()` exclusively in `KeyboardShortcutsDialog.tsx` and add `desktop.settings` / `desktop.keyboardShortcuts` to `DESKTOP_TEXT_EN` and all 9 locales.
  5. Leave `apps/desktop/src/main.ts` untouched (999 lines, 1000-line ratchet): wire `openSettings` and `openShortcutsHelp` in `apps/desktop/src/mainReady.ts` and `DesktopApplicationMenu.ts` with `registerAccelerator: false`, sending explicit native menu actions (`"open-settings"` / `"open-shortcuts-help"`) over `MENU_ACTION_CHANNEL` (`desktop:menu-action`) so menu clicks execute unconditionally even over focused terminals/overlays (matching GOAT 1 `registerMenuAction("open-settings")`), while keyboard chords and browser-preview forwarded chords (`"settings.open"` / `"shortcuts.help"`) remain focus/overlay-guarded.
  6. Apply the exact Escape guards (`canStopTurn`, `!hasOverlay`, `!inTerminal`, `!inSideChat`, `!inNonComposerInput`) to custom `thread.stop` bindings while keeping bare `Escape` built-in and unbound.
  7. Track `shortcutsHelpOpen` via `[data-shortcuts-cheatsheet]` separately from `hasOtherOverlay` (matching `modelPickerOpen`), build `KeyboardShortcutsDialog` on Base UI `<Dialog>` (native Escape/focus-trap, zero new `useEffect`s, mounting `KeyboardShortcutsDialogBody` only when `open` so controlled closes reset the search filter cleanly), omit `data-keybinding-capture` on its search input, and close before navigating to `SETTINGS_KEYBINDINGS_PATH`.
- **PR #4883 coordination**: `chat.find` (`mod+f`, `!terminalFocus && !previewFocus`), `projectSearch.toggle` (`mod+shift+f`), `files.find`, and `preview.find` remain untouched and conflict-free.

## Active Branches/SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `goat/1931523f` | Keyboard shortcuts alignment (Web & Desktop) | `1987d3c74e6` (initial build), `473174586ee` (C-Gate P1/P2/P3 fixes), base `origin/goat2` `5444802c056` (2026-12-10) |

## Verification Proofs
- **Red-first regression proof** (against `origin/goat2` `5444802c056` production files):
  - `apps/web/src/v1/seam/goat2/shortcutsAlignment.test.ts`: 6 failed / 7 total on baseline → 8 passed / 8 total on `473174586ee`.
  - `apps/desktop/src/window/DesktopApplicationMenu.test.ts`: 1 failed / 4 total on baseline → 4 passed / 4 total on `473174586ee`.
- **Static & hygiene gates** (fresh on `473174586ee`):
  - `python3 scripts/v1-lift.py --check`: `1571 lifted, 228 bridges, 68 externals, 0 problems`
  - `pnpm check:i18n`: `9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 8363 keys, 0 missing keys, 0 problems`, `0` untranslatable seam gt strings, `0 new` hardcoded UI text
  - `pnpm check:ratchets`: all PASS (`ts-orphan-exports-and-stubs` 301/301, `file-lines-over-1000` 0/0, `react-effect-hooks` 169/169, `react-compiler-bailouts` 0/0, `web-v1-inward-imports` 0/0, `web-v1-lift-outward-imports` 0/0)
  - `pnpm -r typecheck`: exit 0 across full workspace on `1987d3c74e6`; `pnpm --filter @goat2/desktop typecheck && pnpm --filter @goat2/web typecheck`: exit 0 on `473174586ee`
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: `0 finding(s)`
- **Unit, contract & desktop tests**:
  - `node --test apps/desktop/src/window/DesktopApplicationMenu.test.ts apps/desktop/src/desktopI18n.test.ts`: 16/16 pass (`473174586ee`)
  - `pnpm --filter @goat2/web exec vitest run --project unit` (`shortcutsAlignment`, `KeyboardShortcutsDialog`, `ComposerPromptEditor`, `v1ShortcutsDispatch`, `shortcuts`): 57/57 pass (`473174586ee`); plus `ShortcutsSettingsScreen` (8/8), `composerCore` (17/17), `defaultKeybindings`, `history`, `RailAccountMenu`, `useDesktopStrings.i18n`, `v1CommandPalette` pass (`1987d3c74e6`)
  - `pnpm --filter @goat/contracts test`: 155/155 test files pass (`1987d3c74e6`)
  - `pnpm --filter @goat/shared test`: 213/213 active test files (2766 passed, 0 failed; `1987d3c74e6`)
- **Playwright e2e & visual inspection**:
  - `pnpm --filter @goat2/web exec playwright test e2e/shortcuts-alignment.spec.ts e2e/find-bar.spec.ts`: 5/5 pass (`473174586ee`), Light + Dark screenshots of Keyboard Shortcuts cheatsheet and Settings > Shortcuts inspected for Recessed Precision tokens and layout.
- **C-Gate independent audit** (codex `xai/grok-4.7` `xhigh`):
  - Round 1 (`1987d3c74e6`): FAIL — 1 P1 (desktop menu clicks routed through keyboard focus/overlay guards), plus P2/P3 notes.
  - Round 2 (`473174586ee`, same reviewer continued): **VERDICT: PASS** (P1 fixed with dedicated `"open-settings"` / `"open-shortcuts-help"` menu actions; P2 cheatsheet query reset and P3 stash unassign chord test fixed).
- **NOT RUN**:
  - `NOT RUN: cargo test --workspace` (no Rust files modified).
  - `NOT RUN: full apps/web unit suite and packaged Electron desktop runtime smoke` (covered by targeted web/desktop suites, full workspace typecheck, and Playwright web e2e).
  - `NOT RUN: Windows/Linux native Electron menu manual run` (verified cross-platform menu templates via `DesktopApplicationMenu.test.ts` for `darwin`, `linux`, and `win32`).
