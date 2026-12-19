# Wave 7A: native iOS Recessed Precision tokens and the one-sheet composer picker

## Goal

GOAT 2 Native iOS (`apps/mobile-ios`) uses the Recessed Precision canon (`DESIGN.md` §2.1, §2.2, §10.2): the
porcelain `#F1F2F4` and obsidian `#0B0B0D` floors with raised cards. The composer model picker matches the
owner-approved Option A from RN `#6356`: one sheet in two stages, Stage 1 for effort and Stage 2 for models,
following `PHIL-01..07`. No `sparkles` glyph or loud system hue ships in native sources again.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `7e75873a569`. `swift test` in `apps/mobile-ios`: 101 tests, 0 failures (observed).
- Inferred from reading code at the baseline:
  - `apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift:96-156` shipped the legacy `#FFFFFF` / `#181818` floors.
  - `apps/mobile-ios/Sources/Features/MediaStudio/MediaStudioComponents.swift:450` used `systemImage: "sparkles"`.
  - `apps/mobile-ios/Sources/Features/Thread/ThreadComposerComponents.swift:300-422` was a flat scrolling list with a
    right `✓` on rows that also had a fill, an effort segmented chip row and an Apply button.
- RN references: `apps/mobile/src/features/threads/ThreadSettingsStages.tsx`, `ThreadSettingsModelStage.tsx`,
  `ThreadSettingsTraits.tsx`, `ThreadSettingsControls.tsx` and `ReasoningStepSlider.tsx` (`#6356`).
- File ownership agreed with the parallel M3-INT lane. This lane touches only `GoatTokens.swift`,
  `GoatChromeComponents.swift` (one doc comment), `MediaStudioComponents.swift`, `ThreadComposerComponents.swift`,
  new files under `Sources/Features/Thread/`, tests under `Tests/GoatMobileiOSTests/` and this devlog. It does not
  touch `ThreadDetailView.swift`, `Sources/Protocols/**`, `Package.swift` or `project.yml`.

## Decisions

- **Tokens.** Surfaces, border and neutral ink follow the canon:
  - Light: screen `#F1F2F4`, card `#FDFDFE`, groupedCard `#EAECF0`, border `#DCDFE5`, ink `#15171B` / `#363E49` / `#555E6B`.
  - Dark: screen `#0B0B0D`, card `#24262C`, groupedCard `#2B2E35`, border `#2D3038`, ink `#F1F2F5` / `#BCC2CF` / `#9BA3B3`.
  - New `sheet`, `recessedTray` and `rowSelected` tokens, a `hairlineColor` helper and `Layout.hairlineWidth = 0.5`.
  - Two semantic tokens moved to canon values because the new surfaces broke AA. Light `attention`/`warning`
    `#B45309` measured 4.49:1 on `#F1F2F4` and became `#9A4708` (`--signal-warning`). Light `focus` `#0169CC`
    measured 4.23:1 on `recessedTray`/`rowSelected` and became `#115EA6` (`--signal-needs`). Light `statusOnline`/`prOpen`
    `#059669` measured 3.36:1 on the new floor while used as text and became `#0F6D43` (`--signal-success`, found by the
    C-Gate). Dark semantic hues, diff and terminal tokens are unchanged.
- **Picker state.** The two-stage state machine is the pure, tested `ComposerPickerState` in
  `Sources/Features/Thread/ComposerPickerState.swift`, with slider snap geometry and the closed-rail phrase.
  Views are in `ComposerPickerViews.swift`.
- **Initializer compatibility.** `ComposerModelPickerSheet` keeps the `init(models:currentConfig:onSave:)` call
  shape (the trailing `onSave` closure). New parameters `traits`, `extras`, `initialStage` and `onExtrasChange`
  all have defaults, so `ThreadDetailView.swift` compiles with zero edits.
- **Commit timing.** `ComposerPickerSession` holds the live state, the baseline from when the sheet opened, and
  whether the person edited anything. Model, effort, mode, speed and Persistent count as edits. The stage, tab,
  search and favorites do not.
  - Until the first edit, `reconcile` follows late parent updates (thread load, host refresh).
  - The sheet saves once when it closes, however it closes (`onDisappear`), and only for real edits. A second close
    saves nothing.
  - The rail trigger stays disabled until the thread has loaded.
  - This replaces the Apply button. Closing keeps the changes, as in RN.
