# Browser live view: private-content filter for the owner's own view

## Goal

Owner report (2026-12-16, screenshot): opening `https://naver.com/` in GOAT Desktop's right-panel Browser for a thread on
another machine (`RemoteBrowserLiveView`) blanked the whole viewport with "Hidden while the page shows private content".
Owner direction: lower the private-content filter a lot so the owner can sign in and use Gmail there.

Done means: every authenticated owner viewer (local Desktop/Web, a Desktop/Web on another of the owner's machines, the
owner's paired phones) sees sign-in pages, portals, cross-origin frames, heavy pages and pages an agent filled as they
are, without the page being paused, on both browser backends (headless Chromium in Rust, Desktop Electron); the owner's
phone can also take control of the browser tab and type. Every agent capture path (`screenshot`, `observe`, `read_page`,
`evaluate`, `fetch`, `pdf`, delivery sessions, `fill_*` fences) stays as strict as before, and no agent can reach
`live_frame`.

## Baseline & Audit Evidence

Baseline: `origin/goat2` `1a4c72e018` (fetched 2026-12-16).

Inferred from code at the baseline:

- Headless backend: `crates/goat2-host-screen/src/direct_cdp/ops_live.rs` `live_frame` encoded from `ops.rs`
  `masked_viewport_png`, the agent screenshot's pipeline: `freeze` (`Emulation.setScriptExecutionDisabled`,
  `Animation.setPlaybackRate 0`) on every frame, `known_secrets`, isolated-world collection, mutation watch, masks on
  fields, flagged text and opaque (cross-origin) frames, `mask_all` past the text budget, `redaction_refused` on any
  mismatch.
- Desktop backend: `apps/desktop/src/preview/automation/AutomationActions.ts` `captureLiveFrame` ran the agent secret
  fence and `captureRedactedPng` (`Screencast.ts` -> `CaptureRedaction.ts`: control session required, multi-frame
  masks, pre/post `verify()`, sensitive sign-in hosts), answering `redaction_refused`, `devtools_open` or
  `transient_frame_navigation`.
- Host hub: `crates/goat2-host-screen/src/screen/live_frames/worker.rs` maps `RedactionRefused | DevtoolsOpen |
  RedactionHistoryLost` to `PreviewFrameNoPicture::Private`, shown by web (`RemoteBrowserLiveView.tsx`) and mobile
  (`BrowserPreviewRouteScreen.tsx`) as the private notice.
- Who asks for `live_frame`: only the hub's worker, for authenticated WebSocket subscribers (local UI, paired phones,
  peer panel streams, control-media sockets). A screen cell cannot name it (`screen/tabs/method.rs` `TabMethod::route`,
  `tab_batch` `parse_allowed_step_method`); temporary web sessions get no preview frames
  (`ws/phone_policy.rs` `temporary_web_frame_allowed`).
- Phones: `ws/phone_live_view.rs` `MobileLiveView` defaulted to `BrowserView`: browser frames only, no
  `live_view_control`, so a paired phone (not account-verified) could watch but not take control. Remote live access
  (`goat2-host-kit` `live_access.rs`) defaults to view and control on every surface. The mobile app already offers
  take control when the host advertises `live_view_control` and the grant holds `orchestration:operate`
  (`apps/mobile/src/features/browser/BrowserPreviewRouteScreen.tsx` `canTakeControl`).

Observed (real sites, headless Chromium through `DirectCdpTabPort`, temporary probe, not committed): at the baseline
`live_frame` on naver.com, nid.naver.com sign-in, accounts.google.com and mail.google.com answered, but masked (the
sign-in password field and the cross-origin ad frame were gray boxes) and took 500-800 ms per frame in a debug build with
the page paused for each. The owner's `Private` blank therefore came from the Desktop backend's refusals on the machine
that runs the thread (reported screenshot; Desktop refusal paths inferred from code above).

## Decisions

1. The owner's live view is the owner's screen: `live_frame` gets no agent redaction, no secret fence and no paused
   page, for every authenticated owner viewer including paired phones. Owner decision 2026-12-16 ("폰도 다 보이고
   조작할수 있어야됨"), which overrides review round 1's P1 (send unredacted frames only to viewers who may take control;
   GOAT 1 withheld private frames from non-controllers). A round-2 implementation of that split (an opt-in `unredacted`
   flag and a relay capability) was dropped before push.
