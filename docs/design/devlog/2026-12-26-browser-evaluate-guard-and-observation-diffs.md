# Browser evaluate guard, annotated screenshots and observation diffs

## Goal
Page scripts an agent runs cannot reach out through a worker or a peer connection. Numbered boxes land on their elements
on scrolled and zoomed pages. Reading a long page again returns what changed.

## Baseline & Audit Evidence
Baseline `4bd4fa0f99`, 2026-12-26.

- Observed: both guards allowed all 27 worker, service worker, peer connection and WebTransport expressions in the new
  test list.
- Read from code: desktop element bounds are document-relative (`apps/desktop/src/preview/automation/Observation.ts:766`),
  direct browser bounds are viewport-relative (`crates/goat2-host-screen/src/direct_cdp/js/observe.js:377`).
- Read from code: the host asked the backend for at most 14,000 characters, its own display cap, so on a longer page the
  backend made the cut and the host could not compare the next read.
- Observed: `fullPage: false` was dropped in the cell, and leaving `fullPage` out did not match `fullPage: true`.

## Decisions
- The guard names are the same in TypeScript and Rust. `webkitRTCPeerConnection` is included because Chromium has offered
  it as another name for `RTCPeerConnection`.
- An observation may carry `scroll: { x, y, maxX?, maxY? }` in CSS pixels. `x` and `y` are the offset already included in
  the element bounds, so a backend with viewport-relative bounds sends 0, 0 or nothing. The maximums only feed the
  one-line summary. The desktop sends `x` and `y` (approved by the coordinator, 2026-12-27). A desktop without the field,
  such as an older version, still gets the check that refuses contradicting boxes.
- The host asks for up to 24,000 characters and still shows at most 14,000. It keeps every row with a flag for whether
  the agent was shown it. A diff names a row that was left out once it changes, and stays marked truncated while rows
  are left out.
- A read the backend itself cut still resets the next one with `base_truncated`.
- A removed row longer than 256 characters is shortened in a diff.
- An annotated read that is too large keeps the rows on the picture before all others, and only draws a number that has
  a row. An ordinary cut keeps the ends of the page, which on a scrolled page are not what the picture shows.

## Review
Round 1, independent and read-only, on `3f3ad52354`: 1 P0, 2 P1, 1 P2, all inferred from reading.

- P0, annotating a diff could give a number to the wrong element: not reachable. The host refuses annotate with a diff or
  a base before anything is sent, and a test now holds that.
- P1, a zoomed desktop capture was scaled by the layout width: reproduced and fixed.
- P1, numbers were drawn for rows cut from the reply: reproduced and fixed.
- P2, boxes partly off the picture were not cut, and `cssHeight` was ignored: reproduced and fixed.

Round 2, independent and read-only, on `1d06ea1fa4`: 1 P0, 1 P1, inferred from reading.

- P0, without `scroll` a number on a scrolled desktop page could sit on one element and click another: fixed on the host.
  An element the backend calls `offscreen` gets no number, and a picture is refused when the boxes contradict what the
  backend says is on screen. Both backends compute `offscreen` from the real scroll position.
- P1, a large site note could cut rows after their numbers were drawn: fixed. The note is attached first and rows are
  chosen by exact size.

Round 3, independent and read-only, on `034616f67e`: 2 P0, inferred from reading.

- P0, the check was off for zoomed pages: the desktop also gives the layout viewport's size, so its zoomed pages are
  checked now. The cause, a desktop that did not send its scroll offset, is fixed too.
- P0, clipped children: covered elements get no number, and a box is cut to its frame where the frame's box is known. The
  rest is listed under Open.

Final round, independent and read-only, on `1c94e6944f`, for the desktop scroll offset: 0 findings. The reviewer checked
fixed and sticky element positions in a live Chromium.

## Open
- Clipped children can still get a number over another control: an element scrolled out of a same-origin iframe on the
  desktop, and a child cut off by an `overflow: hidden` ancestor in the direct browser. Neither is called `offscreen` today.
  Left to a follow-up by the coordinator's decision (2026-12-27), because it changes what `offscreen` means for
  `observe({ fullPage: false })` and for the visible and hidden waits.
- The desktop sends no `maxX` and `maxY`, so its scroll line has no total. The snapshot's page size is not converted to CSS
  pixels yet (`apps/desktop/src/preview/automation/snapshotGeometry.ts`).
- Pages over the backend limits (24,000 characters or a third of returnBytes, and 512 elements or fewer) still reset on
  every read.
