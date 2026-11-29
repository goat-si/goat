# Built-in browser (lane P3-B, slice 1): deliberate differences from v1

Pinned v1: `916b5ccc1b2` (`goat-si/goat`, read with `git show 916b5ccc1b2:<path>`). GOAT 2 code: `apps/desktop/src/preview/`,
`apps/desktop/src/window/guestContextMenu.ts`, `apps/desktop/src/main.ts`, `apps/desktop/src/preload.cts`.

Everything not listed here behaves as v1's desktop preview manager (`apps/desktop/src/preview/Manager.ts`): tab state and
its events, the register/close generation guard, navigation with redirects and Stop, load failures kept through
`did-stop-loading`, favicon capture, audio, zoom steps, human input (controller `human` for 750 ms after a click or key),
mouse back/forward inside the tab, forwarded and page-first shortcuts, the refresh chord, native popups for sign-in
flows, `window.open` new tabs as open-link events, the debugger control session (opaque white default background,
console release, busy-page probe, DevTools hand-off) and the guest context menu.

## Differences that stay until the named work lands

1. **Permission asks deny until the needs-you dock exists.** v1 asked with a dialog over the window
   (`BrowserSession.ts:331-375`) for geolocation, clipboard reads, camera/microphone and links that open another
   application (`mailto:`, `zoommtg:`, ...). GOAT 2 asks only through the needs-you dock (structure/70), which does
   not exist yet, so every such ask is denied and nothing is remembered: a page gets "denied" for location and the
   clipboard, and `mailto:` / app links do nothing. The fixed allow-list (`clipboard-sanitized-write`, `fullscreen`,
   `pointerLock`, `loopback-network`) is v1's. Removed when the dock ask path lands: `BrowserPermissions.ts` takes the
   ask as a port (`promptPermission`), and main.ts passes `denyUntilDockAsks` today.
2. **One browser session.** v1 derived a partition per environment and browser profile (incognito included). GOAT 2
   has one persistent partition, `persist:goat2-browser`; `getPreviewConfig(environmentId, profileId?)` checks its
   arguments and returns that partition. `will-attach-webview` refuses every other partition.
3. **No `preloadUrl` in the webview config.** Main forces the guest preload in `will-attach-webview` (as v1 did), so the
   web half never names a preload.
4. **No picture-in-picture** (PRD decision 2026-11-29: no mini popup). `pictureInPicture` in the tab state is always
   `false`.
5. **No agent-driven guests yet.** v1's server relay (`DesktopBrowserHost`, `serverTab`) is not in GOAT 2, so a new-tab
   link opens in the background only when the page asked for a background tab (v1 also did so when the agent's
   input led to the link).
6. **Later slices** (not missing behaviour of slice 1, listed so the gap is visible): find in page, color-scheme
   switching after creation, `setShown`, screenshots and artifacts, recording, element picking and annotation, passkeys,
   cookie import, clearing cookies/cache, downloads, certificate approvals, the client-hint / Teams User-Agent request
   rewrites of `BrowserSession.ts:846-870`.

## Known gap reported to the coordinator

- Forwarded shortcuts leave the guest on v1's channel `desktop:menu-action` (`workspaceFocus.ts`), but GOAT 2's preload
  has no listener for it yet (v1's was `desktopBridge.onMenuAction`), so a shortcut pressed while a page has focus is
  taken from the page and not yet acted on by the app.
