# 2026-12-19 — Wave 7B: Native Android Recessed Precision palette and Option A picker

## Goal

Bring `apps/mobile-android` onto the Recessed Precision palette (DESIGN.md §2.1, §2.2, §10.2), remove the last
AI-slop glyph and guard against its return, and replace the composer's pill-row model sheet with the owner-approved
Option A one-sheet, two-stage model and effort picker (DESIGN.md §5.1, RN `#6356`).

## Baseline

- Base: `origin/goat2` `7e75873a569`.
- File ownership was limited to `GoatTokens.kt`, `GoatTheme.kt`, `MediaStudioComponents.kt`,
  `ThreadComposerComponents.kt`, `ThreadComposerSheets.kt`, tests and this devlog. `ThreadDetailScreen.kt`,
  `ThreadViewModel.kt`, `core/**` and `build.gradle.kts` stay untouched, and every public signature they call is
  unchanged.
- The base did not compile for Android: `features/gitwrite/GitWriteComponents.kt:295` (from `#6455`) passed a
  trailing lambda to `GitSwitchRow`, whose last parameter is `modifier`. The coordinator approved the one-line
  fix (`onCheckedChange = { ... }`) in this PR as a base-branch build unblock.

## What changed

### Palette (`ui/theme/GoatTokens.kt`)

| Token | Light | Dark |
|---|---|---|
| `screen` (well) | `#F1F2F4` | `#0B0B0D` |
| `card` | `#FFFFFF` | `#141418` |
| `groupedCard` (subtle) | `#E8EAEE` | `#1C1C22` |
| `border` (hairline) | `#D8DCE3` | `#26262E` |
| `divider` | `#E2E5EA` | `#1F1F26` |
| `navSurface` | `#F6F6F8` | `#101013` |
| `navSelectedIndicator` | `#E0E4EB` | `#2A2A33` |
| `foregroundTertiary` | `#555E6B` | `#8A8A93` |
| `focus` / `link` | `#115EA6` | `#339CFF` (unchanged) |
| `attention` / `warning` | `#9A4708` | `#FBBF24` (unchanged) |
| `statusOnline` / `prOpen` | `#0F6D43` | `#34D399` (unchanged) |
| `prDraft` | `#555E6B` | `#A8A8A8` (unchanged) |
| `terminalCanvas` | `#16171A` | `#101013` |

The light status and link hues moved to the DESIGN.md §2.2 signal values because the old ones fell below 4.5:1 on
the new porcelain well or subtle surface (`#B45309` 4.45:1 on `#F1F2F4`, `#059669` 3.34:1, `#0169CC` 4.48:1 on
`#E8EAEE`, old tertiary `#6B7280` 4.05:1). Dark tertiary moved from `#7D7D7D` (4.14:1 on `#1C1C22`) to `#8A8A93`
(4.96:1). Primary ink (`#0D0D0D` / `#ECECEC`), danger, diff and PR merged tokens are unchanged.
`GoatTheme.kt` needed no change: it already maps the tokens into Material 3.

### Forbidden glyphs

- `MediaStudioComponents.kt:501` used `Icons.Rounded.AutoAwesome` on the Generate button. It now uses
  `Icons.AutoMirrored.Rounded.Send`, the same glyph as the composer send key, because the button submits a prompt.
- `ForbiddenGlyphGuardTest` scans every Kotlin file under `app/src/main/java/si/goat/mobile` for `AutoAwesome`,
  `Sparkle`, `MagicWand`, `AutoFix*`, `Icons.*.Rocket*`, the sparkle, rocket, brain and ghost emoji, and the
  `0xFF181818` color literal. It ignores fixture strings that quote another platform's hex.
- Remaining `#181818` text outside the owned files, which the guard does not flag because they are strings rather
  than color literals: `core/PreviewDevSurfaceFixtures.kt:49` and `:135` (diff fixture text),
  `features/settings/SettingsComponents.kt:61` (stale copy "light (#FFFFFF) and dark (#181818) surfaces"), and
  `res/drawable/ic_launcher_background.xml:7` (launcher icon background). A follow-up in those owners' lanes should
  update the Settings copy.
- `features/memory/MemoryScreen.kt:154`, `:330` use `Icons.Rounded.Psychology` (a head with a gear). DESIGN.md bans
  the anatomical brain, and this is not one, so the guard leaves it alone. Worth a design look in the Memory lane.

### Option A picker (`ThreadComposerSheets.kt`, `ThreadComposerComponents.kt`)

