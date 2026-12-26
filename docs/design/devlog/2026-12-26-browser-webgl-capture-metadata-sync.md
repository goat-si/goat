# Headless WebGL, emulated capture strips and image metadata sync

## Goal

An agent's headless browser draws WebGL and WebGL2 pages, a capture of an emulated viewport shows that viewport
and nothing else, and the size a result states for a picture is the size of the picture that was delivered.

## Baseline & Audit Evidence

Baseline `9ec4b97e2fc3`, 2026-12-26. Observed on Linux x64 with Chrome 157.0.8103.50, the Playwright
headless shell (build 1259) and Electron 45.7.0.

- WebGL: `crates/goat2-host-screen/src/direct_cdp/process.rs:183` and
  `crates/goat2-host-assets/src/html_render/browser_capture.rs:236` pass `--disable-gpu`. The headless shell, which
  `resolve_browser` prefers, answers `null` for `webgl` and `webgl2` with it, and also with no GPU flag at all. With
  `--use-gl=angle --use-angle=swiftshader --enable-unsafe-swiftshader` both contexts clear to the expected pixel.
  Full Chrome renders WebGL on this machine with every flag set.
- Strips: headless Chromium shows none at 1240x780 in any window size or capture mode. In Electron,
  `webContents.capturePage()` of a 1280x800 guest that emulates 1240x780 returns 1280x800 with 40 px blank on the
  right and 20 px at the bottom. `Page.captureScreenshot` returns 1240x780 with none. Agent screenshots already pass the
  viewport and capture with a clip. The artifact capture and the idle poster do not, and their masks are scaled by
  the wrong width.
- `ScreenTabEmulate.ts:148` leaves out `screenWidth` and `screenHeight`, so the page reads the machine's screen size
  (1920x1200 against a 1240x780 viewport). The headless backend already sends both (`ops_emulate.rs`).
- `resolveHiddenBrowserViewportSize` returns 0x0 for a fixed viewport while the window reports a zero size. The
  fit-scale function beside it guards that case.
- `Screencast.ts` reports `dpr` of the frame before it was resized, and 0 for an emulated `deviceScaleFactor: 0`.
- `tool_images.rs` replaces a picture with `image_omitted` and leaves its `imageMetadata` entry in the stored result.
- `mcp_over_acp.rs:26`: a response over the limit fails the whole call, and a screen cell holds at most 2 MiB of
  pictures, so this bridge cannot deliver metadata without its picture (inferred from the code). No change planned.

## Plan

1. `webgl_args(os)` in both launchers: macOS ANGLE Metal, elsewhere ANGLE SwiftShader, both with
   `--enable-unsafe-swiftshader`. Add `--window-size=1440,900`. Keep `--hide-scrollbars`.
2. Send `screenWidth`/`screenHeight` with the emulated viewport. Guard the zero window size. After `capturePage`, compare
   the picture with the page's own viewport (isolated world) and take the CDP capture when they differ.
3. `dpr` is delivered pixels per CSS pixel. `imageMetadata` gains the CSS size and `dpr` of the attached picture. The 413
   recovery rewrites size fields a part declares. Stored results lose the metadata of omitted pictures.

## Decisions

- Without a GPU, Chromium draws WebGL with SwiftShader only behind `--enable-unsafe-swiftshader`, because page
  shaders then run as generated code on the CPU. The renderer sandbox stays on, and pages an agent opens need WebGL.
- A surface whose size cannot be checked is not used when masks have to be placed on it (plan audit, P1).
- `imageMetadata` takes the CSS size from the screenshot object the cell returned, and leaves it out otherwise.
- The CSS size of a surface picture counts the scrollbars it shows. It was read without them, which also moved masks
  near the right edge (code review, P1).
- Only a screen cell's result (`cellId`, entries with `imageRef`) loses metadata entries (code review, P1).
- The shortened result text is escaped again as its frame did, so tool-call markup from a page stays inert (code review,
  P1).
- `mcp_over_acp.rs` is unchanged: over its limit the whole call fails, so no metadata arrives without its picture.

## Open

- `crates/goat2-host-screen/src/screen/tabs/images.rs:315` copies the capture's `dpr` after the host resized the
  picture, so the screenshot object can state a stale `dpr`. Another change owns that file. `imageMetadata` is right.

- Masks on a pinch-zoomed page are placed as if it were not zoomed. This is so at the baseline too: `redactPng` gets no
  visual viewport offset or scale. The mask call belongs to another change.

## Proof

Observed on Linux x64. Each new test failed before its fix, except the preview launcher's WebGL drawing, which full
Chrome already did there. Its argument test failed first, and the drawing test also passes with the headless shell.

- `cargo test --locked` for host-screen, host-mcp-dispatch, host-ports, host-assets and engine-sdk passes.
- Clippy with `-D warnings` on those crates, `cargo fmt`, the ratchets, oxlint and both TypeScript checks pass.
- Desktop `src/preview` and `src/screen` tests pass, but for two `BrowserSession` tests that Node 22 cancels. They are
  cancelled at the baseline too (the repository asks for Node 26).
- Electron 45.7.0: a 1280x800 guest that emulates 1240x780 is delivered as 1240x780, without strips.

NOT RUN: macOS Metal and Windows launches (no such machine here). Only their arguments are tested.
