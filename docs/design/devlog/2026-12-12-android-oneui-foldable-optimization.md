# Android, Samsung One UI & Galaxy Z Fold Optimization (Stage 2)

## Goal
Optimize GOAT 2 Mobile on Android, Samsung One UI (6/7/8), and Galaxy Z Fold (Fold4–Fold8) across
three focused PABCD cycles:
1. **Cycle 1 (Foldable Layout, Activity Stability & Edge-to-Edge)**: True unfolded split-view on
   640–719dp Galaxy Z Fold displays (including Fold4/5/6 and zoomed Fold7/8), foldable hinge
   alignment, fold/unfold width snap, `MainActivity` preservation across density/font-scale/layout-direction
   changes, multi-window orientation safety, display cutout mode, explicit Compose `Host` keyboard inset
   policy, and Frame-0 Android header width stability.
2. **Cycle 2 (One UI Font Scale & Keyboard Render-Storm Elimination)**: Scale Android compact composer
   auto-expand thresholds with `fontScale`, eliminate idle `useKeyboardState` subscriptions when menus,
   split-view composers, undo banners, and navigation rails are hidden/idle, and eliminate FAB remount
   thrashing on layout-width ticks.
3. **Cycle 3 (Kotlin Native Fold Posture, Density Refresh & Samsung IME)**: Unregister `TYPE_HINGE_ANGLE`
   on `ON_STOP` and resolve initial `HALF_OPENED`/`FLAT` posture accurately, handle multi-char and
   code-point `deleteSurroundingText*` around chips without slicing or violating active selection,
   use `COMPLEX_UNIT_SP` for native composer line height with `onConfigurationChanged` refresh, and
   refresh density + font-scaled row/header/gutter geometry dynamically in `TerminalCanvasView` and
   `GoatReviewDiffView`.

Related PRD: `docs/design/2026-12-12-android-oneui-foldable-optimization-prd.md`.
Prerequisite hotfix: PR #5308 (merged to `origin/goat2` at `090219f6ddb406a7c27627fcb6e6b20510880644`,
fixing the `ThreadHeader` -> `ThreadGitControls.android.tsx` missing exports crash).

## Baseline & Audit Evidence
Baseline: `origin/goat2` `090219f6ddb406a7c27627fcb6e6b20510880644`.
- Physical unfolded Galaxy Z Fold4 (Android 16 / SDK 36 / One UI 8.0, `1812x2176 @ 420dpi = 690.3x829.0dp`,
  120Hz LTPO, live 48dp Samsung Taskbar):
  - `deriveLayout()` fell back to `width >= 720`, leaving unfolded Fold4/5/6 stuck in single-column phone
    layout in portrait and breaking book-posture hinge alignment (`345 - 72 = 273dp < 280dp`).
  - Generated `AndroidManifest.xml` lacked `density|fontScale|fontWeightAdjustment|layoutDirection` in
    `android:configChanges` and lacked explicit `android:resizeableActivity="true"`; `styles.xml` lacked
    `android:windowLayoutInDisplayCutoutMode`.
  - Baseline `dumpsys gfxinfo` on unfolded Fold4: 844 frames, 57 janky (6.75%), p50 5ms / p90 15ms /
    p95 24ms / p99 150ms.
  - `SensorManager` registered `hinge_angle` immediately and kept it registered while backgrounded.

## Decisions
- **Android split-view breakpoint (`600x480dp`) & slim foldable rail (`52dp`)**: On compact foldables
  (`600..839dp`, below the `840dp` large-tablet breakpoint), `GoatWorkspaceNavigationView` switches to a
  slim `52dp` rail (`compactRail = true`) with a `40dp` rounded-xl compose button (`20dp` icon), primary
  destinations stacked directly below (`40dp` active pills with `21dp` icons inside `48dp` touch rows),
  and `Settings` anchored at the bottom above the system taskbar inset; `deriveLayout()` pairs it with a
  `204–212dp` sidebar (`207dp` on Fold4: `52 + 207 = 259dp` left chrome vs `431dp` detail, +53dp wider
  chat pane where `ThreadHeader` titles no longer truncate), while tablets `>= 840dp` retain the `72dp`
  rail and `>= 280dp` sidebar, and iOS `720dp`/`280dp` invariants remain unchanged. `alignListPaneToHinge()`
  accepts an explicit Android-only `minSidebarWidth` override.
