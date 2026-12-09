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


## A-Gate round 1 (Grok 4.7 xhigh): 1 P0, 4 P1, 2 P2, all folded

1. P0 profiles: the agent-tab open message and the renderer's handler carried no profile, so a profile tab would have
   loaded in the person's default partition. Now `openAgentTab` validates the profile before anything opens (unwired
   desktop: `method_not_allowed`; a named profile whose partition is not already registered: `params_not_allowed`, so
   an agent never creates a persistent profile), the renderer opens the guest on `about:blank` with the profile id
   (`Goat2BrowserHost.handleAgentTab` -> `openGoat2BrowserTab(..., profileId)`), Manager reads the guest's real
   partition back (`BrowserSession.partitionOfSession`) and only an exact match (`resolvePartitionScope`; incognito: an
   in-memory partition) navigates to the agent's url. Anything else closes the tab before the page loads. The host never
   falls back from `open_with_profile` to `open`.
2. P1 route blocklist and egress: the host refuses a literal-host pattern that fails `evaluate_passkey_rp_id` (every IdP
   and payment host, path-scoped ones such as github.com included, and their parent domains); the desktop continues
   every paused request whose host is on the passkey blocklist untouched. Header rules cover the recorder's sensitive
   name set (token, secret, auth, session, cookie, api key, csrf, ...) plus credential and transport headers. Every
   continue re-runs `checkAgentEgressUrlWithDns` and fails a denied request with BlockedByClient; urls are never rewritten.
3. P1 route fail-open: the host clear (`reset_cell_routes`, before the emulation reset, in both supervisor paths) is
   tried twice; the desktop expires routes at the cell's own deadline + 1 s (so a lost clear or a dead host never
   reaches the next cell), clears on a real takeover (not an incidental click) and on DevTools, retries a failed clear
   on every state event, drops routes without rebinding on a new guest, close or debugger detach, and continues every
   held request before `Fetch.disable`. A disposed port clears its thread's routes.
4. P1 secret outputs: waitForFunction runs evaluate's sequence (origin gate, fence, secret refresh, same-origin taint,
   post-checks, `maskAndAdmitJsonValue`) with `throwOnSideEffect`. pdf checks before printing: page text, form values
   (not passwords) and open shadow roots against the masking session and the redaction ruleset, and refuses on a
   cross-origin sign-in or payment frame; it re-checks the fence after printing. exportHar refuses on a fenced page.
   Download waits match only downloads the tab started after the agent's latest action, each answering one wait.
