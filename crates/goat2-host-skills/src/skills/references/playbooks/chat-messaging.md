# Playbook: Chat & Messaging Apps

Use this playbook for native messaging apps (KakaoTalk, Slack, Discord, Messages, Teams) where accidental sends, read receipts, shifting element numbers, and CJK/IME composition require extra care.

## 1. Read-only vs opening a chat
- In apps like KakaoTalk, opening a conversation marks messages as read for the sender. If the task is read-only, inspect chat-list previews and do not open the chat unless asked.
- Verify the exact room, channel, or DM recipient title in `app.observe()` before drafting any text.

## 2. Stable composer focus & drafting
- Locate the message composer via `app.observe({ query: { ... } })` and address it by its accessibility `{ id }` (not transient element numbers, which shift as messages arrive, and not accessible name, which changes as you type).
- If `app.type(text, { id })` returns a Tier 2 refusal (`not_editable`, `window_not_key`, `driver_refused`) or fails to focus, click the composer first (`await app.click({ id })`), then type.
- **No-auto-send safety**:
  - NEVER embed `\n` in draft text (newlines can trigger Enter/send).
  - NEVER pass `{ send: true }` while typing a draft or pressing Enter in a search bar.
  - NEVER paste from the system clipboard (`cmd+v` / `ctrl+v`) unless this cell copied that content itself.

## 3. CJK / IME input & readback verification
- Background accessibility typing can drop or mis-order Korean/Japanese/Chinese IME composition.
- **KakaoTalk for Windows (`KakaoTalk.exe`, RichEdit `id=1006`)**: the composer stores `"메시지 입력"` inside the `RichEdit` buffer and keeps the Send (`전송`) button disabled during background `type()` / `setValue()` (even under an active `bringToFront()` lease, because plain background calls do not escalate without `background_unavailable`). Under `await app.bringToFront()`, wake the composer with `await app.press("a", undefined, { delivery_mode: "foreground" })` to clear `"메시지 입력"`, write the exact draft with `await app.setValue({ id: "1006" }, text)`, trigger KakaoTalk's edit-state update with foreground `End` -> `Space` -> `BackSpace` (`{ delivery_mode: "foreground" }`), release with `await app.endForeground()`, and verify the draft before sending with `await app.press("Enter", { id: "1006" }, { send: true })`.
- After typing a draft, **always verify the composed text** with `await app.observe({ query: { id } })` (or `await app.screenshot()` if the composer reports 0-char readback). Fix any garbled composition before asking to send.

## 4. Explicit confirmation & post-send honesty
- Sending goes to other people (Tier 1 confirmation): confirm both recipient and exact draft text with the person first unless they explicitly asked to send that exact message to that chat.
- Pass `{ send: true }` ONLY on the final send action (`await app.press("Enter", { id }, { send: true })` or clicking Send with `{ send: true }`).
- **Readback Honesty**: `verdict: "unverifiable"` is NEVER proof a message was sent. Observe the chat after sending and verify the composer cleared and the newest message bubble matches verbatim. If still unconfirmed, report uncertainty to the person and NEVER resend blindly (risk of duplicate send).
