# Browser live view: private-content filter for the person's own view

## Goal

Owner report (2026-12-16, screenshot): opening `https://naver.com/` in GOAT Desktop's right-panel Browser for a thread on
another machine (`RemoteBrowserLiveView`) blanked the whole viewport with "Hidden while the page shows private content".
Owner direction: lower the private-content filter a lot so the owner can sign in and use Gmail there.

Done means: the paired person's live view (`live_frame`) shows sign-in pages, portals, cross-origin frames, heavy pages
and pages an agent filled as they are, without pausing the page, on both browser backends (headless Chromium in Rust and
Desktop Electron), while every agent capture path (`screenshot`, `observe`, `read_page`, `evaluate`, `fetch`, `pdf`,
delivery sessions, `fill_*` fences) stays as strict as before, and no agent can reach `live_frame`.

## Baseline & Audit Evidence

Baseline: `origin/goat2` `1a4c72e018` (fetched 2026-12-16).

Inferred from code at the baseline:

- Headless backend: `crates/goat2-host-screen/src/direct_cdp/ops_live.rs` `live_frame` encoded from
  `ops.rs` `masked_viewport_png`, the agent screenshot's pipeline: `freeze` (`Emulation.setScriptExecutionDisabled`,
  `Animation.setPlaybackRate 0`) on every frame, `known_secrets`, isolated-world collection, mutation watch, masks on
  fields, flagged text and opaque (cross-origin) frames, `mask_all` past the text budget, `redaction_refused` on any
  mismatch.
- Desktop backend: `apps/desktop/src/preview/automation/AutomationActions.ts` `captureLiveFrame` ran the agent secret
  fence (`isFenced`, `withOriginGate`, origin drift checks) and `captureRedactedPng` (`Screencast.ts` ->
  `CaptureRedaction.ts`: control session required, multi-frame masks, pre/post `verify()`, sensitive sign-in hosts).
  Any of these answered `redaction_refused`, `devtools_open` or `transient_frame_navigation`.
- Host hub: `crates/goat2-host-screen/src/screen/live_frames/worker.rs` maps `RedactionRefused | DevtoolsOpen |
  RedactionHistoryLost` to `PreviewFrameNoPicture::Private`, which web (`RemoteBrowserLiveView.tsx`) and mobile
  (`BrowserPreviewRouteScreen.tsx`) show as the private notice.
- Who can ask for `live_frame`: only the host's `BrowserLiveFramesHub` and `live_control` (paired person's WebSocket
  subscriptions: desktop, web, phone, peer panel). A screen cell cannot name it: `screen/tabs/method.rs`
  `TabMethod::route` has no `live_frame`/`human_*` arm, and `tab_batch` steps parse through the same route.

Observed now (real sites, headless Chromium through `DirectCdpTabPort`, temporary probe not committed): at the baseline
`live_frame` on naver.com, nid.naver.com sign-in, accounts.google.com and mail.google.com answered, but masked (the
sign-in password field and the cross-origin ad frame were gray boxes) and took 500-800 ms per frame in a debug build with
the page paused for each one. The owner's `Private` blank therefore came from the Desktop backend's refusals on the
machine that runs the thread (reported screenshot; Desktop refusal paths inferred from code above).

## Decisions

1. The person's live frame is the person's own screen: it gets no agent redaction. Masking it protected nothing (the
   person can take control and type into the same page) and broke sign-in, Gmail and DevTools use.
2. Agent capture stays untouched: `masked_viewport_png_with_dpr`, `captureRedactedPng`, `CaptureRedaction.ts`,
   `RecordingRedaction.ts`, the secret fence and the idle poster are unchanged. The idle poster keeps skipping sign-in
   hosts and fenced pages (it is a stored image, and skipping it only shows a plain reload).
3. `PreviewFrameNoPicture::Private` and the worker mapping stay wire-compatible for older desktops; the new backends no
   longer produce those refusals for `live_frame`.
4. Desktop reports `viewportWidth/Height` only when the control session read the CSS viewport (with DevTools open the
   frame still draws, and input needs the debugger anyway).

## Change

- `direct_cdp/ops_live.rs`: `live_frame` = `Page.captureScreenshot` (JPEG 90, viewport, from surface) -> existing
  `encode_live_jpeg` (maxWidth 16..=960, quality 1..=100, 256 KiB budget), `allowHumanOwner` gate unchanged, no
  title/URL. `ops.rs`: dropped the now unused `masked_viewport_png` wrapper.
- `apps/desktop/src/preview/LiveFrameCapture.ts` (new): `wc.capturePage` (CDP `Page.captureScreenshot` for hidden
  popups or when capturePage cannot serve), bounded JPEG encode; wired as `captureLiveJpeg` in `Manager.ts`;
  `AutomationActions.ts` `captureLiveFrame` uses it with the ownership gate and byte cap, without the fence.
- `goat2-contracts` `ScreenTabRequest::LiveFrame` doc (and generated `HostFrame.schema.json`): description only.

## Verification (head `dbb2305a1e`)

Red first (new tests run against the baseline capture code, then the fix):

- Rust `direct_cdp::ops_live_human_tests`: `live_frames_show_a_sign_in_portal_as_the_person_sees_it` failed
  (`timeline fell 11 -> 293 ms behind during live frames`, then `password box [128, 128, 128]`);
  `a_person_signs_in_while_live_frames_stream` failed (`Rgb([128, 128, 128])`). Both pass now;
  `the_agent_screenshot_of_the_same_portal_stays_masked` passes before and after.
- Desktop: `LiveFrameCapture.test.ts` (2 of 3), `ScreenLiveFrame.test.ts` (2) and `PopupScreenshot.test.ts` failed with
  the baseline `AutomationActions.ts` and `Manager.ts` (`redaction_refused`, `devtools_open`, 12 CaptureRedaction
  calls); all pass now. The same tests prove the agent screenshot still answers `redaction_refused` / `devtools_open`
  and stays fenced after `fill_secret`.
- `screen::tabs::tests::agent_cells_cannot_reach_the_person_live_view_ops`: no cell method reaches `live_frame` or a
  `human_*` op.

Gates: see the PR for the final list with results.

Live checks (temporary probes, not committed):

- Headless Chromium, real sites, after the fix: naver.com, nid.naver.com sign-in, accounts.google.com and
  mail.google.com each gave 4 of 4 unmasked 960x600 JPEG frames (24-73 KB, 345-436 ms in a debug build); the agent
  screenshot of each still answered with its masked PNG.
- Real Electron 45 (`BrowserWindow` + `webContents.capturePage` + `encodeLiveJpeg`): naver.com and mail.google.com
  encoded to 960x579 JPEGs (53 KB, 12 KB).

NOT RUN: an end-to-end GOAT Desktop build driving the right-panel Browser against a second machine (the reported setup);
covered by the Manager-level Desktop tests and the real Electron capture probe above.
NOT RUN: `screen::upload_guard::tests::resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling`
fails on this machine in code this change does not touch; the rest of `cargo test -p goat2-host-screen` passes.