5. P1 wire compatibility: `annotate` is host-only (never sent; the desktop's observe stays closed); download waits are
   their own op; `OpenWithProfile` requires exactly one of profileId / incognito.
6. P2: PDFs live in an owner-only per-thread temp folder, newest 16 kept, so a later shell step can read them; they are
   not deleted at cell end (the cell's answer is the path). GOAT 1 lift: v1 has no route/pdf/HAR; its download contract
   (one download after the latest input) and profile ids (only existing ones) are what this slice follows.
7. P3: the core API stays under 2,400 B (2,395 B): waitForFunction, pdf, route and unroute are in the core line; the
   locators, annotatedScreenshot and exportHar are in the tab topic, like getByRole and locator.

## Build notes

- `verify({ download })` is a short download check (the prelude verifies with 250 ms), no longer refused.
- `waitForFunction` taints the document like `evaluate`: a secret fill on a page it read is refused afterwards.
- `refreshSecrets` moved to `preview/automation/AutomationSecretRefresh.ts` (shared by evaluate, waitForFunction and pdf).
- The passkey blocklist module is loaded lazily by the route keeper (`startupImportGraph.test.ts` keeps it out of the
  startup and subsystem chunks); a blocklist that cannot load fails closed (untouchable).
- Line budgets: `AutomationPorts.ts` 998, `ScreenTabOps.ts` 997, `AutomationActions.ts` 978, `AutomationPort.ts` 995.

## C-Gate round 1 (Grok 4.7 xhigh): no P0, four P1, folded

1. P1 route parent domains: a wildcard route could reach google.com (above accounts.google.com). The desktop passthrough
   now uses the passkey blocklist with parent domains (`findBlockedPasskeyRule(host, true)`). Red: with `false` the test fails.
2. P1 every release through egress: clear, drop, the overflow and untouchable branches and a spent last route used to
   continue or disable directly. Now every paused request is a held entry with one claimant; the only way a request goes
   on is the egress-checked release (continue, or fail with BlockedByClient); an answer that does not land returns the
   entry for a retry and starts a fail-open clear; `Fetch.disable` runs only once every held request is answered, and a
   clear that cannot finish retries (every 500 ms, 40 times, plus every state event and the deadline expiry). A spent
   last route clears the tab. Red: releasing cleared requests without the egress check fails the clear-path test.
3. P1 header rewrite: Origin and Referer joined the forbidden list, and removals follow the same rule as sets (no
   removing Origin, Referer, Sec-* or credential headers), in the contract, the desktop check and the docs.
4. P1 PDF: the pre-print check now reads every string of the page's DOM snapshot (text, attributes, field values,
   closed shadow roots, same-process frames) and refuses any frame from another origin (its content prints but cannot
   be checked); the printed text, where the PDF's streams can be read, is checked again before the bytes leave.
5. P2 folded: incognito accepts only the exact hashed in-memory partition; aria-labelledby labels are joined like an
   accessible name; download waits are fenced and match only downloads started after the latest action (no look-back);
   the helper backend refuses `open_with_profile` before spawning (a profile tab never falls back to the helper). Not
   changed: getByText/getByLabel search light DOM descendants of the chain like the existing role/CSS steps.

## Status

- P: this file. A: Grok 4.7 xhigh round 1 (above), all findings folded.
- B: built as planned plus the A-Gate changes (contract 68c62c2705, host + prelude d7dd9badb7, desktop 792a0c16f8, docs
  b962c4070f, gates 95fbd30c4e).
- C: checks below; C-Gate (Grok 4.7 xhigh) round 1: four P1 folded (above). Round 2 (final): no P0/P1; P2 folded:
  drop() disables Fetch only after its drain answered every held request, and a route added while a clear is pending
  finishes that clear on the same session first. P2 left on purpose: a PDF whose streams the extractor cannot read
  (Chromium writes CID-font text) is not withheld for that alone; the pre-print DOM and frame check is the guard, and
  readable printed text is checked again. getByText/getByLabel search light-DOM descendants like the role/CSS steps.
- D: PR against goat2 with ui-screenshot-waived (agent and screen API only; the one web change passes a field through).

## Verification (2026-12-09, lidge, Linux)

- `cargo test -p goat2-contracts`: lib screen_relay 9 passed (3 new: Browser 4.1 roundtrip, out-of-bounds and unsafe values,
  incognito mapping); `--test generated` and `--test p3s_screen_relay` pass; packages/contracts-rs blessed.
- `cargo test -p goat2-contracts -p goat2-host-screen -p goat2-screen-cell -p goat2-host-mcp-catalog -p goat2-host-skills`:
  1308 passed, 0 failed on 1a43509a13 (host-screen: 9 cell tests in tabs/leapfrog_tests.rs incl. the helper profile
  refusal, 3 annotate unit tests).
- `cargo test -p goat2-screen-cell`, `-p goat2-host-mcp-catalog -p goat2-host-skills`, `-p goat2-host-mcp screen`: pass.
  Two parity tests (`review_regressions::legacy_shaped_invalid_targets_never_read_or_send`,
  `mcp::tests::goat_screen_run_metadata_and_screen_target_api_parity`) were already red on goat2 since #4816 (their
  method lists lacked emulate/network/wsFrames/analyze); both lists now carry #4816's and this slice's methods.
- `cargo clippy -p goat2-contracts -p goat2-host-screen -p goat2-screen-cell -p goat2-host-mcp-catalog -p goat2-host-skills
  -p goat2-host-mcp --all-targets -- -D warnings` clean; `cargo fmt --all --check` clean.
- Desktop: `tsc -p tsconfig.json` clean; `node --test "src/**/*.test.ts"` exit 0 (8 new in
  `src/screen/ScreenTabLeapfrog.test.ts`, stable over 3 runs); `startupImportGraph.test.ts` passes (blocklist loaded lazily).
- Web `pnpm typecheck` clean; `pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts <merge-base> HEAD` 0 findings.
- Red proofs (each mutation reverted afterwards): without the supervisor's `reset_cell_routes` both host route tests fail
  (cell end; error and stop); without the keeper's takeover `afterState` the desktop unroute/takeover/deadline test fails;
  without the partition match the profile test fails (the page loads in the default profile); without the fence check the
  waitForFunction test fails; without the IdP passthrough the route test fails. Before the held-set fix the unroute test
  failed with the held request answered twice.

NOT RUN: Browser 4.1 calls inside a packaged GOAT desktop build driving a real Electron guest (CDP Fetch, printToPDF,
throwOnSideEffect, download records, partition readback against real webviews): needs a dev app build with this change;
this thread runs inside the installed app and must not replace it. NOT RUN: the cross-platform full CI lane (dispatched by
the landing desk on the goat2 tip, never per PR).
