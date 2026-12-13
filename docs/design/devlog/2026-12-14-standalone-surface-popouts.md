# Standalone File, Diff & Terminal Popout Windows

## Goal

Extend GOAT 2's existing popout architecture so users can pop out individual **Files** (Office, Code, Markdown, Image, PDF, Media, Tables), **Diffs** (Turn / Git / Branch / Uncommitted / PR diffs), and **Terminals** (live PTY sessions) into clean, dedicated standalone windows across both **Web** and **Electron Desktop**, with:

- Minimal `$dev-design` window chrome (40px topbar, `syncDocumentWindowControlsOverlayClass()` + `max(12px, var(--workspace-native-controls-inset, 12px))` WCO inset, compact breadcrumb `machine · project/thread · file/diff/terminal label`, monochrome 1.75px SVG surface icon, Return-to-main-window button, Light/Dark theme sync, UX-STATE-01 loading/disconnected/refused/not-found states, 9-locale i18n).
- Minimal 1-button popout trigger wiring on the File preview header (`FileViewMenu.tsx`), Diff header (`DiffPanelShell.tsx`), and Terminal toolbar (`ThreadTerminalDrawer.tsx`), automatically hidden inside standalone popout windows.
- Strict adherence to owned scope, bundle budgets (`< 2,960,000 B` first-frame gzip), zero ratchet regressions, zero discipline findings, and Dual A-Gate / Dual C-Gate reviews (`2x antigravity / gemini-4-neon`).

## Baseline & Audit Evidence

- **Baseline commit:** `2a3a8a6916` (`origin/goat2`, 2026-12-14).
- **Disk preflight (observed now):** `bash scripts/disk-preflight.sh` → `disk-preflight: ok, 153 GB free`, `dev-machine-check: ok, kache 2.4.0`.
- **Ratchet baseline (observed now):** `pnpm check:ratchets` passed on `2a3a8a6916`. Key zero-headroom ceilings to respect: `react-effect-hooks` (139/139), `react-effect-hooks-justified` (395/395), `manual-memo-hooks` (25/25), `react-compiler-bailouts` (0/0), `native-title-tooltips` (0/0), `non-null-assertions` (0/0), `casts-to-any` (0/0), `web-components-dir-files` (711/711), `frontend-layer-violations` (0/0).
  - **Design consequence:** All new code in `apps/web/src/popout/` uses **zero `useEffect` / `useLayoutEffect` / `useMemo` / `useCallback`** — using React 19 ref cleanup callbacks for mount/unmount bridges (`registerFilesThread`, `installTerminalHost`, `setTerminalsVisible`, `registry.keep`, `syncDocumentWindowControlsOverlayClass`) and reusing `V1ChangesSurface` for the diff surface. All new files stay inside `apps/web/src/popout/`.
