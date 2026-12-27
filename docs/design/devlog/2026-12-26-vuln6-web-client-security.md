# 2026-12-26: VULN-6 web and client security, carried onto goat2 (#7470)

- **Branch**: `fix/vuln6-web-client-security`, merged with `goat2` @ `2b747c0bf534` (previous head `170e5d870fa7`)
- **Class**: C4 (security, sandbox, auth gate)

## Decisions

- The one textual conflict was `ui/open-link` in `apps/web/src/slot-features/mcp-app/McpAppFrame.tsx`. This branch asks
  for consent and then called `window.open`. `goat2` (#7437) opens links through `window.goat2Desktop.openExternal`,
  because the desktop shell now denies every `window.open`. The resolution asks first, checks again that the frame is
  still the same one, then uses the bridge on desktop and `window.open` in a browser.
- The app is told the link opened only when the bridge says so. The one-confirmation-at-a-time guard is held until the
  bridge call settles.
- The other link openers on this branch go through `localApi`, which already uses the bridge, so they needed no change.

## Proof

- The desktop test in `McpAppFrame.security.test.tsx` fails when either side of the conflict is taken alone.
- Real Chromium, `goat2` against this branch, Light and Dark: an unsigned visit to a hosted
  `/popout/thread/<id>?host=<other origin>` contacted that origin before, and now shows the sign-in gate and sends it
  nothing. An MCP app link opened a tab at once before, and now asks first with Cancel focused.
- Independent review (`gpt-6.1-terra`, xhigh), two rounds. Round 1 rated the navigated-frame item below P1. Round 2
  compared it with `goat2`, lowered it to P2 and passed with 0 P0, 0 P1 and 0 regressions. The guard fix from round 2
  has a failing-first test and was not reviewed again.

## Open follow-ups (P2, not regressions)

- `McpAppFrame.tsx` and `BrowserDocumentFrame.tsx` stop a navigated frame on its second `load` event, so messages sent
  before that event are still accepted.
- `formatExternalLinkForConfirm` shortens long URLs in the confirmation, which can hide the end of the address.

NOT RUN: Rust tests and Clippy (the build preflight refuses this machine: no kache, no OpenSSL headers). The only file
changed under `crates/` is the generated `sandbox_lockdown.js`, compared byte for byte by `liveVisualShell.test.ts`.
