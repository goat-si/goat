# Issue #6817: Bot chat link opens, right-click context menus, and link drag-selection

Base `origin/goat2`: `a468adbc` (rebased cleanly over `#6850` / `#6835` `d3f9e4f8`)
Branch: `fix/bot-chat-links-context-menu-selection-6817`

## Root causes and 4-layer wiring

1. **External links not opening on plain click and Cmd/Ctrl+click (`apps/desktop/src/window/subframeNavigationPolicy.ts`, `apps/web/src/browser/openEnvironmentUrl.ts`, `apps/web/src/components/chat/markdownSystemBrowserLink.ts`, `apps/web/src/localApi.ts`, `scripts/lib/os-side-effect-allowlist.ts`)**:
   - `isTrustedMainFrameWindowOpen` rejected `disposition: "background-tab"` (Cmd/Ctrl/middle click) and compared `d.frame !== c.mainFrame` solely by reference identity. Added `isTrustedMainFrame` (strict live top-level frame check with `frameTreeNodeId` / `(processId, routingId)` identity matching wrapped in `try/catch` fail-closed) and allowed `"background-tab"` while keeping subframes, `null`/detached frames, non-app URLs, `userGesture: false`, and `"other"` denied. Moved window-only guards (`isTrustedMainFrame`, `isTrustedMainFrameWindowOpen`, `createMainWindowNavigationGuard`, `createSubframeNavigationGuard`) into lazy `subframeNavigationPolicy.ts` so `rendererNavigation.ts` stays boot-only and the desktop boot chunk stays well under the 200,000-byte budget (`193.9 KiB`).
   - `openEnvironmentUrlExternally` previously bypassed `readLocalApi().shell.openExternal` and called `window.open` directly, and `markdownLinkNeedsExternalBridge` / `handleMarkdownLinkAuxClick` only routed `altKey` and editor links over IPC. Both now route desktop `http(s)` and protocol-relative links (safely falling back to `https:` on custom desktop schemes like `goat2:`) over `window.goat2Desktop.openExternal`, and `localApi.shell.openExternal` surfaces explicit `false` refusals without a redundant `window.open`.
2. **Missing right-click context menus on links and plain text (`apps/web/src/contextMenuSource.ts`, `apps/web/src/contextMenuFallback.ts`, `apps/web/src/components/ChatMarkdown.tsx`, `apps/desktop/src/window/guestContextMenu.ts`, `apps/desktop/src/mainSubsystems.ts`, `apps/desktop/src/main.ts`, `apps/desktop/src/window/threadPopouts.ts`)**:
   - `contextMenuForEvent` returned `undefined` while `ChatMarkdown.tsx` called `event.preventDefault()` first, suppressing native menus without rendering a DOM menu. Wired `contextMenuForEvent` to `showContextMenuFallback` (preserving mouse vs keyboard source), moved the `contextMenuForEvent` guard before `preventDefault()`, and prevented native context menus on right-clicks inside an open DOM menu stack.
   - Added `installAppWindowContextMenu` (lazy-exported through `mainSubsystems.ts` to keep the desktop boot chunk clean) and wired it on main and thread popout windows with `prefix: []`, no `downloadURL` on `defaultSession`, `contents.copyImageAt` instead of `net.fetch`, and zero-egress param sanitization (`linkURL`/`srcURL`/`mediaType`/`hasImageContents` stripped, `openExternal` omitted) for all untrusted/sandboxed subframes (`/live-visual-shell.html`, `/doc-viewer-shell.html`, `/artifact-shell.html`, loopback host `/api/assets/...` & `/api/artifacts/render/...`, and `about:srcdoc`).
