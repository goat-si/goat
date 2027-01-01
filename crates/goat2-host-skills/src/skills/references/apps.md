# Computer use guide and per-app runtime notes (ComputerUseGuide)

Runtime patterns and per-app notes for driving admitted desktop application windows through `goat_screen_run` (`screen.app()`, `screen.launch()`, `screen.discover()`, and read-only macOS `screen.menuBarExtras()`).

## Native apps vs browser windows and dialogs

When `bringToFront()` returns `active_sheet`, read the sheet identity and the
requested window identity together. `acts_on_window_id` names the main window
that a utility-panel action may affect. It does not prove that the action
changed that window. Observe before acting again, especially after
`panel_key_not_bound` or `user_busy`.

- Use `screen.app({ bundleId, windowId })` or `screen.app({ name, windowId })` (snake_case `bundle_id` / `window_id` aliases are also accepted) for native desktop applications, installed web apps, and browser windows with their dialogs (such as permission prompts, native save/print sheets, or profile pickers).
- Always call `await app.observe()` before using numeric element indices in the same cell, and nest search filters inside `query` (`await app.observe({ query: { text } })` or `await app.observe({ query: { name } })` — never pass top-level `text` or `name` to `observe()`).
- Web pages: prefer `screen.tab()` or `screen.openTab({ url })`, which read the page itself and work through the browser extension when one is connected. Use `screen.app()` on the browser window (Chrome, Edge, Brave, Firefox, Chromium, Arc, Aside, Safari) when no tab can reach the page or the person wants that window used. It needs no extension and takes input in pages, address bars and installed web apps. Call `app.observe()` once first: until a read of a browser window succeeded, input and menus there are refused (`stale_reference`), because it may be a private window. Private windows stay refused. Background input can drop Korean/CJK composition and the Return that loads an address: read the field back with `app.observe()`, and check the page after Return before sending it again. GOAT cannot check addresses in a browser window, so never open a site there that the person blocked (`blocked_url`).
- Bound app targets expose `app.note` when the host attaches a per-app runtime note. Always inspect `app.note` and `app.observe()` before acting.
- `screen.launch()` and `screen.app()` take an app's `bundleId`, `name` or (macOS) `path`, never a document, script, shortcut or URL. Open a document from inside its app, for example with `await app.menu(["File", "Open"])`.
- Redacted text: element text and window titles show recognized secrets (private keys, access tokens, card numbers, labelled one-time codes) as `[REDACTED]` on every OS. The app itself still holds the real text, so never type `[REDACTED]` back or call a custom action by a name that contains it. Recognition goes by shape and label, so still avoid reading surfaces that hold secrets; enter agreed credentials with `app.fillSecret` / `app.fillLogin`.
- Note on screenshots: `screen.screenshot()` via `goat_call` returns an `imageRef`, while `goat_screen_run` (`tab.observe({ screenshot: true })` / `app.screenshot()`) returns visible image blocks directly in the tool result.

## Another machine's desktop (`screen.app({ host })`)

- `await screen.app({ host: "Mac B", bundleId, windowId })` binds an app on another trusted machine of the mesh over Pen 2; `host` is its name or device id, and `screen.app` runs its discovery (`list_apps`, `list_windows`) there too. Every later call on the bound app goes to that machine; pass `host` only to `screen.app`.
- That machine's person decides with Settings > `remoteLiveAccess.desktop`: `off` refuses every call (`live_access_off`), `view` serves reads (observe, screenshot, waitFor, bind) and refuses input (`live_access_view_only`), `control` serves both. `live_access_revoked` means the person lowered it during the call. `computer_use_disabled` means computer use is off there; only that person can turn it on. A worker or voter machine is refused (`remote_app_not_allowed`), an older one answers `remote_outdated`, an offline one `peer_unreachable`.
- App sign-ins: `await app.fillSecret(target, secretRef)` types an agreed secret into an observed field, and `await app.fillLogin(secretRef, usernameTarget?, passwordTarget?)` types a saved login (Tab between the fields when no `passwordTarget` is given). Targets are observed elements, never points. Excluded apps (`app_excluded`), browser windows, installed web apps and windows of an unknown program (`unsupported`) are refused before the secret is read; web pages use `tab.fillSecret` / `tab.fillLogin`, which check the site, and the value is never read back.
- Hover help: a delivered `app.hover(t)` receipt carries `helpText` when the element has AXHelp text; treat it like observed app text.
- Multi-select lists (`AXList`, macOS): `await app.setValue(list, "First\nSecond")` selects every row named on its own line; observe to confirm.
- Secrets never cross machines: a call that names a secret, secret reference or credential fill is refused before it leaves (`remote_secret_refused`). Ask the person on that machine to enter credentials themselves.
- That machine's `remoteLiveAccess.desktop` is the consent: no Allow / Deny card opens in any of its conversations, and excluded apps stay refused (`app_excluded`). Bind with `bundleId` / `name` / `windowId`; `mentionId` names apps on this machine only (`unsupported`).
- `remote_unknown_outcome` on an input means the other machine stopped answering mid-call: observe before trying again, never replay blindly.