2. Paired phones' default live-view mode now includes browser takeover and input (`live_view_control`); desktop
   (computer use) frames and control stay opt-in (`GOAT2_MOBILE_LIVE_VIEW=full`), URL navigation stays off for paired
   phones (Rule 6), and control still needs `orchestration:operate` and remote live access allowing control.
3. Agent capture stays untouched: `masked_viewport_png_with_dpr`, `captureRedactedPng`, `CaptureRedaction.ts`,
   `RecordingRedaction.ts`, the secret fence and the idle poster are unchanged.
4. `PreviewFrameNoPicture::Private` and the worker mapping stay wire-compatible for older desktops; the new backends no
   longer produce those refusals for `live_frame`.
5. Desktop reports `viewportWidth/Height` only when the control session read the CSS viewport. A Desktop live frame
   carries the relay deadline (the host's 2.5 s capture deadline): a frame still queued behind another capture of the
   tab when it passes does not start, and the guest wake, the one capturePage attempt (1 s), the CDP capture (1 s) and
   the layout metrics (250 ms) are each cut to the time left; a timeout is `capture_timeout` and a late wake's frame
   capture is given back (review round 1 P2, round 2 P2).

## Change

- `goat2-host-screen`: `direct_cdp/ops_live.rs` `live_frame` = `Page.captureScreenshot` -> `encode_live_jpeg`;
  `screen/live_frames.rs` docs; tests for `tab_batch` steps (round 1 P3).
- `goat2-host-ws`: `ws/phone_live_view.rs` `MobileLiveView::BrowserView` admits browser take/release/input and
  advertises `live_view_control`.
- `goat2-contracts`: `ScreenTabRequest::LiveFrame` doc only (generated schema description).
- Desktop: new `preview/LiveFrameCapture.ts` (`captureLiveJpeg` in `Manager.ts`); `AutomationActions.captureLiveFrame`
  uses it without the fence.

## Verification

Red first (new tests against the baseline code, then the fix):

- Rust `direct_cdp::ops_live_human_tests::live_frames_show_a_sign_in_portal_as_the_person_sees_it` failed
  (`timeline fell 11 -> 293 ms behind during live frames`, then `password box [128, 128, 128]`);
  `a_person_signs_in_while_live_frames_stream` failed (`Rgb([128, 128, 128])`).
- Desktop `LiveFrameCapture.test.ts`, `ScreenLiveFrame.test.ts` and `PopupScreenshot.test.ts` failed with the baseline
  `AutomationActions.ts` and `Manager.ts` (`redaction_refused`, `devtools_open`, CaptureRedaction calls).
- `goat2-host` `browser_live_view_phone` (default-mode phone watches, takes control, types ASCII and Korean; desktop
  control refused): failed with the baseline `phone_live_view.rs` (`live_view_control` missing from the hello capabilities), passes now.

Review round 2 P2: `LiveFrameCapture.test.ts` "does not start a frame queued past its deadline, and gives back a wake
that answers late" failed with the round-1 `LiveFrameCapture.ts` and passes now.

Agent boundary: `the_agent_screenshot_of_the_same_portal_stays_masked`, the Desktop agent-screenshot refusals
(`redaction_refused`, `devtools_open`, fence after `fill_secret`), `agent_cells_cannot_reach_the_person_live_view_ops`
and `batch_steps_cannot_name_the_person_live_view_ops`.

Live checks (temporary probes, not committed): headless Chromium on naver.com, nid.naver.com sign-in,
accounts.google.com and mail.google.com, 4 of 4 unmasked 960x600 frames each (345-436 ms in a debug build), agent
screenshot masked; real Electron 45 `capturePage` + `encodeLiveJpeg` on naver.com and mail.google.com.

Gates: listed with results in the PR body.

NOT RUN: an end-to-end GOAT Desktop build driving the right-panel Browser against a second machine (the reported setup),
and a phone simulator run (`apps/mobile` is unchanged; the host now advertises the capability the app already uses).
FAILED (not caused by this change): `cargo test -p goat2-host-screen --lib resolve_thread_upload_roots_allows` fails on
this machine (`upload_guard_tests.rs:237`, `expected ".../home/projects/demo/input.csv" to be uploadable`); this change does
not touch `screen/upload_guard*`, and the rest of `cargo test -p goat2-host-screen` passes with it skipped.
NOT RUN: the same test on the base commit for comparison.
