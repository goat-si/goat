# Built-in browser (lane P3-B, slices 1, 2a and 2b): deliberate differences from v1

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
   application (`mailto:`, `zoommtg:`, ...). GOAT 2 asks only through the needs-you dock (docs/structure/70), which does
   not exist yet, so every such ask is denied and nothing is remembered: a page gets "denied" for location and the
   clipboard, and `mailto:` / app links do nothing. The fixed allow-list (`clipboard-sanitized-write`, `fullscreen`,
   `pointerLock`, `loopback-network`) is v1's. Removed when the dock ask path lands: `BrowserPermissions.ts` takes the
   ask as a port (`promptPermission`), and main.ts passes the dock bridge's `permissionDock.promptPermission`
   (`createBrowserPermissionDockBridge`), which denies without remembering while no dock listener is attached.
2. **One browser session.** v1 derived a partition per environment and browser profile (incognito included). GOAT 2
   has one persistent partition, `persist:goat2-browser`; `getPreviewConfig(environmentId, profileId?)` checks its
   arguments and returns that partition. `will-attach-webview` refuses every other partition.
3. **No `preloadUrl` in the webview config.** Main forces the guest preload in `will-attach-webview` (as v1 did), so the
   web half never names a preload.
4. **No picture-in-picture** (PRD decision 2026-11-29: no mini popup). `pictureInPicture` in the tab state is always
   `false`.
5. **Agent-driven guests use the desktop automation port rather than v1's `DesktopBrowserHost` / `serverTab`, and
   `window.open` new-tab links still open in the background only when the page asked for a background tab.** Agent
   tabs are driven through the host-to-desktop tab relay (`apps/desktop/src/screen/ScreenRelay.ts`,
   `crates/goat2-host/src/screen/relay.rs`) and `Manager.ts`'s `createAutomationPorts`
   (`apps/desktop/src/preview/automation/AutomationPorts.ts`; see "Agent page reads" and "Agent tabs" below), without
   v1's `serverTab` flag on `PreviewTabState`. `TabLife.ts`'s `setWindowOpenHandler` still sets `background` solely from
   `details.disposition === "background-tab"` (v1 also opened a new-tab link in the background when agent input led to
   the link).
6. **Later slices** (not missing behaviour of slice 1, listed so the gap is visible): find in page, color-scheme
   switching after creation, `setShown`, element picking and annotation, passkeys,
   cookie import, clearing cookies/cache, downloads, certificate approvals, the client-hint / Teams User-Agent request
   rewrites of `BrowserSession.ts:846-870`; private mode on focus of a secret field and during passkey ceremonies, and
   key-press labels on recordings (slice 2c).
