# iOS Build 23: Release size, display math and 9-locale Settings and Notes text

## Goal

Make the native iOS app smaller, set display formulas as mathematics, let work-log detail text follow the
text size, translate the Settings and Notes strings that only had English and Korean, and share one GenUI
card budget between a message and its folds.

Base: 4eef0e49dbb6 (Build 22), 2026-12-22. Branch: goat2_ios_b23_l4_sizeopt_math_l10n.

## Release size

Xcode gives SwiftPM package targets none of the settings in apps/mobile-ios/project.yml. With `-Osize` set
only there, GoatMobileiOSCore and GoatClientCore still compiled with `-O`. Package.swift therefore repeats
`-Osize` for the Release configuration. Debug and `swift test` keep their settings.

Same sources (the base), same Rust core as Build 22, Release, arm64 simulator:

| | Before | After |
|---|---|---|
| Main binary, symbols stripped as an archive does | 115,092,032 | 99,335,232 |
| `__text` | 80,692,852 | 69,233,460 |
| App with symbols, as `xcodebuild build` leaves it | 248,807,436 | 241,532,380 |
| Stripped app, zipped | 47,725,451 | 42,846,814 |

At the final commit f865e0ac1d, with the math view and the new translations included: stripped binary 99,420,000,
__text 69,297,668, app with symbols 242,155,330, stripped app zipped 43,032,771 bytes.

What is left in `__text` after the change: about 34 MB Swift, 27 MB Rust core, and most of the rest Ghostty with
its shader compilers. Swift settings do not reach the last two, so the 70-80 MB goal needs work on them.

Reflection metadata stays. All of it is 0.9 MB, SwiftUI reads it to find state, and
Sources/Features/LiveView/RemoteBrowser/RemoteBrowserService+LiveActions.swift uses `Mirror`.

## Decisions

- Math follows Android's NativeMathBlock.kt: the same LaTeX subset and limits, with the symbol tables generated from
  MathSymbols.kt. Boxes hold glyph ink, `\limits` is honoured, integrals are drawn tall and aligned columns
  meet at the sign. A formula outside the subset shows its source.
- Text without a key of its own is looked up by its English, under `source:<English>`. The prefix keeps a key
  from equalling a translation. Values become numbered placeholders.
- These entries set `generatesSymbol` to false. Xcode 27 otherwise stops the build when two keys differ only in
  punctuation or case.
- Of the 178 new entries, 24 were translated by hand (en and ko existed). The others reuse text already shipped in
  this catalog, the React Native catalogs or Android. A native speaker has not reviewed the 24.
- A fold gets the GenUI budget the blocks before it left, and is charged for its cards. A fold without card
  text is not parsed for this: 3,200 nested folds took 10 s otherwise, and take 0.05 s now.

## Proofs

Final commit f865e0ac1d6040593230266eac2cfa16fbf2bf00.

- Strict build of app code and tests (warnings as errors) passed. Build23SizeOptMathL10nTests 21 of 21.
- Full swift test: 69 tests fail, against 72 on the base. Four of the base failures are gone, three of them the GenUI
  budget tests. One test failed here and passed in the base run:
  LiveWave2CTransportThreadsPerfTests.testGlobalSingleFlightReadRPCDedupAndPerWaiterCancellation. Run alone it fails
  in 2 of 5 runs here and in 6 of 8 on the base, so it was already unreliable.
- Release simulator build passed. Native ratchets 0 / 0, discipline 0 findings.
- Release Dev app from this commit on GOAT Dev iPhone, paired to a scratch host: formulas drawn, unsupported formula shown
  as source, Render math off shows the source (also inside a fold), German Settings labels.
- Independent review: round 1 failed (one P1, one P2, both fixed), 3097e006c8 passed, f865e0ac1d passed.

NOT RUN: device build, archive, IPA and TestFlight size, physical device, VoiceOver, GenUI budget with the Rust parser at runtime.

## Open Gaps

1. apps/mobile-ios/Sources/Features/Notes/NotesL10n.swift has its own English and Korean helper. Its `pick` can
   return `GoatL10n.sourceText` once its strings have catalog entries.
2. A `math` code fence and inline `$...$` formulas are drawn as before.
3. \operatorname{max\_x} shows its source, and braces or ~ inside \text are drawn as typed (review P3).
4. SettingsHubModel.swift has its own English and Korean copy(en:ko:) helper, so these labels stay English in German (Paired hosts, Keyboard, Microphone, Automations, Channels, Connectors).
