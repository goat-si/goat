# iOS Build 26 I3: terminal, live view, MCP apps and artifacts

Lane `goat2_ios_b26_i3_terminal_liveview_artifacts`, from `goat2`. No PR: Central Integration merges the branch.

## What changed

| Item | Change |
|---|---|
| D4-NEW-06 | Long-press selection sends points to Ghostty, which applies the content scale itself. Links, selection and scrolling share one `movePointer`. |
| D4-NEW-11 | A newly measured grid is sent after it settles (the host's `resizeDebounceMs`, 150 ms without one). When another device resizes the terminal later, the fit button offers to take it back, so two devices never fight over it. |
| D4-NEW-22 | The terminal, its sheets and menus use the catalog. |
| GP-10 | MCP apps advertise `fullscreen`, have a full-screen button, and answer `ui/request-display-mode` through the existing `.threadMcpApp` route. Only a person's tap may take the screen, and an approval request closes it. |
| BT-07 | Enter, Backspace, Tab, Escape and arrows for browser and desktop, in a key row while in control. |
| BT-08 | New tab, and "Open a page" when a thread has no tab. |
| RP-02 | Save as artifact for code blocks, with a reusable modifier for visuals. Text artifacts can be edited against `expectedVersion`, with both texts shown after a conflict. |
| BT-14 | OSC 52 writes reach the clipboard with the web limits (100 KiB, UTF-8, canonical base64), only from live output of a terminal on screen that takes typing. Reads stay refused. |
| BT-16 | Mermaid artifacts are drawn natively, with a source toggle. |
| I-22 | Links in HTML and SVG artifacts open. |
| I-18, I-21 | A tapped pull request or issue offers the app's own screen first. A localhost address opens in a browser tab on the thread's computer, or at its LAN or tailnet address when the phone connects directly. With no way there, the menu says so. |

## Decisions

- A localhost link prefers the live view because that also reaches a server listening on loopback only, and it works over a relay.
- A direct address stands in for localhost only when it is private (RFC 1918, link-local, tailnet, `.local`, `.ts.net`), and never for a thread that another machine runs behind this one.
- Issues have no route of their own, so a tapped issue opens in a sheet over the terminal.
- The shared core still answers `source` for the `mermaid` kind. The app overrides that one kind.

## Left for Central Integration

- `i3-rp02-fence-hook.patch` adds `.artifactSaveable` to charts, live visuals and diagrams in `ThreadRichFenceRoute.swift`, with its test. It is applied after I26-3 and I26-4 are merged.
- I26-4 adds the "Open browser" entry in `ThreadHeaderModel.swift`.

## Review

C-Gate by Claude Sonnet 5.6 at high effort, two rounds.

- Round 1 on `60c1d778c4`: FAIL. P1-1, a localhost link opened the live view but not the page on a connected host, because the live session replays its state and starts the load over. P1-2, a cleared scrollback or a theme change measured the same grid again and took a shared terminal back. Three P2 and the P3s covered text composed in Japanese or Chinese, overlapping MCP documents, and a reload inside a cancelled task.
- Round 2 on `64192b4d0b`: PASS, no P0 or P1.
- Fixed after round 2 and not reviewed again: a tab list that arrives late no longer hides the opened page, a page asked for while offline opens after the reconnect, and two rarer cases of a second MCP document.

The preview browser service now replays its last session state to a new listener, as the live broker does. Without that the tests could not see P1-1.

## Verification

- `swift build --build-tests`: 0 errors, 0 warnings.
- `swift test`, twice in a row on the final code: 5,399 run, 87 skipped, 2 failures. Both also fail on the base: `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.
- Two other tests failed once each in earlier full runs and then passed, alone and in both final runs: `Build22DynamicTypeAndPrefsTests.testCodeBlockHeightGrowsWithTextSize` and `LiveTF5iOSPerfOptTests.testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow`. The cause is not known.
- Regression proof: the new tests use new types, so they do not compile against the base. Instead the old behaviour was put back in 16 places in one build. 22 of 45 new macOS tests failed, covering every item that had an old behaviour. On the simulator both terminal surface tests failed (the old selection copied an empty string where "bravo" was expected). The review fixes with a new test were each seen failing first. The composed text, approval button and text focus fixes have no test of their own.
- iOS Simulator: 61 run, 1 skipped (the opt-in pictures), 0 failures. `GOAT2Native` Debug build succeeded with 0 warnings, without the core, as CI builds it.
- The code behind `canImport(GoatClientCore)` compiled without warnings against a macOS build of the core. That was before the review fixes, which do not touch it.
- `check-ratchets`, `check-native-mobile-ratchets` (0 / 0) and `check-discipline` (0 findings) pass. 120 catalog keys added in 9 languages, none changed.
- `i3-rp02-fence-hook.patch` applied to the final code, built without warnings and passed its test, then was taken out again.
- By hand in the demo app on a simulator (Phone Use): the terminal fits by itself, a long press selects the cells under the finger, Korean text and Enter in the live view, New tab, and an MCP app to full screen and back.
- NOT RUN: a run paired to a GOAT Dev host. This machine has no iOS Rust targets, which only the owner installs, so the app cannot link the core here. The terminal link menu, saving and editing an artifact against a real host, and OSC 52 from a real program are covered by tests only.