- **Speed, Persistent and favorites.** `ComposerConfiguration` (owned by `Sources/Protocols`) carries none of them.
  The sheet takes them through the optional `traits` / `extras` / `onExtrasChange` parameters. Without traits, a
  model falls back to `ComposerModelTraits.inferred(from:)`, which offers every effort step when it reasons and
  hides speed and `∞`. Favorites persist locally in `@AppStorage("goat.composer.favoriteModelIDs")`.
- **Provider mark.** `apps/mobile-ios` has no provider SVG set, so the provider slot shows a monochrome ink disc with
  the provider's initial at a fixed size. A real glyph set can replace it without moving anything.
- **Options corner glyph.** The options corner uses `slider.horizontal.3` to match RN `OptionsCorner`. The brief
  suggested a gear, but RN parity decided. Its menu holds the execution mode (Auto/Plan/Ask), and one quiet dot
  shows while the mode differs from Auto.
- **Media Studio.** The Generate CTA uses `photo.stack`.
- **Design gate.** `NativeDesignGateTests` scans `Sources/**/*.swift` for `"sparkles"`, `"wand.and.stars"`,
  `.systemBlue`, `#007AFF`/`0x007AFF`, `Color`/`UIColor` `.blue`/`.green`/`.yellow` and `(.blue)`-style arguments.
  A self-test pins the forbidden forms and the allowed ANSI-enum lookalikes.

## Verification

- Red first (observed):
  - Token tests: 17 assertion failures on the legacy hexes.
  - Design gate: 1 failure, `Sources/Features/MediaStudio/MediaStudioComponents.swift:450 [sparkles-symbol]`.
  - `ComposerPickerSheetTests` failed to compile because `ComposerModelTraits` and `ComposerPickerState` were missing.
- Green: see the PR body for the exact-head commands and counts.
- Snapshots: `ComposerPickerSnapshotTests` writes @2x PNGs only when `TEST_RUNNER_GOAT_SNAPSHOT_DIR` is set, on an
  iOS Simulator run. It renders through `UIHostingController` and `CALayer.render`, because hostless `xctest`
  has no render server for `drawHierarchy`. No PNG is committed.

## C-Gate round 1 (on `00d18231814`)

- gpt-6.3-astra REQUEST_CHANGES. One P1: an untouched close after a late load could save stale defaults.
- claude-opus-5-5 APPROVE (P2/P3 only). Its first P2 was the same stale-save path.
- Fixed:
  - the session baseline, edit tracking, idempotent close and gating the rail until load
  - a slider index for efforts the model does not offer
  - preview reset on cancelled drags (`@GestureState`)
  - vertical swipes ignored by the slider (RN `failOffsetY`) and selection haptics
  - a reserved `∞` slot so the slider keeps its width across models
  - light `statusOnline`/`prOpen` moved to canon, and every status and PR ink added to the contrast matrix
  - a wider design gate (`.blue.opacity(`, `accentColor`)
  - two assertions that were always true, removed
- Left as reported P2/P3: see Open.

## C-Gate round 2 (on `d6d56e0e56d`)

- gpt-6.3-astra APPROVE: P1 closed, no new P0/P1.
- Its two P2s were fixed after the round:
  - When the saved effort is not a model step, the title names the fallback stop, and committing that stop saves it.
  - A provider refresh keeps the dock tab the person picked while that provider still exists.

## Open

- Wiring per-model speed, Persistent and default-model traits from the host into `ThreadDetailView` needs a
  `Sources/Protocols` change (M3-INT ownership). Until then those controls stay hidden in the app.
- The native provider SVG glyph set is not ported yet.
- Picker text uses fixed `.system(size:)` sizes, and the Stage 1 detent is a fixed 300pt (PHIL-04). Dynamic Type
  scaling and an iPad form-sheet height are not done.
- RN #6356 features not ported:
  - the "ultrathink" prompt lock
  - provider option descriptors
  - Build/Plan and Runtime as separate menus
  - the inherited model row
  - hiding models and refreshing providers
  - the provider update notice
  - the keyboard-aware deck
  - short step labels for 5+ steps
  - reduced-motion handling of the stage transition
- Selected-row fill is 1.25:1 (light) and 1.14:1 (dark) against the card. Selection is also carried by semibold text
  and the `isSelected` trait, the same as RN.
