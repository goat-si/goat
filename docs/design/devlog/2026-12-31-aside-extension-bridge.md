# Aside through the browser extension, and a bridge that repairs itself

## Goal
A person who uses the Aside browser can connect it through the GOAT Browser Bridge extension as they
would connect Chrome. An agent reaches it with `engine: "aside"`. The bridge recovers from a lost
token file and from a locked Windows wrapper without a restart.

## Baseline & Audit Evidence
Baseline `c848569e7c` (2026-12-31).

- Observed: the installed Aside 2.0 (Chromium 160) has a `NativeMessagingHosts` folder in
  `~/Library/Application Support/Aside`, and it starts a native host registered in its data folder.
- Observed in scratch headless profiles: Aside's User-Agent and brand list say only "Chromium". Its
  extension worker has `chrome.asideAccount`, `asideMiniPopup`, `asideNotification` and
  `asideOmnibox`. Google Chrome 159 has none of them.
- Read in code: `engine: "aside"` reached only the Aside CLI adapter, which is registered only with
  `GOAT2_BROWSER_ENGINE` (`crates/goat2-host-screen/src/screen/engines.rs:52`) and refuses a named
  open (`crates/goat2-host-screen/src/screen/engines/aside.rs:521`).
- Read in code: a claim used only the number in a `chrome:<profile>:<tab>` id
  (`crates/goat2-host-screen/src/screen/engines/chrome.rs:785`).
- Independent plan audit: GO-WITH-FIXES, all findings accepted.
- Two independent code reviews of `d56edb2a68`: GO-WITH-FIXES. The one P1 (a tab the Aside CLI opened
  was not checked again for consent) and the P2 findings are fixed, except the one under Open Gaps.

## Decisions
- A connected Aside is served by the Chrome engine with its exact profile key. The route stays
  "chrome", because later calls repeat the consent check only on that route.
- `engine: "aside"` passes the Chrome consent check first, also when the CLI adapter serves it. A tab
  the CLI opened by name carries that consent, and every later call checks it again.
- `engine: "chrome"` without a profile leaves Aside out, so connecting Aside changes nothing for a
  person with one Chrome profile.
- No store or development extension ID is built in. The store has not assigned one
  (`docs/chrome-extension/CWS_REVIEW_PACKET.md`). `--extension-id` stays the input (coordinator).
- `GOAT2_BROWSER_ENGINE=auto` stays the only opt-in for automatic routing (coordinator). It needs the
  Chrome consent for Aside too, its CLI included. Without consent, or when no single connected
  profile fits, the tab opens in the next engine and at last in GOAT browser.
- Automatic order: Aside, Chrome, Ego, GOAT browser. A connected Chrome comes before Aside while only
  Aside's CLI could serve it.
- The token file is checked every 15 seconds and restored when it is missing, a symlink or unreadable.
  A valid token of another host is left alone. A deleted `run` folder also loses the socket and still
  needs a restart.
- On Windows the new wrapper is copied beside the old one before the old one is renamed to
  `.old-<number>`. A failed swap moves it back. Uninstall removes what is left, and keeps the file that
  proves ownership while a program is still running, so a later uninstall can finish.
- An extension open checks the tab limit first. Before, the extension opened the tab and the host then
  refused it, so automatic routing opened the same page again elsewhere. A failure after the request
  was sent, a timeout included, now answers "unknown" and is never tried in another engine.
- When the browser refuses to create the tab, for example with every window closed, the extension says
  that nothing was opened and automatic routing goes on to the next engine.
- Consent is checked again after the readiness check, right before the open is sent, for a named engine
  too.
- A CLI engine's open that was killed for its deadline or its output answers "unknown". Before, it
  answered "unavailable", and automatic routing could open the page again in GOAT browser.
- Starting the person's own Chrome is not part of this work (coordinator).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/browser-w5a-1-aside-mv3-installer` | W5-A | Registration, detection, `engine: "aside"` | #8058, `3cc5356338` (2026-12-31) |
| `feat/browser-w5a-2-bridge-selfheal` | W5-A | Token repair, Windows replacement, routing | stacked on #8058 |

## Verification Proofs
First pull request (2026-12-31):

- Built extension and Rust broker with scratch profiles on macOS. Aside 2.0 connects as `aside`, Google
  Chrome 159 connects as `chrome`, and `open_tab` answers ok in both.
- `cargo test --locked -p goat2-host-screen --lib -- chrome_bridge engines tabs`: 355 passed, 2 failed.
  Both failures are in `shot_browser_tests` and compare `/var` with `/private/var`. They fail the
  same way at the baseline.
- `goat2-host-skills` 179 passed, `goat2-host-core` instructions 34 and prompt budget 3 passed,
  `goat2-host-ws` chrome_bridge 4 passed, `goat2-host-mcp-catalog` passed.
- Extension: typecheck, 150 tests and `lint:bundle` passed.
- NOT RUN: a real Windows or Linux browser.

Second pull request (2026-12-31):

- `cargo test --locked -p goat2-host-screen --lib -- chrome_bridge engines tabs`: 357 passed, and the
  same 2 `shot_browser_tests` failed.
- Without the tab limit check the new routing test fails: a ninth tab is opened.
- Two independent reviews of `03db824efe`: GO-WITH-FIXES. The one P1 (the tab limit) and all P2
  findings are fixed.
- A review of `3cfdbe18be`: no P0 or P1. Its findings on timeouts, refused tabs, late consent and a
  leftover temporary token file are fixed.
- Extension: typecheck, 154 tests and `lint:bundle` passed. The new test fails without the change.
- `goat2-host-ws` chrome_bridge: 4 passed.
- A review of `9b1c6f6bf1`: one P1 (the killed CLI open), found by reading and not reproduced with a real
  CLI. It and both P2 findings are fixed. Without the second consent check the new test fails.
- NOT RUN: a real browser with every window closed.
- NOT RUN: replacing a wrapper that is running on a real Windows machine.

## Open Gaps
- A profile that disconnects after it was chosen and before the open is sent answers "unknown", so the
  open stops there instead of moving to the next engine. Nothing is opened twice.
- A crash during a Windows install can leave a `.new-<number>` copy that only uninstall removes.
- The built-in extension ID, once the store assigns it.
- The `claimTab` type in `packages/contracts/src/screenTargetApi.ts` does not list "aside" yet.
