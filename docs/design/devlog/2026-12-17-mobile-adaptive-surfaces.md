# Mobile adaptive surfaces: Settings, GOAT Bot, Board, previews and sheets (PR 2 of 3)

## Goal

PR 1 (`#6197`) measured the window once and placed the thread, Live and `ModalSheet` by size class
and fold. This PR moves the remaining surfaces onto the same numbers on iPad (portrait and landscape),
Android tablets, unfolded foldables and spanned dual-screen windows, and closes the PR 1 follow-ups.
iPhone portrait stays as it is.

## Baseline

- `origin/goat2` at `a0d476596ef50186d79963bd7f90872180c70ca5` (includes #6181, #6178, #6183,
  #6193 and #6197).

## Plan (vertical wiring)

| Layer | Change |
|---|---|
| Geometry | `src/lib/adaptive-viewport.ts`: detail frame counts the Android rail when the list hides; Live panel starts below the detail's top bar and ends above the soft keyboard; Board sheet frame (centered card, one side of a fold, short-window height); overlay span for transparent sheets. |
| Native | `GoatFoldPostureModule.kt`: a flat, separating, non-FULL vertical fold is reported (no angle sensor needed). Robolectric case in `GoatFoldPostureTest.kt`. |
| Shared UI | `AdaptiveSheetContainer`: `layout="window"` for transparent and full-bleed modals, `AdaptiveOverlayFrame` for their cards, `grow` option for non-flex columns. Every `Modal` in `apps/mobile/src` goes through it (test-enforced). |
| Workspace | Android workspace keeps content inside one half of a horizontal (tabletop) fold. Registered detail frame passes rail visibility. |
| Settings | `ScreenScrollView` keeps a centered 720 column on every platform (was Android only). |
| GOAT Bot | Chat feed and composer in the 760 chat column; Bot Home, profile, template, package, file and text sheets centered and hinge-safe. |
| Board | `MobileBoardSheet` uses the board frame: centered card on wide windows, one side of a fold, shrinks above the keyboard; footer capped by the split height. |
| Previews | Browser and Live View: controls and address bar in a centered column, side safe areas, one side of a spanned fold. |
| Live | Panel clears the top bar and the keyboard. |

## Decisions

- The Live panel stays a non-modal floating panel (PR 1). It reserves the detail's top bar (64 below
  the safe top: Material's small top app bar, taller than the 50 pt iPad navigation bar) instead of
  docking as an inspector, so the 760 chat column keeps its width and the header actions stay reachable.
- The keyboard only shortens the panel; it never changes its kind (panel or full screen).
- Transparent sheets keep a full-window backdrop; only their card moves to one side of a fold.
- Review round 1 (gpt-6.3-astra, high) found two P1s, both fixed:
  - Board on a tabletop with the keyboard up subtracted the fold gap and the keyboard separately. The
    fold's room now sits outside the KeyboardAvoidingView, so it measures the keyboard against the
    band the card lives in.
  - A short tablet window with the keyboard up could clip the Live controls. The panel grows upward
    into the top bar's room (never above the safe top) to keep 200 for its header and dock; below
    that the sheet drops the transcript and shows the status in its header.
- Round 1 P2s fixed in the same pass: the folded Live fallback leaves the top bar when the controls
  fit, overlay cards keep to one half of a horizontal fold, the command palette keeps to one side of
  an Android fold, the work-timeline sheet closes on any outside tap, and the thread's draft and
  approval heights count only the keyboard reaching into a tabletop band.
- Review round 2 found three P1s, all fixed:
  - The command palette stacked UIKit's division side and the adaptive span's opposite side, which
    could make its card width negative. iOS keeps UIKit's choice; Android takes the span; the width
    is never below 0.
  - The Board's Android KeyboardAvoidingView used "height", which keeps the first frame it measured,
    so a posture change with the Board open went stale. Both platforms now pad, which re-reads the
    band's current frame.
  - In a short panel above the keyboard the consent disclosure and recovery actions could be
    clipped. Below 200 the panel scrolls its disclosure, words and actions (the call's compact dock
    too); the consent, error and ended steps scroll below 360. The scroll lets the first tap reach a
    control while the keyboard stays up.
- Android Kotlin: one existing Robolectric fixture used the fake's default `isSeparating = true` for
  a flat single-screen crease; Jetpack reports that crease as not separating, so the fixture now says
  so explicitly. The new test covers the flat separating case.

## Verification

- Unit and component tests: `src/lib/adaptive-viewport.surfaces.test.ts` (rail without a list, flat
  separating fold, tabletop band and composer offset, Live top bar, keyboard and short-window cases,
  Board frames, overlay spans and bands), `AdaptiveSheetContainer.test.tsx` (no raw Modal anywhere in
  `apps/mobile/src`, orientations, overlay frames), `ScreenScrollView.test.tsx`,
  `MobileBoardSheet.test.tsx`, `GoatBotScreen.readingColumn.test.tsx` (same composer and draft across
  resizes). With the production files of the base, 22 of their 24 cases fail; the two that pass pin
  behavior the base already had (the list-visible detail frame, and the JS side of a flat separating
  fold, which only the Kotlin observer dropped).
- Kotlin: `GoatFoldPostureTest.flatSeparatingVerticalFoldIsReportedWithoutTheAngleSensor` failed on
  the base module (15 tests, 1 failed) and the module passes with the change (lidge,
  `scripts/android-build.sh :goat-native-controls:testDebugUnitTest`).
- Release Hermes on the iPad Pro 13-inch simulator (portrait and landscape) and GOAT Dev iPhone, paired
  to a scratch Replay host: before and after captures, counts and the review verdict are in the PR
  description for the final head.

## Open (PR 3)

- Real-device fold evidence (Surface Duo, Galaxy Z Fold / Pixel Fold, Android tablets).
- Horizontal folds for full-screen modals (browser, Live View) and docking Live as an inspector.
