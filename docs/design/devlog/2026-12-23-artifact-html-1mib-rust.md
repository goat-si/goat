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

- `LiveHtmlSurface` names the two cases: `inline-fragment` (default, 256 KiB, output unchanged) and
  `artifact-document` (1,048,576 bytes). The FFI function keeps its signature. The surface is an optional
  `surface` field in `optionsJson`, so callers that do not send it keep the inline limit and layout.
- An over-limit source on either surface returns `ok: false` with `error.code: "too_large"`,
  `exceededLimit: true`, `actualBytes` and `maxBytes`. No HTML is returned.
- An artifact document gets no kit CSS, like the web. Theme variables stay available. Host CSS sits in
  `@layer goat-host`, so every author rule wins, layered ones included. The host `<html>` and `<body>` carry no
  class or `data-theme`, because the parser drops an author attribute the host tag already has.
- A tag that never closes before a nested `<` is now emitted as text up to that `<`, including any `<` inside
  its quoted values. This keeps the sanitizer linear.
- The LiveHTML part of `wire_rich_ffi.rs` moved to `wire_rich_ffi/live_html.rs`, because that file was at 993 lines.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_rust_rich_artifact_html_1mib` | Rust-Rich-ArtifactHtml1MiB | `goat2-client-rich`, additive option in `goat2-client-ffi` | see the pull request or bundle |

## Verification Proofs

- Red first, on the baseline code: `cargo test -j 1 -p goat2-client-ffi --lib wire_rich_ffi` -> 12 passed, 3 failed
  (late script cut, no over-limit result, clipping CSS).
- `cargo test -j 1 -p goat2-client-rich` -> 22 passed.
- `cargo test -j 1 -p goat2-client-ffi` -> all passed (326 unit tests plus the integration tests, bindgen signatures included).
- Headless Chrome, 390px window, 317,012-byte page with a sticky scene, `html{overflow-x:hidden}` and its only
  script at the end. Top of the pinned element at scroll 0 / 500 / 1500:

  | Page | Top |
  |---|---|
  | Raw file | 0 / 0 / 0 |
  | `artifact-document` | 0 / 0 / 0 |
  | `inline-fragment` (250 KB copy) | 0 / -500 / -1500 |
  | `inline-fragment`, fullscreen (250 KB copy) | 16 / -484 / -1484 |

NOT RUN: iOS Simulator, Android emulator, the owner's artifact itself.

## Open Gaps

- The native apps must send `surface: "artifact-document"` and handle `too_large`. Until then artifacts over
  256 KiB get the `too_large` error.
- iOS falls back to its own Swift builder on any FFI error. That builder has its own 256 KiB cut
  (`LiveHtmlSecurityPolicy.maxFragmentBytes`), and iOS adds its own kit CSS after the Rust document
  (`RustRichContentBridge.augmentLiveHtmlDocument`). Both need the native change to get the result above.
- Author selectors that name a direct child of the body (`body > section`) do not match, because the page content
  sits in `#goat-viz-root`.