7. **Screenshots hide secrets (slice 2a, GOAT 2 addition).** v1 saved the tab's pixels as they were. GOAT 2 masks the
   page before `capturePage` (`CaptureRedaction.ts`, rules only from `@goat2/secret-redaction`): every input,
   textarea and select shows a solid gray box with no text unless the ruleset finds its attributes and value harmless;
   text the ruleset flags (Bearer tokens, keys, ...) is drawn transparent; every iframe, frame, object and embed is not
   painted until its own document was masked and checked, so a frame that cannot be scripted stays blank. The masks
   are checked once more after the paint check, right before the pixels are taken. Without the debugger control
   session (DevTools open) or when a mask does not hold, the screenshot is refused with the failure reason
   `redaction-refused` (a GOAT 2 addition to v1's `PreviewCaptureFailure` reasons). A person chooses where this runs
   (`browserCaptureRedaction`, Settings > Browser): every site, every site except localhost (the default) or nowhere. A
   secret GOAT filled keeps its tab, its thread and its origin masked in every mode (`captureRedactionPolicy.ts`), and
   the headless browser follows the same setting (`ops_screenshot.rs`).
8. **Masks flash on screen during a capture.** The masks are real styles on the live page, so while a screenshot is
   taken (well under a second) the person sees fields turn gray, flagged text disappear and frames go blank, and the
   page's own scripts can see the added attributes and stylesheet. Everything is removed afterwards.
9. **Out of scope for capture redaction (slice 2a):** a secret split across several text nodes (each node is checked
   on its own), text drawn into a canvas or an image, text placed by CSS (`content:`), and pseudo-element colours
   other than `::selection` / `::first-line`. Text in a closed shadow root that is slotted from the light DOM is
   masked through its light-DOM parent only.
10. **Recordings hide secrets for their whole length (slice 2b, GOAT 2 addition).** v1 recorded the tab's pixels as
   they were. GOAT 2 puts the screenshot mask of item 7 on the page before the stream exists and holds it until the
   recording stops (`RecordingRedaction.ts`, rules only from `@goat2/secret-redaction`): the recording starts only
   after the mask was installed, verified, the page painted and verified again; otherwise `startScreencast` answers
   the failure `redaction-refused` (stage `recording-start`). While recording, every new document gets the mask before
   its own scripts run, a new cross-process frame is held paused until its masks are in (and stays blank if that fails
   or takes over 2 s), script-made shadow roots (open and closed) carry the mask from creation, a page replacing its
   `adoptedStyleSheets` keeps the mask, and each frame's masks are checked every 250 ms. Text that appears while
   recording starts hidden and is shown once the ruleset finds nothing in it (checked every 500 ms; masks are only
   ever removed by that check, never by the page). When anything cannot be verified (a new top-level page, a shown
   frame that navigated, a mask that stopped holding, a shadow root found without the mask, a lost debugger) the tab
   is reported private (`recording.onPrivate`, a GOAT 2 event) until it verifies again, and the app's compositor
   draws a private frame meanwhile. The masks come off after `stopScreencast`, on window close and when the tab
   closes (GOAT 2: a closed tab's recording ends with it).
11. **The person sees the recording masks.** As with screenshots (item 8) the masks are live styles: during a recording
   fields show gray boxes, new text appears a moment after it is added (when the 500 ms check clears it), a typed value
   in an ordinary field is hidden until the next check, and a new page's text is hidden for its first half second or
   so. The page's scripts can see the masks, the per-recording attribute names and key, the extra adopted
   stylesheets and the wrapped `attachShadow` / `adoptedStyleSheets` setters; a page can only use that to reveal what
   it already holds.
12. **No cursor or key labels inside the page.** v1 drew its recording cursor and key-press badges into the page
   (`RecordingCursor.ts`, `RecordingCursorEvent.ts`, `RecordingInput.ts` key labels, the
   `preview:recording-controller/-pointer/-key` channels). GOAT 2 draws one cursor on the app's canvas compositor
   (PRD browser.md row 16, part3/cursor.md row 10): the guest preload reports the person's pointer while recording
   (`pointer-move` in video pixels, at most one per animation frame, a GOAT 2 input) and presses as v1's
   `DesktopPreviewRecordingInput`. v1 read `showKeyPresses` / `showMousePresses` from its client settings (both off by
   default); GOAT 2 has no such settings yet and always forwards presses, never key labels. The pointer inside an
   iframe is not reported (the preload runs in the top document only, as v1's cursor did).

## Recording gaps for owner sign-off (slice 2b)

- **Declarative closed shadow roots** (`<template shadowrootmode="closed">` in the HTML) are made by the parser, not by
  `attachShadow`, so they carry no mask until main finds them (a DOM push or the 1 s scan, about one round trip). The
  tab goes private as soon as such a root is found, but the frames before that are already in the video.
- **A page emptying its `adoptedStyleSheets` in place** (`document.adoptedStyleSheets.length = 0`, which skips the
  setter) loses the mask until the next animation frame puts it back; the 250 ms check is the backstop.
- **The private flag is after the fact**: frames recorded before an unverified state was detected are not replaced.
- **A screenshot taken during a recording** leaves cross-process frames blank (the recording holds the frame
  auto-attach the screenshot would otherwise use).
- Item 9's limits (split secrets, canvas and image text, CSS `content:`) apply to recordings too.

## Known gap reported to the coordinator

- Forwarded shortcuts are not wired yet. The desktop forwards only the shortcuts the app registers with
  `setForwardedShortcuts`, and nothing in GOAT 2 calls it yet, so today every shortcut stays with the page. Wiring
  needs both halves: the web app registering its commands with `setForwardedShortcuts` and a preload listener for
  v1's channel `desktop:menu-action` (v1's `desktopBridge.onMenuAction`) that runs the forwarded command.

## Agent page reads (automation port, observe() / logs())

v1's agent read the page through a Playwright aria snapshot (a YAML text tree with masked values,
`S/ServerBrowserPage.ts:535-620` @916b5ccc1b2), `read` (markdown render, `S/pageRead.ts`), `logs`, `status` and
`evaluate`. GOAT 2's agent gets page content only through `observe()` and `logs()` (apps/desktop/src/preview/automation/Observation.ts);
the CDP lease carries input, navigation and geometry only (owner decision 2026-11-30). Kept: title, URL, ordered visible
text, links with hrefs, buttons and other roles with names, form fields with kind / filled / required / checked /
selected option labels, heading level, the states v1's tree showed (active, checked, mixed, disabled, expanded, pressed,
selected) plus focused / pointer / occluded / offscreen, boxes, frames, an open dialog's type and message, console /
exception / failed-request logs, and stable element ids (backendNodeId per frame; P3-S builds `[N]` refs on them).
Caps follow v1's screen observe (4096 elements, name 1024, text 4096, URL 8192) with `truncated` and per-reason
`omitted` counts. Dropped or changed:

1. **No typed values.** v1 showed a text field's value after `:` in the tree (masked when private). GOAT 2 shows
   only whether a field is `filled`; select fields keep their chosen labels, checkboxes their state.
2. **Cross-origin iframes are omitted** (marked `cross_origin` with their ids). v1's aria tree included them through
   Playwright's per-frame sessions. Closed shadow roots are marked `closed_shadow`.
3. **No raw tree, `@layers` header, `diff`, `actionTimeline`, scope by CSS selector or `getBy…()` locator strings.**
   P3-S builds refs, diffs and compaction on the element list.
4. **No `evaluate`** until a guarded evaluate port (later slice); no cookie or storage reads (v1 had them only through
   `evaluate`).
