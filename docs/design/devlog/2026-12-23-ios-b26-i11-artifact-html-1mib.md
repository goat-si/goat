# iOS Build 26 I11: HTML artifacts whole, up to 1 MiB

Lane `goat2_ios_b26_i11_artifact_html_1mib`, from `goat2` (`bc1351a320`) with I3 (`5cf0e57f32`) merged. No PR: Central Integration merges the branch.

## The report

A 317,001 byte landing page opened on an iPhone with "Visual error: Script error.", two texts on top of each other and no picture. Scrolling showed plain gray.

| Seen | Cause |
|---|---|
| Script error, texts on top of each other, no picture | `sanitizeFragment` cut every page at 262,144 bytes, in the middle of its script |
| Gray while scrolling | The page was a card inside the screen's scroll view, at most 640 pt high, and `#goat-viz-root { overflow-y: hidden }` breaks `position: sticky` |
| Frame around the page | Card, 16 pt padding on two levels |

The tests found one more cause. The page was patched into a finished document, so its `DOMContentLoaded` handlers never ran, and its `<html>` and `<body>` attributes were lost.

## What changed

- An HTML artifact is loaded as a page of its own (`LiveHtmlArtifactDocument.swift`, `LiveHtmlChromeStyle.document`), as the web's artifact frame does. It fills the Artifact screen and scrolls itself.
- Artifacts preview up to 1,048,576 bytes, which is all the store holds. Visuals in a chat keep 256 KiB.
- Nothing is cut any more. A larger text is not drawn: `LiveHtmlOversizeNotice` says how large it is and what the limit is, and one tap shows the source. In a chat, where there is no source view, it opens in a sheet. Three catalog keys in nine languages.
- "Save as artifact" for a visual over 256 KiB now saves all of it.
- Source over 250,000 bytes is drawn line by line as it scrolls into view (`LargeSourceTextView`), because the notice leads there with the largest files.

## The shared core

The Rust side of this limit is built in a lane of its own. Agreed with the coordinator:

- The app asks the core with `"surface": "artifact-document"`. Without it the core keeps the 256 KiB of a chat visual.
- The core answers with the author's own page, policy and lockdown first, and the app loads it as it is.
- A `too_large` answer is final. The notice is shown and the app does not build the page itself. The sizes are read from `error`, or from beside it.
- The app builds the page itself without a core, with a core older than the surface, when the answer lacks the policy, the lockdown or a viewport, and for pages that need GOAT's chart runtime or the `goat` bridge.

## Decisions

- The policy is the same as before: the CSP and the lockdown come before the first byte of the artifact, the network rule list and the navigation rules are untouched, and the sanitizer still takes out frames, `<base>`, `<link>` and `http-equiv`.
- An artifact gets none of GOAT's styles or colors, on any platform. It is drawn on a white canvas like in a browser, so a page that sets no colors stays readable in dark mode. An HTML fragment without a page of its own used to get them on iOS and no longer does.
- Version line, version strip and pin row are not above a page that fills the screen. Versions and pins are in the Versions sheet, which now marks the version shown, and all of it is above the source. A saved copy read without its machine keeps the version line, because nothing else says that it is not live.
- SVG artifacts keep their card and also take 1 MiB.
- Script errors are now caught from the first line of the page. The bridge that reported them starts only after the page's own scripts ran.

## Review

C-Gate by Claude Opus 5.6 at high effort, two rounds, both PASS with no P0 or P1.

- Round 1 on `3537e1a4bf`: three P2, all fixed with a test that failed first. A Chart.js page drew light text on white. A page that rewrites itself on load stayed behind the spinner. An old version's error stayed over the new page. Five of six P3 are fixed as well.
- Round 2 on `a734e2360c`, which added the core's contract: one P2 and three P3, all fixed. A core page without a viewport would have opened as wide as a desktop. A refusal changed view state during a view update, the answer's lockdown was not checked, and `goat.` without `window.` was missed. These last fixes were not reviewed again.

## Verification

- Failing first: on the old code all 5 viewer tests failed in a real web view. The script after 260 KiB never ran, the sticky scene stood at -1000 px, and the page was 326 pt wide in a 390 pt screen.
- `swift build --build-tests`: 0 errors, 0 warnings.
- `swift test` on the final code: 5,433 run, 87 skipped, 2 failures. Both also fail on the base (`51966526fb`, run there): `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.
- `GOAT2Native` Debug Simulator build succeeded with 0 warnings, without the core, as CI builds it.
- `check-discipline` 0 findings, `ios-swift-file-lines-over-800` 0 / 0. Three catalog keys added in nine languages, none changed.
- By hand in the demo app on an iPhone 17e simulator (Phone Use), at `3537e1a4bf`: a stand-in page of 317,001 bytes with an inlined picture, sticky scenes and its script at the end; a page of 1.3 MB with the notice in Korean and its source; and a page without colors in dark mode. The shared `GOAT Dev iPhone` was held by another thread.
- NOT RUN: the reported page itself, which is on another machine. The stand-in copies its size and structure.
- NOT RUN: anything with the core linked. This machine has no iOS Rust targets and the core's branch is not on origin, so the code behind `canImport(GoatClientCore)` is not compiled, and the contract is tested against made-up answers.
- NOT RUN: `check-ratchets` (this worktree has no `node_modules`), VoiceOver, Dynamic Type, a physical iPhone.

## Left over

- `window.goat.theme` keeps the value it had when the page loaded.
- The lockdown covers the main frame only, as before. A frame that a script creates still has `RTCPeerConnection`.
- The offline cache takes texts up to 512 KiB, so a larger artifact cannot be read without its machine.
