# direct_cdp parity with the desktop preview, real networkIdle, Windows own-address egress

## Goal

The headless browser (`crates/goat2-host-screen/src/direct_cdp`) serves the tab calls it still refused:
`waitForFunction`, `network`, `wsFrames`, `analyze`, `exportHar`, `route`, `unroute`, `waitFor({ download })` and
region or JPEG screenshots. `networkIdle` waits for a quiet network, and Windows blocks this computer's own
addresses like Unix does.

Class C4: network interception, redaction and an egress check change. Baseline `041eafec55` (`goat2`, 2026-12-23),
which contains `78084f57a0`.

## Plan

| Slice | Files | Failure it must not have |
|---|---|---|
| Record and reads | `network_record.rs`, `ops_network.rs`, `js/site_probe.js`, `events.rs` | a query value, credential, cookie or a cut-off secret in a reply |
| Waits | `ops_wait.rs`, `ops_wait_function.rs` | `networkIdle` met while a request is open; a throw reported as "may have landed" |
| Routes | `ops_routes.rs`, `events.rs`, `tab.rs`, `port.rs` | a route that lets a denied request through, a narrower Fetch pattern, a request held for good |
| Downloads | `ops_download.rs`, `browser.rs`, `events.rs`, `events_transport.rs` | a program or an oversized file kept, a file outside its private folder |
| Screenshot | `ops_screenshot.rs`, `png_mask.rs` | pixels cropped or encoded before they are masked |
| Egress | `egress.rs`, `Cargo.toml` | an empty address list on Windows |

## Plan audit

- Interception is already on for every headless tab, with the pattern `*`, once on the tab's session and once at the
  browser root (`fetch_fence.rs`). Both are the egress guard. A route therefore never sends a narrower
  `Fetch.enable` and never `Fetch.disable` on a headless tab. It only changes the answer to a request the guard has
  already allowed.
- One request can pause at both layers. Routes act on the tab's session only, so `times` counts once and a delay
  is served once.
- An attached Chrome tab has no interception of its own. There the patterns are switched on with the first route and off
  with the last one.
- The end-of-cell `unroute` must work on a tab that needs a new observation, or routes would outlive the cell.
- The browser sets download behaviour per browser context. Files land in a private folder of the context under
  a random name and move to the tab's own private folder once they are complete and checked.
- A preview cut in the middle of a secret no longer matches that secret. The end of a cut text is checked for the
  beginning of a known value before it is masked.
- No production file may pass 1000 lines.

## Review round 1

An independent reviewer read `1ddbf12d87` and found no P0 and two P1. Both are fixed, with these P2 and P3 notes.

- P1, `networkIdle` was never met on a page with a sandboxed frame of its own origin. Chrome moves that frame to its
  own process, and the tab's session hears its document start and never end. Requests of a frame stop counting
  when the frame leaves the tab's process. The real-page test
  `network_idle_is_met_on_a_page_with_a_sandboxed_frame_of_its_own_origin` fails with that line switched off
  (`left: Bool(false) right: true`) and passes with it.
- P1, an attached Chrome tab answered network reads from an empty record, because the extension passes network events on
  only after the host sends `Network.enable`. Reads, `networkIdle` and the agent's actions now send it first. Reads and
  `networkIdle` are refused (`unavailable`) when it fails. `recordedSince` tells when the record of such a tab begins.
- Attached Chrome tabs: a used-up or cleared route switches interception off, a frame whose URL is unknown is never
  routed, and a page of this computer keeps reaching this computer while it is routed.
- Download filters see the masked name and URL, replaced cookie values stay masked in the record,
  `waitForFunction` masks values seen earlier on the page, and a route answer that times out is followed by a plain
  continue.
- An open dialog is answered first. Nothing is sent to an attached tab ahead of it.

## Review round 2

The same reviewer read `74186f1751`: both P1 fixed, one new P1 from the first round's fix, five P2. All are fixed.

- P1, an attached Chrome tab dropped its open requests whenever its status said `loading`, which Chrome also reports for
  `pushState`, a hash change and a frame. Only a committed document of the main frame ends them now.
- A frame of another process is never judged as the page around it, so routing a page of this computer does not open this
  computer to an embedded site.
- A lost `Fetch.disable` is sent again by the next request that pauses. Each switch takes at most 2 s, and `unroute`
  reads the remaining routes only once it holds the switch.
- Leaving a hung page sends no `Network.enable` first. Recording starts when the next document is committed.
- At most 128 replaced cookie values (32 KiB) are remembered, which bounds the time a reply takes to mask.

The tests for the status, the embedded frame and the lost switch-off fail with the old behaviour put back.

## Left as they are

Review round 3 read `84f014c2f8`: 0 P0, 0 P1. Its open notes, all on attached Chrome tabs:

- P2, the first requests of a page can be missing from the record, and `networkIdle` can then be met early. After an attach
  recording starts only once the next document is committed, and until the tab's URL is refreshed early requests are
  compared with the previous one.
- P2, a page that hangs while it loads can still hold the next navigation behind `Network.enable`. The extension has
  network events on from its attach, so it can answer that command at once.
- P3, `networkIdle` with a short timeout can take 5 s on a busy page.
- P3, a debugger that detaches and attaches again while a route is being added can leave interception on after the cell.

A tab's private download folder is removed while the browser state is locked, so it is always
gone when the tab is. A popup opened by `target="_blank"` may miss adoption, which the base commit does too.

## Verification

Windows, Chrome 159.

- `cargo test -p goat2-host-screen`: 852 passed, 0 failed, 1 ignored (needs a signed-in browser).
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: exit 0.
- `cargo test -p goat2-host-skills -p goat2-host-mcp-catalog`: 0 failed.
- The own-address test failed on the empty Windows list and passes with `GetAdaptersAddresses`.
- NOT RUN: Unix build and tests. CI covers them.
- NOT RUN: an attached Chrome tab through the real extension. Its paths are tested with a recorded transport.
