# Playbook: Multi-Window AppKit Apps (macOS)

Use this playbook for multi-window macOS AppKit applications such as KakaoTalk, Notes, Mail, or document-based apps where actions open auxiliary windows, popovers, or detached panes.

## 1. Binding without ambiguity
- Always start with `const found = await screen.discover()` when an app may have multiple windows or hidden/minimized windows.
- Bind explicitly by `{ bundleId, windowId }` (snake_case `bundle_id` / `window_id` aliases are also accepted): `const win = await screen.app({ bundleId, windowId })`.
- Never re-call `screen.app({ bundleId })` without `windowId` when multiple windows exist (`target_ambiguous`) or when a window is minimized/off-screen (`target_missing`).
- For windowless running macOS apps (`TextEdit`, `Preview`, `Finder`), `await app.menu(["File", "New"])` (or `["File", "New Finder Window"]` in Finder) opens a document window cleanly.

## 2. Opening secondary windows & focus handoff
- **KakaoTalk chat rows**: open a chat by double-clicking its list row by number or handle (`await app.click(row, { count: 2 })`). Never use Enter or a point click for that: Enter can send a message, and strict input guards refuse both (Enter except as a confirmed send). Remember opening a chat marks messages read for the sender.
- After any action that opens a window (double-click, `app.menu(["Window", ...])`, or shortcut), inspect:
  1. The input result's `note` (`windows opened [...]`)
  2. The cell outcome's `windowsOpened`
  3. The next observation's `otherWindows`
- Bind the newly opened window with `const child = await screen.app({ bundleId, windowId })` and call `await child.observe()` before typing or clicking inside it.

## 3. Window menu & switching
- When a target window is behind other windows or on another Space, call `screen.discover()` and bind it by `{ bundleId, windowId }` before asking the person to unhide/move it.
- `window_not_key` means the bound window is not the app's key window. The app's menus and keys need the key window too, so a background `app.menu(...)` on that window refuses with the same code: do not retry the menu or the keys there. Call `await app.bringToFront()`, retry the step, then `await app.endForeground()` (never `click(t, { foreground: true })`). Without foreground approval, bind a window listed in the refusal's `candidateWindows` (or from `screen.discover()`) and act there, or use an element number or `setValue`.
- `panel_key_not_bound` means a raw key was withheld because an active sheet could own it. Observe the sheet and use its observed control. A parent window with a different `active_sheet` does not hold the keyboard lease. A requested sheet can hold its own lease when `bringToFront()` verifies that exact sheet window.
- `user_busy` is operational and retryable. Yield, observe, and retry once after the person or desktop lane is idle.
- `menu_item_disabled` means the app has the item off, sometimes only while it is in the background. Still keep the app in the background: observe, and use the window's own control or set up what the command needs before calling `app.menu(...)` again.
- If a background click or key returns another Tier 2 refusal (`driver_refused`, `background_unavailable`), do not stop: re-observe and switch route (element number, `setValue`, or a menu command when the refused step was not one itself; finish or dismiss an open file panel or sheet first), or call `await app.bringToFront()` (which holds a foreground lease that automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `await app.endForeground()`, never with `send: true`) when permitted.

## 4. Cleanup
- Close auxiliary windows you opened (`cmd+w`) and leave the person's existing windows untouched.
- Verify closure with `await win.waitFor({ window: "gone" })` or a fresh `screen.discover()`.
