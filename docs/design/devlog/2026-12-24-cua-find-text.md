# app.findText: finding a label in a window's pixels on the Mac itself

## Goal

Canvas, Electron and webview windows often leave labels out of the accessibility tree. Until now the only way on was a
screenshot the model has to look at. `app.findText("Label")` reads the bound window with macOS Vision inside the
computer use helper and returns places `app.click` accepts. No picture leaves the helper.

Baseline `f3d262c8ada8` (goat2, 2026-12-24).

## How it works

1. `crates/goat2-screen-cell/src/prelude.js`: `findText(text, { accuracy, languages, caseSensitive, timeoutMs })`
   observes the window first when it has not been read, and returns the matches or a `RefusedResult`.
2. `crates/goat2-host-cua/src/cua/engine/find_text.rs`: checks the call and applies the checks a screenshot passes,
   before the helper is asked and again with its answer. It sends the known password fields as rectangles to paint over.
3. `apps/desktop/native/computer-use-helper/WindowTextFinder.swift`: captures through the guarded window capture that
   ephemeral screenshots use (`Frames.swift`), paints the rectangles black, then reads.
4. `crates/goat2-host-skills`: observe, then findText, then a screenshot.

## Decisions

- **Own time budget.** Default 1,500 ms, 200 to 3,000 ms allowed. The wait for the shared helper client counts against
  it. A read that outlives its budget is cancelled and answered with `timedOut: true`.
- **Warming.** The first read of a level loads a model. A small drawn picture loads it, no window is captured before
  that is done, and a call answers `warming: true` after 500 ms.
- **Level.** Fast for Western European text; accurate is chosen when the text's script needs it (Korean, Japanese,
  Chinese and others). Asking for fast there is refused with `language_unsupported`.
- **1x displays.** The window is captured at the display's scale and enlarged to 2x before reading. In a drawn 1x
  picture the fast level missed most 13 pt labels, and found them once enlarged.
- **Unknown password fields refuse.** A window that was never read, or whose password fields may have moved, answers
  `stale_reference` and asks for `observe()`. So does a window whose last read did not list the whole window (a filtered read). Such a refusal keeps what is known, so a retry is refused the same way.
- **Unsupported.** Other systems, macOS 13 and helpers without the `windowText` feature answer a `RefusedResult` with
  `find_text_unsupported`.
- **Helper errors carry their code.** The host client now passes `code: message`. `selectOption` therefore reports a
  missing control as `stale_reference` where it said `unknown_outcome`.

## Found on the way

- **Vision never finished loading in the real helper.** It opens the working folder while it loads. The helper inherited
  the host's folder, and on an external volume macOS holds that open until a person answers a prompt, so every call said
  `warming` for as long as it was watched (over 120 s). The service now works from `/`. Afterwards the first fast call
  got past loading within 57 ms.
- **The optimised helper crashed at start** while bridging the feature list, when `windowText` was added by joining
  arrays inside the call. The list is now built first.
- **Masks after a move.** A read updates the window's place for clicking. If the window had moved, a later call could have
  placed password rectangles from the new corner. It now asks for `observe()` first.

## Measured

On an Apple silicon Mac with macOS 27, on drawn pictures: fast 33 to 64 ms, accurate 95 to 122 ms once loaded. The
accurate model took 18 to 38 s to load the first time.

## Not covered

- A password field that the last read did not list cannot be painted over: one the tree leaves out, one past the cut of a
  very large window, or one that appeared after the read. A focused password field is refused either way.
- `timedOut` and `warming` say nothing about whether the text is there.

## Verification

Recorded in the pull request with the exact head. NOT RUN: a live capture by the packaged helper (no Screen Recording grant for the Dev build on the build Mac); it stopped at `screenRecordingNotGranted` as it should.
