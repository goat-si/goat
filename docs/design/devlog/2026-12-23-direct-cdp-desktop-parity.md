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