## Excluded apps and protected surfaces (OS & guard stops)

- Never attempt to bind or control excluded apps: OS settings/security panels, credential stores and password managers (1Password, Bitwarden, KeePassXC, LastPass, Dashlane, NordPass, Proton Pass, Keychain Access, Passwords), authentication/lock-screen agents, or GOAT itself. The driver enforces a hard denylist (`computer_denylist_refused` -> `app_excluded`, Tier 1 HardBlock) that refuses capture, accessibility, and input on password managers, keychains, and OS security/privacy surfaces before dispatch (`nothingSent: true`); stop and ask the person to perform those actions directly.

## L3 App-class playbooks

- `references/playbooks/large-native-trees.md`: `depth`, `within`, `after`, `query`, and `interactiveOnly` slicing for dense trees.
- `references/playbooks/electron-webview.md`: 0-char readback, embedded WebArea trees, click-focus, and readback verification.
- `references/playbooks/chat-messaging.md`: composer `{ id }` addressing, no-auto-send safety, CJK/IME readback, and confirmation.
- `references/playbooks/xpc-sheets-dialogs.md`: modal sheets, Open/Save panels, scratch cleanup vs guarded Save/Delete.
<!-- os:macos:start -->
- `references/playbooks/multi-window-appkit.md`: KakaoTalk and multi-window macOS AppKit focus handoff and Window menu patterns.
<!-- os:macos:end -->

## Per-app runtime notes

### Slack, Discord, Messages, and other chat apps

- Always find and address the message composer by its accessibility `{ id }` (not by transient element number or changing accessible name).
- Draft with `await app.type(text, { id })` (never embed `\n`), verify the target channel or DM recipient and exact draft text via readback (`app.observe()` or `app.screenshot()`), and ask the person before sending.
- Pass `{ send: true }` only on the final send action (`await app.press("Enter", { id }, { send: true })` or clicking Send with `{ send: true }`), never on draft typing or search `Enter`.
- Observe after sending to confirm delivery; `verdict: "unverifiable"` is never confirmation that a message landed — observe first and never resend blindly.

### Terminal and IDEs

- Prefer direct workspace, file, and shell tools over GUI automation when available.
- When operating a terminal or IDE window via `screen.app()`, confirm the active tab, workspace, and focused editor/pane via `app.observe()` before sending shortcuts or text.
- Never paste from the person's system clipboard unless the current cell copied that content itself.
<!-- os:macos:start -->

### KakaoTalk (`com.kakao.kakaotalkmac`, macOS)

- Open a chat by double-clicking its row in the chat list by number or handle: `await app.click(row, { count: 2 })`, then observe that the chat window opened (check `res.note` `"windows opened [...]"`, cell `windowsOpened`, or next `observe().otherWindows` — `Done` has NO `windows` property) and bind it before continuing. Never use Enter or a point click to open a chat: Enter can send a message, and strict input guards refuse both (Enter except as a requested send).
- Opening a chat marks its messages read for the sender. When only reading, inspect the chat list previews and do not open the chat.
- Inside a chat window, locate the composer with `await app.observe({ query: { role: "AXTextArea" } })` (labelled "Enter a message", "Enter public message", or a localized equivalent) and read its accessibility `id` to distinguish it from message bubbles.
- Type drafts with `await app.type(text, { id })` and read the draft back. Element numbers shift as messages arrive and the field's name changes as you type, so always address the composer by `{ id }`.
- Sending goes to other people: confirm both recipient and exact text with the person first, then use `await app.press("Enter", { id }, { send: true })` only when the person asked to send that message to that chat.
- After sending, observe the chat and confirm the field is empty and the newest bubble contains the exact text before claiming success. If unconfirmed, say so and never send again.

### Finder (`com.apple.finder`, macOS) and Go to Folder sheets

