# Track A-Web: GOAT Apps Web UI, Shell Bridge v2, UI Slots & Marketplace

- **Date:** 2026-12-31
- **Branch:** `feat/goat-apps-web-ui`
- **Base commit:** `c848569e7cc` (`origin/goat2`)
- **Write scope (STRICT):** `apps/web/src/**` and `docs/design/devlog/2026-12-31-goat-apps-web-ui.md` only (zero edits to `crates/**` or `packages/**`).

## 1. PABCD Summary

### P — Plan & Architecture
- **Shell Bridge v2 (`apps/web/src/artifacts/ArtifactFrame.tsx`, `apps/web/src/goat-apps/appBridge.ts`, `apps/web/src/goat-apps/toolRelay.ts`):**
  - Extended the opaque-origin iframe `MessageChannel` host bridge (`attachArtifactBridge`) backward-compatibly for `getWithRev`, `set(key, value, { expectedRev })`, `delete(key, { expectedRev })`, `keys(prefix?)`, HTTP `409` -> `conflict` propagation, host-pushed `kv_changed` events (`window.goat.storage.onChange`), `window.goat.composer.attachChip(chip)`, and M0 Contract 2.3 Level 1 Live Tool Relay (`app_tool_call` -> `goat.tool.call` -> `goat.tool.result` -> `POST /api/apps/rpc/tool_result`, with immediate `app_not_open` fallback when no frame is mounted).
  - Implemented abortable live events long-poll (`startAppStorageEventsLoop` calling `POST /api/artifacts/storage/events` with `{ frameGeneration, since }` using the frame's bridge handle) so Level 1 frames stay registered as open on the host and receive real-time `kv_changed` and `app_tool_call` events.
- **Composer Chip Attachment (`apps/web/src/goat-apps/composerAppChips.ts`, `AppComposerChipStrip.tsx`, `apps/web/src/composer/V1ThreadComposer.tsx`, `useThreadComposerState.ts`):**
  - Sandboxed app frames call `window.goat.composer.attachChip({ appId, kind, id, label, summary, meta })` to attach structured context chips into the active thread composer.
  - Rendered as flat borderless Recessed Precision chips (`INV-03`) above the editor and serialized cleanly into the outgoing prompt payload on send.
- **Offline Outbox & Conflict Copy Preservation (`apps/web/src/goat-apps/outbox.ts`, `ConflictResolverDrawer.tsx`):**
  - Buffers offline writes in FIFO order and preserves optimistic-concurrency conflicts under `conflict/<key>/<ts>` without overwriting remote keys (`INV-07`).
  - Side-by-side `ConflictResolverDrawer` allows Keep Local, Keep Remote, or Keep Both resolution with zero data loss.
- **Pure HTTP RPC Client (`apps/web/src/goat-apps/appsApi.ts`):**
  - Aligned strictly with Track A-Core's HTTP contract: `POST /api/apps/rpc/{list|get|preview_github|install_github|update_sha|uninstall|set_permissions|remix_local|publish_prepare|open|close|tool_result}` with `Authorization: Bearer <UI token>` and `Content-Type: application/json`.
  - Zero `localStorage` fake fallbacks and zero client-side manifest guessing; real host `{ code, message }` errors surface directly in the UI. Tests inject an explicit `AppsHttpTransport` via `setAppsHttpTransportForTest`.
  - `preview_github` returns the real manifest (slots, permissions, MCP tools, Level 2 sidecar spec, `bundleId`) before installation; Level 2 install follows `install_github` with `POST /api/apps/rpc/set_permissions` `{ appId, sidecarConsent: true, bundleId }`.
  - Storage bridge (`ArtifactFrame.tsx`, `appBridge.ts`, `outbox.ts`) preserves and forwards `args.keepConflict` (boolean) alongside `args.expectedRev` (including `0`, never treating `0` as falsy/omitted) to `POST /api/artifacts/storage/set` so HTTP 409 stores the losing write under `conflict/<key>/<ms>`.
- **UI Slots & Unrestricted Vertical Rail (`apps/web/src/app/rail.tsx`, `apps/web/src/sidebar/railPrefs.ts`, `apps/web/src/sidebar/RailMorePopover.tsx`, `apps/web/src/ui-state/workspaceRailOrder.ts`, `apps/web/src/ui-state/uiState.ts`, `apps/web/src/goat-apps/railApps.tsx`, `apps/web/src/rightPanelStore.ts`, `apps/web/src/rightPanel/V1ThreadRightPanel.tsx`):**
  - Pinned `apps` rail destination (`data-rail-apps=""`, 1.75px monochrome 2x2 geometric grid, silent default `PHIL-02`, invariant 30x30 silhouette `PHIL-04`), toggleable and reorderable in `GOAT2_RAIL_DESTINATIONS`.
  - Preserved the single vertical left rail and vertical stacked `RailMorePopover` layout (no tabs, no rigid rail zones), adding an **`APPS ON RAIL`** section with filter, launch, `Browse / Install Apps`, and unrestricted `+ Pin` / `Pinned` toggling (`rail:app:<appId>`) with zero artificial count cap.
  - Added `appRailIcon(appId)` and persisted `railApps: string[]` in `UiState`; updated `workspaceRailOrder`, `moveWorkspaceRailIcon`, and `moveGoat2RailDestination` to preserve dynamic `rail:app:*` entries across drag-and-drop, keyboard (`Alt+Shift+ArrowUp/Down`), and built-in destination moves while allowing clean vertical scrolling (`overflow-y: auto`) without clipping the bottom account dock.
  - Extracted `useRailAppsModel` into `apps/web/src/goat-apps/railApps.tsx` so `apps/web/src/app/Workspace.tsx` remains at 987 lines (`<= 1000` ratchet).
  - Mountable **Right Dock App Surface** (`GoatAppDockSurface`, `rightPanelStore` kind `"goat-app"`) and **Full-Tab App Surface** (`GoatAppsMode`) calling `/api/apps/rpc/open` on mount and `/api/apps/rpc/close` on unmount via React 19 ref cleanup callbacks (0 new `useEffect` hooks).
  - Removed unimplemented `modal` slot from `GoatAppSlot` so every declared slot (`rail`, `right_dock`, `tab`) is genuinely mountable.
  - Strict iframe sandbox safety: `sandbox="allow-scripts"` when `network: false` (never `allow-top-navigation` or `allow-popups`).
- **Apps Hub, GitHub Import / Publish / Remix & 4-Way Permissions:**
  - Curated catalog: `goat-canvas` (#1 · Pure Web/TS), `goat-hwp` (Rust-Wasm), `goat-slides` (PPTX), and `openpeach` (Level 2 `lazy_stdio` MCP sidecar).
  - `GitHubImportModal`: calls `POST /api/apps/rpc/preview_github` to render the real manifest (slots, permissions, MCP tools, `bundleId`, `remixOf`, and Level 2 Sidecar consent card); requires preview before install and binds Level 2 consent to the previewed `bundleId` via follow-up `set_permissions`.
  - `PublishRemixDrawer`: Private/Public GitHub Publish with mandatory code/manifest-only confirmation (`INV-02`), plus Local Overlay Remix badge, diff/reset, `remixOf` attribution, and empty-storage notice (`INV-02`).
  - `AppPermissionsPanel`: 4-way switches (`Local Agent` ON, `Bots` OFF, `External ACP` OFF, `Network` OFF per `INV-05`), host-reported `app.notGranted` pending approval banner & row badges (including newly added items after `update_sha`), and inline Level 2 sidecar consent approval bound to `app.bundleId`.
- **9-Locale i18n (`apps/web/src/i18n/`):**
  - Added `nav.apps` and lazy `goatApps` catalog group across all 9 supported languages (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`).

### A — Pre-Build Audit & Ratchets
- Verified zero new `useEffect`/`useLayoutEffect` hooks (used `useSyncExternalStore` + React 19 ref cleanup callbacks with `useStableCallback`).
- Verified zero `useMemo`/`useCallback`, zero `as any`, zero `!` assertions, zero native HTML `title` tooltips, zero `<form onSubmit>` without IME guards, zero raw hex/rgb literals in views/CSS, zero `<12px` fonts, zero `backdrop-filter: blur` on default overlays, zero `border-l-2`/`border-s-2` accent stripes, and zero `hot-map-subscriptions` or unwired module exports.

## 2. Verification Proofs

All commands ran fresh on the final working tree prior to commit:

- **i18n check:** `pnpm check:i18n` -> PASS (9 languages, 17,238 keys, 0 missing keys, 0 hardcoded UI text).
- **Repo ratchets:** `pnpm check:ratchets` -> PASS (0 regressions across all ratchets including `file-lines-over-1000: 0 / 0`, `recessed-precision-web-invariants`, `hot-map-subscriptions`, `ts-unreached-modules`, `react-effect-hooks`, `react-compiler-bailouts`).
- **TypeScript typecheck:** `pnpm --filter @goat2/web typecheck` -> PASS (0 errors).
- **Focused unit tests:** `pnpm --filter @goat2/web exec vitest run --project unit src/goat-apps/goatAppsPlatform.test.tsx src/app/rail.test.tsx src/ui-state/shellPolish.test.tsx src/ui-state/ime.test.tsx src/i18n/catalogGroups.test.ts src/artifacts/ArtifactFrame.hardening.test.tsx` -> PASS (6/6 files, 36/36 tests — covers `preview_github`, Level 2 `install_github` -> `set_permissions { sidecarConsent: true, bundleId }`, `app.notGranted` rendering, unrestricted `rail:app:*` pinning/unpinning, drag/keyboard/Customize-Rail reorder preservation, vertical `RailMorePopover` without tabs, IME composition guards, Outbox conflicts, and Permissions/Import/Remix/Publish flows).
- **Real Chromium bridge v2 browser tests:** `GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=... pnpm --filter @goat2/web exec vitest run --project browser src/goat-apps/goatAppsBridgeV2.browser.test.ts src/artifacts/ArtifactFrame.browser.test.ts` -> PASS (2/2 files, 9/9 tests — covers `getWithRev`, `expectedRev: 0` + `keepConflict: true` forwarding and HTTP 409 `conflict/<key>/<ms>` preservation, `keys(prefix)`, `/api/artifacts/storage/events` long-poll `kv_changed` + `app_tool_call` -> `window.goat.tools.handle` -> `POST /api/apps/rpc/tool_result`, `app_not_open` fallback, and `window.goat.composer.attachChip`).
- **Real Chromium Visual QA (`goat_screen_run` / `screen.openTab`):** Rendered `http://127.0.0.1:4179/?demo=1` in Light and Dark themes for Apps Hub, OpenPeach Level 2 Sidecar consent modal, and the vertical `RailMorePopover` (with `APPS ON RAIL` and `CUSTOMIZE RAIL` including `Apps`, no tabs) -> verified Recessed Precision palettes, opaque overlays, zero horizontal overflow, and clean visual parity.
- **NOT RUN:** Rust crate tests (`crates/**` untouched, owned by parallel Track A-Core lane); full monorepo `pnpm -r test` / Electron packaged app E2E (out of scope for Track A-Web branch; live end-to-end integration against Track A-Core `/api/apps/rpc/*` runs once both branches integrate).
