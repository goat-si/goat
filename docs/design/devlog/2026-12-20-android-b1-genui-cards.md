# Android B1 GenUI cards

## Goal and scope

Recover the published native card renderer on Stage 13, keep inline math controlled by the document
and match RN fence handling. B1 owns rich content. A06 owns the thread feed.

## Baseline and decisions

- Observed on branch `goat2_nt_android_b1_genui_cards` on 2026-12-20. Started at published
  `d7f6297e3dc7` (includes `4651cff03c` and its GenUI contract vectors). Merged Stage 13
  `c2a7bce15f` at `81411692c9`, then #6800 `047fa3f431a6` at `327e2c1b3f`. Kept both sets of
  evidence fixtures in the enum conflict. No thread feed changes.
- At `327e2c1b3f`, under `apps/mobile-android/app/src/main/java/si/goat/mobile/features/richcontent`,
  `markdown/MarkdownLinearScanners.kt:15` uses JVM dot for code fences. RN `262794c8b540`
  `packages/goat2-client/src/shared/fenceOpener.ts:18` allows NEL and excludes CR, LF, LS and PS.
  Import its 15 shared vectors byte for byte into Android test resources since Stage 13 predates them.
- Check both streaming code and live card offsets, including CRLF normalization. Keep the existing
  linear scanners and their bounded-work tests. Check the nine locale resources and the existing
  card surface, host interaction, contract, budget and inline math suites with the Gradle wrapper.

## Observed on Windows

- `327e2c1b3f` ran `gradlew.bat :app:compilePreviewDebugKotlin` successfully, 15 tasks executed.
  The first wrapper run automatically installed missing Android SDK Platform 36 revision 2 alongside
  35 despite the no-toolchain-change constraint. Reported to the coordinator. Subsequent runs use
  `-Pandroid.builder.sdkDownload=false -Porg.gradle.java.installations.auto-download=false`.
- At `eb33ad8532` the focused `:app:testPreviewDebugUnitTest` run found three failures in 116 tests.
  `FenceOpenerVectorsTest:66` lost a streaming opener containing NEL. The card loading surface lacked
  its child text in merged semantics (`GenUiCardSurfaceRobolectricTest:277`). The hand-written word
  check disagreed with the JVM details prefix for a non-ASCII suffix (`MarkdownRecursionFreeScannersTest:41`).
- `51eafa388c` uses ECMAScript terminators and closing whitespace, merges the loading label and shares
  the runtime's bounded details prefix while keeping the iterative attribute scan. The vectors now
  check rich document and per-message budget offsets too. `git hash-object` on the Android fixture and
  `git rev-parse 262794c8b540:packages/goat2-client/src/shared/fenceOpenerVectors.json` agreed on
  `7e8c997f216f991d445bf426765319dc2c6626ef`. XML inspection matched all nine GenUiCardHost string
  keys to nonblank values in all nine Android locales. The iOS catalog mirrors come from the published
  card branch unchanged.
- The expanded run at `51eafa388c` had three failures in 149 tests. The loading label, details
  prefix, and NEL assertions passed. The new test had treated LF as part of a line even though
  `apps/mobile/src/native/codeBlockMarkdown.ts` at `262794c8b540` splits the document on LF first.
  Two older fold fixtures omitted the separate body position introduced at `1b9ebab2b3`, implicitly
  equating it with the opening tag. `8d6007b8f4` asserts both line and document behavior and checks
  both positions independently from the input. It also tests the same nested card through the feed
  plan and the document renderer.
- At `8d6007b8f4` the three affected classes ran 22 tests with only the new nested offset assertion
  failing. The feed plan placed the card at 84, exactly the source prefix length. The document reported
  11. `442f7dff41` uses the body start for each recursion in `markdown/RichMarkdownBlocks.kt:113` and
  keeps the tag position on the fold itself.

## Focused verification

Observed on `442f7dff41` with the command below. Gradle reported `BUILD SUCCESSFUL in 2m 6s`,
4 tasks executed and 24 up to date. Both the app compilation and the focused test task executed.
The XML reports under `app/build/test-results/testPreviewDebugUnitTest` totaled 150 tests across
24 classes with zero failures, errors or skips. This includes the 7 host interaction and 6 card
surface Robolectric tests, contract fixtures and vectors, scanner bounds, all 15 shared fence cases,
the nested offset regression, inline math settings and nine-locale completeness.

From `apps/mobile-android`, using PowerShell and the checked-in wrapper:

```powershell
$classes = @(
    'genui.*', 'livehtml.LiveVisualBlocksTest', 'markdown.FenceOpenerVectorsTest',
    'markdown.MarkdownLinearScannersTest', 'markdown.MarkdownRecursionFreeScannersTest',
    'markdown.RichFeedFenceClosureTest', 'markdown.RichMarkdownGenUiBudgetRobolectricTest',
    'markdown.InlineMathSettingTest', 'code.CodeBlockMarkdownTest', 'A12LocalizationCompletenessTest',
    'markdown.MarkdownDetailsAndTemplateTest', 'markdown.RichMarkdownBlocksTest',
    'markdown.InlineMathTest', 'markdown.RichMarkdownParityRobolectricTest'
)
$filters = foreach ($class in $classes) { '--tests'; "si.goat.mobile.features.richcontent.$class" }
.\gradlew.bat --no-daemon '-Pandroid.builder.sdkDownload=false' '-Porg.gradle.java.installations.auto-download=false' `
    --max-workers=4 --console=plain '-Pkotlin.compiler.execution.strategy=in-process' `
    :app:compilePreviewDebugKotlin :app:testPreviewDebugUnitTest @filters
```

## Integration and screen checks for A06

At `442f7dff41`, the published API is unchanged. Call `budgetedGenUiFenceOffsets(markdown, streaming)`
once per full message. Pass each original source offset, its membership as `budgetedGenUi`, the parsed
`closed` flag and message streaming state to `RichFeedFence` (`markdown/RichFenceBlock.kt:131`).
Use the named `RichContentScope` callbacks for allowed actions. Keep proposal prefills separate from sends.

For later screen QA, open a populated test thread in Light and Dark. Check both fence aliases, the
loading label, a disabled streaming preview, activation at closure, dismiss and restore, disabled
unavailable intents and invalid final code fallback. Put the ninth card after a fold and check that it
stays code. Toggle math on the same inline expression in a heading, paragraph, list, quote and table.
Check Korean and the default locale at phone width.

NOT RUN: full gate, emulator, contact sheets or screen evidence. B1 is a branch handoff only.
