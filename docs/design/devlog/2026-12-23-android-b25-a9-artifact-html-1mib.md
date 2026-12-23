# Android Beta .25, lane A9: HTML artifacts up to 1 MiB, shown as full pages

Branch `goat2_android_b25_a9_artifact_html_1mib`, based on goat2 bc1351a320, with lanes A4 (119340f66b) and A2 (409f0b2d01) merged in.

## The report

An HTML artifact of 317,001 bytes opened broken on a phone. The app cut every live visual after 256 KiB without saying so. The scripts of that
page are at its end, so they were lost. The viewer also put the page in a card with GOAT's own styles, where `overflow-y: hidden` on the root
stopped `position: sticky`.

## What changed

| Item | Before | Now |
|---|---|---|
| HTML artifact over 256 KiB | Cut in the middle of a script, silently | Shown whole up to 1 MiB (1,048,576 bytes of UTF-8), the most the host stores |
| HTML over the limit | Cut | Not run. A notice names the limit, and its Source button opens the text |
| Visual in a chat over 256 KiB | Cut | The limit stays. The same notice, with the source on a sheet |
| HTML artifact in the viewer | A card with the height of its content, in a scrolling column | Fills the space between the two bars and scrolls by itself |
| Page with its own `<html>` or `<body>` | Its parts were copied into GOAT's shell | Loaded as written, with no GOAT styles, padding or scroll container |
| Source over 64 Ki characters | One text layout | A list that lays out only the lines on screen |

## Decisions

- **A page is the document of the WebView.** `LiveVisualPage.kt` puts the content policy, the network lockdown and the bridge in front of the first
  byte the author wrote. The host does the same for the web (`artifact_render/mod.rs`, `with_bootstrap`). The classes on `<body>`,
  `DOMContentLoaded` and sticky elements now work as in a browser.
- **A leading comment or doctype is never copied in front of the policy.** A browser ends `<!-->` early, so a script after it would run first.
  A fixed doctype is written instead.
- **Fragments, SVGs and visuals saved by GOAT keep the shell.** They need its styles. They use its full screen mode, which scrolls and lets sticky work.
- **A page has a white background unless it sets one**, as in a browser. It stays hidden until it is ready, so nothing flashes.
- **Version details.** Over a page, the line below the title names the version, the computer and, for a saved copy, when it was saved. Pin, restore and
  the other versions are in the Versions sheet. The details above other kinds of artifact did not change.
- **Links with `#`** are followed by the page itself, so routes and `:target` work. If the address does not move, the app scrolls there.
- **A refresh tag** in the head is removed, and a page may not go to `about:blank` by itself. Both would leave an empty page.
- **A lost connection keeps the page open.** The phone stores at most 512 KiB of one text, so a longer page is only on screen. It stays, labelled as a saved copy.
- **Rust contract.** `Wave2LiveHtmlDocumentRequest.surface` sends `"surface":"artifact-document"`, and `too_large` is a result of its own that nothing in Kotlin
  replaces. The app does not call this Rust builder yet: `LiveVisualPage.kt` builds the same shape (policy and lockdown first, no wrapper, no styles, white
  background) and counts the same UTF-8 bytes. The Rust side was not merged when this was written.
- **`blockNetworkLoads`** is now on for every live visual, in addition to the content policy and the refused requests.

## Merge

A4 is older than #7057. Five files had one conflict each, always the line that names `push_seal_key` or `sealedPush`. The goat2 side was kept, because it
contains everything A4 had there. A2 merged without a conflict.

## Checks

Run on a560cfbe9f, on Linux with JDK 17.

- `:app:testPreviewDebugUnitTest`, the full suite: 4,108 unit tests (13 skipped) and 658 Compose tests (1 skipped), 0 failures.
- An earlier full run, on dc0b55cbe9, had one failure: `AndroidBlindSpotCoreRobolectricTest.pairDetentSheetRendersFormAndPrimaryActionButtonInsideVisibleBounds`. It passes
  alone and in the final run. The Beta .24 lane A7 devlog records the same failure.
- `scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on every line. `scripts/check-discipline.ts`: 0 findings.
- **Tests that fail without the change.** The nine tests of the first draft that use only the screen and older functions all failed on the merged base. The test for a lost
  connection failed with each of its two fixes switched off.
- **Chrome 157, headless, with the documents the app builds** (317,001 and 1,048,576 bytes): the last script ran, `DOMContentLoaded` arrived, the sticky header stayed at the top,
  Korean anchors, routes and `:target` worked, and the page saw neither the bridge nor its secret. The policy blocked a remote image, script and fetch.
- Independent review, two rounds (`anthropic/claude-opus-5-6`, high): dc0b55cbe9 passed, bd88b6fedd passed, both without a P0 or P1. a560cfbe9f was written after round 2. It
  holds the fixes for that round's findings and the Rust contract, and was not reviewed.

NOT RUN: an emulator, a phone or a real Android WebView. Desktop Chrome shares its engine, but not its settings or navigation callbacks.
NOT RUN: screenshots for the pull request. It needs the page and the notice in Light and Dark.
NOT RUN: the artifact from the report itself. The test page has the same size, with its script at the end.
NOT RUN: a native speaker's reading of the translations.

## Left for later (P3)

- A page longer than 512 KiB cannot be opened again offline, because the phone does not store it.
- Taking a saved visual out of its frame still runs on the main thread: about 20 ms for 800 KB on the test machine.
- The text on screen is matched by the version list, not by an identity of its own. A host that returned another text under the same version number would need that.
- The text of the "External script blocked in offline mode" error is English in every language, as it was before.

