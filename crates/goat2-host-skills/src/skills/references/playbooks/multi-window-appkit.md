# Playbook: Multi-Window AppKit Apps (macOS)

Use this playbook for multi-window macOS AppKit applications such as KakaoTalk, Notes, Mail, or document-based apps where actions open auxiliary windows, popovers, or detached panes.

## 1. Binding without ambiguity
- Always start with `const found = await screen.discover()` when an app may have multiple windows or hidden/minimized windows.
- Bind explicitly by `{ bundle_id, window_id }`: `const win = await screen.app({ bundle_id, window_id })`.
- Never re-call `screen.app({ bundle_id })` without `window_id` when multiple windows exist (`target_ambiguous`) or when a window is minimized/off-screen (`target_missing`).

## 2. Opening secondary windows & focus handoff
- **KakaoTalk chat rows**: open a chat by double-clicking its list row by number or handle (`await app.click(row, { count: 2 })`). Enter is refused except as a confirmed send, and point clicks are refused in chat lists. Remember opening a chat marks messages read for the sender.
- After any action that opens a window (double-click, `app.menu(["Window", ...])`, or shortcut), inspect:
  1. The input result's `note` (`windows opened [...]`)
  2. The cell outcome's `windowsOpened`
  3. The next observation's `otherWindows`
- Bind the newly opened window with `const child = await screen.app({ bundle_id, window_id })` and call `await child.observe()` before typing or clicking inside it.

## 3. Window menu & switching
- When a target window is behind other windows or on another Space, inspect `app.menu(["Window", "<title>"])` or `screen.discover()` before asking the person to unhide/move it.
- If a background click or key returns a Tier 2 refusal (`window_not_key`, `driver_refused`, `background_unavailable`), do not stop: re-observe, try a menu invocation, or switch to foreground delivery (`app.bringToFront()` / `delivery_mode: "foreground"`, releasing with `app.endForeground()`) when permitted.

## 4. Cleanup
- Close auxiliary windows you opened (`cmd+w`) and leave the person's existing windows untouched.
- Verify closure with `await win.waitFor({ window: "gone" })` or a fresh `screen.discover()`.
