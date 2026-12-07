# Playbook: Electron & Embedded WebView Apps

Use this playbook for Chromium/Electron desktop shells (Slack, Discord, VS Code, Notion, Linear, Teams) and native apps embedding WebView content. Never use `screen.app()` for ordinary browser web pages — use `screen.tab()` / `screen.openTab({ url })` instead.

## 1. Deep WebArea trees
- Electron windows expose a large embedded document subtree (`AXWebArea` on macOS, `Document`/`WebArea` on Windows UIA and Linux AT-SPI).
- Avoid unfiltered full-tree dumps on first read: start with `await app.observe({ depth: 3 })` or `await app.observe({ interactiveOnly: true })`, or search directly with `await app.observe({ query: { role, name, text, id } })`.

## 2. Click-focus & 0-char readback
- Many contenteditable composers and custom inputs in Electron report an empty `value` (`""`, 0-char readback) or ignore background `setValue`.
- Standard pattern when `setValue` returns `not_editable`, `control_unsupported`, or `suspected_noop`:
  1. Click the input control directly (`await app.click(target)` or `{ id }`) to focus the webview editor.
  2. Select existing content if replacing (`cmd+a` on macOS, `ctrl+a` on Windows/Linux).
  3. Insert text with `await app.type(text)` (without embedded `\n` unless submit is intended).
  4. **Readback Honesty**: `verdict: "unverifiable"` is never confirmation that text landed. Call `await app.observe({ query: ... })` or `await app.screenshot()` to verify the text actually rendered in the field before pressing Enter or claiming success.

## 3. Tier 2 adaptation & covered paint-freeze
- **Covered background paint-freeze**: covered or background Chromium/Electron windows (or windows on another macOS Space / minimized on Windows/Linux) can update their title/URL while their embedded webview (`AXWebArea` on macOS) freezes painting until brought to front or uncovered. Call `await app.bringToFront()` (or ask the user to uncover the window), re-observe or screenshot, and release afterward with `await app.endForeground()`. Do **not** repeat error-free actions just because a deferred refresh notice hasn't painted yet — bring the window forward and inspect first.
- On Tier 2 refusals (`driver_refused`, `not_editable`, `window_not_key`, `input_busy`, `control_unsupported`), treat `RefusedResult` as pass-through: follow `res.nextStep` / `res.nextCall`, re-observe to pick the inner editable node, use click-then-type, or call `await app.bringToFront()` -> act -> `await app.endForeground()` (ONLY `app.press()` accepts `delivery_mode: "foreground"`, never with `send: true`; `click`/`type`/`setValue`/`drag`/`menu` reject it unsent).
- For IDEs like VS Code, prefer workspace/file/shell tools over GUI automation whenever possible.
