# Screen workflows

Common patterns for `goat_screen_run` cells against `screen.app()` and `screen.tab()` targets.

## Discovery and binding

- Inspect live surfaces first: `const found = await screen.discover();` returns `{ apps, windows, tabs, unavailable }`.
- Reuse a matching browser tab with `await screen.tab({ tabId })`, `{ url }`, `{ mentionId }`, or `{ identity }` before opening a new one with `await screen.openTab({ url })`. Use `await screen.listTabs()` when you only need live tabs, and pass `{ tabId: entry.tabId }` — never a raw `listTabs()` entry object (refused unsent as `invalid_argument`), and never a bare string for `:popup:<n>` managed popup IDs (parsed as `{ url }` due to `:`).
- Bind an admitted app window with `await screen.app({ bundle_id, window_id })`. Without `window_id`, `screen.app({ bundle_id })` binds a running app's only on-screen window, or launches a closed app in the background and binds its first window (`screen.launch({ bundle_id })` only starts the app). Use `await screen.menuBarExtras()` to inspect menu bar extras.

## Large windows

- Map a large window to a shallow depth first: `await app.observe({ depth: 2 })` or `await app.observe({ depth: 3 })` shows `(+K)` counts of omitted children.
- Drill into one subtree from that read with `await app.observe({ within: n })`, continue paging with `await app.observe({ after: n })`, keep only controls and fields with `await app.observe({ interactiveOnly: true })`, or search up to 4,096 elements with `await app.observe({ query: { role, name, text, id } })`.
- Request a full read with `await app.observe({ diff: false })` whenever you need a fresh complete numbering. Always check `complete`, `truncated`, and read evidence; a missed item in an incomplete search proves nothing.

## Dialogs, sheets, and opened windows

- Inspect the observation's `scope` for an active sheet and act on its current rows.
- Check `otherWindows`, an input result's `note` / `windows.opened`, and the cell outcome's `windowsOpened` for newly opened windows; bind the new window with `await screen.app({ bundle_id, window_id })` and observe it.
- If `window_gone` returns alternatives, inspect them or call `await screen.discover()` and rebind.

## Menus

- Invoke native app menus with `await app.menu(["File", "Open"])`, then observe the result before making the next decision.

## Chat apps

- Observe the message field's accessibility id (for example `await app.observe({ query: { role: "text" } })` or `{ role: "AXTextArea" }` on macOS), then type with `await app.type(text, { id })` because element numbers shift as messages arrive and the field's name changes as you type.
- Verify the draft and recipient via readback (`app.observe()` or `app.screenshot()`). Only after the person confirms sending, pass `{ send: true }` on the final send action: `await app.press("Enter", { id }, { send: true })` (never pass `{ send: true }` on draft typing or search `Enter`).
- `verdict: "unverifiable"` is never confirmation that a send landed: observe the chat to verify the composer cleared and the new message appeared before claiming success, and never resend blindly. See `references/playbooks/chat-messaging.md`.

## Waiting and verification

- Prefer `waitFor` over sleep loops:
  - Apps: `await app.waitFor({ value: "702" })`, `await app.waitFor({ name, value })`, `await app.waitFor({ role, value: "Ready" })`, `await app.waitFor({ window: "hidden" })`, or `await app.waitFor({ window: "gone" })`; inspect `met`.
  - Disappearing app elements: `await app.waitFor({ gone: true, name: "Loading" })` takes `role` and `name` only and is `met` only when a complete check finds no match; otherwise `reason` is `still_present` or `incomplete_read` (always on Windows).
  - Tabs: `await tab.waitFor({ text, url, load, target, role, name, enabled, value, checked, selected, state }, { timeoutMs })` (or `tab.waitFor(condition, 5000)`). The timeout is the second argument; a `timeoutMs` key inside the condition is refused unsent, and tabs refuse `waitFor({ download })` as `unsupported`.
- Cells have no `setTimeout`. When nothing observable can be waited on, pause with `await sleep(ms)` (also `screen.sleep(ms)`).
- `await target.verify(condition)` runs a short settle check (`60 ms` for apps, `250 ms` for tabs).
- Pass `{ verify: true }` on an app input only when that single input's effect must be proven (it adds window/element reads and includes `result.debug` for that call). Set `screen.debug = true` to inspect input diagnostics across the cell.

