# Screen workflows

Common patterns for `goat_screen_run` cells against `screen.tab()`, `screen.app()`, and `screen.phone()` targets.

## Discovery and binding

- Inspect live surfaces first: `const found = await screen.discover();` returns `{ apps, windows, tabs, unavailable }`.
- Reuse a matching browser tab with `await screen.tab({ tabId })`, `{ url }`, `{ mentionId }`, `{ identity }`, or a summary entry directly from `await screen.listTabs()` (`await screen.tab(entry)` — `__LIST_TAB_SUMMARY_KEYS` extracts `tabId` or `url`) before opening a new one with `await screen.openTab({ url })`. Managed popups (`<a target="_blank">` / `window.open` children) appear in `listTabs()` with `tabId` ending in `:popup:<n>`; bind them via `await screen.tab(entry)` or `await screen.tab({ tabId: entry.tabId })` (never as a bare string, because `:` parses as `{ url }`).
- Bind an admitted desktop app window with `await screen.app({ bundleId, windowId })` (snake_case `bundle_id` / `window_id` aliases are also accepted). Without `windowId`, `screen.app({ bundleId })` binds a running app's only on-screen window, or launches a closed app in the background and binds its first window (`screen.launch({ bundleId })` only starts the app). Call `await app.observe()` before using numeric element indices in the same cell. Use `await screen.menuBarExtras()` to inspect menu bar extras (macOS, read-only).
- For mobile devices (physical iPhone USB/Wi-Fi, iOS Simulator, Android / foldable multi-display), bind with `const phone = await screen.phone()` (or `screen.phone({ deviceId })`), call `await phone.claimControl()` (0 args) before mutations, and note the **arg-order trap**: `phone.type(target, text)` is target-first (opposite of `tab.type(text, target)` and `app.type(text, target)`). See `references/phone.md`.
- Screenshots: `screen.screenshot()` via `goat_call` returns an `imageRef`, whereas inside `goat_screen_run` returning `await tab.observe({ screenshot: true })` (preferred over standalone `tab.screenshot()`) or `await app.screenshot()` delivers visible image blocks directly in the tool result. A completed cell that returns no screenshot still gets its latest capture; to get several, return them or pass each to `screen.emitImage(shot)` (a screenshot, an observation with one, or its `imageRef`). A failed or stopped cell attaches every screenshot it took. A cell that filled a secret attaches only the screenshots it returned or emitted, and none when it failed or was stopped.
- Looking again at the same window: `await app.screenshot({ skipUnchanged: true })` returns `{ unchanged: true, unchangedFromImageRef }` and no picture while the window looks like the last screenshot you received, so a wait or a check after an input costs no image. If you do not have the picture it names, take the screenshot without skipUnchanged. `unchanged: true` right after an input means the window shows no change yet: observe or wait before you repeat the input. On a phone the same is `await phone.observe({ screenshot: true, skipUnchanged: true })`.

## Large windows

- Map a large window to a shallow depth first: `await app.observe({ depth: 2 })` or `await app.observe({ depth: 3 })` shows `(+K)` counts of omitted children.
- Drill into one subtree from that read with `await app.observe({ within: n })`, continue paging with `await app.observe({ after: n })`, keep only controls and fields with `await app.observe({ interactiveOnly: true })`, or search up to 4,096 elements with `await app.observe({ query: { role, name, text, id } })` (always nest search fields inside `query`, never top-level `observe({ text })` or `observe({ name })`).
- Request a full read with `await app.observe({ diff: false })` whenever you need a fresh complete numbering. Always check `complete`, `truncated`, and read evidence; a missed item in an incomplete search proves nothing.
- Check a step cheaply with `await app.observe({ mode: "diff", deltaOnly: true })`. It returns `{ unchanged, added, changed, removed, basis, axRevision?, treeAgeMs?, text }` against your latest observation, and takes no other option.
  - After any input it always reads the window and returns only what changed. A small change stays small; a large one comes back whole with `resetReason`.
  - Repeated with no input in between, it can answer without reading the window: `basis: "notifications"` means the app reported no accessibility change since the tree read `treeAgeMs` ago (at most 1,000 ms). Apps do not report every change, so this is not proof that an action worked. `basis: "tree"` means the window was read.
  - `axRevision` is present once the macOS helper watches the app. Windows with web content, Windows and Linux always read the window.
  - Numbers in `added` and `changed` are current; `removed` lists old numbers. With `renumbered: true`, take `{ diff: false }` before using a number you did not just receive.

