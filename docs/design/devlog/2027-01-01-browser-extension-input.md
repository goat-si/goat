# Background input and extension refusals

## Plan and audit

At `aee688e6c9e`, the reported Aside typing failure has no recorded refusal code. Exercise the
production Rust engine through `apps/chrome-extension/e2e/suites-person.ts` before changing dispatch.
Check three possibilities against the same fixture. A missing focus destination should also lose
ASCII. A text encoding problem should change Korean alone. A takeover should block later actions
and emit a yield. Check the DOM and the browser's selected tab and window independently of receipts.
GOAT 1 at `bd37d35b333b` routed focused guest text via CDP and used Electron for an unfocused guest
(`apps/desktop/src/preview/GuestInput.ts:4-20,434-445`). The extension has no Electron guest.

Keep profile selection after consent. At the baseline,
`crates/goat2-host-screen/src/screen/engines/chrome_family.rs:131-146` can distinguish an Aside-only
connection, but `screen/tabs/args.rs:200-202` tells the agent both are absent. Keep the public error
code and fix the guidance. Preserve the signed-in extension's default private-host refusal
(`apps/chrome-extension/src/urlGuard.ts:442-468`), explicit block precedence and metadata protections.
The host accepts plain loopback for local development (`screen/tabs/agent_url.rs:215-247`).
No automatic browser switch, new permission, or page-controlled text in recovery instructions.

Run scoped Rust, extension unit and real Chromium gates, formatting, lint, discipline and ratchets.
Review the exact head independently and publish for coordinator review without merging.

## Reproduction and decisions

Using Chrome for Testing 157.0.8103.78 on Linux, the nine suites in
`pnpm --filter @goat2/chrome-extension test:e2e` passed with additional assertions on the
production engine and MV3 bridge before changing dispatch. The background field accepted decomposed
Korean via an observed ref, ASCII, Enter, and Korean replacement. Select, checkbox, multiline
contenteditable, an offscreen button, screenshot, confirm, and prompt worked. This does not
reproduce a keyboard failure on macOS Aside. Keep the existing CDP text path and the secret checks.

A click that called `window.open` changed the selected window. Chromium emitted `Page.windowOpen`
with a user gesture on the driven tab, then created an active child. For a new tab in the same
window it reported the previously selected tab as the opener. The adapter now scopes the two
listeners to the input command and checks the child, previous tab, focus, control and elapsed time
before recovering. The same-window case requires the announced URL if Chromium names the previous
tab. A new popup loses focus without forcing any window to the front. Chromium owns initial
activation, so this checks restored focus at completion and cannot rule out a transient switch.

The broker-backed test reproduced the incorrect disconnection message. The relay now consults the
connected families only after an authorized request returns a connection refusal. The loopback test
failed on the old URL guard text. Only guidance changed, with explicit blocks and metadata still
covered by `apps/chrome-extension/src/__tests__/networkGuard.test.ts`.

The additional shared-input probe on the same base produced interleaved text for four targeted
appends and no mismatch flag for an uppercase formatter. Both were reported to the shared-input
owner. A separate patch with the two assertions was delivered to the coordinator for the combined
build. The 30 successive ordinary replacements remain in this branch and check the DOM each time.

## Verification

- A one-off Rust test opened the identical `apps/chrome-extension/e2e/controls.html` via
  `direct_cdp::test_support::Server`. The builtin browser accepted the same Korean and ASCII text,
  Enter, replacement, select, checkbox, editor, scrolling and screenshot, all 30 replacements,
  opening a tab and popup, and answering confirm and prompt. Both that test and the permanent host
  guidance test passed in one run. The one-off test was removed.
- A separate one-off adapter check passed 10 cases including hand-back to a person, unrelated
  opener, changed selection, moved or closed previous tab, an unfocused browser and a rejected
  dispatch. Event listeners were removed in every case.
- NOT RUN: macOS Chrome and Aside with a native Korean input method. The Chromium checks exercise
  committed Hangul through CDP, including decomposed input. Native composition and any momentary
  OS activation need the coordinator's combined-branch check.