5. **logs have no request ids, durations or successful requests**; network entries keep method, status and the URL
   without credentials, query values or fragment.
6. **No `read` paging (`revision` / `offset`)**: `observe()` is one capped snapshot.
7. **Masking runs once over all text in output order** (v1 masked each tree and text separately), so a secret split
   across neighbouring text runs or log entries is masked in each part. A page that re-encodes a secret itself (hex,
   base64, reversed) is not recognised, as in v1.

v1 performance hazards not carried over: the full aria walk plus full `body.innerText` on every call, the secret scan
run twice per snapshot, and masking unbounded page text (GOAT 2 trims each text slot to its cap plus 4096 characters
before masking and stops reading past the total budget).

### Delivery session and accepted residuals (owner decision 2026-11-30, option A)

Every `observe()` / `logs()` result passes P3-B's delivery session (DeliverySession.ts) before it leaves the port. The
session is keyed by thread, shared by the thread's tabs and kept in desktop memory only. It masks with the union of the
thread's tab secrets, checks each delivery joined to the last 4096 characters already sent, and refuses a delivery
whose whole tokens of 3 or more characters would, together with earlier ones, cover a protected value (or one of its
encoded or numeric forms). Hitting a cap answers `redaction_history_lost` for that thread. Accepted risk, recorded
by the owner:

- **Desktop restart.** The session starts empty (no secrets at rest); the first read carries `historyReset`. A
  fragment sent before the restart plus one sent after could rebuild an old value. Tabs restored at start are
  observed strict until they navigate or reload: fields and editable elements carry only their kind and filled state.
- **Fragments under 3 characters** and **values a page re-encodes itself** are not recognised.
- **Geometry numbers** are page-controlled.

### Agent tabs (automation port, slice I1)

An agent opens its tabs as Browser tabs of its thread's right panel, added in the background: the person's current tab,
their new-tab placeholder and the panel's open or closed state stay as they are, and the guest starts at once (the
"no guest until shown" rule does not apply to agent tabs; at most 6 per thread and 24 per app). v1 ran agent tabs as
server Playwright sessions. After an app restart an agent tab comes back as an ordinary Browser tab of the thread (no
guest until shown); the port no longer drives it, and the agent opens a new one.

A `<a target="_blank">` link or `window.open` popup opened from an agent tab becomes a managed popup tab named
`<openerTabId>:popup:<n>` (`PopupLifecycle.ts`): each opener numbers its popups from 1, never reuses a number, and a
popup opened by a popup counts against the same top-level opener. It shows up in `list_tabs` with `isPopup`,
`openerTabId`, `adopted` and `hidden`, and `select_tab` by its `tabId` (or URL) adopts it so the returned tab ref
drives every tab op. There are no separate popup list or adopt ops. The headless server browser names, lists and
adopts its popups the same way, without `hidden` since it has no windows to show: the Rust DirectCDP backend (`crates/goat2-host-screen/src/direct_cdp/popup.rs`).

### Reload chords (2026-12-10, GOAT 2 addition)

v1 reloaded a focused page on Cmd/Ctrl+R (`previewRefresh.ts`) and offered Hard reload only in the More menu
(`apps/web/src/components/preview/PreviewMoreMenu.tsx:94`): Cmd/Ctrl+Shift+R in a page did nothing, and with focus on
the address bar or toolbar the desktop's View > Reload and Force Reload accelerators reloaded the whole app window.
GOAT 2:

- In a focused page, Cmd+Shift+R (macOS) or Ctrl+Shift+R (Windows, Linux) hard-reloads it (`reloadIgnoringCache`,
  `apps/desktop/src/preview/Input.ts`, `previewHardReload.ts`). A held chord reloads once. A binding the person put on
  that chord keeps it: the renderer forwards it with the page's forwarded shortcuts (`forwardedShortcuts.ts`), so the
  page is left alone and the app gets the command (it runs when it is one the page can forward, as before).
- With focus in the Browser panel's own chrome (address bar, toolbar, find bar, tab strip), Cmd/Ctrl+R refreshes and
  Cmd/Ctrl+Shift+R hard-reloads the panel's page (`apps/web/src/ui-state/browserReloadShortcut.ts`, run by
  `Goat2BrowserHost.tsx`), unless the person bound that chord to a command. Outside the panel both chords still reload
  the app. Hosted web (no desktop bridge) leaves them to the web browser.
- Shift+Click on Refresh hard-reloads (`PreviewChromeRow.tsx`, adapted). The More menu's Hard reload item and the
  shortcuts cheatsheet show the chord.
- A person holding live control of a browser session reloads it with the same chords (`live_view_input`
  `{ type: "reload" }`, with `ignoreCache: true` for the hard reload); a desktop app window still gets them as keys.
- The headless server browser honours `tab.reload({ ignoreCache: true })` (`crates/goat2-host-screen/src/direct_cdp/`); before, it validated the flag and did a plain reload. The Aside engine
  still reloads plainly: its tab API names no cache bypass (`crates/goat2-host-screen/src/screen/engines/aside.rs`).

