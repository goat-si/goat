# Android PR markdown fences (N19-410, N19-411)

## Baseline and decision

On `goat2_native_android_stage_13` at `c2a7bce15f31d1d13083cea62d2a7b60bff8bb53`,
`apps/mobile-android/app/src/main/java/si/goat/mobile/features/pullrequests/activity/PullRequestActivitySharedUi.kt:287-315`
toggled code on backtick prefixes alone. In the same feature,
`detail/PullRequestMarkdownLogic.kt:139-157,222-228` trimmed indentation and checked
only three markers. A short closer could expose literal markdown and hide a later task.

The two block parsers now use one PR-local scanner. It follows
`apps/mobile/src/native/codeBlockMarkdown.ts:49-54` and
`apps/mobile/src/features/threads/liveVisualBlocks.ts:158-169` at `262794c8b540`.
The first info token supplies the language. Original offsets preserve code whitespace,
internal CRLFs and task positions. Paragraph and table boundaries use the same opener rule.

## Verification on this change

- Compiled the two pure parsers and their tests with the cached Kotlin JVM compiler.
  Ran `org.junit.runner.JUnitCore` for `PullRequestMarkdownFenceTest` and
  `PullRequestMarkdownLogicTest`. With baseline comment logic extracted from Compose
  and exposed for testing, 7 of 10 failed. With this change all 10 passed.
- Checked `startsFence` and `fencedCodeAt` against the `opens` field of every vector
  in `packages/goat2-client/src/shared/fenceOpenerVectors.json` at `262794c8b540`.
  All 15 matched.
- From `apps/mobile-android`, `./gradlew --offline --no-daemon --max-workers=2 -Pandroid.builder.sdkDownload=false :app:compilePreviewDebugKotlin`
  stopped at configuration. AGP 8.9.1 was unavailable offline. Only SDK 35 was installed
  for a project targeting 36.
- NOT RUN: full Gradle suite and device QA, reserved for integration. In PR Discussion
  and Description, verify a four-tilde fence keeps a three-tilde line and an example
  task literal. Check that a longer closer restores prose and the next real task toggles
  without changing the example.
