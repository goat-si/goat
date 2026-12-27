# Side panel tab zoom

## Goal

While the right panel's Browser tab or an artifact has focus, or was pressed last, Cmd/Ctrl with `+`, `-` or `0` zooms that tab only.
In the chat, the sidebar and every other panel tab the same keys keep zooming the whole window. A tab that is not at 100% shows its
level in its own toolbar. A click on the level goes back to 100%.

## Baseline & Audit Evidence

- Baseline: `7444d9056c` (branch base on `goat2`).
- Read: chords pressed inside a web page already reached the tab (`apps/desktop/src/preview/Input.ts`). Focus in the browser toolbar, the
  tab strip or an artifact fell through to the View menu accelerators, which always zoomed the window (`zoomMain` in
  `apps/desktop/src/main.ts`).
- Read: `Cmd/Ctrl+Shift+=` was not forwarded out of a focused page, so the `+` key did nothing there.
- Observed (built desktop app, real key presses): a window zoom replaced the zoom of every built-in browser page. A page at 125% drew at
  110% and then 100% while GOAT still held 125%. Electron gives a window's zoom to its guests.
- Observed: 37 of 61 desktop preload and channel tests fail on the baseline. `savedDownloadsPreload.ts` (#7392) was missing from the test
  loader and from two test inventories.
- Observed: `host-core-src-lines` is over its ceiling on the baseline (88062 / 88000). #7570 owns that.

## Decisions

- Lane: the page decides, the window is the fallback. A keydown in GOAT's page is taken in `apps/web/src/ui-state/panelZoom.ts`, as
  `browserReloadShortcut.ts` does for reload. For a key the page never sees (focus inside a sandboxed artifact frame) and for a click in
  the View menu, main asks the page (`goat2:zoom-request`). The page takes it or hands it back (`goat2:zoom-window`). Without a live app page
  the window zooms at once.
- Lane: one rule for artifacts wherever their viewer is shown, so the Artifacts page behaves as the side panel does.
- Lane: one level per panel tab (thread, machine, artifact), kept in memory. Pages use 50% to 200%. The SVG and Mermaid canvas keeps its
  25% to 400% stops and its own control.
- Lane: text zooms with CSS `zoom`. The HTML frame is scaled and laid out in the room it then has, as browser zoom does. The phone
  preview keeps 390 px for its document and grows on screen.
- Lane: on the hosted web a small script in the frame reports the chord. An artifact can send that message itself, so it only ever moves
  its own level, and only while its frame is shown, focused and still on its first document.
- Lane: evening out split panes keeps `Cmd/Ctrl+Shift+=` wherever panes are on screen (its capture listener runs first).
- Lane: built-in browser pages keep their own zoom when the window zooms.
- Lane: in an artifact header narrower than 30rem the title now shrinks before the More menu wraps to a row of its own.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/sidepanel-tab-zoom` | side panel tab zoom lane | web and desktop routing, artifact zoom, toolbar control, i18n, tests | see PR (2026-12-27) |

## Verification Proofs

- Built desktop app on Linux with real key presses, demo data: header, keypad, tab strip, inside the HTML frame, View menu, address bar and
  inside a web page all moved only the tab. Composer, sidebar and chat text moved only the window. Before and after a window zoom a page at
  125% stayed at 125%.
- `apps/web/e2e/artifact-tab-zoom.spec.ts`: every kind grows in real layout, and the frame keeps its place.
- Web unit suite: 13,168 of 13,183 passed, 3 skipped, 12 failed. One was this branch's own (the export list in
  `apps/web/src/narrowEntries.test.ts`, updated since). Eleven are `AccountMeshJoinPanel.recovery.test.tsx`, where the first test ran into
  its 5 s limit on a loaded machine. The file passes alone.
- Web browser tests for artifacts, the browser tab and the right panel: 120 passed. Desktop suite: 2,866 passed, 11 skipped, 3 failed. The three
  (`apps/desktop/src/runtime/compileCache.test.ts`) fail the same way on the baseline.
- Typecheck (web and desktop), frontend layers, i18n (9 languages, 0 missing), React Compiler bailouts (0), surface parity, web flat check,
  discipline (0) and the entry bundle budget pass. The only ratchet over its ceiling is `host-core-src-lines`, unchanged from the baseline.
- Independent review (`gpt-6.1-terra`, xhigh): round 1 found one P1 (a zoom reached every visible Browser tab), fixed. Round 2 found 0 P0 and
  0 P1. Its two P2 findings are fixed too.

NOT RUN: macOS and Windows desktop runs. NOT RUN: Rust checks (no Rust file changed).

## Open Gaps

- A zoom chord pressed inside an HTML artifact frame in a plain web browser that a host serves directly still zooms the browser page. That
  frame's document comes from the Rust host (`crates/goat2-host-assets/src/artifact_render/bootstrap.rs`), which would have to add the same
  small script. The toolbar control and the More menu work there.
- A browser tab shown as a live picture from another machine has no page here to zoom, so it keeps the window zoom.
