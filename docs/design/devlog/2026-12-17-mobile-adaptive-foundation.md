# Mobile adaptive foundation: tablet, foldable and dual-screen windows (PR 1 of 3)

## Goal

One window measurement drives the whole mobile app, so iPad (portrait, landscape, Split View, Stage
Manager), Android tablets, unfolded foldables and spanned dual-screen devices lay out list, detail,
sheets and the Live call correctly, and nothing the user is working on remounts when the window
changes: the open thread, its unsent draft, the feed position, the Live media peer and the socket.

## Baseline & audit evidence

- Baseline: `origin/goat2` at `3b74f2951fd128274fc7902256456c1e6f95fc97`.
- Inferred from reading code at the baseline:
  - `apps/mobile/src/Stack.tsx:1152-1154` derived the root stack's split flag without the platform or
    the iPad native-columns flag, so the root stack and the workspace disagreed on Android foldables
    (600-719 wide) and on iPad windows 600-719 wide.
  - `apps/mobile/app.config.ts` listed `UISupportedInterfaceOrientations~ipad` only for capture builds.
  - `apps/mobile/src/features/voice-input/LiveCallPill.tsx` centered the pill in the window, across a
    fold or the list/detail seam; `LiveCallSheet.tsx` covered the whole window on tablets.
  - `GoatFoldPostureModule.kt` reported only a vertical fold while bent like a book; a dual-screen gap
    lying flat (FULL occlusion) and horizontal folds were not reported.
  - Live and the overlay portal sat outside the window-metrics provider, so they could not read the fold.
  - `ThreadDetailScreen.tsx` capped chat at 960 on iOS split, 760 on Android and nothing on iOS compact.
  - React Native `Modal` allows only portrait on iOS unless `supportedOrientations` is passed.

## Decisions

- Keep the React Navigation tree, the iOS `Split.Host` and the Android workspace envelope. A resize
  changes values only; no navigator, key or parent changes with the window.
- `apps/mobile/src/lib/adaptive-viewport.ts` is the pure geometry: size class (600 / 840), orientation,
  short window (< 500), tablet hint, fold posture (FULL first, then separating or half-opened by axis),
  segments, the detail rectangle that never crosses a separating fold, chat column (760 outer, 720
  prose), sheet width (560 form, 720 document) and the Live pill and panel frames. The column widths
  come from the existing `deriveLayout` and `alignListPaneToHinge`, unchanged.
- `AdaptiveLayoutProvider` sits above navigation, Live and the overlay portal, owns the single Android
  fold observer, publishes the legacy `WindowHingeContext` and a registered detail rectangle. A fold
  event measured for another window size is dropped as a whole.
- Medium width keeps list and detail side by side (820 iPad portrait, 717 Fold), per the architecture
  plan; the overlay-drawer alternative was not taken.
- Horizontal folds are modeled and kept clear by window-level overlays; moving the workspace itself into
  one half (and the keyboard offset that needs) is left for the content PR.

## Branches & commits

- Branch: `goat2_tablet-fold-adaptive-pr1` (head recorded in the PR).

## Verification

Filled in from the final head; see the PR description for counts and screenshots.

## Open

- PR 2: chat composer height cap in short windows, sidebar tab bar and empty-detail fixes, the
  remaining `Modal` sweep, Board, GOAT Bot and Settings surfaces.
- PR 3: real-device fold evidence.
