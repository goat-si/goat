# Compaction and screen ingest diet, wave 1

## Goal

An agent that looks at screens should spend far fewer context tokens on pictures, trees and logs, and every
coordinate it reads off a smaller picture must still land on the same spot. Screenshots are normalized before they
reach the model, repeated views are not sent twice, desktop reads after an action return only what changed, and
output that is too long keeps its start and end with the whole text saved to a file.

Class C4 (tool contract, coordinate safety). Base: goat2 at 77331e85d1.

Out of scope by owner decision: isolating visual loops in subagents, and stripping or rewriting images or tool results
of earlier turns. The browser relay file crates/goat2-host-screen/src/screen/relay/tab_relay.rs is left alone.

## Baseline & Audit Evidence

Inferred from reading code at 77331e85d1 unless marked observed.

- tab.screenshot() returned the capture at device pixels as PNG with no size limit other than the cell's 2 MiB image
  budget (direct_cdp/ops_screenshot.rs, screen/tabs/images.rs).
- **Existing mis-click.** After tab.screenshot({ region }) the cell uses the cropped image for [x, y]
  (goat2-screen-cell/src/prelude.js, seen.image = image), but both backends keep the scale of the last whole capture
  and add no crop origin (ops_screenshot.rs, "the last whole image keeps that role"; ScreenTabExtras.ts records the
  scale only without a region). A click at [10, 10] of a crop landed at (10, 10) of the page.
- **Existing mis-click.** The size limit for remote desktop callers rewrites the image size, but on Linux and Windows
  the pixels go to the driver unchanged with the original capture's basis (engine/remote_proxy_guard.rs,
  desktop/target_points.rs click_at_basis).
- Desktop observe() asks the driver for a diff, but falls back to the whole tree when the driver has no diff support
  or any row is named by text beside it (desktop/observe/run.rs). The host's own snapshot comparison is reachable only
  through an argument the cell API never sends.
- The shared tool result limit (32 KiB, 8 KiB for one provider) replaced a larger result with its first 1,024 bytes.
  The rest was lost (goat2-host-ports/src/mcp/outbound.rs). Console lines past 16 KiB were dropped, newest first.

## Decisions

Revised after the first plan audit, which found six blocking problems. All twelve findings are resolved below.

1. **One mapping, owned by the host.** Every delivered image gets a region id. The host keeps for it: the page scale of
   its capture, the crop origin, the size before resizing and the delivered size. A point is converted to logical
   coordinates first and then to the pixels of the newest capture that the backend holds for that real tab. The
   newest scale is kept per tab, shared by every binding of it, and stored before the host can refuse the image. It
   changes only for a whole capture or a crop that reports the fields of decision 4, because an older desktop app
   does not record a crop's scale. After a screenshot call without a usable reply the scale is unknown and points are
   refused until the next capture.
2. Conversion covers x and y, point, sourcePoint, toPoint, destinationPoint, path, condition and condition.target. It
   runs once, when a step is sent. A batch checks every point before its first step and sends nothing if one is bad.
3. A point without a region id means the newest image delivered to that binding. With no such image, or with an unknown
   id, it is refused as stale_reference and nothing is sent. The cell applies its own check for a current image to every
   screenshot point, whatever call shape carries it.
4. Both backends report sourceWidth, sourceHeight, cropX and cropY in the pixels of the scale they recorded. Fractions
   are allowed. A crop from a backend that does not report them is mapped by its logical rectangle, and its points are
   refused when the page is pinch zoomed.
5. The desktop app applies the visual viewport offset when it crops, as the headless browser does. Its recorded scale
   belongs to one document: after a navigation a screenshot pixel is refused as stale_reference.
6. A cached zoom rectangle is converted through its source image. The zoomed picture itself cannot be clicked, and the
   cell says to use crop when a clickable close-up is needed. The host records it as the newest image, so a point
   without a region id is refused too. A contact sheet cannot be clicked either and leaves the newest image as it was.
7. Default long edge 1280 px. detail: "high" allows up to 2048 px, and 1568 px for remote desktop callers. The remote
   limit is applied in the same step, so the hash, format and size describe what is delivered. Nothing is enlarged.
8. scale is image pixels per logical pixel, so scale: 0.5 gives the same picture size on 1x and 2x displays. crop is in
   logical coordinates (viewport CSS pixels, or window points). region stays as another name for crop.
9. An opaque PNG over 100 KiB becomes JPEG at quality 80 when that is smaller. An explicit format wins.
10. The hash covers the delivered pixels exactly. Hashes count as seen only when the picture was attached to a finished
    cell. An unchanged view still gets a new region id, so its points work.
11. **Redaction first.** The complete text goes through the host's redaction before it is cut or saved. The cell process
    cuts its console only between lines and says how many lines and bytes are missing.
12. A file path is offered only to a local thread with full file access. Everyone else gets the start and end with the
    omitted counts.