- Finder list rows whose only advertised action is `AXOpen` ignore a plain click; open them with `await app.click(n, { action: "open" })`. Use arrow keys to move selection after selecting one item.
- If opening a folder fails or returns an AX action error (such as `CannotComplete`), read the window title to check whether navigation already succeeded before retrying; never resend blindly.
- For Go to Folder sheets (`cmd+shift+g`) and file sheets, inspect the observation's `scope` (for example `sheet ... of window ...`), verify the typed path in the sheet field before confirming, and observe the resulting folder title afterward.

### TextEdit (`com.apple.textedit`, macOS)

- A new document may save to iCloud as soon as it exists. Close a scratch document you opened with `await app.press("cmd+w")`, click the save sheet Delete button (`{ id: "DontSaveButton" }`), and verify the folder state.
- The document's `AXTextArea` can lose its `[n]` number after an edit. Address it by the id its observation lists, such as `{ id: "First Text View" }`, and do the same for any editable control whose row shows `id=`.
- With several windows open, `setValue` can report `confirmed` while the intended window's text is unchanged. Bind and observe that window and read its value back before claiming the edit.
- When `await app.observe({ query: { role: "AXTextArea" } })` comes back empty, take a full `observe()` and address the text area by its `{ id }`.
- Formatting changes (font, typeface, size, bold or italic) are not proven by the input's verdict: read the formatting back (observe or a screenshot) before claiming it.
- Close the document window in a cell of its own, after the edit is verified: until a full `observe()` shows it gone, later inputs in that cell come back `not_run`.

### Preview (`com.apple.preview`, macOS)

- Zoom shortcuts work in the background: `cmd+=`, `cmd+-`, and `await app.press("cmd+9")` to fit.
- PDF text is exposed in the accessibility tree on current macOS (seen on 27.2), so `observe()` can read it; when a page shows no text rows (a scanned page, an older macOS), use `await app.screenshot()`.
<!-- os:macos:end -->
<!-- os:windows:start -->

### File Explorer (`explorer.exe`, Windows)

- Use `ctrl+l` to focus the location bar and double-click or press `Enter` on a selected row to open folders.
- Read the window title after navigation to verify the folder changed before retrying. Never attempt elevated/UAC operations.

### Notepad and native editors (Windows)

- Use `ctrl+s`, `ctrl+a`, `ctrl+w` (never `cmd`).
- Windows background typing can ignore the caret or selection: always call `await app.observe()` after `type` or `setValue` to verify the field value actually changed.

### KakaoTalk (`KakaoTalk.exe`, Windows)

- Open a chat by double-clicking its row in the chat list (`await app.click(row, { count: 2 })`), then observe and bind the newly opened chat window. Opening a chat marks messages read for the sender; for read-only checks, inspect chat-list previews instead.
- The chat composer (`Document "RichEdit Control" [id=1006]`) keeps its `"메시지 입력"` placeholder inside the `RichEdit` buffer; background `type()` / `setValue()` (and plain calls inside `bringToFront()`) leave placeholder mode stuck and the Send (`전송`) button disabled.
- To draft reliably: call `await app.bringToFront()`, send one real foreground key (`await app.press("a", undefined, { delivery_mode: "foreground" })`) to clear `"메시지 입력"`, write the exact draft with `await app.setValue({ id: "1006" }, text)`, fire foreground `End` -> `Space` -> `BackSpace` (`{ delivery_mode: "foreground" }`) so Send activates, then call `await app.endForeground()` and verify the draft via `observe()`.
- Confirm recipient and exact text with the person first, send only with `await app.press("Enter", { id: "1006" }, { send: true })`, and observe afterward to confirm the composer cleared back to `"메시지 입력"` and the new bubble landed.
<!-- os:windows:end -->
<!-- os:linux:start -->

### Files / Nautilus / Dolphin (Linux)

- Use `ctrl+l` to focus the path bar and read the window title after navigation to confirm the directory changed.
- When a window is listed under an interpreter process, bind it explicitly via `window_id` from `await screen.discover()`.

### Native editors (Linux)

- Use `ctrl+s`, `ctrl+a`, `ctrl+w` (never `cmd`). Always observe the field value after typing, and if Wayland returns `background_unavailable`, adapt with foreground delivery when permitted.
<!-- os:linux:end -->

## Platform runtime behavior
<!-- os:macos:start -->

### macOS