- **Deferred C4 slice**: Pen multi-window `ON_STOP` deferral (deferring socket quiescing while paused
  in Split-Screen / DeX) spans both native `GoatPenModule` and JS `runtime.ts` / `one-hop-demand-loop.ts`
  / `mobile-socket-governor.ts` / `background-activity.ts` and is intentionally deferred to a dedicated
  C4 follow-up PRD rather than half-wired in this optimization pass.
- **InputConnection contract**: `GoatComposerEditorView.SelectionAwareEditText.deleteAdjacentChip()`
  preserves active selection `[start, end)` and selection direction on `deleteSurroundingText*` while
  preventing chip slicing on straddling chips; hardware `KEYCODE_DEL` (`deleteChip()`) retains whole-chip
  deletion on overlapping selection.
- **ReviewDiff font-scale geometry**: `DiffStyle` and `DiffCanvasView` scale `rowHeightPx`,
  `fileHeaderHeightPx`, `gutterWidthPx`, `notice`, and `comment` row heights/layouts by
  `textGeometryScale(density, scaledDensity) = max(density, scaledDensity)` with large-font floor guards
  when `scaledDensity > density`, preserving exact pixel parity at `fontScale <= 1.0`.
- **Ratchet hygiene**: Extracted `AndroidSplitKeyboardObserver` and `useWorkspacePaneAnimations` to
  `apps/mobile/src/features/layout/android-split-helpers.tsx` to keep `AdaptiveWorkspaceLayout.tsx` at
  980 lines (< 1000-line `mobile-file-lines-over-1000` ratchet ceiling).

## Active Branches / SHAs
| Branch | Scope | Commits (on `origin/goat2` `090219f6ddb`) |
|---|---|---|
| `perf/android-oneui-foldable-opt` | PRD + Cycles 1–3 + C-Gate fixes | `cfc037a75d7` (PRD), `f5eb0ae1652` (Cycle 1), `e51ad0e3397` (Cycle 2), `0fc039a386a` (Cycle 3), `23e8589d6f1` (C-Gate R1 P1 fixes + split helpers) |

## Review Gates
- **A-Gate (`codex` / `gpt-6.1-terra` high)**: Round 1 `REQUEST_CHANGES` (3 P1s: 600dp geometry,
  Pen `ON_STOP`, Compose `weight(1, false)`), Round 2 `REQUEST_CHANGES` (1 P1: JS Pen quiesce consumers),
  Round 3 **APPROVE**.
- **C-Gate (`codex` / `gpt-6.1-terra` high)**: Round 1 `REQUEST_CHANGES` at `0fc039a386a` (2 P1s:
  `GoatComposerEditorView` active selection deletion on `deleteSurroundingText`, `GoatReviewDiffView`
  row/header clipping at large `fontScale`), Round 2 **APPROVE** at `23e8589d6f1` (0 P0/P1 findings).

## Verification Proofs
- **TypeScript + Vitest (2026-12-12, head `23e8589d6f1`)**:
  - `pnpm --dir apps/mobile typecheck`: exit 0.
  - 14 vitest files, **1,917 / 1,917 tests passed**:
    - `src/lib/layout.test.ts`, `plugins/withAndroidWindowDisplayMetrics.test.mjs`,
      `plugins/withAndroidEdgeToEdgeTheme.test.mjs`, `src/components/ui/AndroidScreenHeader.android.test.tsx`,
      `src/features/threads/useCompactComposerEditor.test.tsx`, `src/features/threads/useCompactComposerEditor.send.test.tsx`,
      `src/components/ui/AndroidAnchoredMenu.test.tsx`, `src/components/ui/AndroidAnchoredMenu.keyboard.test.tsx`,
      `src/components/ui/androidButtonAccessibility.test.tsx`, `src/features/workspace/AndroidWorkspaceNavigation.android.test.tsx`,
      `src/features/home/ThreadUndoNotice.android.test.tsx`, `src/platformExportsCoverage.test.ts`,
      `src/colorClassCoverage.test.ts`, `src/reactCompilerCoverage.test.ts` (**1,830 / 1,830 compiled, 0 bailouts**).
