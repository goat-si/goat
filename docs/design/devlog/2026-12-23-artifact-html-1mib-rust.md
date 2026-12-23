# HTML artifacts up to 1 MiB in the Rust LiveHTML builder

## Goal

A stored HTML artifact (up to 1 MiB) opens in the native apps as the author wrote it: no missing
script, no host padding, and `position: sticky` scenes that work. A larger source gives an explicit
"too large" result the app can show with a View Source button.

## Baseline & Audit Evidence

Baseline: `bc1351a3202c90820d59454cc9deb3129a85a0d0` (`goat2`, 2026-12-23).

- Reported (owner): a 317,001-byte artifact shows `Visual error: Script error.` and a broken layout on iPhone.
- Observed: `crates/goat2-client-rich/src/live_html/mod.rs:16` set one 256 KiB limit for every document, and
  `live_html/sanitize.rs:18` cut the source there without telling the caller. The store accepts 1 MiB
  (`crates/goat2-contracts/src/artifact.rs`, `ARTIFACT_MAX_TEXT_BYTES`).
- Observed: the kit CSS clips `#goat-viz-root` (`overflow-y:hidden`), sets `overflow-x:hidden` on the body, and
  pads the fullscreen body by 16px. In headless Chrome a sticky scene scrolled away in both inline layouts.
- Observed: the web serves an artifact without any host CSS (`crates/goat2-host-assets/src/artifact_render/mod.rs`).
- Observed: the sanitizer was quadratic. When a tag met a nested `<`, it restarted one character later, so tags
  hidden in attribute quotes were scanned to the end once each. A 1 MiB test source did not finish in 10 s.

`apps/mobile` (RN): skipped (deprecated per owner).

## Decisions

- `LiveHtmlSurface` names the two cases: `inline-fragment` (default, 256 KiB) and `artifact-document`
  (1,048,576 bytes). The FFI function keeps its signature. The surface is an optional `surface` field in
  `optionsJson`, so callers that do not send it keep the inline limit and layout.
- The limit counts the UTF-8 bytes of the `fragment` argument, before sanitizing.
- An over-limit source on either surface returns `ok: false` with `error.code: "too_large"` and, in the same
  `error` object, `exceededLimit: true`, `actualBytes` and `maxBytes`. No HTML is returned.
- An artifact document is the author's own page. The host head (CSP, then egress lockdown) comes first and the
  source follows it, so the parser fills `<head>` and opens the author's `<body>`. There is no `#goat-viz-root`
  except for SVG. The first version kept that wrapper; review round 1 showed that it breaks pages whose body is a
  grid or flex container.
- An artifact document gets no kit CSS, theme variables or colors, like the web. With them, a page that sets only a
  white background had light text in the dark theme. The one host rule zeroes the body margin, in
  `@layer goat-host`, so every author rule wins. WebViews without `@layer` (Chromium before 99) show the
  default 8px margin.
- The sanitizer strips `frame` and `frameset`. Without the wrapper they would load, and a frame's window does
  not have the lockdown.
- While scripts are stripped, no markup can hide in attribute quotes, stylesheets, end tags or bogus comments
  (review round 1). This gap was older than this change.
- A tag that never closes before a nested `<` is emitted as text up to that `<`. This keeps the sanitizer linear.
- The output text of valid markup can differ while its meaning stays: `<` in an attribute becomes `&lt;`, end tags
  are plain, an unquoted value before `/>` gets a space, and `textarea` and `title` content is escaped. Doctypes, bogus
  comments and an unfinished tag at the end are dropped, as a browser does.
- The host writes `<!doctype html>` on an artifact page only when the source has a doctype, so a page without one
  keeps its quirks-mode layout, like the web.
- The artifact head meets the check the iOS app makes before it loads the page as it is: viewport before the
  author's content, CSP before the first script, lockdown in the first script, and no `goat-theme` id. The style
  id is `goat-document`.
- The one host rule with `!important` unclips `#goat-viz-root` in a page that was saved from a chat visual.
- The LiveHTML part of `wire_rich_ffi.rs` moved to `wire_rich_ffi/live_html.rs`, because that file was at 993 lines.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_rust_rich_artifact_html_1mib` | Rust-Rich-ArtifactHtml1MiB | `goat2-client-rich`, additive option in `goat2-client-ffi` | see the pull request or bundle |

## Verification Proofs

- Red first, on the baseline code: `cargo test -j 1 -p goat2-client-ffi --lib wire_rich_ffi` -> 12 passed, 3 failed
  (late script cut, no over-limit result, clipping CSS).
- `cargo test -j 1 -p goat2-client-rich` -> 27 passed.
- `cargo test -j 1 -p goat2-client-ffi` -> all passed (327 unit tests plus the integration tests, bindgen signatures included).
- Independent review, two rounds -> 0 P0, 0 P1 in both. The findings are fixed except the iframe gap below. The
  round 2 fixes had no further review.
- Fuzz of the final sanitizer with scripts stripped, parsed by Chrome: 200,000 random sources in each of the LiveHTML
  and SVG modes gave no live script, frame, `object`, `embed`, `base`, `link`, `meta http-equiv` or event handler. The same
  check flagged 3,688 of 10,000 unsanitized sources.
- Headless Chrome, checked by hand (there is no committed browser test). The builder's output, made with the dark
  theme, gave the same measurements as the raw file in each case:

  | Page | Measured |
  |---|---|
  | 318 KB, sticky scene, only script at the end | pinned element at 0 for scroll 0, 500 and 1500 |
  | `body{display:grid}` | `main` in the second column |
  | `body{display:flex;min-height:100vh}` | footer at the bottom |
  | white background, no text color | black text |

  Each page also kept its `<html>` and `<body>` classes and ran its `DOMContentLoaded` handler. The inline
  layouts scrolled the sticky scene away (-500 at scroll 500).
- Ratchets: the full script did not finish on the build VM. Its Rust analysis of the touched files reports nothing.

NOT RUN: iOS Simulator, Android emulator, the owner's artifact itself.

## Open Gaps

- The native apps must send `surface: "artifact-document"` and handle `too_large`. Until then artifacts over
  256 KiB get the `too_large` error.
- iOS falls back to its own Swift builder on any FFI error. That builder has its own 256 KiB cut
  (`LiveHtmlSecurityPolicy.maxFragmentBytes`), and iOS adds its own kit CSS after the Rust document
  (`RustRichContentBridge.augmentLiveHtmlDocument`). Both need the native change to get the result above.
- The apps must load the returned page as a document, not patch it into a shell, and draw an opaque white WebView
  canvas behind it. On a transparent WebView over a dark screen, a page without a background has black text on dark.
- Older than this change: in final mode an author script can create an iframe, whose window still has
  `RTCPeerConnection` (review round 2, shown in Chrome; whether data can leave was not tested). The native apps would
  have to inject the lockdown into every frame at document start.