## Mixed forms and synchronous dialogs

The coordinator reported three fast failures on a Selenium form with a password and a separate
dialog stall. A local MV3 probe reproduced four failures. With a password elsewhere on the page,
`evaluate("1+1")`, `set_value` of an empty textarea and `select` by label returned
`unknown/lost_channel` in 24–26 ms. The initial sensitive-surface check classified all three
as unscoped scripts. The dialog page used a synchronous confirm in evaluate. It held the operation
lock to the deadline, leaving the answer refused as unavailable.

- Permit only literal numeric arithmetic beside unrelated secrets. Only hash-matched local catalog
  copies of the two control scripts get the target check, in the same isolated-world call as the
  edit. Arbitrary expressions, unverified targets, credential fields, payment and authorization
  pages retain the existing guards. An incomplete inspection refuses the scoped call.
- Race evaluation and its redaction reads with the pending modal. Report only type and sequence,
  withhold the interrupted result, and let the next call answer. The first repair still took 3 s
  when the thread held other same-origin tabs. Script accounting sent history reads to the paused
  extension tab. Attached tabs already refuse secret fills, so retain a conservative fence for the
  whole tab without querying history. With the same four-tab probe the results were 2 in 23 ms,
  successful textarea and select in 79 and 84 ms, pending dialog in 18 ms, and successful accept.
- A separate Chromium focus probe returned the original foreground after 15 new tabs and eight popups.
  The standalone real-broker suite includes both paths. The fixture read in
  `apps/chrome-extension/e2e/fixtures.ts` serves HTML to Chromium. Its assertions use the DOM
  and browser state, hence the one source-oracle exception.
- `cargo test --locked -p goat2-host-screen --lib` with filters for extension routing and guidance,
  agent URLs, external tabs, evaluation, fills, extra operations, input and popups passed 94 tests
  with zero failures or ignores. The real extension harness passed all nine suites, including the
  mixed-form DOM checks and a synchronous modal followed by a separate accept within the call budgets.

A repeat run on `06b17c21ee` failed in the extension popup test helper. In 30 popup opens,
the original ready check returned the initial blank document once, a loading or interactive
extension document 19 times, and the complete extension page 10 times. After checking the
requested URL and ready state together, all 30 probes found the complete extension page with
its runtime API available.

## Review follow-up

Review of `7745e6d50a` identified another wait during the public API's pre-dialog status
refresh. The MV3 chain evaluate, status, accept reproduced a 3002 ms wait on the four-second
budget. Racing history with the modal reduced status to 1 ms and the answer took 30 ms.
A redaction marker is never a verified URL. A one-off `screen::tabs::call` test on the
builtin browser also opened the page, ran a synchronous confirm, checked that the message
was withheld, accepted the dialog and observed the resulting title.

The review also found that a replaced select lost its readback. A fixture that immediately
replaces the list went from `lost_channel` to a successful selection. The guarded script now
leaves the read-only kept phase to the catalog's pinned replacement check. A second 13-case
adapter probe included switches away and back to the child tab and window. Both cancel
restoration. Private non-loopback refusals now mention only the explicit allowlist.

## Current-page authorization and shared input integration

Review of `19fd0af88e` raised the case where the top page changed before the modal opened.
With a protected sign-in URL on the tab, the test received a dispatched answer. The browser now
checks the current tab and the available dialog location against the host policy, tier A and
person-only pages internally. The test covers sign-in, payment, a password vault and a user block,
then the permitted answer. The page-wide sensitive-input check includes unfocused selects.

In a local test snapshot with `06eaad7564ce`, the first targeted typing on a form containing
a password failed because the new caret operation was an unscoped script. Scope only the
catalogued caret and readback steps alongside the existing control calls. Rebuilding both
the extension catalog and the driver passed nine suites twice. The second run required
four ordered ten-character appends, 30 exact readbacks with `matches: true` and an uppercase
formatter with `matches: false`. The shared-input code and extra assertions are outside the
standalone branch. The coordinator received the assertion patch.