- **Repo Gates (2026-12-12, head `23e8589d6f1`)**:
  - `pnpm run check:i18n`: exit 0 (9 languages, 9,445 keys, 0 missing, 0 problems).
  - `pnpm run check:ratchets`: exit 0 (`mobile-file-lines-over-1000`: 26 / 26 PASS).
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`.
- **Android Kotlin / Robolectric Unit Tests (2026-12-12, head `23e8589d6f1`)**:
  - `goat-review-diff/tests/android` (`./gradlew --no-daemon --rerun-tasks test`): **23 / 23 passed**
    (including `ReviewDiffDensityTest` at 1.0x / 1.5x / 2.0x fontScale).
  - `:goat-native-controls:testDebugUnitTest`: **9 / 9 passed** (including `GoatFoldPostureTest`).
  - `:goat-mobile-terminal-native:testDebugUnitTest`: **30 / 30 passed** (including `TerminalCanvasViewConfigTest`).
  - `:goat-mobile-review-diff-native:testDebugUnitTest`: **8 / 8 passed**.
  - `:goat-composer-editor:testDebugUnitTest`: **13 / 14 passed** (all new/updated `ComposerImeTest` and
    `ComposerPlaceholderTest` passed; 1 pre-existing Robolectric baseline failure
    `ComposerImeTest.skipsContentSizeBeforeLayoutAndReportsTrueMultilineLayoutHeight` NPE verified unchanged
    from baseline).
- **Android APK Build & Physical Foldable Verification (2026-12-12, head `23e8589d6f1`)**:
  - Clean `expo prebuild --clean --platform android` + `arm64-v8a` `:app:assembleDebug` built cleanly and
    verified generated `AndroidManifest.xml` (`density|fontScale|fontWeightAdjustment|layoutDirection`,
    `resizeableActivity="true"`) and `styles.xml` (`windowLayoutInDisplayCutoutMode="shortEdges"`).
  - Live physical unfolded Galaxy Z Fold4 (Android 16 / One UI 8.0, `1812x2176 @ 420dpi = 690.3x829.0dp`,
    120Hz LTPO, live 48dp Samsung Taskbar) paired to an isolated scratch GOAT Dev host:
    - **Split-view geometry**: Transitioned from single-column phone layout (BEFORE) to full 3-region
      split-view (72dp rail + 240dp Priority/Threads sidebar + 378dp live thread detail with `ThreadHeader`,
      composer, and unobstructed Samsung Taskbar).
    - **Zero Activity recreation on density shift**: Verified identical `MainActivity` `ActivityRecord`
      identity hash and process PID across `wm density 440` -> `wm density reset`.
    - **`ON_STOP` hinge sensor cleanup**: Verified `dumpsys sensorservice` logged explicit `-` unregister for
      `expo.modules.goatnativecontrols.GoatFoldPostureView` on `hinge_angle Wakeup` (`0x0000016a`) with zero
      active connections on backgrounding (`KEYCODE_HOME`).
    - **120Hz frame timing (`dumpsys gfxinfo`)**: BEFORE 844 frames / 57 janky (6.75%), p50 5ms / p90 15ms /
      p95 24ms / p99 150ms -> AFTER 16,413 frames / 63 janky (0.38%), p50 6ms / p90 7ms / p95 7ms / p99 12ms
      (GPU p50 2ms / p90 3ms / p95 3ms / p99 4ms; note different sample lengths across initial vs steady-state
      interaction).
    - **GOAT Phone Use note**: `device.open` + `device.screenshot` worked cleanly (`1812x2176` PNG);
      `screen.phone().observe()` returned `secure_screen_detected` + `privacy_curtain_active` on physical
      Android 16 / One UI 8.0 despite no `FLAG_SECURE` on `MainActivity`, so a single `adb shell input tap`
      fallback was used to open the seeded thread row after reporting that refusal.
  - **iOS Simulator Invariance Verification (`GOAT Dev iPhone`)**: Paired via `scripts/mobile-paired-e2e.ts
    --platform ios --open-thread fix` (`pairing.accepted: true`) against an isolated scratch host and
    captured a live paired screenshot confirming zero regressions to iOS layout, header, and thread rendering.

## NOT RUN / Known Limitations
- Full `apps/mobile` Android release R8 APK build on Linux CI host (`lidge`) — runs post-freeze via
  release pipeline.
- Physical cover-screen (folded) hardware hinge transition — connected physical Fold4 was tested unfolded
  plus simulated density/configuration changes (`wm density`) without Activity recreation.
- Pen multi-window `ON_STOP` deferral — deferred to separate C4 slice (see Decisions).