13. A desktop diff computed by the host needs a baseline whose complete text was in the final result of a completed
    cell, after cutting. Reads the cell makes on its own, reads it did not return and failed cells never count. Rows
    are compared by the number they carry, with their state and unshortened text, so a row the diff leaves out reads
    exactly as before. A row that changed depth, numbers that do not rise down the tree, or a diff longer than half
    the tree returns the full tree.
14. New code goes into new modules. The crop code moves out of Screencast.ts first, because that file is at its limit.

## Four-layer wiring

| Capability | Core | Contracts | Cell and tool surface | Skills and tests |
|---|---|---|---|---|
| Normalized screenshots | goat2-host-screen screen/image_ingest.rs | mapping fields on Shot, screen.run type text | tab.screenshot, app.screenshot, observe({ screenshot }) options scale, crop, detail, format, quality, dedupe | screen-code and browser guides, image_ingest tests, real browser tests |
| Point mapping, tabs | screen/tabs/shot_map.rs, crop origin from direct_cdp and the desktop app | sourceWidth, sourceHeight, cropX, cropY in the capture reply (additive) | [x, y] with regionId in click, hover, scroll, drag, path, waitFor, verify, batch | unit matrix, headless 1x and 2x click, drag and scroll tests, desktop app tests |
| Point mapping, windows | goat2-host-cua desktop/shot_delivery.rs, applied once at the entry of input and secret fill; engine/shot_ingest.rs | same Shot fields | app.click, drag, scroll, hover with [x, y] | macOS, Linux and Windows resolution tests, engine round trips with a scripted driver |
| Desktop diff | goat2-host-cua desktop/observe/host_diff.rs | baseSnapshotId, delta counts, resetReason | app.observe() after an action, { diff: false } for all rows | observe tests for add, change, remove, fallback |
| Contact sheet | screen/contact_sheet.rs | contact_sheet cell call | screen.contactSheet(captures, options) | composer tests, cell tests |
| Unchanged views | content hash in image_ingest.rs, hashes of attached pictures per turn | hash, unchanged on Shot | dedupe: true; the same picture twice in one tab cell is attached once | cell tests |
| Long output | goat2-host-kit output_spill.rs | truncated envelope with fullOutput | screen.run value and console, tab.observe and tab.read, every tool result over the limit | outbound tests, console tests, observe tests |

## Coordinate safety proof matrix

Each cell is a real page with small targets. The test takes the image, finds the target's pixel in the delivered image
and acts there, then reads which element and which page point received the event.

| Capture | 1x click | 2x click | 1x drag | 2x drag | 1x scroll | 2x scroll |
|---|---|---|---|---|---|---|
| Whole viewport under 1280 px | required | required | required | required | required | required |
| Whole viewport resized to 1280 px | required | required | required | required | required | required |
| scale: 0.5 | required | required | required | required | required | required |
| crop | required | required | required | required | required | required |
| crop with scale: 0.5 | required | required | required | required | - | - |
| Logical { x, y } after each capture | required | required | required | required | required | required |
| obs.ref(n) after each capture | required | required | - | - | - | - |
| Two bindings of one tab, older whole image after a newer crop | required | required | - | - | - | - |
| Failed capture, then a click on the earlier image | required | required | - | - | - | - |