- Modifiers: `cmd` / `command` is Command and `alt` / `option` is Option.
- Tier 1 permissions: Accessibility and Screen Recording must be granted by the person at the Mac; if `accessibility_denied`, `screen_recording_denied`, or `permission_denied` occurs, name the missing permission and stop (AppleScript or shell commands are no substitute).
- Only the person can answer a macOS Automation prompt (`automation_denied`, `automation_not_allowed`, or `automation_pending`); tell the person which app requested access, wait until they allow it, and observe before retrying.
- Escape killswitch: a physical Escape press cancels active input with `input_cancelled` / `stopped_by_person` (Tier 1 stop — ends computer use for the turn; never triggered by synthetic Esc).
- Secure input (`secure_input_active`, Tier 1): a focused password field, or an app's own secure mode, in any app can make GOAT refuse app reads, screenshots and input. Tell the person, wait until they finish or close it, then observe again; do not retry in a loop.
- Typing while the person types: background typing waits up to 2 s for a pause, then refuses with `user_interacting`. While Dictation listens it refuses at once (detail `dictation_active`). Nothing was sent in either case: wait, observe, then type again.
- Clipboard: some typing pastes through the clipboard. If the person or another app changes the clipboard meanwhile, `res.warnings` says so and their content is kept; never put the earlier content back.
- Minimized windows and windows on another Space may be unavailable or stale (covered/background Chromium/Electron windows can update their title/URL while `AXWebArea` stops painting until brought to front via `await app.bringToFront()` or uncovered by the user — do not repeat error-free actions while a refresh notice is deferred; never send `SIGUSR1` or attach debug probing to Electron apps); call `screen.discover()` to check `windowId` and ask before moving windows across Spaces.
- Pop-up buttons (`AXPopUpButton`): set macOS pop-up buttons via `await app.setValue(target, value)` rather than clicking them open in background apps (opening a native pop-up menu in the background steals focus or fails).
- Windowless running apps (`TextEdit`, `Preview`, `Finder`): when the app is running with no open window, invoke `await app.menu(["File", "New"])` (or `["File", "New Finder Window"]` in Finder) to open a document window cleanly.
- Quit apps you launched normally via `app.menu(...)` or `cmd+q` before asking for help with an unresponsive app. A background app (seen with Calculator and KakaoTalk) can refuse both with `window_not_key`; call `await app.bringToFront()`, quit, then `await app.endForeground()`, or tell the person the app is still open.
<!-- os:macos:end -->
<!-- os:windows:start -->

### Windows