## Fast grounding for labels the tree leaves out (macOS)

- Climb this ladder and stop at the first step that shows the target: `await app.observe()`, then `await app.findText("Label")` (text recognition on that Mac, for canvas, Electron and webviews), then `await app.screenshot()`.
- `const hit = await app.findText("Publish"); if (hit.unique === true && hit.matches[0].exact) await app.click(hit.matches[0].target);` With `exact: false` the text sits in a longer line ("Save" in "Don't Save"): read `hit.matches[0].line` before you click.
- `timedOut: true` carries no matches and proves nothing. With `warming: true` the recognition model is still loading (about a minute after an update): do something else and try later, never in a loop. Without it, try once more with a larger `timeoutMs` (at most 3000).
- On Windows, Linux and older Macs the call returns a `RefusedResult` (`find_text_unsupported`), so `hit.unique` is not true and the script goes on to a screenshot. Another machine that runs an older GOAT throws instead.

## Dialogs, sheets, and opened windows

- Inspect the observation's `scope` for an active sheet and act on its current rows.
- Check `res.note` (`"windows opened [...]"`), the cell outcome's `windowsOpened`, and the next observation's `otherWindows` for newly opened windows (`Done` has NO `windows` property); bind the new window with `await screen.app({ bundleId, windowId })` and observe it.
- If `window_gone` returns alternatives, inspect them or call `await screen.discover()` and rebind.

## Menus

- Invoke native app menus with `await app.menu(["File", "Open"])`, then observe the result before making the next decision. Prefer it to clicking through a menu. On macOS it normally runs the item in the background while the menus stay closed, and the person's window keeps the focus.
- `menu_item_disabled` (macOS) means the item is off right now and the command did not run. Do not call `app.bringToFront()` or click the menu for it. Observe, then use the window's own control for the same command, or give the command what it needs (a selection, focus, a mode) and call `app.menu(...)` again.
- On Windows, modern non-HMENU apps (WinUI 3, UWP, WPF, Ribbon, Chromium) can refuse `app.menu(...)` with `background_unavailable`; switch to UIA controls from `app.observe()`, keyboard shortcuts, or `await app.bringToFront()` -> act -> `await app.endForeground()`.

## Switches, checkboxes and selected rows

- An app read ends the line of a switch, checkbox or toggle button with `[on]` or `[off]`, and the line of a selected row, tab or radio button with `[selected]`. Read the mark first and click only when the state is not the one you want: a click on a toggle that is already right turns it the wrong way.
- After the click, the next `await app.observe()` shows the new mark. A toggle without a mark is mixed or did not report its state, so check its value or a screenshot.

## Chat apps

- Observe the message field's accessibility id (for example `await app.observe({ query: { role: "text" } })` or `{ role: "AXTextArea" }` on macOS), then type with `await app.type(text, { id })` because element numbers shift as messages arrive and the field's name changes as you type.
- Verify the draft and recipient via readback (`app.observe()` or `app.screenshot()`). Only after the person confirms sending, pass `{ send: true }` on the final send action: `await app.press("Enter", { id }, { send: true })` (never pass `{ send: true }` on draft typing or search `Enter`).
- `verdict: "unverifiable"` is never confirmation that a send landed: observe the chat to verify the composer cleared and the new message appeared before claiming success, and never resend blindly. See `references/playbooks/chat-messaging.md`.

## Waiting and verification

- Prefer `waitFor` over sleep loops:
  - Apps: `await app.waitFor({ value: "702" })`, `await app.waitFor({ name, value })`, `await app.waitFor({ role, value: "Ready" })`, `await app.waitFor({ window: "hidden" })`, or `await app.waitFor({ window: "gone" })`; inspect `met`.
  - Disappearing app elements: `await app.waitFor({ gone: true, name: "Loading" })` takes `role` and `name` only and is `met` only when a complete check finds no match; otherwise `reason` is `still_present` or `incomplete_read` (always on Windows).
  - Tabs: `await tab.waitFor({ text, url, load, target, role, name, enabled, value, checked, selected, state }, { timeoutMs })` (or `tab.waitFor(condition, 5000)`). The timeout is the second argument; a `timeoutMs` key inside the condition is refused unsent. `tab.waitFor({ download: true | { filename?, url? } })` waits for a download on its own; `tab.verify({ download })` is refused as `unsupported`.