## Tab method signatures

- `await tab.type(text, target?)`: text first, then the field.
- `await tab.select(target, value | { value } | { label })`: control first. A bare string is the option `value`; pick by visible text with `{ label }`. Multi-select is not supported: pass one `value` or `label` (a `values` array is refused).
- `await tab.upload(target, ["/abs/path"])` and `await tab.setValue(target, value)`: target first.
- `await tab.drag(from, to)`: two elements, or two `[x, y]` points from the latest `tab.screenshot()` (positional `{ x, y }` is refused with `A target does not take x`). For `{ x, y }` viewport points use `await tab.drag({ from: { x, y }, to: { x, y } })` or `{ path: [{ x, y }, ...] }`.
- `await tab.evaluate(expression)` resolves to the expression's raw value, with no `{ value }` wrapper.

## Handles (`obs.ref(n)`)

- Hold an element across awaits with `const obs = await app.observe(); const field = obs.ref(n);` (works on tabs too).
- Pass `field` directly as the target argument (`await app.type("hello", field)`). A replacing observation retires old handles (`stale_reference`, nothing sent), and copying or spreading a handle is refused unsent.

## Batching decided steps (`Promise.all`)

- Steps you have already decided in one app window (`click`, `right_click`, `type`, `setValue`, `press`, `scroll`, `drag`, `menu`, `selectText`) form one GOAT-side group (up to 16 calls per target) when started together and awaited once:
  `await Promise.all(ids.map((id) => app.click({ id })))`, with each `id` read from the latest observe.
- A string target matches the element's accessible name, which is not always the symbol on the control. macOS rows read `[n] Role "title" = "value" (description) [id=…]`; Calculator's 2 key reads `[38] AXButton (2) [id=Two]`, so `app.click({ id: "Two" })` names it exactly. When a row lists `id=`, prefer `{ id }`.
- GOAT preflights the group and dispatches individual driver calls in order. Read every result; with strict input guards on, later group members stop after a failure.
- Await sequentially (for example in a `for` loop) only when a later step depends on an earlier step's result.

## Modifiers, held keys, foreground, and text selection

- App and tab clicks accept `{ modifiers: ["cmd", "shift", "alt", "ctrl"] }` (`cmd`/`alt` on macOS; `ctrl`/`alt` on Windows & Linux) and `{ count: 1 | 2 | 3 }`; app clicks also accept `{ action }` advertised by the latest observation.
- App `press(key, target, { holdMs })` accepts `0..30000` ms when supported by the driver; tabs refuse `holdMs` unsent.
- When background input does not land or returns a Tier 2 refusal (`background_unavailable`, `window_not_key`), use `await app.bringToFront()` / `delivery_mode: "foreground"` (releasing with `await app.endForeground()`), requesting `foreground: true` via `computer_use.request` when strict guards require approval.
- Use `selectText(target, text, { occurrence, prefix, suffix, selection: "text" | "cursor_before" | "cursor_after" })` (macOS) or `app.type(text, target, { replace: true })` / `setValue(target, value)` for targeted edits.

## Agent cursor controls (`screen.cursor`)

- Inspect the host's native agent cursor overlay with `await screen.cursor.state()`.
- Toggle it explicitly when needed with `await screen.cursor.setEnabled(true)` or `await screen.cursor.setEnabled(false)` (takes a strict boolean; invalid arguments are refused unsent).

## State persistence and recovery

- Top-level `const`/`let`/`function`/`class` declarations, `screen.state`, and `screen.values` (bounded frozen JSON up to 64 KB per key) persist across cells and turns until `reset: true` or a `context_reset`.
- Target bindings survive cells within one turn (including in `screen.state`); rebind at the start of a new turn or after a target closes or resets.
- After `unverifiable` or `suspected_noop`, observe before sending the same input again. Never act on an old element number after a newer observation: always use the latest rows. Elements, keys, and point clicks all work in the background; use what the observation supports.
