# 2026-12-10 Mobile GOAT Bot: sent text stays in the box

Report: "모바일 회귀생김 봇 채팅 전송후 전송은 되었는데 입력창에 남는문제" (the bot chat sends the
message, but its text stays in the input box). Base `origin/goat2` d8db35474e7.

## Root causes

1. **Stale same-text revision captured the clear (JS, iOS and Android).** The composer stamps
   every controlled payload with a native revision and the native editors reject one older than
   their own (`GoatComposerEditorView.swift` `setControlledDocumentJson`,
   `GoatComposerEditorView.kt` `setControlledDocumentJson`). `resolveComposerControlledEventCount`
   matches the rendered value against the native event history so a lagging render stays behind.
   When the last keystrokes and Send reach React in one batch (the app busy, e.g. a reply
   streaming), the history still holds an older empty-box entry: the mount state, the state
   assumed after the previous Send, or the Korean keyboard's delete event before `네`. The
   parent's `""` matched it, the clear went out with the older revision, and native dropped it.
   This predates #4904 (the ref version matched the same snapshots); #4904 did not change it.
2. **iOS dropped a controlled value during an IME composition.** `applyControlledDocument`
   returned whenever `markedTextRange != nil`, before comparing text, so Send while a Japanese,
   Chinese or predictive composition was open left the text in `UITextView`. Android already
   resets on a changed value (#4584).
3. **The bot pane had no way to say a value was its own.** `GoatBotComposerPane.send()` cleared
   `text` and attachments correctly, but the editor could not tell the clear from a lagging render.

## Fix

- `ComposerEditorProps.replaceRevision`: the owner bumps it when it replaces the text itself. The
  editor records the value rendered with a new revision; while `value` equals it, the payload is
  stamped at the latest native revision. Other renders keep the lag protection unchanged. The
  replacement is one-shot: the next accepted native event or a render showing other text ends it,
  so a later stale render of the same text cannot erase newer keystrokes (Terra review round 1 P1).
- `GoatBotComposerPane` bumps it on send, answer, drafted request, owner reset and the settings
  sheet's prompt change; `GoatBotComposer` forwards it and drops its emitted-text cache on a
  revision change.
- iOS: a different value during a composition unmarks the text, then rebuilds; same-text redraws
  still wait. `textViewDidChange` ignores callbacks raised while applying a controlled value.

## Proof (RED on base, GREEN on the fix)

- `apps/mobile/src/native/GoatComposerEditor.ios.test.tsx`: first keystroke + Send in one batch,
  Korean `ㄴ` → delete → `네` + Send, second message typed and sent in one batch. Base left
  `k`, `네`, `ok` in native.
- `apps/mobile/src/native/composerEditorRevision.test.ts`: replaced value resolves to the latest
  revision (base returned 0).
- `apps/mobile/modules/goat-composer-editor/tests/ios/main.swift`: controlled clear during a
  composition (base left `送信し`); same-text chip redraw still defers.
- `apps/mobile/src/features/goat-bot/GoatBotScreen.composer.test.tsx`: each Send hands the editor
  a new replace revision (base passed none).

Review: Codex gpt-6.1-terra xhigh round 1 REQUEST_CHANGES (one P1, fixed above).

NOT RUN: iOS Simulator / device run of the bot chat; Android emulator run (the Android editor
needed no native change; its JS wrapper shares the revision fix).

## Follow-up: the clear still lost on a real iPhone (base f75b908dc5f)

Report: an iPhone screenshot after #5021. Korean text sent, the message showed `Read`, the Send
button was grey (React's text was empty), and the native box still held the sent words with the
caret after them.

### Root cause

#5021 kept `replaceRevision` in JS. The payload still went out stamped with the latest revision JS
had acknowledged, and both native editors reject a payload older than their own event counter
(`GoatComposerEditorView.swift` and `GoatComposerEditorView.kt` `setControlledDocumentJson`). Any
native event raised while the Send render crossed the bridge (a caret move, a Korean keyboard
callback) put native one revision ahead, so it dropped `value: ""`. When that event then reached
JS it also ended the one-shot replacement, so nothing ever re-sent the clear.

### Fix

- The controlled payload carries `replaceRevision` (0 when the owner never replaces). Native applies
  a payload whose revision differs from the last one it applied unconditionally, skipping the
  revision and echo guards, and records it.
- Every native edit event reports the replacement it had applied. JS drops an event that reports
  an older replacement than the one it rendered (`acknowledgeComposerNativeEvent`), so a pre-clear
  event can neither bring the sent text back nor end the replacement. Builds that omit the field
  are accepted as before.
- iOS: a replacement tells the keyboard the document changed (`inputDelegate` will/did change),
  unmarks any composition, empties `text` for a clear, then rebuilds (restoring typing
  attributes). Android: a replacement restarts the input connection even without composing spans.
- Composers that never pass `replaceRevision` (ThreadComposer) send 0 throughout and keep the old
  behavior.

### Proof (RED on f75b908dc5f, GREEN on the fix)

- `apps/mobile/modules/goat-composer-editor/tests/ios/main.swift`: a clear stamped behind an
  unrendered caret event (base left `됐다 너한태 내가 뭘바라겠냐`), a clear behind a composing syllable,
  a later stale render of the sent text, and events after the clear reporting the revision.
- `apps/mobile/src/native/GoatComposerEditor.ios.test.tsx`: the device sequence through the JS
  wrapper with a fake native that follows the Swift rules (base left the sent text in native).
- `apps/mobile/src/native/composerEditorRevision.test.ts`: pre-replacement events are dropped.
- `ComposerImeTest.kt`: `shouldApplyControlledDocument` lets a replacement through a lagging stamp.

### Review

Codex gpt-6.1-terra xhigh round 1: REQUEST_CHANGES, one P1. A keystroke typed after JS committed Send
but before the clear reached native was dropped in JS (old revision) and then wiped by the forced
clear. Fixed: with a replacement JS sends `replaceBase`, the text it last saw; native keeps what
was appended after it, applies it after the replaced value, puts the caret at the end and reports it
as a new event (iOS `typingAfter`, Android `typingAfterReplaceBase`). A box that no longer starts
with the base is not an append, so the clear wins. Proof: `main.swift` "Typing after Send kept over
the clear" and `GoatComposerEditor.ios.test.tsx` "keeps a word typed after Send", both RED before.

Round 2 (final): REQUEST_CHANGES, two P1s.

- Owner reset carried old typing (introduced by the round 1 fix): `useGoatBotDraftOwner` resets the box
  through the same replacement as Send, so a suffix typed for the old bot, task or destination would
  move into the new owner's draft. Fixed: `ComposerEditorProps.replaceKeepsTyping`; only Send and
  answer (`GoatBotComposerPane` `clearSent`) set it, and JS sends `replaceBase` only then. Proof:
  `GoatComposerEditor.ios.test.tsx` "hands the box to another owner without the old owner's unreported
  typing"; `GoatBotScreen.composer.test.tsx` checks Send marks it.
- Not fixed, recorded as a limit: a keystroke made after Send that changes the sent text instead of
  appending to it (an IME turning the last syllable 가 into 각 before the clear lands) is not an
  append, so the clear wins and it is lost with the sent text. Keeping it needs a native-side send
  boundary (native capturing its own text at the Send tap); left for a follow-up.

NOT RUN: Android Robolectric unit tests (no Gradle Android project in this worktree); device and
Simulator run of the bot chat.