- In a tab batch, a `dom_settle` step between an action and the next read waits until the DOM stops changing, without a fixed sleep:
  `await tab.batch([{ method: "click", target: obs.ref(3) }, { method: "dom_settle", args: { quietMs: 80, noisyCeilingMs: 600, timeoutMs: 1500 } }, { method: "observe" }])` (these are the defaults).
  `status: "settled"` means no DOM change for `quietMs`. `noisy` (a ticker or animation kept changing the page) and `timeout` do not stop the batch, so read the page before trusting it. An open JavaScript dialog refuses the step: answer it with `tab.dialog(...)`. The step sees neither network requests nor changes inside frames: wait for a known text, element or URL with a `wait_for` step instead.
- When an app input starts an animation, a sheet or a reload and you do not know what will appear, let the input wait: `await app.click(n, { waitForSettle: true })`, or `{ waitForSettle: { quietMs: 80, noisyCeilingMs: 600, timeoutMs: 1000 } }` (those are the defaults). It works on app `click`, `type`, `press`, `setValue`, `drag` and `menu`; tabs refuse it unsent (use `tab.waitFor`).
  - `res.settle.reason` is `quiet_window` when the window went quiet for `quietMs`, or `noisy_ceiling` when it was still changing `noisyCeilingMs` after its first change (a spinner, a clock, streaming text). Both are `settled: true`: go on with one `app.observe()`, and do not wait again for a window that never stops.
  - `settled: false` with `outcome: "pending"` means the time ran out first, often while a page loads. `pageLoading: true` means the page had not finished: wait for its content with `app.waitFor(...)`.
  - `res.settle.watched` says what was watched. `events` covers the window's content. `window_list` covers only its title, place and visibility, so content can still be changing: check it with `app.waitFor(...)` or `app.observe()`. Linux, and a window whose events could not be watched (`nativeReason` says why), answer that way.
  - On Windows the wait needs at least 200 ms of quiet and lasts at most 1.5 s, whatever you pass, and a window that keeps changing ends `pending`.
  - Settled says the window stopped changing, never that the action worked. Read the result before claiming it.
- When nothing observable can be waited on, pause with `await sleep(ms)` (also `screen.sleep(ms)`). Bounded `setTimeout(fn, ms)` / `clearTimeout(id)` exist for callbacks: a function only (a string is refused, never evaluated), they share sleep's pending-timer cap and never outlive the cell deadline; a timer still pending when the cell's value settles is dropped, and a callback that throws fails the cell.
- `await target.verify(condition)` runs a short settle check (`60 ms` for apps, `250 ms` for tabs).
- Pass `{ verify: true }` on an app input only when that single input's effect must be proven (it adds window/element reads and includes `result.debug` for that call). Set `screen.debug = true` to inspect input diagnostics across the cell.

## Tab & phone method signatures (watch the 3 arg-order traps!)

- `await tab.type(text, target?)` and `await app.type(text, target?)`: **text first**, then the field.
- `await phone.type(target, text)`: **target FIRST, text SECOND** (opposite of `tab.type` and `app.type`!).
- `await tab.select(target, value | string[] | { value?, label?, values? })`: **control first**. A bare string selects one option `value`, `{ label }` picks by visible text, and `string[]` / `{ values }` performs multi-select.
- `await tab.upload(target, ["/abs/path"])` and `await tab.setValue(target, value)`: **target first**.
- `await tab.drag(from, to)`: accepts two elements, two `[x, y]` points from the latest screenshot, or two positional `{ x, y }` viewport coordinate objects (`await tab.drag({ x: 100, y: 200 }, { x: 300, y: 200 })`), as well as `await tab.drag({ from: { x, y }, to: { x, y }, steps? })` or `{ path: [{ x, y }, ...], steps? }`.
- `await tab.evaluate(expression)` resolves to the expression's raw value, with no `{ value }` wrapper. When the result was cut by the size caps (long strings, many items, deep nesting) it resolves instead to `{ truncated: true, value, totalChars, returnedChars, cutStrings?, omittedValues?, nextStep }`: `value` is partial, so read the rest in slices (for example `JSON.stringify(x).slice(4000, 8000)`) or return fewer fields.
- `await tab.click({ x, y })` (and `tab.hover`, `tab.drag`) takes a plain `{ x, y }` object as CSS viewport pixels and needs no screenshot; `[x, y]` stays screenshot pixels from the latest screenshot, which a `tab.observe()` read no longer retires.
- `await tab.observe({ query: "Sign in" })` or `{ query: { role, name, text } }` returns only the elements matching every given field (case-insensitive substring), filtered inside the page; a query read is always fresh (never a diff).

