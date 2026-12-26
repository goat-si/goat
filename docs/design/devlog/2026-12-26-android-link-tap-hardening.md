# Android: links with an icon, and links that leave the app

## Goal
A message with a GitHub link, a file chip or a thread chip always draws on Android. A tap opens it, a long press selects it, and a
link that cannot open says so. Asked for together with the iOS crash on a tap on a GitHub link.

## Baseline & Audit Evidence
Baseline `33c5219cd400f4cd2278e080ebacff3fceaabffd` (`goat2`), Compose Foundation 1.7.6, 2026-12-26. Paths are below
`apps/mobile-android/app/src/main/java/si/goat/mobile/features/`.

- Observed: a paragraph, list item, title or table cell that starts with a source control link, a file chip or a thread chip throws
  `IllegalStateException: PlaceholderSpan is not laid out yet` while it is measured, in a thread reply and in a bot reply. Nobody has
  to tap. Two such links without a space between them do the same.
- Read in code: `richcontent/markdown/RichMarkdownText.kt:210` appended `text.subSequence(0, 0)` before a link at the start. Compose
  keeps the annotation of the icon that starts there on the empty piece, so the paragraph gets a second placeholder of no width.
- Observed: the message that ended the iOS app (`• 주소: <GitHub link>`) has words before the link and does not crash here.
- Observed: `voice/VoiceInputControls.kt:211` started the system settings unguarded. `settings/notifications/SettingsNotificationsPlatform.kt:25`
  caught a missing page but not a `SecurityException`.
- Observed: `prs/detail/PullRequestOverviewTab.kt:331` and `prs/list/PullRequestListChrome.kt:183` opened any scheme, `goat2://pair`
  included. Read in code: `prs/thread/ThreadPullRequestsSheet.kt:324`, `git/GitOverviewScreen.kt:328`,
  `git/GitActionProgressOverlay.kt:132`, `threads/launched/JobSheet.kt:138` and `settings/machines/cloudagents/CloudAgentsScreen.kt:250`
  did not check the address either.
- Observed: a web link that no app takes did nothing and said nothing in a thread.
- Read in code: `issues/IssuesScreens.kt:485`, `threads/detail/ThreadHumanHandoffCard.kt:172`, `usage/UsageScreen.kt:119`,
  `prs/activity/PullRequestActivitySharedUi.kt:228` and `richcontent/livehtml/LiveVisualWebViewSurface.kt:292` caught a failure and
  said nothing. The first one had no pairing check either.
- Read in code, no change needed: the other callers of `startActivity` and `openUri` catch what the system throws.

## Decisions
- Empty pieces are never appended (`withClickableLinks`, `MarkdownTableLineBreaks`), and a link without words makes no link.
- `RichContentWebLinks.mayLeave` is the one rule for addresses an agent or a forge wrote: http or https, and none that Android hands
  back to pairing. Pull request text can also open `mailto:`.
- A link that does not open shows "Could not open the link."
- An address goes to the system with its scheme in small letters. Android compares schemes letter for letter, so `Https://` finds no app.

## Proof
- `LinkTapHardeningTest`: 14 of its first 18 tests failed on the baseline sources. All 19 pass with the fix. They use real touches in
  a thread and in Bot Chat.
- Full `:app:testPreviewDebugUnitTest` with JDK 17 on `c97965fb42`, the fix merged with `goat2` `a037d004f5`: 5992 tests, 0 failures,
  30 skipped. The four native ratchets pass.
- Android 15 emulator, a throwaway screen with a paragraph, a list, a table header and a cell that start with a GitHub link: the app
  with the baseline `RichMarkdownText.kt` ended with `PlaceholderSpan is not laid out yet`, the fixed one drew all of them.
- Independent review of `666d754b36`: no P0, P1 or P2, seven P3. The silent openers, the issue page, the scheme and the tests were
  changed after it.

## Open
- Second review, of `1ae38c2f09`: no P0, P1 or P2, two P3 left open. Notes, terminal, Git overview, inbox and live visual links still
  pass `Https://` on as written, and the wiring of the screens changed last has no test of its own.
- The table guard is a precaution: no input was found that crashes through `MarkdownTableLineBreaks` itself.
- NOT RUN: a tap and a long press on the emulator, whose control was paused. The touch tests cover both under Robolectric.
- NOT RUN: the packaged app with the Rust library and a paired computer.
- Photo and file pickers that start without a guard are not links and were left as they are.