3. **Drag-selecting a link initiating a link drag or grabbing earlier text (`apps/web/src/components/ChatMarkdown.tsx`, `apps/web/src/components/chat/MarkdownExternalLink.tsx`, `apps/web/src/index.css`)**:
   - Markdown links now set `draggable={false}` with `-webkit-user-drag: none` on non-chip / non-`[draggable="true"]` links and descendants plus `user-select: text`, keep decorative link favicons `pointer-events-none` (without `select-none`, preserving triple-click line selection), and suppress pointer mouseup clicks via `isSelectionClick(event)` when a drag-selection touches the anchor (preserving keyboard `Enter` activation).

## Audits (Neon x Neon)

- **A-Gate pre-build audit**: caught 1 P0 (subframe zero-egress & unguarded `defaultSession` download risk in `installAppWindowContextMenu`) and 4 P1s (`threadPopouts` `openExternal` wiring, `goat2:` protocol-relative normalization & `openExternal` `false` refusal, strict `WebFrameMain` identity guards, and `event.detail !== 0` selection-click ordering); all resolved before build.
- **C-Gate independent review**: **PASS** (0 P0, 0 P1, 3 P2s; all 3 P2s applied: required `isAppUrl` on `InstallAppWindowContextMenuOptions`, `try/catch` fail-closed wrapper on `isTrustedMainFrame`, and explicit `Alt+click` unit assertion).

- **Rebase C-Gate independent review (over `#6850` / `#6835`)**:
  - Round 1 caught P1 boot-chunk overflow (`200,131 > 200,000` bytes because `rendererNavigation.ts` was statically in the boot chunk while exporting window-only guards imported by lazy chunks) + 2 P2s (stale devlog SHAs and full 6-class subframe sanitization matrix in `guestContextMenu.test.ts`). Moved window-only helpers to lazy `subframeNavigationPolicy.ts` (boot chunk now `193.9 KiB`, `bootBundle.test.ts` PASS) and addressed both P2s.

## Verification (red -> green)

- **Fail-first (RED before fixes)**: desktop unit tests 4 failed (`rendererNavigation.test.ts`, `guestContextMenu.test.ts`), web unit `ChatMarkdownLinks.test.tsx` 4 failed, real Chromium `ChatMarkdownLinks.browser.test.tsx` 1 failed (`anchor.draggable === true`); rebase R1 `bootBundle.test.ts` failed (`200,131 > 200,000` bytes).
- **Fresh GREEN on rebased head over `origin/goat2` (`a468adbc`)**:
  - `pnpm --filter @goat2/desktop build`: pass (`boot: 193.9 KiB`, `<= 200,000 bytes`)
  - `pnpm --filter @goat2/desktop typecheck`: pass (exit 0)
  - `pnpm --filter @goat2/web typecheck`: pass (exit 0)
  - Desktop focused tests (`bootBundle`, `startupImportGraph`, `rendererNavigation`, `guestContextMenu`, `attachMainWindow`, `threadPopouts`, `threadPopoutWindow`, `ElectronProtocol`, `openExternal`): 69 passed, 0 failed
  - Web focused unit tests (`ChatMarkdownLinks`, `ChatMarkdownAlerts`, `ChatMarkdownFinalizedRemount`, `ChatMarkdownStreamingStability`, `MarkdownThreadLink.remote`, `contextMenuFallback.iconColumn`): 40 passed, 0 failed
  - Web Chromium browser tests (`ChatMarkdownLinks.browser.test.tsx`, `MarkdownFileLinkActions.browser.test.tsx`, `MarkdownFileLink.browser.test.tsx`): 15 passed, 0 failed
  - `pnpm check:ratchets`: pass (exit 0, 0 regressions)
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`

## NOT RUN

- `cargo fmt` / `cargo clippy -D warnings` (no Rust files touched)
- Live packaged macOS Electron desktop app click/right-click/drag smoke test (Linux host; Electron main-process navigation/context-menu handlers verified via unit tests and Chromium DOM/selection/context-menu behavior verified via headless Google Chrome Playwright browser tests)
- Full monorepo `pnpm test` across all unrelated packages