- One `ModalBottomSheet`, two stages driven by the pure `ModelPickerState`:
  - Stage 1 (vertically scrollable for short windows and large fonts): model hero row (provider mark, model name,
    provider, chevron), a full-bodied effort slider (recessed `groupedCard` track, ink fill that reaches the rim at
    the top step, 48dp tall) that snaps to discrete steps on tap and horizontal drag, with a haptic tick per step and
    TalkBack slider semantics (`progressBarRangeInfo` and `setProgress`), and one flat `Options` row with a
    dropdown of the model's modes plus Persistent when the model offers it. The row shows nothing at the default
    mode and shows the bolt, the infinity glyph or the mode name otherwise. A model without effort levels keeps the
    rail's height and says so inside it.
  - Persistent: a model may offer it as a mode or as an effort. Both are normalized. The options menu offers it
    whenever the model does, and choosing an ordinary effort step leaves Persistent in either case (as RN
    `ThreadSettingsControls.tsx` does).
  - Stage 2: back button, search field, and models grouped by provider in a fixed-height list (360dp, so filtering
    never resizes the sheet). The selected row is filled with the primary ink and uses on-primary text, with no
    checkmark and no border, so the only selection mark keeps >= 3:1 against the card (light 19.4:1, dark 15.6:1).
    Tapping a model returns to Stage 1.
- Back: the sheet sets `shouldDismissOnBackPress = false` and owns Back with `BackHandler`. On Stage 2 Back folds to
  Stage 1. On Stage 1 Back hides the sheet. Material 3 1.3.1 registers its own platform back callback on API 33+
  that would otherwise close the sheet before a `BackHandler` runs.
- Commit: `ThreadViewModel.updateComposerSelection` closes the sheet on every commit, and that file is outside this
  lane. The sheet therefore edits a draft and commits it once when it closes (swipe, scrim, Back on Stage 1).
  Nothing is committed when the draft equals the original. Closing always calls the dismiss callback as well, so a
  failed commit shows its error in the thread and never leaves a hidden sheet composed. Back on Stage 1 finishes
  only once the hide animation has actually hidden the sheet.
- Composer chip: a borderless 48dp chip with one fused phrase, `[bolt] [provider mark] [model] [effort or infinity]`,
  plus a non-default mode name such as `Plan`. Standard and the model's default mode show nothing extra.
- Provider marks: the ClaudeAI and OpenAI paths from `packages/provider-icons/src/Icons.tsx` (verbatim), built as
  Compose `ImageVector`s. Other providers get a neutral outlined hexagon, because Android has no other real marks yet.
- Fast and Persistent are read from the mode and effort strings (`Fast`, `Ultrafast`, `Persistent`), because
  `ComposerModelOption` in `core/` has no speed or persistence fields.

## Verification

Tool setup on the Linux build machine: Gradle ran with `JAVA_HOME` set to the Gradle-provisioned JDK 17 (the system JDK 21 has no
`javac`) and `-Dorg.gradle.jvmargs=-Xmx6g` on the command line, because the repository's 2 GB heap ran out of memory
in parallel dex merging. No project file was changed for either.

- Red first, on the old code:
  - `RecessedPrecisionTokensTest` and `ForbiddenGlyphGuardTest` against the base `GoatTokens.kt` and
    `MediaStudioComponents.kt`: 8 tests, 5 failed (palette hex values, contrast, surface steps, the `AutoAwesome`
    and `0xFF181818` hits).
  - `OptionAModelPickerTest` against the base composer files: does not compile (`ModelPickerState`,
    `ModelPickerStage`, `composerChipIndicators` are unresolved).
- Green on the final head: `./gradlew :app:testDebugUnitTest :app:assembleDebug :app:assembleRelease` runs 121
  tests in each of the preview, dev and production flavors (363 in total) with 0 failures and builds all six APKs. Production release needs an explicit version code, so the release build used a
  local `-PgoatMobileVersionCode=2099999999`. Release APKs are unsigned.
- Independent review round 1 (Codex `gpt-6.3-astra`, high, read-only): FAIL with 0 P0 and 2 P1. The selected model
  fill was 1.28:1 (light) and 1.29:1 (dark) against the card, and the effort rail was tap-only per-step radio
  buttons. Both are fixed above, along with three P2s (failed commit stranding the sheet, Persistent reachability,
  Stage 1 overflow) and one P3 (aliased forbidden icon imports now fail the guard). The new tests do not compile
  against the round 1 code (`modelRowColors`, `effortIndexAt`, two-argument `chooseEffort` are missing).
- Independent review round 2 (same reviewer, continued): both round 1 P1s resolved. One new P1: the slider mapped
  pointer X left to right while Compose mirrors the rail in right-to-left layouts, so RTL taps and drags picked the
  opposite step. Fixed by measuring X from the right edge in RTL (`effortIndexAt(..., rtl)`, keyed on
  `LocalLayoutDirection`), with a mirrored-coordinate regression test that does not compile against the round 2
  code. The repository allows at most two review rounds, so this fix has no third round.
- Not done from the review, recorded for a follow-up: RN's Stage 2 provider dock, scrolling to the active model and
  pinned effort controls, and descriptor-driven speed and favorites. They need catalog fields that `core/` does not
  expose yet.
- Emulator (`goat-dev`, Android 15, preview debug APK, driven with Phone Use): the new dark palette renders on
  Threads (`#0B0B0D` well, `#141418` cards).
- NOT RUN: live check of Stage 2 Back folding, the effort drag and the picker screens on the emulator. Phone Use
  control was paused (`control_paused`) before the thread screen was reached, and the emulator was then shut down
  from outside this task. It was not restarted against that takeover.
- NOT RUN: light theme on a device, physical Android hardware, and TalkBack.
