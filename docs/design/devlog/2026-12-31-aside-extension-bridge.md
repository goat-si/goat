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
- `GOAT2_BROWSER_ENGINE=auto` stays the only opt-in for automatic routing (coordinator).
- Starting the person's own Chrome is not part of this work (coordinator).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/browser-w5a-1-aside-mv3-installer` | W5-A | Registration, detection, `engine: "aside"` | in progress |
| `feat/browser-w5a-2-bridge-selfheal` | W5-A | Token repair, Windows replacement, routing | not started |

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

## Open Gaps
- The built-in extension ID, once the store assigns it.
- With `GOAT2_BROWSER_ENGINE=auto` or `aside`, an open that names no engine still reaches the Aside CLI
  without a consent check, as at the baseline. The second pull request closes this.
- The `claimTab` type in `packages/contracts/src/screenTargetApi.ts` does not list "aside" yet.
