# Android Beta .25, lane A4: terminals of several computers, live view input, artifacts

Branch `goat2_android_b25_a4_terminal_liveview_artifacts`, based on a609bec603.

## What changed

| Item | Result |
|---|---|
| D4-NEW-05 | Every computer keeps its own `t1`. Output, input, resize and close reach only the computer they belong to |
| #7062 | A new terminal subscription sends `after`, so the host continues where the output on the phone ends |
| D4-NEW-17 | A swipe in `less`, `vim` or `tmux` scrolls the program, with arrow keys or the mouse wheel as the program asked |
| D4-NEW-18 | A tap finds a link that wraps over several rows, and a link a program attached to its text (OSC 8) |
| A-23 | A tapped pull request or issue opens in the app when a project has its repository, else in the browser |
| D4-NEW-22 | Terminal copy comes from resources in nine languages |
| BT-07 | Enter, Backspace, Tab, Escape and the arrows reach the page or desktop, from a key row and from the keyboard |
| BT-08 | New tab, and a form to open the first page of a thread without tabs |
| RP-02 | Save as artifact on visuals, and text editing that never overwrites a newer version unseen |
| BT-14 | A program can copy text (OSC 52, at most 100 KiB). Reading and emptying the clipboard stay refused |
| BT-16 | A Mermaid artifact shows its diagram. The Source toggle shows its text |
| AS-07 | A code block starts wrapped when Settings > Appearance > Word break is on |

## Decisions

- **Terminal identity.** `TerminalKey` is the computer that runs the shell plus the terminal id. The brief named three parts, with the relayed
  computer separate from the connection. The connection is kept outside the key, in `TerminalSubscriptionRoutes`, because the same
  terminal can move between a relay and a direct connection and must keep its output.
- **Relayed frames.** A host names only the subscription in a frame, so the subscription id decides which computer a relayed `t1` is on.
  A frame that could belong to two computers is dropped. A request with a bare id that two computers use is refused.
- **Hidden links.** When the text on screen does not show the attached address, the app shows the address before opening it.
- **Editing.** The draft keeps the version it began from, also when a live update moves the viewer to a newer one. On a conflict the person sees
  the newer text and chooses. A changed draft is kept while the app runs, also when another screen replaces the viewer.
- **Owner phones.** The host allows `artifact_create` and `artifact_promote` for an owner's phone (`phone_policy.rs`). The Kotlin adapter now
  agrees. `goat2-client-core` (`domains/artifacts/wire.rs`) still marks both as not allowed and is outside this lane.
- **Base64.** The OSC 52 decoder is written out, because `java.util.Base64` is missing before Android 8 and the app supports Android 7.

## For the integration

- `a4-rp02-fence-hook.patch` (sent with the report) adds Save as artifact to charts and live visuals in replies. It edits
  `RichFenceBlock.kt`, which lane A2 owns, and brings its own test. Until it is applied, only `html.render` cards have the action.
- `goat_terminal_jni.cpp` has two new functions, `nativeModes` and `nativeTapTarget`. `libgoatterminal.so` is built from it with the app, so
  the integration needs the NDK build for all four ABIs.

## Tests that changed

- `Beta17TerminalWorktreeCwdTest` reconnected a bare `t1` while two computers had one. It now expects a refusal, then names the computer.
- `Beta20IssuesPrsWorktreesQueueGitTest` and `WaveArchAndroidMig1118Test` followed the moved strings and the owner phone rule.
- `ArtifactsModelTest` expects the diagram viewer for Mermaid.
- `Wave11FParity4N5209RemoteTest` allows key names in `RemoteBrowserKey.kt`, which are protocol values.

## Checks

Run on a83ed5f08a, on Linux.

- `:app:testPreviewDebugUnitTest`, the full suite: 4,028 unit tests (13 skipped) and 658 Compose tests (1 skipped), 0 failures.
- `:goat-terminal-core:testDebugUnitTest` with Java 21: 52 tests, 0 failures. Four classes run on Android SDK 36, which needs Java 21.
- `scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on every line. `scripts/check-discipline.ts`: 0 findings.
- **Tests that fail without the change.** The new tests cannot compile against a609bec603, so the behaviours were switched off in the
  finished code, several per run: terminal addresses, subscription ids, the resume position, link routes, wrapped lines, attached links,
  swipes, OSC 52, localized messages, key release, `openNewTab`, the first page form, `expectedVersion`, kept drafts, Save as artifact,
  repeated saves, Mermaid, owner phones, Word break. The tests for them failed.
- `goat_terminal_jni.cpp` passes a syntax check with `-Wall -Wextra -Werror`. The four packaged `libghostty-vt.so` export every function
  it calls. A test build for the JVM found wrapped and attached links in the x86_64 library.
- Independent review, two rounds (`anthropic/claude-opus-5-6`, high). Round 1 on b7ced4bde5 failed: an unsaved edit was lost when another
  screen opened. Round 2 on a83ed5f08a passed.

NOT RUN: the NDK build of `libgoatterminal.so`. This machine has no NDK.
NOT RUN: an emulator, a phone or a real host. Three of the new screens were drawn headless, so the pull request still needs its screenshots.
NOT RUN: a native speaker's reading of the translations.

## Left for later (P3)

- A draft whose artifact is deleted while its screen is closed stays in memory, but nothing in the list leads to it.
- After a temporary refusal, an artifact with an unsaved draft shows only the copy page until the person discards the text.
- A save whose screen closes before the answer shows the text as unsaved on the next visit. Saving again finds the same text and ends.
- Two terminals with the same number, one reconnecting while the other opens: a frame that arrives before both ids are known can go to the
  wrong one, and later frames with that id follow it. The two moments are very short.
- Drafts do not survive the end of the app process.
- Repeating Save as artifact can still write a second copy when the lookup of the first one fails too. A request id through `core/media` and
  `core/rpc` would close that.
