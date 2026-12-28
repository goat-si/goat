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

## Wave 2 (2026-12-29)

Base `f572b34b52`, which has the first wave (#7712). Branch `fix/mobile-crash-sweep-wave2-android`. The list of paths came from the lane brief. Each one
was read again on the base before it was changed. Scope: `apps/mobile-android/` and this entry.

### Fixed

| Crash | Fix | Test (in `app/src/test/java/si/goat/mobile/crash/`) |
|---|---|---|
| Any copy button or selection with a text over the binder limit, or a clipboard service that refuses | `GuardedClipboard.kt` holds the only `setPrimaryClip` of the app. Copy buttons and selections take at most 256 KB as Android sends it, whole files and text fields what Android takes. The person reads "Could not copy text." when it fails. A code block wrote its code twice, and now once | `LargeCopyEverywhereTest`, `CrashGuardsTest` |
| Clearing a copied handoff value after 60 seconds | The clear is guarded, and the timer's scope has an exception handler | `LargeCopyEverywhereTest` |
| A live visual or a Mermaid diagram that loses the shared WebView renderer | The page leaves the screen and is destroyed inside `onRenderProcessGone`, as in `MediaBitmapDecoding.kt`. After the last retry no page is mounted | `WebPageRendererLossTest` |
| Focus asked for a field that is not on screen (11 places) | `requestFocusSafely` and `requestFocusWhenShown` in `FocusRequests.kt` | `CrashGuardsTest` (the helpers) |
| Two list entries with one key: bot tabs, folders, branches, board outcomes, pull request activity, workflow runs and deployments, issues, diff files, memory, connectors, review comments, web login alerts, guide excerpts | Entries are made unique where they are read. Bot tabs, guide excerpts and memory hits all stay and get a key of their own | `RepeatedListEntriesTest`, `CrashGuardsTest` |
| A voice pill while the activity closes, a microphone thread that fails, a lifecycle observer added off the main thread, an unreadable page request, a socket that is already gone | Guarded where nobody else catches it. The recording keeps what was heard | `AndroidRefusesTest` (not the socket) |
| A keystore that refuses a write | `SecureSecretStore` answers false. Reads still throw, see below | `AndroidRefusesTest` |
| The language service, the list of notifications, the photo picker, an image of another app or a share from another app that answers with an exception | Guarded, with the system language, an empty list or a message instead | `AndroidRefusesTest` (not the picker) |
| Terminal cursor counts, thread id lengths, comment ranges, hunk headers, diagram sizes and saved folders out of range | Checked before they are used | `NumbersOutOfRangeTest` |
| Out of memory with a full screen Mermaid diagram or a bot photo | The diagram is drawn at half and at a quarter of the size, and its PNG is made off the main thread. A photo is read up to its limit | `CrashGuardsTest` (the diagram) |

Observed: 39 of the 49 tests ran on the sources of the base and failed there. Three came from the review and fail without their fix: a long Cut in a
field and in the composer of a bot, and an extra of an unknown class. The other 7 test the new helpers. An independent review in two rounds found
these three as P1 and nothing higher.

### Decisions

- **Reads of the secret store keep throwing.** `hostStorage` tells "cannot be read" from "nothing saved" by the exception. With null instead, the phone
  would make a new key over the one it has and lose its computers. For the same reason a store that does not open is never deleted. The callers that
  had no guard (push keys, host sealing, voice keys) got one. A host whose sealing record cannot be read counts as one that offered sealing.
- **The artifact and file screens of the first wave keep their own limit.** They offer up to 400,000 characters, which 256 KB would refuse.
- **Text fields have no 256 KB limit.** Compose deletes what it cuts whether or not the copy worked, so a smaller limit would lose text that fits today.
- **A computer stays in the list while its push keys cannot be removed.** Its alerts would still open with them. The person can remove it again.
- **A Google data ruling that cannot be read blocks.** It must not look like the missing ruling of an older computer.
- **A dialog needs its own guard.** Compose sets `LocalClipboardManager` again in each window, so `GoatSelectionContainer` replaces `SelectionContainer`.
- **Four listed places were already safe.** `LocaleList.get(0)` answers null for an empty list, and `SettingsAccountRecoveryCards.kt` (twice),
  `CloudAgentsScreen.kt` and `CloudStartScreen.kt` use a default then. Five other files passed the null on and now use `Configuration.firstLocale`.

### Next pull request: Compose, Navigation and JNA (A-P0-5)

Not part of this change. The base has `composeBom` 2024.12.01 (Compose 1.7.6), `navigationCompose` 2.8.5 and `jna` 5.17.0. Before the update:

- Compose 1.8 adds `LocalClipboard`, and its selections and fields copy through that. `BoundedClipboard` must then wrap both, or large selections end the
  app again. `LargeCopyEverywhereTest.theSelectedWordsOfAMessage` shows it.
- `BotImagePaste.kt` and `MessageSelection.kt` replace `LocalClipboardManager` and depend on how 1.7 pastes and selects.
- `PagesOnScreen` (first wave) depends on the way pages are kept during a back swipe. Run `BackGestureWhilePageOpensTest`.
- The JNA library must stay aligned to 16 KB pages, and the Rust client must load on a phone. No JVM test covers that.

### Open

- P2: a very large text in a field of a dialog or sheet still copies through Android's own clipboard.
- P2: `McpAppWebViewHost.kt` destroys a page without a renderer when Compose releases it, and not in the callback. Found in review, not changed.
- P2: "Copied" still shows on a message or a code block of a message when Android refuses a copy that is not too long. `onCopy` gives no result back.
- P2: a live visual that lost its renderer four times does not come back for new content of the same card. It did not before either.
- P3: the push keys of a computer that removed this phone stay when the store refuses, until the person removes the computer too.
- P3: a sign-in that cannot be saved says "Could not access saved computers."
- P3: a recording that ends early keeps its sound, and the screen does not say that it ended.
- The focus, photo picker, web login alert and socket changes have no test that fails on the base.

NOT RUN: emulator or phone. The shared `goat-dev` emulator was out of bounds for this lane. A real loss of the renderer, a real keystore failure and
memory pressure were simulated in Robolectric only.
