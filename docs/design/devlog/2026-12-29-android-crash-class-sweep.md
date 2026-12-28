# Android crash class sweep

Base `5fdcd83582`. Scope: `apps/mobile-android/`. The sweep looked for crashes in the composer, scrolling, Hangul composition, lazy lists,
saved state, coroutines, native callbacks, services and notifications. No P0 was confirmed. Four P1 crash classes were confirmed with tests
that failed before the fix.

Paths below are under `apps/mobile-android/app/src/main/java/si/goat/mobile/`.

## Fixed

| Crash | Cause | Fix | Test |
|---|---|---|---|
| `IllegalArgumentException: Key 1 was used multiple times` on a back swipe while a page is still opening | `navigation/GoatNavigationHost.kt` and `features/adaptive/AdaptiveSplitHost.kt` composed the page below under the finger while the push animation still had it | `PagesOnScreen` records what the animation has composed. The page below is added only when it is not there | `BackGestureWhilePageOpensTest` (phone and split) |
| `IllegalArgumentException: Key ... was already used` in the Branch picker | The host pages by offset over a list sorted by the newest commit (`crates/goat2-host-mesh/src/vcs_refs.rs`), so a commit between two pages repeats a branch | `NewTaskDraftController` drops repeated branches when it adds a page | `NewTaskBranchSearchTest` |
| `TransactionTooLargeException` after leaving the app with a long note open | The saved state held the note twice after a save, at two bytes a character. 253 KB of text measured 1,012,176 bytes, and the one-way call has about 512 KB | `NoteEditorSavedStateSaver` deflates texts from 8,000 characters on | `NoteSavedStateSizeTest` |
| `TransactionTooLargeException` on copying about 1 MB, by a button or by a selection | `ArtifactEditor`, `ArtifactsBrowser` and `FileSourceView` copied unguarded. The size check for a file counted characters, but Android sends UTF-8 | `GuardedClipboard` shows "Could not copy text." and goes on. A file is also measured in UTF-8 bytes | `CopyTooLargeForClipboardTest` |

The Android limits were read from the framework classes for Android 14, 15 and 16: `TextUtils.writeToParcel` writes UTF-8,
`IActivityClientController.activityStopped` is one way, and `PendingTransactionActions.StopInfo` rethrows for target SDK 24 and later.

## Checked without a finding

- Typing, Hangul composition, drags, tool calls, an emptied feed and a replaced draft in random order on the thread screen: 24 runs of 90
  steps, kept as `Beta29ScrollComposerStabilityTest.typingScrollingAndNewRowsInAnyOrderDoNotEndTheApp`.
- A message that gets shorter, empties or loses its row while a finger selects its words: `SelectedMessageChangesTest`.
- Lazy list keys, focus requests, other saved state, coroutine scopes, services and notifications: read in the source only.

## Left as P2

- Other copy buttons (thread message, tool output, terminal, diff hunk) are unguarded. They need about 1 MB in one item.
- Cut in the artifact editor removes the text even when it was too large for the clipboard. The person reads that it was not copied.
- When a push animation ends during a back swipe, the page below is missing for one frame (found in review, by reading).
- The split layout may compose a Settings page twice when `openSettings` moves it out from above a sheet that is still animating (found in
  review, by reading, not reproduced).
- `features/prs/activity/PullRequestGuideStopScreen.kt` could repeat a key, but the live client returns no guide.

## Follow-up: a finished back swipe resets the page below

Not a crash and not new: a test on the base code reproduced it. A page that is shown under the finger loses its `rememberSaveable` values when
the swipe finishes, because `GoatNavigationHost` then composes it in another place. The back button keeps them. Scroll positions and unsaved
text such as `NoteScreen`'s editor state are kept that way. `AdaptiveSplitHost` has the same structure. A fix would keep each page in one
`movableContentOf`.

NOT RUN: emulator or phone, Samsung keyboard and Gboard. The shared `goat-dev` emulator was in use by another lane.