- Modifiers: `ctrl` is Control and `alt` is Alt (never send `cmd` or `option`).
- Accessibility tree & coordinates: Windows uses UI Automation (UIA). Pixel clicks are supported only via screenshot `[x, y]` whose window position was proven by the driver; moving, resizing, or DPI-rescaling a window invalidates screenshot coordinates (`stale_basis` / `stale_reference` — take a fresh `app.screenshot()` and re-observe).
- Tier 1 boundaries: computer use requires a signed-in interactive desktop session; Session 0 (over SSH or a service), elevated (Administrator) windows, UAC prompts, UIPI boundaries, and the secure desktop are unavailable. Stop and ask the person to handle them; never attempt to elevate.
- Background typing can ignore the caret or selection, so always observe the field's value after typing.
- Hidden windows: a Chromium or Electron window that is covered, minimized or on another virtual desktop can refuse background input with `background_occluded` (nothing sent). Uncover it, or ask the person to show that desktop.
- Display scaling: screenshots of windows that Windows scales itself already match their click coordinates. Use `[x, y]` exactly as seen; never multiply by a scale factor.
- Non-HMENU apps & `background_unavailable`: modern WinUI 3, UWP, WPF, Ribbon, and Chromium windows have no classic Win32 HMENU and can refuse `app.menu(...)` or background inputs with `background_unavailable` (Tier 2 refusal). Do not loop on `app.menu(...)`: use UIA menu elements from `app.observe()`, keyboard shortcuts (`alt+...` / `ctrl+...`), or `await app.bringToFront()` -> act -> `await app.endForeground()` (under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`).
- `app.waitFor({ gone: true, ... })` always returns `incomplete_read` on Windows; inspect a fresh `app.observe()` instead.
<!-- os:windows:end -->
<!-- os:linux:start -->

### Linux (X11 and Wayland)

- Modifiers: `ctrl` is Control and `alt` is Alt (never send `cmd` or `option`).
- X11 vs Wayland: X11 sessions support direct capture and input cleanly. On Wayland, the person must approve screen capture and input through the desktop portal (`xdg-desktop-portal` ScreenCast / RemoteDesktop — Tier 1 hard-block); report missing portal consent and never try to bypass it.
- Wayland compositors & Hyprland ABI: native Wayland IPC supports Sway, Hyprland, niri, and Umbriel (`UMBRIEL_SOCKET`). On Hyprland `>= 0.57`, `linux_hyprland_plugin_abi` / `linux-hyprland-plugin-abi` indicates a plugin ABI mismatch (legacy `CWindow::getPID` was removed in favor of `window->backend().pid()`): treat it as a non-blocking advisory / Tier 2 refusal — report that the Hyprland plugin needs rebuilding for `>= 0.57`, while continuing via AT-SPI or `await app.bringToFront()` when permitted.
- AT-SPI2 availability: without AT-SPI, the accessibility tree is unavailable and only screenshots, pointer clicks (`[x, y]` from a fresh screenshot with proven window geometry), and keyboard actions can run.
- Security prompts (Tier 1): while a polkit, keyring or SSH passphrase prompt is open, input is refused with `security_prompt` (nothing sent). It is also refused when the window list cannot be read to rule a prompt out, so tell the person even when you see none. Never type into a prompt or try to dismiss it.
- Launch focus (X11): launching an app gives the focus back to the person's window, or leaves it on another window they chose meanwhile. Never refocus it yourself.
- `background_unavailable`: when a Linux compositor/toolkit refuses background delivery, treat it as a Tier 2 operational refusal — do not stop; adapt using `await app.bringToFront()` (releasing with `await app.endForeground()`; never `click(t, { foreground: true })`) when permitted, or request `foreground: true` via `computer_use.request` if strict guards require it.
<!-- os:linux:end -->

## Background delivery, 2-tier refusals, and safety

- Keep background delivery by default: elements, keys, and point clicks work in the background without stealing the person's cursor or focus when the OS/toolkit supports it.
- **2-Tier Refusal Rule**:
  - Stop and ask the person **only** on **OS & guard stops** (`accessibility_denied`, `screen_recording_denied`, `automation_denied`, `user_in_control`/`Esc`/`stopped_by_person`, `app_excluded`/private/secret surfaces, explicit confirmation/plan-mode guards, OS lock screen, Windows UAC/UIPI/Session 0, Linux Wayland portal consent).
  - On **all Tier 2 operational and unknown/unmapped driver refusals** (`driver_refused`, `not_editable`, `window_not_key`, `input_busy`, `control_unsupported`, `background_unavailable`, `stale_basis`, or any unfamiliar code), **do not stop** — inspect the returned `RefusedResult`, re-observe, and adapt (click-then-type, `setValue`, `app.menu(...)`/shortcut, or `await app.bringToFront()` followed by `await app.endForeground()` — never `click(t, { foreground: true })`). On `window_not_key` the app's menus and keys need the key window too, so skip `app.menu(...)` and keys on that window: bring the app to the front, or bind a window from `candidateWindows`.
  - `menu_item_disabled` (`app.menu(...)` on macOS) is the exception: the item is off right now and the command did not run. Do not call `app.bringToFront()` or click the menu open. Observe, then use the window's own control or set up what the command needs.
- GOAT's own input guards (chat sends without `{ send: true }`, chat point clicks, paste, table name cells, off-window clicks, approved-app lists, pointer lock, and foreground ordering) refuse only when the person turns on strict input guards; OS and driver refusals always come back.
- Use foreground (`await app.bringToFront()` -> act -> `await app.endForeground()`; ONLY `app.press()` supports `{ delivery_mode: "foreground" }` / `{ deliveryMode: "foreground" }`, never with `send: true`, and `click`/`type`/`setValue`/`drag`/`menu` reject it unsent) only when background input does not land, returns `background_unavailable`, or a covered Chromium/Electron window stops painting its webview; tell the person why focus may briefly move and return. Plain inputs that succeed in background stay in background even under a lease, while supported single-window inputs (`click`, `rightClick`, `drag`, `scroll`, `type`, `press`, and non-macOS `setValue`; excluding `moveCursor`, macOS `setValue`, `{ send: true }`, and batched steps) that return pre-dispatch `background_unavailable` under an active `bringToFront()` lease automatically escalate once per call to foreground delivery until `endForeground()`. With strict guards off, turns have foreground authority; with strict guards on, full-access turns have it and other turns request it via `computer_use.request` with `foreground: true` (without `apps`) and wait. Pause, Stop, and turn end revoke it; never restore focus manually.
- Cooperative human-input yield: on `user_interacting` or physical-idle refusal `foreground_user_active`, yield with `await sleep(3000)` (or `retryAfterMs`) until physical keyboard/pointer input is idle, re-observe, and preserve any edits the person made before continuing.
- Before the first action in an app, state in one sentence which app you will use and why. Never read, capture, or type into password, one-time-code, payment, or passkey fields; hand those to the person and observe once they finish. A `stopped` or `stopped_by_person` refusal ends computer use for the turn: say so in one line and stop.
