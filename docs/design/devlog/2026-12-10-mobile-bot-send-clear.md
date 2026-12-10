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
