# 2026-12-09 GOAT browser E2E: tab.emulate, tab.network, tab.wsFrames, tab.analyze, matrix runner

Branch `goat2_goat-browser-e2e` from `origin/goat2` d55dda133d (includes #4794 demo presets + `e2e:ui`).
Owner directive 2026-12-09 plus the owner enhancement the same day (site analysis and packet inspection).

## Goal

Agents drive Playwright-grade checks through GOAT's built-in browser (`goat_screen_run`, `screen.tab()`) against
the #4794 demo presets and against a live isolated scratch host: emulate viewport, theme, reduced motion and network;
read structured HTTP and WebSocket traffic; get a one-call site analysis; run a light/dark x desktop/mobile matrix
with a machine-readable verdict and screenshot bundle.

GOAT 1 has none of this (no `setDeviceMetricsOverride`, `emulateNetworkConditions` or WebSocket frame capture in
`packages/v1`), so nothing is lifted.

## Plan

### 1. Contract (`crates/goat2-contracts/src/screen_relay.rs`)

New `ScreenTabRequest` variants, added to `KNOWN_OPS` (older desktops answer `unsupported_op`):

- `Emulate { tab_ref, viewport?: {width 200..4096, height 200..4096, deviceScaleFactor? 0.5..4, isMobile?, hasTouch?},
  colorScheme?: light|dark|no-preference, reducedMotion?: reduce|no-preference, offline?: bool, latencyMs? 0..10000,
  reset?: bool }`. `reset: true` cannot be combined with any other field. At least one field required.
- `Network { tab_ref, url? (substring, <=512), method?, status? (100..599), resourceType?, failedOnly?, includeBody?,
  limit? 1..200 }`.
- `WsFrames { tab_ref, url?, direction?: sent|received, limit? 1..200 }`.
- `Analyze { tab_ref }`.

Validation in the contract types (serde + schemars bounds) and again on the desktop (defense in depth).
Red-first: roundtrip + schema rejects out-of-range, `reset` + other fields, unknown keys.

### 2. Host code mode (`crates/goat2-host-screen`)

- `TabMethod::{Emulate, Network, WsFrames, Analyze}` routed from `tab_emulate`, `tab_network`, `tab_ws_frames`,
  `tab_analyze`. Only Emulate is effecting. Arg parsing in a NEW file `screen/tabs/inspect_args.rs` (tabs.rs is
  already over 1000 lines); tabs.rs gets only the match arms.
- `relay.rs`, `browser_helper/fallback.rs`, `supervisor.rs` op names, `app_port.rs` tab method list updated.
  The browser helper (Chrome) backend answers `unsupported_op` for the four new ops; the desktop backend serves them.
- `crates/goat2-screen-cell/src/prelude.js`: `tab.emulate(o)`, `tab.network(o?)`, `tab.wsFrames(o?)`,
  `tab.analyze()`, with `__only` key checks; method list updated. MCP catalog tab topic documents them.
- Red-first unit tests in `tabs/tests.rs` (routing, arg refusals with nothing sent, request shape).

### 3. Desktop

New files, minimal hooks:

- `apps/desktop/src/screen/ScreenTabEmulate.ts`: parse/validate, merge state, build the CDP call plan
  (`Emulation.setDeviceMetricsOverride` / `clearDeviceMetricsOverride`, `Emulation.setTouchEmulationEnabled`,
  `Emulation.setEmulatedMedia` with the full feature list, `Network.emulateNetworkConditions`), the reset plan,
  and `serveEmulateOp`. `setEmulatedMedia` replaces every feature, so each plan re-sends the preview tab's own
  `prefers-color-scheme` (the browser pane's theme toggle, `ControlSession.sendColorScheme`) unless the agent
  overrides it, and reset restores it instead of clearing it.
- `apps/desktop/src/screen/ScreenTabInspect.ts`: `NetworkRecorder` (pure; fed CDP `Network.*` events): ring of
  200 HTTP entries and 200 WS frames per tab, 512 tracked in-flight requests, header maps capped (32 headers,
  1 KB each), WS payload preview 256 chars, body preview 2 KB fetched on demand (`Network.getResponseBody`, text
  mime only). Redaction: sensitive headers (authorization, proxy-authorization, cookie, set-cookie, x-api-key,
  x-auth-token, x-csrf-token, x-xsrf-token, plus any name matching token|secret|session|auth|key|password) become
  `[redacted]`; URL query values and body/payload text pass the same bearer/JWT/`token=`/api-key scrubbers and
  then the thread's masking session (page secret values). Also `buildSiteAnalysis` and the fixed in-page probe
  (performance timing, DOM/frame counts, localStorage/sessionStorage KEY names only, capped at 64 each).
- Port methods on `AutomationPort` (`emulateTab`, `networkLog`, `wsFrames`, `analyzeTab`) implemented in a NEW
  `apps/desktop/src/preview/automation/AutomationInspectActions.ts` (uses `ctx.live` / `ctx.effect` receipts,
  the secret fence and masking session like `evaluate`).
- Hooks in `AutomationPorts.ts`: the logs collector's existing `onEvent` forwards `Network.*` events to the
  tab's recorder (one line); the tab record carries `emulation`; `emit` resets emulation through the raw session
  when the controller leaves `agent` (local takeover, remote takeover), `keepTab` resets before handing the tab to
  the person, close/guest replacement drop the state, `dispose` resets every emulated tab.
- `ScreenTabOps.ts`: four ops in EFFECTING/READ sets and four `case` lines.
- Not touched: `ScreenLiveControl.ts`, `ScreenTabExtras.ts` (P3-09), `apps/web/src/onboarding`, `planned`,
  `v1/seam/goat2/pullRequests*`.

Security (fail closed):

- network/wsFrames/analyze refuse `redaction_refused` while the tab's current origin is fenced by
  fillSecret/fillLogin/fillCard (same check as evaluate) and when the masking session refuses.
- No body is read unless `includeBody: true`; never for requests that carried a sensitive header or a
  sensitive-looking body (password/otp field names); never for non-text mime.
- Replies capped well under `WS_MAX_CLIENT_MESSAGE_BYTES` (the relay's maxReplyBytes check, as fetch does).
- Emulate is lease-gated: controller must be `agent` (refuses `user_in_control`), and is never applied while a
  JS dialog holds the renderer (same rule as focus emulation).

Red-first tests (node:test, like the existing ScreenTab*.test.ts): plan building, merge, reset restores the preview
color scheme, reset on takeover/keep/dispose against a fake session, header/query/body/WS redaction, fence
refusal, ring caps, reply size cap.

### 4. Matrix runner (`apps/web`)

- `apps/web/e2e/matrix/matrix.ts`: one shared matrix definition (theme light/dark x viewport desktop 1280x800 /
  mobile 390x844 x scenes: #4794 presets `?fake=1`, `demo=fleet-rows`, `demo=phones`, `demo=lan`) and checks
  (no console errors, no failed requests, root error boundary absent, key landmark visible).
- `apps/web/e2e/goat-browser-matrix.spec.ts` runs it under Playwright (`pnpm --filter @goat2/web e2e:matrix`),
  `--base-url` / `GOAT2_E2E_BASE_URL` targets a live scratch host instead of the vite fake host.
- `scripts/goat-browser-e2e.ts`: drives the same matrix and writes `verdict.json` (per cell: pass/fail, console
  errors, failed HTTP/WS requests, DOM summary, screenshot path) plus PNGs into one evidence folder for
  `scripts/pr-evidence-upload.sh`; `--goat-cell` prints the equivalent `goat_screen_run` cell (tab.emulate +
  tab.network + tab.analyze + screenshot per matrix cell) so an agent runs the identical matrix in GOAT's browser.
- Docs: `apps/web/README.md` section, browser skill note.

## A-Gate round 1 (Grok 4.7 xhigh): no P0, four P1 folded

1. Emulation lifecycle. Reset is not hooked on emit, keep or per-client dispose (an incidental click flips the
   controller and back; keep does not hand the tab over; a port is per client while the tab survives reconnect).
   Now: emulation is cell-scoped. The host records every tab a cell emulated (`Bindings`) and sends
   `emulate {reset: true}` after the cell ends on every path (ok, error, timeout). The desktop keeps a safety net:
   explicit human takeover (local explicit or remote) and port destruction reset, guest replacement and close only
   drop the bookkeeping. Every Emulation/Network command runs with the focus-emulation dialog rule (skipped while a
   JS dialog is open, retried when it closes, bounded by a timeout).
   Media: `ControlSession.sendColorScheme` replaces the whole feature list, so emulated media lives in one
   per-guest registry that both the preview theme and the agent's emulation compose through (agent override wins
   while active; preview "system" stays `""`).
2. Network privacy. The collector enables Network with zero body/post buffers on purpose (GOAT 1 never returns
   bodies or headers), so body previews are out of this slice and `includeBody` is removed from the contract.
   URLs go through `scrubLogUrl` (no userinfo, query values or fragment); the url filter matches only the scrubbed
   url. Header values come from an allowlist (content-type, content-length, content-encoding, cache-control,
   access-control-allow-origin, server); other headers are listed by name only. WebSocket payload previews (256
   chars) pass the masking session plus key-based JSON redaction and bearer/JWT scrubbing. analyze reads timing,
   DOM/frame counts and storage key names in an isolated world, never resource-timing URLs, and the result goes
   through the masking session like evaluate.
3. Layering. The recorder and every debugger call live in `apps/desktop/src/preview/automation` (new
   `AutomationNetworkRecorder.ts`, `AutomationEmulation.ts`) next to the log collector, using `session.send`
   (never the lease allowlist). `apps/desktop/src/screen/ScreenTabEmulate.ts` keeps request validation, the pure
   CDP plan and `serveEmulateOp`; `ScreenTabInspect.ts` validates network/ws/analyze requests and builds the
   endpoint grouping from redacted entries.
4. Matrix runner. `playwright.config.ts` reads `GOAT2_E2E_BASE_URL` (no vite server when set). Scenes carry
   `fakeOnly`; a live host runs only live-safe scenes. The `--goat-cell` output is unit-tested against the real
   tab method names; driving it in GOAT's browser needs a desktop build with this change (listed as NOT RUN if not
   possible on this machine).

P2 folded: network/ws replies trimmed to the cell's return budget on the host; exhaustive matches in relay.rs and
fallback.rs; screenCellRow titles. Viewport minimum is 100 px (contract), not 200.

## Checks

`cargo test -p goat2-contracts -p goat2-host-screen -p goat2-screen-cell -p goat2-host-mcp-catalog`, clippy
`-D warnings`, `cargo fmt --check`, desktop node tests for the touched screen/automation files,
`pnpm -r typecheck` (desktop, web), `pnpm check:ratchets`, `scripts/v1-lift.py --check`,
`node scripts/check-discipline.ts origin/goat2 HEAD`, the matrix spec on the fake host.

## Status

- P: this file. A: Grok 4.7 xhigh round 1, four P1 folded (above).
- B: built as planned, with these choices made while building:
  - `preview/EmulatedMedia.ts` (no imports) holds the per-guest media registry, because `ControlSession.ts` loads with
    the subsystems and `startupImportGraph.test.ts` keeps `ScreenTabVerify.ts` out of that chunk; `ScreenTabEmulate.ts`
    therefore has only type imports. Reduced motion is sent only while the agent sets it, so the preview's own
    theme send is unchanged once the agent is gone.
  - Inspect replies are masked per entry (cross-field masking within an entry, url last, a separator between
    entries): joined across entries, a scrubbed `?session=` followed by the next field read as `session=<value>`.
  - The browser test port methods live in `AutomationInspectPort` (`AutomationPort` extends it) to keep
    `AutomationPort.ts` under the 1000-line budget.
  - The matrix's fleet-rows scene expects different text per viewport: at 390 px the Computers card collapses to
    "2 of 2 online" and lists no machine names.
- C: checks below. C-Gate round 1 (Grok 4.7 xhigh): no P0, two P1 and one P2, folded:
  - P1 WebSocket previews: the old JSON key rewrite cut values at the first space or comma, so nested objects and
    arrays under a sensitive key kept their secrets. Now a JSON payload (up to 64 KB) is parsed and every value under
    a sensitive key is replaced at any depth; other text is cut right after its first sensitive key; then pairs,
    bearer/basic, JWT and the secret-redaction ruleset run as before.
  - P1 emulation surviving a stop or a dialog: the cell-end reset moved from `child.rs` into the supervisor, after
    the `select!` (every ended cell, `Supervisor::cancel` included) and, detached, in the cancel branch (the race where
    the cancel wins). A reset never fails on a JS dialog any more: the desktop starts a deferred clear (it waits for
    `Page.javascriptDialogClosed`) and answers `clearPending: true` at once.
  - P2 takeover bookkeeping: the desktop marks a tab `emulationMustClear` and drops its emulation record only once
    the clear landed; every later state event retries (debugger busy, a dialog that outlived the wait).
  - Red proofs: the old `redactPreview` fails the new preview cases; without the post-`select!` reset the stop test
    fails; with the old drop-before-clear the retry test fails. The detached cancel-branch reset has no
    deterministic test (a stop through `Supervisor::cancel` ends the cell on the normal path).
  - C-Gate round 2 (final): every round-1 finding fixed, no new P0/P1.
- D: PR opened against `goat2` (fast CI is the merge gate; merging is the landing desk's call).

## Verification (2026-12-09, lidge, Linux)

- `cargo test -p goat2-contracts --lib screen_relay`: 6 passed (3 new). Generated `packages/contracts-rs` blessed;
  `--test generated` 6 passed.
- `cargo test -p goat2-host-screen`: 335 passed (4 new, incl. the stop reset). Red proof: with the end-of-cell
  reset line removed, the reset test failed (two emulate calls seen, no reset).
- `cargo test -p goat2-host-mcp-catalog -p goat2-host-skills`: all passed (core API stays under 2400 B).
- `cargo check --workspace --all-targets` clean; `cargo clippy` on the five touched crates `-D warnings` clean;
  `cargo fmt --all --check` clean.
- Desktop: `node --test "src/**/*.test.ts"` 1257 tests, 0 failed (6 new in `ScreenTabEmulateInspect.test.ts`). Red
  proofs: without the takeover reset hook the emulation test fails; without the fence check the secret-fill refusal
  test fails. `pnpm typecheck` clean.
- Web: `pnpm typecheck` clean; `vitest --project unit src/v1/seam/goat2/timeline/` 368 passed (one 5 s timeout in
  `timelineEmbeds.test.tsx` under parallel load, passing alone).
- Runner: `node --test scripts/goat-browser-e2e.test.ts` 4 passed (incl. the printed cell run against a fake screen).
  `node scripts/goat-browser-e2e.ts` on the vite fake host: PASS 16/16. `--base-url` against a separate vite server:
  PASS 4/4, no dev server started by Playwright, report url without query values.
- `pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check` 0 problems.

NOT RUN: tab.emulate / network / wsFrames / analyze inside a packaged GOAT desktop build driving a real Electron
guest (needs a dev app build with this change; this thread runs inside the installed app and must not replace it).
NOT RUN: `--base-url` against a real goat2-host scratch host (the live-mode wiring was proven against a separate
vite server).