## Handles (`obs.ref(n)`)

- Hold an element across awaits with `const obs = await app.observe(); const field = obs.ref(n);` (works on tabs too).
- Pass `field` directly as the target argument (`await app.type("hello", field)`). A replacing observation retires old handles (`stale_reference`, nothing sent), and copying or spreading a handle is refused unsent.

## Batching decided steps (`Promise.all`)

- Steps you have already decided in one app window (`click`, `right_click`, `type`, `setValue`, `press`, `scroll`, `drag`, `menu`, `selectText`) form one GOAT-side group (up to 16 calls per target) when started together and awaited once:
  `await Promise.all(ids.map((id) => app.click({ id })))`, with each `id` read from the latest observe.
- A string target matches the element's accessible name, which is not always the symbol on the control. macOS rows read `[n] Role "title" = "value" (description) [id=…]`; Calculator's 2 key reads `[38] AXButton (2) [id=Two]`, so `app.click({ id: "Two" })` names it exactly. When a row lists `id=`, prefer `{ id }`.
- GOAT preflights the group and sends it in order, with a run of keys in one driver call. Read every result; later group members stop after a failure.
- Await sequentially (for example in a `for` loop) only when a later step depends on an earlier step's result.

## Mixed batches (`app.batch`)

- Use `await app.batch(steps, { settle, observeDiff })` for 1 to 25 steps you have already decided in one window of this machine, such as a form:
  `await app.batch([{ method: "setValue", target: 4, value: "Ada" }, { method: "click", target: { name: "Save" } }, { method: "menu", path: ["File", "Close"] }], { settle: true, observeDiff: true })`.
- Steps: `click`, `rightClick`, `type`, `setValue`, `press`, `scroll`, `menu`, `selectText`, each with that method's own fields (`target`, `text`, `value`, `key`, `path`, `direction`, `amount`, ...). Targets are elements, never points.
- GOAT checks every step before it sends the first one. A batch throws with nothing sent when a step fills a secret, copies, cuts or pastes, types into a password field, asks for foreground delivery, or presses a shortcut that quits, locks or switches apps. Send such a step as a call of its own.
- It stops at the first step that fails. `steps` holds one result per step (`not_run` for those it did not reach) and `completedSteps` says how many ran before the stop. Never repeat a step whose result does not say `nothingSent: true`: observe, then continue from there.
- `settle: true` waits until the window stops changing, and `observeDiff: true` returns one `app.observe()` as `observation` (or `observationError` when that read failed; the steps still ran).
- A step that seemed to do nothing (`suspected_noop`) or a value the app did not take also ends the batch, so a click does not follow a field that stayed empty. Take a whole `app.observe()` before the batch: after a filtered or cut read GOAT cannot check a value the driver left `unverifiable`. Only inside a run of `press` steps can later keys still go out.
- When the first step's element went stale and nothing was sent, GOAT can read the window once, find the elements again and send the batch once more. Any other stale step ends the batch: observe and continue from there.

## Controls with the same label (`rowAnchor`, `nearLabel`)

