# iOS Build 28 L4: chips, colours, @ menu headers and review images

## Goal

Close P1-5, P1-6, P1-7 and P2-1 of the Build 28 audit on `goat2_ios_b28_l4_chips_colors_l10n`, based on
`pr/ios-native-tf28-build28` at `497faf8cca`.

## What was wrong and what changed

- **Chip shadows.** The strips of Threads and Pull requests cut the shadows of their chips at the edge of the scroll view. In
  Light that left a gray band under the chips with one hard step at its lower edge (gray value 242 to 255 on Threads).
  `scrollClipDisabled` alone is not enough, because the list below is drawn later and covers the shadow, so the strip is also
  drawn above the list. Both are in `workspaceChipStripShadows`. No spacing changed.
- **Pressed menu chip.** The button style dimmed the words, and the pill behind the Menu stayed as it was. The style now reports
  the press and the modifier dims both. The pill stays behind the Menu, which is the Build 27 fix for the tall chip on iOS 27.
- **@ menu headers.** Headers that the bot chat also has use its words. Capabilities, Apps, Files & folders, Models, Categories and
  Mentions are new in the catalog. The four of them that the web menu has too read the same there in all nine languages.
- **Bot colours.** `SettingsBotColorOption.preset(for:)` resolves a saved colour the way the face does. The pickers show the preset
  for a name, and a name and its hex code count as no change, so saving a bot does not rewrite its colour.
- **Review images.** The page uses `ViewerGestureState` of the Studio viewer. The drag stops at the edges of the image, is off at
  normal size, and the image moves back inside when the phone turns. The brief asked for the mask `.none` at normal size. It is
  `.subviews`, as in the other galleries, because `.none` also turns off the pinch.

## Verification

Run on macbookpro2 with Xcode 27.0, because the Mac mini of this lane has no Xcode. The sources were copied to its scratch folder.

- `swift build --build-tests` from an empty build folder: exit 0, 0 warnings. The flag `-warnings-as-errors` did not turn a warning in
  a test into an error here, so the log was searched as well.
- `swift test`: 6334 XCTest tests with 88 skipped and 0 failures, and 871 Swift Testing tests passed. The base had 6312 and 871.
- GOAT2Native Debug for the simulator, clean build: BUILD SUCCEEDED, 0 warnings, without the Rust core.
- Catalog: 2167 keys, each in nine languages. The 2161 keys of the base are unchanged.
- check-native-mobile-ratchets passes and check-discipline has 0 findings. The largest changed Swift file has 551 lines.
- Failing first on the base: the header tests, the catalog test and the source checks of the strips and the pressed chip. The
  tests of the colours and of the image use new functions, do not compile on the base and have no failing run.
- iOS 26.0 simulator with preview data, base and branch side by side in Light and Dark: the shadows fade out on Threads and Pull requests,
  and all seven pull request menus have a 44 point touch area and open. A recording shows the pill dimming with its words.
- iOS 26.0 simulator: the @ menu of a new task shows its headers in Korean, and a colour saved as "zinc" shows as 아연 in the New bot row.
- iOS 26.0 simulator, review images in a throw-away host view: pages turn at normal size, a zoomed image stops at its edges and
  after a rotation, a pinch back to normal size frees the pages, and a vertical drag closes.
- iPad simulator: chips that scroll out of the thread sidebar are cut at the edge of the sidebar.

NOT RUN: iOS 27. The build Mac only has the iOS 26.0 runtime, so the chip height there rests on the Build 27 fix and the source checks.
NOT RUN: Phone Use. The device host of this lane has no simulator, so a throw-away XCUITest drove the app.
NOT RUN: a real phone, a paired computer, the member editor and the Settings picker on screen, CI.

## Independent review

Round 1 on `b02f4b6751` by claude-opus-5-6 at high effort: PASS, 0 P0/P1, 2 P2, 3 P3. Fixed in the next commit:

- P2, a zoomed image kept its old position after a rotation and could leave the screen.
- P3, an image could jump when a drag outlived a pinch. P3, the tests for picking the saved colour again and for the catalog claimed too
  much. P3, French and Spanish words for Capabilities. Apps now follows the web too.

There was no second round, because round 1 had no P0 or P1. The fixes after it were not reviewed independently.

## Remaining Work

- P2 of the review: the `/` menu of an existing thread builds its skill rows in `ComposerSlashCommandCatalog.swift` with the English
  header "Skills", now below a translated "Commands". The file belongs to no part of this lane. It should use
  `ComposerTriggerHeader.skills`.
- The rows of the @ menu (Skills, Apps, Files, Threads and their descriptions) and its messages without results are still English.
- Pull requests keeps its gray page above the white list, so the edge between the two remains. `PullRequestsView.swift` draws it.
