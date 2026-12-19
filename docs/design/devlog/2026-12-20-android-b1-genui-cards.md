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
