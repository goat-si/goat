# Desktop "Open at login" setting (Discussion #2667)

Implements [Discussion #2667](https://github.com/goat-si/goat/discussions/2667):
an **Open at login** setting for the packaged GOAT 2 Desktop app, targeting Windows
first (NSIS per-user installs, with Squirrel layout support) and supporting packaged
macOS cleanly without conflicting with the headless `goat2-host` LaunchAgent.

## Architecture (4-layer vertical wiring)

1. **Desktop login-item controller (`apps/desktop/src/settings/loginItemSettings.ts`, `apps/desktop/src/settings/loginItemIpc.ts`)**:
   - Pure, Electron-free logic in `loginItemSettings.ts`; Electron adapter in `loginItemIpc.ts`, lazy-loaded via `mainSubsystems.ts` so the desktop boot chunk stays within its 200,000-byte budget (`195.2 KiB`).
   - **Packaged/dev guard**: blocks unpackaged runs (`!app.isPackaged`, `process.defaultApp === true`, or raw `electron.exe` / `Electron.app` paths) and Linux (`unsupported_platform`) so dev mode can never register `electron.exe`.
   - **Windows (`win32`)**: resolves NSIS/standalone `execPath` directly (or Squirrel `..\Update.exe --processStart "<exeName>"` with whitespace quoting) and passes the exact same `{ path, args }` to `getLoginItemSettings` and `setLoginItemSettings`. Re-reads after every write to detect silent OS/Group Policy refusals (`os_refused`) and surfaces Windows Task Manager Startup Apps disables (`executableWillLaunchAtLogin === false` -> `disabled_by_os`).
   - **macOS (`darwin`)**: calls Electron `setLoginItemSettings({ openAtLogin })` (`SMAppService.mainApp` on macOS 13+) without Windows `path`/`args`, surfacing `requires-approval` (`requires_approval`). This manages the GUI `.app` login item independently of `goat2-host`'s `~/Library/LaunchAgents/*.plist` daemon, which Desktop already attaches to when running.
   - **OS side-effect discipline**: `apps/desktop/src/settings/loginItemIpc.ts` is allowlisted in `scripts/lib/os-side-effect-allowlist.ts` (`OS-BACKGROUND`, `maxMatches: 1`) because it runs strictly in response to the user toggling the setting in Settings.
   - **Windows NSIS uninstall cleanup (`scripts/release/windows-nsis-script.ts`)**: `goat2_un_owner:` deletes the channel-scoped `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` and `StartupApproved\Run` values (`${aumid}`) so uninstalling never leaves a dangling Windows Startup Apps entry.

2. **IPC & Preload bridge (`ipcChannels.ts`, `mainSettingsBridge.ts`, `preloadTypes.ts`, `preload.cts`)**:
   - Adds `goat2:login-item-get-state` and `goat2:login-item-set-enabled`.
   - Enforces `trustedInvoke(event)` and strict boolean input validation in both preload and main.
   - Exposed only inside `trustedDesktopApi` (`info.build !== null`), never on untrusted pages.

3. **Web Settings UI, Search & i18n (`apps/web/src/openAtLogin.ts`, `OpenAtLoginRow.tsx`, `GeneralSettingsScreen.tsx`, `settingsSearch.ts`, `SettingsNav.tsx`, `env.d.ts`)**:
   - Renders an **Open at login** toggle in Settings > General only when the desktop bridge reports `supported: true`; hidden cleanly in browsers, Linux, and unpackaged dev runs.
   - Uses a single immutable external store with `useSyncExternalStore` (0 `useEffect`, 0 React Compiler bailouts, Recessed Precision compliant): keeps the last resolved state across Settings revisits so `#open-at-login` focus/highlight never flashes, synchronizes `saving` across subscribers, reconciles on window `focus`, and preserves the prior switch position on double-failure writes (`systemState === null`).
   - Gates the `general-open-at-login` Settings search entry (`openAtLoginOnly: true`) so browsers and Linux never surface a dead search hit.
   - Adds localized title, description, and status/error copy across all 9 web i18n locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).

## C-Gate review

Independent Gemini Neon (High) review identified 4 P1 issues (Windows NSIS uninstall `Run`/`StartupApproved\Run` cleanup, Squirrel `--processStart` whitespace quoting, Settings search visibility gating on web/Linux, and `OpenAtLoginRow` revisit flash/multi-mount `saving` store race) plus 2 P2 items (double-failure fallback switch preservation and ASCII/keyword polish) and a 2-line overflow in `windows-nsis-update.test.ts` (1002 -> 999 lines). All were fixed and verified before commit.

## Verification

- Focused desktop unit tests (`loginItemSettings.test.ts`, `preload.loginItem.test.ts`, `ipcChannels.test.ts`, `bootBundle.test.ts`, `startupImportGraph.test.ts`)
- Focused Windows NSIS tests (`windows-nsis-login-item.test.ts`, `windows-nsis-update.test.ts`)
- Focused web Vitest tests (`openAtLoginRow.test.tsx`, `generalSettingsScreen.test.tsx`, `settingsSearch.test.ts`)
- `pnpm --filter @goat2/desktop typecheck && pnpm --filter @goat2/desktop build`
- `pnpm --filter @goat2/web typecheck`
- `pnpm check:i18n`
- `pnpm check:ratchets`
- `node scripts/check-discipline.ts origin/goat2 HEAD`

NOT RUN: Live Windows 11 / macOS packaged app E2E login-reboot smoke test (Linux host), whole-package / full-workspace test suites (per owner directive), full cross-platform CI.