Windows and desktop apps repeat the matrix in point resolution tests for macOS (window points) and for Linux and
Windows (capture pixels with the driver's basis).

Pinch zoom is covered for whole and cropped images in both browsers, and a crop from an older desktop app is covered in
the host tests. One table test has a row for every argument shape in decision 2.

Negative cases: a point outside the delivered image, a point with no image, a bad point late in a batch, an unknown region id, a page that navigated after the capture, a
window that moved, a crop outside the viewport, an image that cannot be decoded with scale or crop.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| feat/compaction-screen-diet-1 | screen ingest lane | everything above | in progress |

## Verification Proofs

Run on macOS (Apple silicon) with goat2 merged in at 617d9bfb92.

**Picture sizes.** One page of 12 cards with gradients, text and buttons, 1440x900 CSS px, headless Chromium. Captured
is what the backend handed over (and what an agent received before), delivered is what it receives now.

| Display | Request | Captured | Delivered | Change |
|---|---|---|---|---|
| 1x | default | 777,405 B, 1440x900 PNG | 179,075 B, 1280x800 JPEG | -77% |
| 1x | scale: 0.5 | 777,405 B, 1440x900 PNG | 67,174 B, 720x450 JPEG | -91% |
| 1x | crop 460x380 | 128,361 B, 460x380 PNG | 35,778 B, 460x380 JPEG | -72% |
| 2x | default | 2,359,641 B, 2880x1800 PNG | 184,727 B, 1280x800 JPEG | -92% |
| 2x | detail: "high" | 2,359,641 B, 2880x1800 PNG | 353,808 B, 2048x1280 JPEG | -85% |
| 2x | scale: 0.5 | 2,359,641 B, 2880x1800 PNG | 69,243 B, 720x450 JPEG | -97% |
| 2x | crop 460x380 | 362,421 B, 920x760 PNG | 95,254 B, 920x760 JPEG | -74% |

**Coordinates.**

- Tabs, real Chromium: screen/tabs/shot_browser_tests.rs finds a colored 18 px target in the delivered bytes and
  clicks, drags and scrolls that pixel at 1x and 2x for the whole, high detail, scale: 0.5, crop, uneven crop and crop
  with scale pictures. The page reports which element and point got the event. Logical points, element handles, an
  older picture after a newer crop, a bad point inside a batch and a navigated page are in the same file.
- Tabs, arithmetic: screen/tabs/shot_map_tests.rs has a row for every argument shape, two scales for one tab, an older
  desktop app and pinch zoom.
- Desktop app: ScreenTabShotPoints.test.ts covers its crop, 2x, pinch zoom, an older reply and a navigation.
- App windows: engine/shot_ingest_tests.rs sends pixels of seven kinds of picture at 1x and 2x through dispatch for
  macOS (window points) and for Linux and Windows (capture pixels). engine/tests/shot_points_tests.rs does the round
  trip through the engine with a scripted driver, with the cached zoom refusal.

**Other layers.** Desktop diff: host_diff_tests.rs applies each diff to the shown tree and must get the current tree.
Long output: long_output_tests.rs moves a secret across both cuts, byte by byte. A long result and console go through a
real cell in handoff_tests.rs, with and without full access. Contact sheet and dedupe also run in real Chromium.

**Independent review.** Round 1 on the final diff found 0 P0, 1 P1 and 7 P2, all fixed. The P1 was a wrong click on macOS:
a new binding of a window has no picture, and a pixel read off an earlier, shrunk picture went to the driver as it was.
Such a point is now refused as stale_reference on every system. Three older engine tests clicked a bare pixel that way
and now take the screenshot first, as they already did on Linux and Windows. The other fixes: pictures from before the
page could move are refused in batches and by explicit region id, a viewport change retires the picture, a capture that
is not delivered is forgotten, a stopped capture leaves the scale unknown, only a whole tree is compared, results over
the limit are redacted before they are cut, and a console kept in part says so.

Round 2 on the fixed branch found 0 P0, 0 P1 and 5 P2, also fixed. The one that could click the wrong place: a tab point
with a region id beside x and y, and no coordinateSpace, was read as CSS pixels. It now counts in the picture it names.
The others refused or dropped more than needed: an ephemeral capture that is not delivered keeps the earlier picture, a
capture that was never sent keeps the known scale, a result that fits once it is redacted is returned whole, and
network emulation no longer retires the picture.

A fresh review of the result found 0 P0, 1 P1 and 1 P2, both fixed. The P1 is older than this change: the host clears an
emulated viewport when the cell ends, but a picture of that layout could still be clicked in the next cell, and landed
elsewhere on the page. Emulating or clearing a layout now forgets the pictures of that tab in every binding, so the
pixel is refused as stale_reference. The P2: a batch step or condition whose point names only a region id was read as
CSS pixels. Every call shape now reads it as a pixel of that picture.

## Open Gaps

- NOT RUN: app windows against a real desktop driver (macOS, Linux or Windows). A scripted driver stands in.
- NOT RUN: the packaged desktop app's own browser. Its crop and point code is covered by tests with a fake page.
- NOT RUN: the opt-in Rust, web and full CI lanes. The pull request carries only the fast checks.
- tab.read() keeps both ends of a long page inline, without a saved file. scope and maxChars narrow it.
- tab.read() text is cut to the cell's budget before the host's own redaction of the result. The start was cut that way
  before, the end is new. A secret that only the host knows and that lies across a cut would leave a part of itself.
- A contact sheet cannot be clicked, but a pixel read off one is not recognised as such: [x, y] still means the newest
  screenshot. The guides say so.
- A diff the host computes needs the earlier tree in the result of a finished cell, so two reads inside one cell return
  the whole tree twice when the driver has no diff of its own.
- A pixel of a picture taken with dedupe counts in the picture the agent already has.

Failing before this change as well, on the same machine: goat2-host-screen upload_guard
resolve_thread_upload_roots_allows_workspace_scratch_and_downloads_and_blocks_personal_and_sibling, goat2-host-mcp
stdio_pool (7 tests), and, depending on load, goat2-host-mcp-dispatch force_stop_answers_when_the_engine_never_stops and
the desktop form test "chooses a file through a button in an iframe". The direct_cdp test
cross_origin_frames_in_the_pages_process_work_the_same needs about 1.85 MB of the 2 MB default test stack with and
without this change, and overflowed in two of the full runs here.
