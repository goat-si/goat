# 2026-12-09 Browser 4.1 (B4.1-W1 + B4.1-W2): locators, waits, profiles, pdf, annotated screenshot, HAR, route

Branch `goat2_browser41` from `origin/goat2` 0f2ef3390c (includes #4816: tab.emulate / network / wsFrames / analyze).
Owner mission W4-6b (Nightly .4). Clean-room: public CDP and DOM APIs only.

GOAT 1 has no locator helpers beyond role/CSS, no waitForFunction, no download waits, no printToPDF, no Set-of-Mark
capture, no HAR export and no request interception in `packages/v1`, so nothing is lifted.

## Goal

Agents get the Playwright-grade calls they reach for first, through GOAT's built-in browser and every GOAT fence:
`getByText/Label/Placeholder/TestId`, `waitForFunction`, `waitFor({ download })`, `screen.openTab({ url, profileId?,
incognito? })`, `tab.pdf()`, `tab.annotatedScreenshot()`, `tab.exportHar()` and `tab.route()` / `tab.unroute()`.

## Plan

### Contract (`crates/goat2-contracts/src/screen_relay.rs` + new `screen_relay/leapfrog.rs`)

New `ScreenTabRequest` variants in `KNOWN_OPS` (an older desktop answers `unsupported_op` and does nothing):

- `OpenWithProfile { url, profileId?, incognito? }` (op `open_with_profile`). A separate op on purpose: extra fields on
  `open` would be ignored by an older desktop, which would then load the page in the person's default profile.
  profileId: 1..64 of [A-Za-z0-9_-]; `incognito: true` alone (with no profileId) means the in-memory "incognito" profile.
- `WaitForFunction { tabRef, expression, timeoutMs? (0..30000), pollingMs? (50..2000) }`.
- `WaitForDownload { tabRef, filename? (substring), urlIncludes?, timeoutMs? }`.
- `Pdf { tabRef, pdf: { landscape?, printBackground?, scale? (0.1..2), paper? (letter|legal|a4|a3|tabloid), pageRanges? } }`.
- `ExportHar { tabRef, query: { url?, limit? 1..200 } }`.
- `Route { tabRef, route: { pattern (glob <= 512), action: abort{errorReason?} | fulfill{status, headers?, body?, contentType?}
  | continue{setHeaders?, removeHeaders?} | delay{ms 0..10000}, times? } }` and `Unroute { tabRef, pattern? }`.

Bounds in serde + schemars, again on the desktop. Red-first: roundtrip, schema rejects out-of-range / unknown keys.

### Host (`crates/goat2-host-screen`)

- `TabMethod::{OpenWithProfile, WaitForFunction, WaitForDownload, Pdf, ExportHar, Route, Unroute}` routed from
  `open_tab` (when profileId/incognito present), `tab_wait_for_function`, `wait_for` with `download` (args.rs:311 no
  longer refuses), `tab_pdf`, `tab_export_har`, `tab_route`, `tab_unroute`. Arg parsing in a NEW
  `screen/tabs/leapfrog_args.rs`; tabs.rs gets match arms only.
- waitForFunction: the same `is_blocked_cookie_evaluate_expression` guard as evaluate (`redaction_refused`, nothing sent).
- route: refuses `blocked_host` when the pattern's literal host is an IdP/payment host
  (`goat2_host_secrets::blocked_hosts::is_blocked_host`); records the tab in `Bindings.routed_tabs`; the supervisor sends
  `unroute {}` to every routed tab after every cell (ok, error, timeout, stop: same two places as the emulation reset,
  routes first).
- pdf: the desktop answers base64 (<= 4 MiB); the host writes it to a per-thread temp folder
  (`<tmp>/goat2-screen-pdf/<thread hash>/<cell>-<call>.pdf`, 0600, newest 16 kept) and returns `{ path, bytes, pages }`.
- annotatedScreenshot: host-side. `observe({ screenshot: true, annotate: true })` (full mode, never diff, no fullPage)
  captures through the desktop's redacting `capturePng` like every screenshot, then draws numbered boxes for the
  elements with on-screen bounds (numbers = that observation's `[N]`, so `tab.click(N)` works) with the `image` crate
  and stores the new PNG. The raw agent lease is never used.
- relay.rs, fallback.rs (browser helper: `unsupported_op`), supervisor step names, app_port tab method list.

### Cell prelude (`crates/goat2-screen-cell/src/prelude.js`)

- `getByText(text, {exact?})`, `getByLabel(text, {exact?})`, `getByPlaceholder(text, {exact?})`, `getByTestId(id)` on the
  tab and on every locator (chainable), resolved by the existing read-only DOM chain evaluator (new step kinds).
- `tab.waitForFunction(expr, {timeoutMs?, pollingMs?})`, `tab.waitFor({ download: true | { filename?, url? } })`,
  `tab.pdf(o?)`, `tab.annotatedScreenshot()`, `tab.exportHar(o?)`, `tab.route(pattern, spec)`, `tab.unroute(pattern?)`,
  `screen.openTab({ url, profileId?, incognito? })`, all with `__only` key checks.

### Desktop (`apps/desktop`, every TS file <= 1000 lines)

New files: `screen/ScreenTabLeapfrog.ts` (op parsing + serve functions), `preview/automation/AutomationLeapfrogActions.ts`
(port methods), `preview/automation/AutomationRoutes.ts` (route keeper), `preview/automation/AutomationHar.ts` (HAR 1.2
builder). One-line hooks in `ScreenTabOps.ts` (op sets + one delegating case), `AutomationPorts.ts` (the keeper the
emulation keeper already uses drops/clears routes at the same points), `ScreenRelay.ts` (open_with_profile).

- waitForFunction: `Runtime.evaluate` on the tab's own session with `throwOnSideEffect: true` (V8 refuses any
  side effect, so it is read-only by construction), `returnByValue`, polled until truthy; refused `redaction_refused`
  while the page is fenced by a secret fill; the value passes the masking session.
- waitFor download: the download manager's records for the tab's guest (agent tabs save headless); each download
  satisfies one wait; returns `{ filename, path, bytes, mimeType, state, url (scrubbed) }` (path <= 4096 chars).
- openTab profile: the agent-tab open message carries profileId (incognito -> "incognito"), the renderer opens the tab
  in that profile (`openGoat2BrowserTab(..., profileId)` already exists), the egress check is unchanged.
- pdf: `Page.printToPDF` on the tab's own session (no header/footer, no tagged PDF, no outline) after the fence check;
  refused `devtools_open`; the extracted text (`InlinePdfRead.extractInlinePdfText`) and the raw bytes are checked
  against the masking session, and any page secret refuses `redaction_refused`; > 4 MiB refuses `image_too_large`.
- exportHar: HAR 1.2 built only from the #4816 recorder's already scrubbed entries (no query values, safe header values
  only, every other header `[redacted]`, no cookies, no bodies), then the masking session.
- route: `Fetch.enable` on the tab's own debugger session (target-scoped; never `session.webRequest`), Request stage,
  newest matching route wins, blocked IdP/payment hosts always continue untouched, no URL rewriting (egress and the
  SOCKS5/DNS checks stay in front of every continued request), no credential headers set (cookie, authorization,
  proxy-authorization, host), no set-cookie in fulfilled responses. Fail-open: any handler error continues the request;
  `unroute`, the cell end (host), a person taking the tab, guest replacement, close, devtools, debugger detach, port
  dispose and a 10-minute desktop TTL all continue every paused request and `Fetch.disable`.

### Docs

MCP catalog tab topic + core interface line, builtin browser skill line, `references/sites.md`.

## Checks

`cargo test` on contracts, host-screen, screen-cell, mcp-catalog, host-skills; clippy `-D warnings`; `cargo fmt --check`;
desktop `node --test` + `pnpm typecheck`; web typecheck; `pnpm check:ratchets`; `scripts/v1-lift.py --check`;
`node scripts/check-discipline.ts origin/goat2 HEAD`.

## Status

- P: this file.
