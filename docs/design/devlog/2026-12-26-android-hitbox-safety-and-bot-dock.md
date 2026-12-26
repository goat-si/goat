# Android hitbox safety, browser preview hide and bot dock height

## Goal
Android UX audit P0/P1 findings on `origin/goat2` (base `9ec4b97e2f`), branch `fix/android-hitboxes-pip-and-bot-dock`:
destructive taps ask first or can be undone, destructive buttons sit apart from their neighbours, the thread's browser
preview card never closes the real tab, and Bot Chat's docks can no longer squeeze the transcript to zero height.
Out of scope by brief (no edits): `ComposerAttachmentStrip.kt`, `ThreadDetailScreen.kt`, `ThreadComposerSection.kt`,
`GoatDockLayout.kt`, `ThreadFeedGestures.kt`, `MediaViewerComponents.kt`.

## Baseline & Audit Evidence (inferred from reading code at `9ec4b97e2f`)
- `liveview/overlay/Wave11FThreadSurfaces.kt:476`: the card's × called `source.client.closeTab` on the host with one tap.
- `threads/detail/ThreadQueueStrip.kt:298-303` and `ThreadMessageRows.kt:200`: Remove queued message ran on the first tap.
  The 36dp (queue) and 32dp (feed) buttons get a 48dp touch area, so with 4dp spacing the touch areas of Move/Edit and
  Remove overlapped.
- `threads/list/ThreadsComponents.kt:147-152` and `ThreadsRowMetaComponents.kt:343-348`: a full left swipe ran Stop on a
  running remote thread, or discarded an unsent draft, with no question.
- `media/studio/MediaMaskCanvasOverlay.kt:97,283-301`: Clear sat between Undo and Done, Clear could not be undone
  (`MediaMaskCanvasLogic.kt:94-95`), and × or Back closed without asking.
- `voice/GlobalVoiceInputControl.kt:333-370`: the dictation × (48dp touch, 30dp drawn) sat 4dp from the "Recording"
  collapse target. `voice/live/LiveVoiceCallHost.kt:382-398`: Mute and End call were flush (0dp).
- `bots/chat/GoatBotChatScreen.kt:430-485`: every dock between the transcript and the composer was unbounded, and
  `bots/work/BotChildApprovals.kt:182` (35% of the screen) plus `bots/work/BotRequestDock.kt:91` (45%) each kept a cap
  of their own, so together they could take the transcript's whole height.

## Decisions
- New `designsystem/components/GoatConfirmDialog.kt` for every confirmation; strings in `res/values*/strings_hitbox_safety.xml`
  (all nine locales).
- Browser card × hides the card for the app session (`BrowserFloatHiddenCards`, keyed by scoped thread and tab). The
  thread's browser chip still opens Live View. Live View's "Close tab" menu item now asks first and re-checks
  `canCloseTab` (live CONTROL access) when confirmed.
- Only a full swipe that stops a thread or discards a draft asks (`ThreadRowActionResolver.fullSwipeNeedsConfirmation`).
  Settle, Archive, Read and Wake stay one fling. Tapping the revealed swipe button is already a second step and is unchanged.
- Mask: Clear is pushed on a `clearedStrokes` stack that Undo pops after the strokes painted since; Clear moved below
  the picture with its name written out.
- Bot Chat: `bots/chat/GoatBotChatDocks.kt` measures all docks in one budget from `threadBarsMaxHeight` (the thread's
  `ThreadBarsColumn` rule); the two docks dropped their own caps.
- Bot Chat banners above the transcript (pool failover, briefing) share one scrolling block of at most 30% of the screen
  (`GoatBotChatTopBanners`), so the docks below, which measure what is left after them, still leave the transcript its
  room. Added after review round 1 (P2).

## Commits
- `f1c280fe1d` fix(android): confirm or undo destructive taps, hide the browser card locally, share the bot dock height
- `12e95dd285` fix(android): keep the bot chat banners above the transcript inside a bounded height

## Review
- Round 1, Codex `gpt-6.1-terra` (high), read-only on `9ec4b97e2f..f1c280fe1d`: P0/P1 none. One P2 (top banners outside
  the budget), fixed in `12e95dd285`.

## Verification (observed on a Linux lane machine, Android SDK in the lane scratch folder)
- `AndroidHitboxSafetyTest` (13 new tests) and `Beta26LiveViewTest` (21, incl. 2 new and 1 rewritten): 0 failures.
- Fail-first: with each guard reverted in place (queue, feed row, pending swipe, swipe policy, mask clear/discard,
  dictation gap, call pill gap, dock budget, Live View confirm), the same run had 11 failures; restored afterwards.
- Affected classes on `12e95dd285`: 30 shared-JVM classes through `:app:testPreviewDebugUnitTest --tests ...`, 430 tests,
  0 failures; 18 classes listed in `isolatedComposeRobolectricPatterns` (`app/build.gradle.kts:920`) through
  `:app:testPreviewDebugComposeUnitTest --tests ...` (one JVM per class), 0 failures (bot classes re-run after the P2 fix:
  158 tests). Running isolated classes in one shared JVM fails about 100 of their tests on any tree; only
  `Beta18DevicePreviewTest` (3) and `Beta17HtmlRenderLiveFlashTest` (1) also fail that way on the base.
- Headless Light/Dark renders of the queue strip, its confirmation, the dictation and call pills and the mask editor were
  looked at (lane scratch, not committed).
- `node scripts/check-native-mobile-ratchets.ts --android`: 3 of 3 PASS.
- NOT RUN: `scripts/pr-evidence-upload.sh` Light/Dark captures (no PR is opened by this lane; the PR author uploads them).
- NOT RUN: live check on the `goat-dev` emulator through Phone Use (no emulator on this machine).

