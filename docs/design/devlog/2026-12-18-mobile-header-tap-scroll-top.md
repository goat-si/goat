# Mobile: a tap near the thread header throws the chat to its oldest row (IMG_3454)

- **Base SHA (`origin/goat2`)**: `bc36b46b923`
- **Class**: C2 (mobile scroll behaviour, native feed + RN fallback lists)
- **Owner report**: on iOS, tapping near the transparent thread header (`< title  [... >_ folder branch]`) suddenly moves
  the chat up to its oldest row.

## Root cause (reproduced before the fix)

- `apps/mobile/modules/goat-thread-feed/ios/GoatThreadFeedView.swift` creates the feed's `FeedCollectionView` and never
  sets `scrollsToTop`, so UIKit's default status-bar scroll-to-top stays on. The native feed backs both the thread chat
  and the GOAT Bot chat (`GoatBotNativeFeed`).
- Release Hermes simulator build of the base (Dev variant, iPhone 17e, iOS 27.0), paired to a seeded scratch GOAT Dev
  host, `fix` thread lengthened to three pages and resting on its newest row:
  - a tap on the status bar (x=195, y=22) moved the vertical scroll indicator from 100% to 0% (oldest row on screen);
  - a tap on empty navigation-bar space below the status bar (x=110, y=70, between the back button and the action
    pill) moved it from 60% to 0%. On iOS 26+ a tap on the bar's empty area triggers the same scroll-to-top, which is
    why the jump follows taps "near the header".
- The RN fallback lists (`KeyboardAwareLegendList` in `ThreadFeed.tsx`, `LegendList` in `GoatBotScreen.tsx`) leave
  React Native's `scrollsToTop` default (on) as well.
- GOAT 1 (`916b5ccc1b2`) keeps the default on its chat list too; it turns it off only for `thread-work-log.tsx` and
  `PullRequestDescription.tsx`. Nothing to lift.

## Fix

- `GoatThreadFeedView.init`: `collectionView.scrollsToTop = false`.
- `scrollsToTop={false}` on the thread and GOAT Bot RN fallback lists (LegendList passes unknown props on to its scroll
  component; `ThreadFeedScrollView` and `NativeScrollView` spread props onto the scroll view).

## Verification

- Red first: `apps/mobile/modules/goat-thread-feed/tests/run-ios.sh` with the new
  `checkStatusBarTapKeepsReadingPosition` failed 307/308 on the base; Vitest
  `ThreadFeed.setup-handoff.test.tsx` + `GoatBotScreen.events.test.tsx` failed 2 of 23 with the source lines reverted.
- Green: Swift harness 308/308, `ios/Tests/run-interactions.sh` 57/57, the two Vitest files 23/23,
  `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings).
- Release Hermes simulator build of the fix on the same device and thread: both taps left the indicator at 100% with the
  first visible row unchanged.
- NOT RUN: GOAT Bot chat on the simulator (its seeded conversation fits on one screen; it shares the native view the
  Swift check covers); iOS 18-25 simulator; full `pnpm --filter @goat/mobile test`.
