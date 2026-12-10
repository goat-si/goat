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
  shared keybinding packages. A person's own keybinding on Cmd/Ctrl+Shift+R wins in both places: in the page the
  renderer forwards it with the page's forwarded shortcuts (page-focus context, as the existing forwarding), in the
  panel chrome the handler defers to a binding the app's keydown dispatcher resolves (its default context, so a
  `when: previewFocus` binding that dispatcher never runs cannot leave the key to Force Reload). v1's Cmd/Ctrl+R in a
  page keeps v1's order (review round 1, P1 fixed, one P2 answered).
- The headless hard reload waits for the main frame's DOMContentLoaded lifecycle event of a new loaderId on the
  helper's CDP session (review round 1, P2 fixed). The deadline and the request's abort signal cover the whole call,
  CDP session setup included, and no step sends Page.reload once either ended it (review round 2, P1 fixed).
  It succeeds only once Page.reload itself was accepted (review round 3 P2, fixed forward).
- Review (Codex gpt-6.1-terra xhigh, owner asked for rounds until zero P0/P1): round 1 CHANGES REQUIRED (1 P1, 2 P2),
  round 2 CHANGES REQUIRED (1 P1), round 3 APPROVE with no P0/P1.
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
| `goat2_fix-browser-hard-reload` | fix-browser-hard-reload lane | red tests `d1b166292f`, fix `9e31dcfb7f`, review round 1 fixes `c3ebc4ea73`, round 2 fix on top | see PR (2026-12-11) |

## Verification Proofs

Observed on a Linux lane machine, tree of `c3ebc4ea73` unless noted:

- Red first: at `d1b166292f` the new desktop guest tests failed 5/8, the web panel/menu/cheatsheet/live-control tests
  failed 8, and the helper tests failed 2 (real chrome-headless-shell: `ignoreCache: true` sent `Cache-Control: max-age=0`).
  The real-Chromium address-bar test and the forwarded-binding test fail with the old code restored and pass with the fix.
- `cd apps/desktop && node --test 'src/**/*.test.ts'`: 1457 tests, 5 failures, all in
  `src/updates/applyVerifiedUpdate.test.ts` and identical on the untouched tree (`9e31dcfb7f` run).
- `cd apps/web && pnpm exec vitest run --project unit --project unit-compiled`: 1015 files, 7139 passed (`9e31dcfb7f`);
  seam + ui-state rerun on the final tree: 413 files, 3020 passed. Browser project (Chromium) for the Browser panel:
  all passed, including the new address-bar key test.
- `cd apps/browser-helper && vitest run` (sandbox off, chrome-headless-shell): all passed except
  `childFramesAndPdf.test.ts` inline PDF, which fails the same way on the untouched tree.
- `pnpm -r typecheck` 0, `pnpm check:ratchets` 0 (ceilings unchanged), `pnpm check:i18n` 0 problems,
  `python3 scripts/v1-lift.py --check` 0 problems, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Screens: the shortcuts cheatsheet (vite fake host, Playwright) and the Browser tab More menu (Chromium harness),
  light and dark, attached to the PR.

NOT RUN: macOS and Windows runs of the Electron probe and of the packaged app (Linux only here); cargo tests (no Rust
change); the GOAT Desktop app end to end against a live host (the Electron probe and the unit, jsdom and Chromium
tests cover the paths).

## Open Gaps

1. Aside engine: `tab.reload({ ignoreCache: true })` still reloads plainly until Aside's tab API offers a cache bypass.
2. macOS menu-versus-renderer ordering is from Chromium's design and Electron's `before-input-event` contract; the
   probe ran on Linux only.