- **Architecture findings (observed from reading code at `2a3a8a6916`):**
  1. `apps/web/src/main.tsx:37-46` already lazy-loads `apps/web/src/popout/ThreadPopoutRoute.tsx` for every URL with `location.pathname.startsWith("/popout/thread/")`, keeping popout code out of the main entry closure.
  2. `apps/desktop/src/electron/ElectronProtocol.ts:153` already resolves nested packaged assets (`./assets/...`, `./theme-boot.js`) for `[["threads"], ["popout", "thread"]]`.
  3. `apps/desktop/src/mainIpcHandlers.ts:198-246` and `apps/desktop/src/preload.cts:810-818` delegate all popout request validation, URL building, window keying, navigation policy, and bounds calculation to `apps/desktop/src/window/threadPopoutWindow.ts` and `apps/desktop/src/window/threadPopouts.ts`.
  4. `apps/web/src/host/HostProvider.tsx:69-74` reads `parseThreadPopoutLocation(loc.pathname, loc.search)` to set `cache: null` and an isolated outbox key (`threadPopoutOutboxKey(popout)`). Surface popouts MUST NOT share the same outbox key as an open thread popout for the same thread, and desktop `createThreadPopoutManager` MUST NOT emit `onClosed` outbox adoption, include surface popouts in `list()` outbox ownership, or hijack `focusThread()` notifications for surface popouts.
  5. `apps/web/src/index.css:149,185` defines `--workspace-native-controls-inset: 0px` when `.wco` is inactive and `calc(100vw - env(titlebar-area-width, 100vw) - env(titlebar-area-x, 0px) + 0.75rem)` under `.wco`. Using `paddingRight: "max(12px, var(--workspace-native-controls-inset, 12px))"` guarantees zero overlap on Windows/Linux WCO while preserving 12px padding on macOS and Web.
  6. `apps/web/src/i18n/coreCatalog.ts:5-43` includes `popout.json` in the core catalog across all 9 locales (`de`, `en`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`), so `popout.*` keys are always loaded without lazy-catalog entry violations.
  7. Entry point wiring targets:
     - `apps/web/src/components/files/FileViewMenu.tsx:71-261` already receives `filePath`, `workspaceRoot`, `environmentId`, `threadRef`.
     - `apps/web/src/components/DiffPanelShell.tsx:24-51` renders the header row for `DiffPanel.tsx:1129`, inside `TimelineThreadContext` (`useTimelineThreadId()`). Wrapping `props.header` in a `flex min-w-0 flex-1 items-center justify-between gap-2` container lets us append 1 trailing icon button without altering existing `justify-between` spacing.
     - `apps/web/src/components/ThreadTerminalDrawer.tsx:1720-1841` renders the terminal toolbar in both single-terminal floating mode and multi-terminal sidebar mode. `apps/web/src/terminal/terminalMove.tsx:121` locates the toolbar via `button[aria-label^="Split Terminal Horizontally"]`, so adding a trailing popout button keeps `TerminalMoveAction` and `TuiHandoffAction` intact.

## Work Classification & Plan (Class C3)

Crosses `apps/web/src/popout/**`, three surface entry headers, 9 i18n locale catalogs, and `apps/desktop/src/window/threadPopoutWindow.ts`.

### Planned File Scope (Strict Owned Scope)
1. **Desktop window contract & navigation allowlist (`apps/desktop/src/window/`):**
   - `apps/desktop/src/window/threadPopoutWindow.ts` — extend `ThreadPopoutRef` with optional validated surface fields (`surface: "file" | "diff" | "terminal"`, `environmentId`, `targetPath`, `terminalId`, `diffScope`, `baseRef`, `turnId`, `cwd`), fail-closed `parseThreadPopoutRef` / `parseThreadPopoutRequest` (rejecting `:remote:` raw threadIds, control chars, traversal segments, unknown surfaces, missing required targetPath/terminalId), composite `threadPopoutKey`, URL builder with query params, strict canonical `URLSearchParams` equality in `threadPopoutNavigation` (plus refusing all other `/popout/` routes), surface default bounds (`920×700` file/diff, `820×560` terminal, `560×760` thread unchanged), preserving full validated `ThreadPopoutRef` in `entries` so `dock`/`close` closes the exact surface window, and isolating `focusThread` / `list` / `onClosed` to thread popouts only.
   - `apps/desktop/src/window/threadPopouts.ts` — pass `surface: request.surface` to `threadPopoutBounds(...)` so surface default window sizes take effect in Electron.
   - `apps/desktop/src/window/threadPopoutWindow.test.ts` — RED→GREEN unit tests covering surface parsing, validation/rejection, URL building, canonical navigation allowlist (including `v1fixture`/`fake`/duplicate-param rejection), window dedupe, `dock`/`close` isolation, outbox/focusThread isolation, and default bounds.
2. **Web popout route, launcher, chrome, and live surface views (`apps/web/src/popout/`):**
   - `apps/web/src/popout/threadPopoutLocation.ts` — pure dependency-free URL parser/builder (`parsePopoutLocation`, `buildSurfacePopoutPath`, `PopoutLocation`, `SurfacePopoutRef`, `PopoutSurfaceKind`, `PopoutDiffScope`, strict post-decode path/scope validation); `parseThreadPopoutLocation` returns exact `{ threadId, machineId }` for thread popouts and a unique per-surface synthetic key for surface popouts (so `HostProvider.tsx:69-74` uses `cache: null` and a non-colliding outbox key without touching `HostProvider.tsx`).
   - `apps/web/src/popout/surfacePopout.ts` — lightweight leaf helper imported by entry triggers: `DesktopSurfacePopoutRef` (structurally assignable to `DesktopThreadPopoutRef` without touching `env.d.ts` or any `as any` cast), `PopoutSurfaceContext` / `useIsInSurfacePopout()`, `popOutSurface(...)` (normalizes remote `:remote:[nodeId,threadId]` keys via `threadPopoutRefOfKey`; Desktop Electron bridge with surface-aware limit/error toasts; Web same-origin `window.open` forwarding validated `host` query param and in-memory `hostAuthToken()` strictly in `#token=` hash fragment, omitting `noopener` so popup-block detection and `window.opener?.focus()` work), and `returnPopoutToMain(...)` (Electron `bridge.dock(ref)` + Web `window.opener?.focus(); window.close()` fallback).
   - `apps/web/src/popout/SurfacePopoutChrome.tsx` — `$dev-design` minimal window chrome using inline semantic CSS variables + `goat2-btn` + `motion/microMotion.css` `.goat2-skeleton-bar` (zero unlisted Tailwind classes for `check-web-flat.mjs`): `40px` macOS/Web or `max(40px, var(--native-titlebar-height, 40px))` WCO topbar, `paddingRight: max(12px, var(--workspace-native-controls-inset, 12px))`, narrow-window-safe breadcrumb prioritizing target label (`machine · project/thread · target`), monochrome 1.75px SVG surface icons, `<title>` hoisting, Return-to-main button (Desktop & Web), and UX-STATE-01 panels (skeleton loading, disconnected/reconnecting with Retry, refused, not-found with Return-to-main + Close).
   - `apps/web/src/popout/SurfacePopoutViews.tsx` — lazy-loaded live views wrapped in `<PopoutSurfaceContext.Provider value={true}>` + `<V1Boundary>` + `<AppAtomRegistryProvider>` + `<TimelineThreadContext.Provider value={cardKey}>`:
     - `FilePopoutView`: synchronous idempotent `setGoat2FilesClient(client)` + `registerFilesThread(cardKey, cwd)` with keyed ref-cleanup teardown, `useMachineInterest` for remote threads, `ThreadComposerHandleProvider`, `ChatMarkdownVisualScopeContext`, rendering lazy `FilePreviewPanel` (`hideExplorerBesideFile`, supporting Office/Code/Markdown/Image/PDF/Media/Tables and in-popout file navigation).
     - `DiffPopoutView`: renders lazy `V1ChangesSurface` (reusing its `installReviewHost`, `ChangesFilterToolbar`, `ReviewCommentBatchBar`, `CheckpointRollbackDialog`, live revisioning, and `useThread` machine interest) with one-time initial scope/turn/baseRef/path sync when URL params explicitly request one.
     - `TerminalPopoutView`: earlier-sibling client-only ref sentinel installing `installTerminalHost(client)` before mounting `<TerminalPopoutSession>`, `useMachineInterest`, `useThreadTerminals`, inner ref callback for `registry.keep` + `setTerminalsVisible`, UX-STATE-01 `loading → live | exited | not-found | error(retry)` state machine, rendering `<TerminalViewport visible autoFocus>` and retaining scrollback on exit (never calling `registry.close`).
   - `apps/web/src/popout/ThreadPopoutRoute.tsx` — keeps single module-level `syncDocumentWindowControlsOverlayClass()` for non-darwin desktop windows; dispatches thread popouts (unchanged) vs lazy `SurfacePopoutViews` for `file` / `diff` / `terminal` popouts.
   - `apps/web/src/popout/threadPopoutLocation.test.ts`, `apps/web/src/popout/surfacePopout.test.ts`, `apps/web/src/popout/SurfacePopoutRoute.browser.test.tsx` — RED→GREEN unit + Chromium browser tests.
3. **Minimal 1-button entry triggers:**
   - `apps/web/src/components/files/FileViewMenu.tsx` — 1 crisp `FileSurfaceAction` button (guarded against empty/folder paths and hidden inside popout context).
   - `apps/web/src/components/DiffPanelShell.tsx` — wraps `props.header` in `flex min-w-0 flex-1 items-center justify-between gap-2` + 1 trailing `shrink-0 [-webkit-app-region:no-drag]` ghost icon button (guarded against null `useTimelineThreadId()` and hidden inside popout context; snapshots active scope/turn/baseRef/path on click).
   - `apps/web/src/components/ThreadTerminalDrawer.tsx` — 1 crisp `TerminalActionButton` in both single-terminal floating bar and multi-terminal sidebar header (widening sidebar `w-36 min-w-36` → `w-44 min-w-44` so all 7 `w-6` buttons fit with zero overflow while preserving `Split Terminal Horizontally` for `TerminalMoveAction`/`TuiHandoffAction`, hidden inside popout context).
4. **9-locale i18n:**
   - `apps/web/src/i18n/translations/{de,en,es,fr,ja,ko,pt-BR,ru,zh}/popout.json` (with relative `i18n` imports so `pnpm check:i18n` statically verifies all keys).

## Decisions

- **D1 (2026-12-14): Sub-route via `/popout/thread/<threadId>?surface=file|diff|terminal&...`.** Reuses `main.tsx` lazy route chunking, `ElectronProtocol.ts` nested asset resolution, and desktop IPC (`mainIpcHandlers.ts` / `preload.cts`) with zero edits outside owned scope.
- **D2 (2026-12-14): Strict owned-scope type & outbox isolation.** `DesktopSurfacePopoutRef extends DesktopThreadPopoutRef` stays structurally assignable without editing `env.d.ts` or casting to `any`. `parseThreadPopoutLocation` returns exact `{ threadId, machineId }` for thread popouts and a unique per-surface synthetic key (`__surface__:<surface>:<threadId>:<hash>`) for surface popouts so Desktop `HostProvider.tsx:69-74` uses `cache: null` and non-colliding outbox keys without touching `HostProvider.tsx`; desktop `threadPopoutWindow.ts` preserves full surface refs in `entries` (so `dock`/`close` closes only the exact surface window) while scoping `onClosed`, `list()`, and `focusThread()` to thread popouts only.
- **D3 (2026-12-14): Zero entry/first-frame bundle regression.** Entry triggers import only `apps/web/src/popout/surfacePopout.ts`; `SurfacePopoutViews.tsx` and the underlying `FilePreviewPanel` / `V1ChangesSurface` / `TerminalViewport` stay behind `lazy()` inside `apps/web/src/popout/`.
- **D4 (2026-12-14): WCO geometry & `$dev-design` compliance.** Popout topbar uses `height: max(40px, var(--native-titlebar-height, 40px))` on non-darwin desktop (`40px` on macOS/Web), `paddingRight: max(12px, var(--workspace-native-controls-inset, 12px))`, inline semantic CSS variables + `motion/microMotion.css` (zero novel Tailwind classes for `check-web-flat.mjs`), and `V1Boundary` + `AppAtomRegistryProvider` around lifted surfaces.
- **D5 (2026-12-14): Web `#token=` fragment forwarding.** In Web mode, `popOutSurface` forwards `hostAuthToken()` strictly in the URL hash (`#token=...`) on verified same-origin URLs without `noopener`, so `captureLocationAuthToken` scrubs it immediately on popup boot, popup-block detection is accurate, and `window.opener?.focus()` works for Return-to-main.

- **D6 (2026-12-14): Unscoped `popoutWco.css` + `installTimelineHost` in standalone popouts.** Because `apps/web/src/index.css` is scoped to `:where([data-v1])` by `postcss.config.js`, `apps/web/src/popout/popoutWco.css` defines unscoped `html.wco` (`--native-titlebar-height` and `--workspace-native-controls-inset`) inside owned scope. `SurfacePopoutViews.tsx` installs `installTimelineHost(client)` and `installTimelineThreadScope(cardKey, resolvedCwd)` via earlier-sibling ref sentinels so binary/image/PDF/Office `workspace_asset_url` and Diff VCS/PR queries resolve cleanly.

## Dual A-Gate Audit

- **Reviewer A1 (`antigravity / gemini-4-neon`, Architecture/Security/Contracts):** `REVISE_BEFORE_BUILD` — 3 P0 + 4 P1 + 6 P2 findings.
- **Reviewer A2 (`antigravity / gemini-4-neon`, UX Design/Accessibility/Surface Integration):** `REVISE_BEFORE_BUILD` — 3 P0 + 6 P1 + 3 P2 findings.
- **Resolution (2026-12-14):** All 6 P0 and 10 P1 findings incorporated into the implementation while remaining 100% within strict owned scope.

## Dual C-Gate Audit

- **Round 1:**
  - **Reviewer C1 (`antigravity / gemini-4-neon`, Code/Security/Contracts):** `FIX_BEFORE_PR` — 1 P0 (`installTimelineHost` / `installTimelineThreadScope` missing for binary/image/Office/VCS atoms), 2 P1 (terminal `listError` Retry microtask unmount, file root breadcrumb `""` falsy fallback), 4 P2 (`environmentId` key normalization, malformed `?machine=` fail-closed on surface popouts, `attachKeepVisible` ref stability, `DiffPopoutSurface` one-shot ref guard).
  - **Reviewer C2 (`antigravity / gemini-4-neon`, UX/Visual/i18n/WCO):** `FIX_BEFORE_PR` — 2 P1 (`html.wco` scoped inside `[data-v1]` in `index.css`, topbar `terminalExited` pill overflow at 380px / duplication), 2 P2 (exited banner `flexWrap`, `drawerGrid.ts` out-of-scope follow-up).
- **Round 2 (after fixing all P0/P1/P2 findings within owned scope + adding regression tests):**
  - **Reviewer C1 (`antigravity / gemini-4-neon`):** **`APPROVE`** (0 P0, 0 P1, 0 P2).
  - **Reviewer C2 (`antigravity / gemini-4-neon`):** **`APPROVE`** (0 P0, 0 P1).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/e3859985` | Feature-Popout lane | Standalone File, Diff & Terminal Popout Windows | Base `2a3a8a6916` (2026-12-14) |

## Verification Proofs

All commands executed fresh on the final working tree before commit:
- `node --test apps/desktop/src/window/threadPopoutWindow.test.ts` → **PASS** (`19/19`, 0 failed, RED→GREEN verified)
- `pnpm --filter @goat2/web exec vitest run --project unit src/popout/threadPopoutLocation.test.ts src/popout/surfacePopout.test.ts src/desktop/threadPopouts.test.ts src/desktop/threadPopoutOutbox.test.ts` → **PASS** (`16/16`, 0 failed, RED→GREEN verified)
- `pnpm --filter @goat2/web exec vitest run --project browser src/popout/SurfacePopoutRoute.browser.test.tsx` → **PASS** (`8/8` in Chromium: File popout + native `html.wco` inset, `workspace_asset_url` image preview via `installTimelineHost`, Terminal `listError` Retry recovery, Diff popout, inactive/active Terminal popouts, remote disconnected UX-STATE-01, `DiffPanelShell` trigger visibility)
- `pnpm typecheck` → **PASS** (all 22 workspace packages, exit 0)
- `pnpm lint:oxlint apps/web/src/popout apps/web/src/components/files/FileViewMenu.tsx apps/web/src/components/DiffPanelShell.tsx apps/web/src/components/ThreadTerminalDrawer.tsx apps/desktop/src/window/threadPopoutWindow.ts apps/desktop/src/window/threadPopouts.ts apps/desktop/src/window/threadPopoutWindow.test.ts` → **PASS** (`0 warnings, 0 errors` on 14 files)
- `pnpm check:i18n` → **PASS** (`9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 10965 keys, 0 missing keys, 0 problems, 0 hard-coded UI text`)
- `pnpm check:ratchets` → **PASS** (`react-effect-hooks` 139/139, `react-effect-hooks-justified` 395/395, `react-compiler-bailouts` 0/0, `frontend-layer-violations` 0/0, `non-null-assertions` 0/0, `casts-to-any` 0/0, `native-title-tooltips` 0/0, `web-components-dir-files` 711/711)
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` → **PASS** (`entry JS: 4,840,847 B raw / 1,424,177 B gzip`; `threads with a terminal drawer: 2,941,676 B gzip < 2,960,000 B`; `0 lazy English keys`)
- Visual verification: 6 Light & Dark Chromium PNGs captured (`popout-file-{light,dark}.png`, `popout-diff-{light,dark}.png`, `popout-terminal-{light,dark}.png`) and inspected against `DESIGN.md` tokens and `FE-COLOR-RESTRAINT-01`.
- `NOT RUN:` Rust cargo tests (`crates/**` untouched), mobile simulator tests (`apps/mobile/**` untouched), full desktop Electron packaged smoke (unit + Chromium browser suite cover desktop window policy & web popout renderer).

## Open Gaps

- Non-blocking fix-forward outside owned scope: `apps/web/src/terminal/drawerGrid.ts:11` (`SIDEBAR_REM = 9 + 0.375`) can be updated to `11 + 0.375` in a follow-up to match the widened `w-44` multi-terminal sidebar initial column estimate before first resize.
- Non-blocking fix-forward outside owned scope: `apps/web/src/host/HostProvider.tsx:82-91` Web `?host=` branch can mirror desktop's `cache: null` popout isolation in a follow-up.