- `app.click({ name: "Delete", rowAnchor: "Bob" })` names the Delete button on the row that shows "Bob". `app.click({ name: "Edit", nearLabel: "Phone" })` names the Edit button nearest "Phone"; it has to be at least 8 points nearer than the next one, or the only one of the close ones in the label's column.
- The text must match a whole label (any letter case) that appears once in the window. Take a full `app.observe()` first: a filtered or cut read cannot prove which control is meant. After `waitForSettle` or `settle: true` observe again first, or pass `observeDiff: true`.
- When an earlier step can change a list, such as typing into its filter, name the later targets in that list with `rowAnchor`: a number follows the control that looks the same.
- When no single control is proven, the call is refused as `ambiguous_target` with nothing sent. They work in every app call that takes an element except `drag` and secret fills, and not on tabs.

## Modifiers, held keys, foreground, and text selection

- App and tab clicks accept `{ modifiers: ["cmd", "shift", "alt", "ctrl"] }` (`cmd`/`alt` on macOS; `ctrl`/`alt` on Windows & Linux) and `{ count: 1 | 2 | 3 }`; app clicks also accept `{ action }` advertised by the latest observation.
- App `press(key, target, { holdMs })` accepts `0..30000` ms when supported by the driver.
- In a tab `press(key, target, { holdMs })` and `click(target, { holdMs })` keep the key or the button down for `1..10000` ms, for a long press or a game. The page gets one press and one release, and no repeats. A hold ends early when a dialog opens (the release follows once it is answered), and as `unknown_outcome` when a person takes the tab. Nothing stays down after the call, so the page cannot be observed during a hold.
- When background input does not land, returns a Tier 2 refusal (`background_unavailable`, `window_not_key`), or a covered/background Chromium/Electron window updates its title/URL while its webview stops painting, call `await app.bringToFront()`, act, then release with `await app.endForeground()`. Plain inputs that succeed in background stay in background even under a lease, while supported single-window inputs (`click`, `rightClick`, `drag`, `scroll`, `type`, `press`, and non-macOS `setValue`; excluding `moveCursor`, macOS `setValue`, `send: true`, and batched steps) that return pre-dispatch `background_unavailable` under an active `bringToFront()` lease automatically escalate once per call to foreground delivery until `endForeground()` (never pass `foreground: true` or `delivery_mode` to `click`/`type`/`setValue`/`drag`/`menu` — they reject it unsent). ONLY `app.press(key, target?, { delivery_mode: "foreground" })` (or `deliveryMode: "foreground"`, never with `send: true`) accepts a foreground delivery option directly; request `foreground: true` via `computer_use.request` only when strict guards require approval. If physical input is active (`foreground_user_active` / `user_interacting`), yield (`await sleep(3000)` or `retryAfterMs`) and re-observe before continuing.
- Use `selectText(target, text, { occurrence, prefix, suffix, selection: "text" | "cursor_before" | "cursor_after" })` (macOS) or `app.type(text, target, { replace: true })` / `setValue(target, value)` for targeted edits.
- `app.hover(target)` shows an app's hover-only controls without moving the person's pointer where the driver has a pointer-free route (macOS accessibility, Electron and Chromium pages; Linux on Hyprland). It answers `hovered: true` with the `hoverRoute` (the verdict can still be `unverifiable`: the app saw the hover, but nothing new may have appeared), `hovered: "unknown"` with verdict `unverifiable` when the driver could not tell, and otherwise a `RefusedResult` `hover_not_delivered` (only GOAT's cursor moved; always on Windows). Then `observe()` to read what appeared, or act on the control's element ref directly.

## Agent cursor controls (`screen.cursor`)

- Inspect the host's native agent cursor overlay with `await screen.cursor.state()`.
- Toggle it explicitly when needed with `await screen.cursor.setEnabled(true)` or `await screen.cursor.setEnabled(false)` (takes a strict boolean; invalid arguments are refused unsent).

## State persistence and recovery

- Top-level `const`/`let`/`function`/`class` declarations, `screen.state`, and `screen.values` (bounded frozen JSON up to 64 KB per key) persist across cells and turns until `reset: true` or a `context_reset`.
- Target bindings survive cells within one turn (including in `screen.state`); rebind at the start of a new turn or after a target closes or resets.
- After `unverifiable` or `suspected_noop`, observe before sending the same input again. Never act on an old element number after a newer observation: always use the latest rows. Elements, keys, and point clicks all work in the background; use what the observation supports.
