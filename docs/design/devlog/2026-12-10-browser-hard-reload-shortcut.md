# Browser hard reload shortcut (Cmd/Ctrl+Shift+R)

## Goal

Cmd+Shift+R (macOS) / Ctrl+Shift+R (Windows, Linux) hard-reloads the active built-in Browser tab (cache bypassed)
whenever the Browser panel or its page has focus, and never force-reloads the GOAT window there. Outside the panel the
app's View > Force Reload keeps working. Owner bug report, 2026-12-10 (a VitePress SPA in a Browser tab).

## Baseline & Audit Evidence

Baseline `origin/goat2` `3aaaf1a367`.

- Inferred from code: the guest's before-input handler (`apps/desktop/src/preview/Input.ts`) handles only v1's
  refresh chord (`previewRefresh.ts` excludes Shift), and the guest ignores application menu shortcuts
  (`setIgnoreMenuShortcuts(true)` on attach), so the chord typed in a page was dropped.
- Inferred from code: the View menu registers `CmdOrCtrl+R` / `Shift+CmdOrCtrl+R` on the main window's contents
  (`apps/desktop/src/window/DesktopApplicationMenu.ts`, `main.ts runMainContentsCommand`), and no renderer handler
  consumed the chords in the Browser panel's chrome, so they reloaded the whole window from the address bar.
- Observed (Electron 45.5.0 under Xvfb, real X key events via xdotool, scratch probe outside the repo):
  - focused renderer input, no handler: `MENU forceReload accel=true`;
  - renderer keydown `preventDefault()`: page keydown seen, no menu click;
  - focused `<webview>` with `setIgnoreMenuShortcuts(true)`, no handler: guest before-input only, nothing happens
    (the bug);
  - same with `setIgnoreMenuShortcuts(false)`: `MENU forceReload` fires (the app reloads);
  - guest before-input `preventDefault()` + `reloadIgnoringCache`: guest hard reload, no menu click.
- Inferred from code: contracts already carry `ignoreCache` on `ScreenTabRequest::Reload`
  (`crates/goat2-contracts/src/screen_relay.rs`) and `LiveViewInputEvent::Reload` (`preview_frames.rs`); the host
  parses it (`crates/goat2-host-screen/src/screen/tabs/request_page.rs`) and the desktop passes it to CDP
  (`apps/desktop/src/screen/ScreenTabOps.ts`). The headless helper validated it and did a plain reload
  (`apps/browser-helper/src/tabNavActions.ts`); the Aside engine drops it (`engines/aside.rs`, Aside's `tab.reload()`
  takes no options). `RemoteBrowserLiveView` is read-only (no input, no reload control).
- GOAT 1 @ `916b5ccc1b2` has the same gap: Hard reload only in `PreviewMoreMenu.tsx:94`, no chord.

## Decisions

- Fixed chords (like v1's refresh chord), no new keybinding command: adding one would change the v1 contracts and
  shared keybinding packages. A person's own keybinding on the chord wins in both places (forwarded layout bindings in
  the page, any resolved binding in the panel chrome).
- The panel chrome uses the Cmd+F focus rule (`isBrowserSurfaceFocused`) and sends the existing preview action bus a
  new `hard-reload` action (`previewActionBus.ts` adapted); Cmd/Ctrl+R there refreshes the page too, so both chords
  mean the page while the panel has focus. Key repeats stay consumed without reloading again (an unconsumed repeat
  would reach Force Reload).
- The R key matches by letter on Latin layouts and by `KeyR` when the layout types a non-Latin letter (Korean),
  as the keybinding matcher does; Dvorak's "p" on that key does not reload.
- Live control of a browser session maps the chords to `live_view_input` reload (hard: `ignoreCache: true`).
- Contracts unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-browser-hard-reload` | fix-browser-hard-reload lane | red tests `d1b166292f`, fix on top | see PR (2026-12-10) |

## Verification Proofs

Recorded in the PR description with the head SHA.

## Open Gaps

1. Aside engine: `tab.reload({ ignoreCache: true })` still reloads plainly until Aside's tab API offers a cache bypass.
2. macOS menu-versus-renderer ordering is from Chromium's design and Electron's `before-input-event` contract; the
   probe ran on Linux only.
