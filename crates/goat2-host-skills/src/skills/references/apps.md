# Computer use guide and per-app runtime notes (ComputerUseGuide)

Runtime patterns and per-app notes for driving admitted desktop application windows through `goat_screen_run` (`screen.app()`, `screen.launch()`, `screen.discover()`, `screen.menuBarExtras()`).

## Native apps vs browser windows and dialogs

- Use `screen.app({ bundle_id, window_id })` for native desktop applications and for a browser's own native OS chrome or dialogs (such as macOS permission prompts, native save/print sheets, or profile pickers).
- Never bind a browser with `screen.app()` to load web pages, type into the address bar, enter Korean/CJK web text, or click page elements: background accessibility input can drop IME composition and the Return that loads an address, and GOAT refuses web content/address-bar targets with `browser_surface_required`. Use `screen.tab()` or `screen.openTab({ url })` for web pages in Safari, Google Chrome, Brave Browser, Microsoft Edge, Arc, Firefox, or Chromium.
- Bound app targets expose `app.note` when the host attaches a per-app runtime note. Always inspect `app.note` and `app.observe()` before acting.

## Per-app runtime notes

### KakaoTalk (`com.kakao.kakaotalkmac`)

- Open a chat by double-clicking its row in the chat list by number or handle: `await app.click(row, { count: 2 })`, then observe that the chat window opened (`windows.opened`, `otherWindows`, or `windowsOpened`) and bind it before continuing. Enter is refused here except as a requested send, and point clicks are refused, so neither opens a chat.
- Opening a chat marks its messages read for the sender. When only reading, inspect the chat list previews and do not open the chat.
- Inside a chat window, locate the composer with `await app.observe({ query: { role: "AXTextArea" } })` (labelled "Enter a message", "Enter public message", or a localized equivalent) and read its accessibility `id` to distinguish it from message bubbles.
- Type drafts with `await app.type(text, { id })` and read the draft back. Element numbers shift as messages arrive and the field's name changes as you type, so always address the composer by `{ id }`.
- Sending goes to other people: confirm both recipient and exact text with the person first, then use `await app.press("Enter", { id }, { send: true })` only when the person asked to send that message to that chat.
- After sending, observe the chat and confirm the field is empty and the newest bubble contains the exact text before claiming success. If unconfirmed, say so and never send again.

### Finder (`com.apple.finder`) and Go to Folder sheets

- Finder list rows whose only advertised action is `AXOpen` ignore a plain click; open them with `await app.click(n, { action: "open" })`. Use arrow keys to move selection after selecting one item.
- If opening a folder fails or returns an AX action error (such as `CannotComplete`), read the window title to check whether navigation already succeeded before retrying; never resend blindly.
- For Go to Folder sheets (`cmd+shift+g`) and file sheets, inspect the observation's `scope` (for example `sheet ... of window ...`), verify the typed path in the sheet field before confirming, and observe the resulting folder title afterward.

### Slack, Discord, Messages, and other chat apps

- Always find and address the message composer by its accessibility `{ id }` (not by transient element number or changing accessible name).
- Draft with `await app.type(text, { id })`, verify the target channel or DM recipient and exact draft text, and ask the person before sending.
- Pass `{ send: true }` only on the final send action (`await app.press("Enter", { id }, { send: true })` or clicking Send with `{ send: true }`), never on draft typing or search `Enter`.
- Observe after sending to confirm delivery; if `unverifiable`, observe first and never resend blindly.

### TextEdit (`com.apple.textedit`)

- A new document may save to iCloud as soon as it exists. Close a document you opened with `await app.press("cmd+w")`, click the save sheet Delete button (`{ id: "DontSaveButton" }`), and verify the folder state.

### Preview (`com.apple.preview`)

- Zoom shortcuts work in the background: `cmd+=`, `cmd+-`, and `await app.press("cmd+9")` to fit.
- PDF text is drawn rather than exposed in the accessibility tree; use `await app.screenshot()` to read it.

### System Settings (`com.apple.systempreferences`)

- Click a sidebar row to open its pane; `await app.press("cmd+[")` navigates back.
- Panes load lazily: wait for a control of the new pane (for example `await app.waitFor({ name: "Software Update" })`) before acting.
- Never change privacy, security, permission, or account switches unless the person explicitly asked for that exact change.

### Terminal and IDEs

- Prefer direct workspace and shell tools over GUI automation when available.
- When operating a terminal or IDE window via `screen.app()`, confirm the active tab, workspace, and focused editor/pane via `app.observe()` before sending shortcuts or text.
- Never paste from the person's system clipboard (`cmd+v`) unless the current cell copied that content itself.

## Platform runtime behavior

### macOS

- Accessibility and Screen Recording must be granted by the person at the Mac; if a `permission_denied` refusal shows one missing, name the missing permission and stop (AppleScript or shell commands are no substitute).
- Only the person can answer a macOS Automation prompt (`automation_not_allowed` or `automation_pending`); tell the person which app requested access, wait until they allow it, and observe before retrying.
- Minimized windows and windows on another Space may be unavailable or stale (Chromium windows on another Space show old trees and pixels until shown); call `screen.discover()` to check `window_id` and ask before moving windows.
- `cmd` / `command` is Command and `alt` / `option` is Option. Quit apps you launched normally via `app.menu(...)` or `cmd+q` before asking for help with an unresponsive app.

### Windows

- Computer use requires a signed-in interactive desktop session; Session 0 (over SSH or a service), elevated (Administrator) windows, UAC prompts, and the secure desktop are unavailable. Ask the person to handle them and never attempt to elevate.
- Background typing can ignore the caret or selection, so always observe the field's value after typing.
- `app.waitFor({ gone: true, ... })` always returns `incomplete_read` on Windows; inspect a fresh `app.observe()` instead.

### Linux

- X11 sessions work best; on Wayland the person may need to approve screen capture and input through the desktop portal.
- Without AT-SPI, the accessibility tree is unavailable and only screenshots, pointer, and keyboard actions can run. Report missing permissions or portal denials instead of trying to bypass them.

## Background delivery, strict input guards, and safety

- Keep background delivery by default: elements, keys, and point clicks all work in the background without stealing the person's cursor or focus.
- GOAT's own input guards (chat sends without `{ send: true }`, chat point clicks, paste, table name cells, off-window clicks, approved-app lists, pointer lock, and foreground ordering) refuse only when the person turns on strict input guards in Settings > Computer use; OS and driver refusals always come back.
- Use foreground (`app.bringToFront()` or `delivery_mode: "foreground"`, releasing with `app.endForeground()`) only when background input does not land; tell the person why focus may briefly move and return. With strict guards off, turns have foreground authority; with strict guards on, full-access turns have it and other turns request it via `computer_use.request` with `foreground: true` (without `apps`) and wait. Pause, Stop, and turn end revoke it; never restore focus manually.
- With strict guards on, the pointer may be locked; use element actions, keyboard input, or background clicks and report if the app ignores them.
- Before the first action in an app, state in one sentence which app you will use and why. Never read, capture, or type into password, one-time-code, payment, or passkey fields; hand those to the person and observe once they finish. A `stopped` or `stopped_by_person` refusal ends computer use for the turn: say so in one line and stop.
