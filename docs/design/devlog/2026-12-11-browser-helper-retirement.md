# Browser helper retirement (Node Exit)

## Goal

Make the Rust DirectCDP backend (`crates/goat2-host-screen/src/direct_cdp/`) the default for headless agent browser
sessions, close the parity gaps that keep the Node daemon `apps/browser-helper` alive, and write down every remaining
caller of the helper with the order in which they go, so the helper can be deleted once nothing needs it.

## Baseline & audit evidence

- Baseline: `origin/goat2` `e47d2d89f24` (2026-12-11), after #5099 (DirectCDP tab port), #5114 (Linux AppArmor +
  headless shell popup switch) and #5130 (Windows 11: whole-tree kill, light default media, restricted-port test fix).
- Branch `goat2_node-exit-direct-cdp-default`.
- Routing (observed in code): `FallbackTabPort::send_with_upload_roots`
  (`crates/goat2-host-screen/src/screen/browser_helper/fallback.rs:446`) sends a tab call to the Electron desktop relay
  whenever one is attached and to the headless backend (Node helper or DirectCDP) only when none is. Tabs remember their
  backend, so a desktop tab never falls back to the headless browser.

### Attached user tabs and managed popups

Neither touches `apps/browser-helper` today:

- Tabs a person has open in the GOAT window (the ones an agent claims) and the window's managed popups
  (`apps/desktop/src/preview/PopupLifecycle.ts`, `apps/desktop/src/preview/automation/AutomationPopupBridge.ts`) live in
  Electron and are driven over the desktop relay. They are not a deletion blocker and need no Rust CDP port.
- The helper itself only launches its own Chromium (`apps/browser-helper/src/pageAdapter.ts:991` `chromium.launch`);
  nothing attaches to a person's browser.
- What the helper calls "managed popups" is headless popup adoption: a `window.open` from an agent tab becomes tab
  `<rootOpener>:popup:<n>` (`apps/browser-helper/src/tabPopups.ts`, `tabManager.ts` `registerPopupPage`). DirectCDP
  blocked new web contents at the baseline; this branch ports adoption (`direct_cdp/popup.rs`).

### Op parity (headless tabs)

| Op | Node helper | DirectCDP at baseline | DirectCDP on this branch |
|---|---|---|---|
| open, close, navigate, history, reload, status, claim, keep, observe, read_page, screenshot (png), click, hover, type_text, press_key, scroll, set_value, drag, select, select_text, wait_for, verify_state, evaluate, dialog, emulate, clear_storage, list_tabs, select_tab, receipt | served | served | served |
| logs | served | unsupported_op | served (`ops_logs.rs`) |
| fetch | served | unsupported_op | served (`ops_fetch.rs`) |
| upload | served | unsupported_op | served (`ops_upload.rs`) |
| live_frame, human_take_control, human_release_control, human_input | served | unsupported_op | served (`ops_live.rs`) |
| popup adoption (`<root>:popup:<n>` tabs) | served | popups blocked | served (`popup.rs`) |
| pdf, wait_for_function | unsupported_op | served | served |
| network, ws_frames, analyze, wait_for_download, export_har, route, unroute, human_navigate | unsupported_op | unsupported_op | unsupported_op |
| fill_secret, fill_login, fill_card, named-profile open | refused by `FallbackTabPort` (`fallback.rs:524`) before any headless backend | same | same |

Observed with `rg` over `apps/browser-helper/src` at the baseline: the helper's op switch is `tabActions.ts` plus
`executeTabExtraOp` (`tabExtraActions.ts:238`, emulate and clear_storage only); no case serves the ops in the
"unsupported_op" row.

## Decisions

- **Default.** `direct_cdp::headless_backend(flag, real_engine)`: real hosts run DirectCDP unless
  `GOAT2_HEADLESS_CDP_DIRECT=0`; fake-engine test hosts keep the Node helper path (which serves them only with an
  explicit `GOAT2_BROWSER_HELPER_ENTRY`) unless `=1`, so no test host gets a browser it did not ask for.
  `BrowserHelperConfig::for_headless_host` builds the config and `crates/goat2-host/src/server.rs:409` calls it.
  `GOAT2_BROWSER_HELPER=0` still switches every headless backend off. `=0` is the transition escape hatch and goes
  with the helper.
- **live_frame** encodes JPEG only from `ops::masked_viewport_png`, the screenshot path's frozen, verified and masked
  PNG, so no unmasked pixel is encoded. Size and quality steps follow `pageAdapter.ts` `screenshotLiveFrame`.
- **Take control** follows `liveControl.ts` and the `tabActions.ts` gate. While a person holds a tab, every agent op
  answers `user_in_control`, the close included. `live_frame` passes only with `allowHumanOwner`. Release lets go of
  held keys and buttons, keeps the human controller until the agent claims, and requires a fresh observe. Input events
  parse through the contract's `LiveViewInputEvent` plus the helper's forbidden-shortcut list.
- **logs** records Runtime and Network events of the tab session into a 600-entry ring (16 KiB of text per entry) and
  redacts when read. On top of the helper's static rules it masks every cookie and sensitive field value of the tab, and
  every sensitive value seen during the tab's life: `ops::field_secrets` remembers what each sweep sees (up to 1024
  values; past that, logs and fetch refuse), and a console message or exception starts a coalesced background sweep.
  The helper passes a dynamic redactor to `finalizeLogs` but never applies it (`observation.ts:826`). A read that
  cannot learn the current values (for example while a JavaScript dialog blocks the page) is refused
  `redaction_refused`, where the helper answers.
- **fetch** runs in the isolated world (the helper uses the main world, where a page can replace `fetch`); the
  request still comes from the page renderer, so the Fetch guard and the context's SOCKS policy proxy apply. HTML is
  rendered in the page with the helper's rules, because the crate has no regex dependency. `&amp;` is decoded last
  so `&amp;lt;` is not double-decoded.
- **upload** re-verifies each path with the host's `screen/upload_guard.rs` (the guard `tabs/request_page.rs` already
  runs) against the staging roots the host passes, and copies into private staging owned by the tab (64 calls kept,
  removed with the tab), because the host's staging ends with the call.
- **Popups.** `--block-new-web-contents` is gone. A page with an opener in one of our browser contexts attaches paused
  (browser-level auto-attach with `waitForDebuggerOnStart`), reserves a tab slot under the state lock, gets the agent
  tab setup with Fetch interception first (`Browser::setup_session`), and is registered as `<root>:popup:<n>` before
  `Runtime.runIfWaitingForDebugger`. It stays in its opener's context, so the context's SOCKS proxy carries it too. A
  popup that cannot be adopted (unknown context, tab limit, setup failure) and any page outside our contexts get
  interception, run with every request failed (the guard knows no tab for the session) and are closed; closing a target
  that still waits for the debugger never completes in chrome-headless-shell. The baseline comment said a paused popup
  blocks its opener there; with set-up-then-resume the opener keeps answering on chrome-headless-shell 1255 and system
  Chrome (observed in `ops_popup_tests`).
- **Delegation.** Five gpt-6.1-terra (high) worker runs (logs/fetch/upload, live view, popup adoption, and re-dispatches
  of the first and third) each ended without code, experiments or a stated blocker, so the lead implemented the slices.
  The two review rounds (gpt-6.1-terra high) completed.

## Work

- `de4bfd751a1` DirectCDP is the default headless backend on real hosts.
- `5c52bdb91fd` live_frame and paired-person take control.
- `1db719d1ee2` logs.
- `f7e70762581` upload.
- `5abb3813dc1` fetch.
- `1c102d56e31` logs test polls on an interval.
- `0adde9bd5d7` popup adoption; review round 1 fixes.
- `67427707ce4` popups being adopted hold a tab slot (review round 2).

Every new real-Chromium op test failed with `unsupported_op` before its port, and the popup tests failed with no popup
listed (observed on a macOS lane machine with system Chrome): `ops_live_tests`, `ops_logs_tests`
(`logs_carry_console_exceptions_and_failed_requests_redacted`; `a_secret_cleared_after_it_was_logged_stays_masked`
failed showing the cleared value), `ops_upload_tests`, `ops_fetch_tests`, `ops_popup_tests`
(`window_open_becomes_a_managed_popup_tab`, `popups_stay_guarded_and_in_their_opener_context`).
`simultaneous_popups_respect_the_tab_limit` passed before its fix too: on this build Chrome attached the burst one
popup at a time, so the race the round 2 review found by reading the code did not reproduce; the test stays as a guard.

## Review

- Round 1 (gpt-6.1-terra high, on `1c102d56e31`): P1 popup flows (OAuth, payment) break on the new default, fixed by
  adoption; P1 log text could return a sensitive value the page cleared before the read (the Node helper has the same
  gap with static rules only), narrowed by the seen-secrets set and the console-event sweep; P2 upload staging cap per
  file instead of per call, fixed; P2 log entries unbounded in size, fixed.
- Round 2 (on `0adde9bd5d7`): P1 simultaneous popups could pass the tab limits between check and registration, fixed
  in `67427707ce4`. The log residual below was ranked below P1 because the Node helper does not cover it either.
- Also fixed: `socks::tests::proxy_relay_refusal_policy_and_shutdown` failed 2 of 20 runs (it asserted a connect to the
  freed proxy port fails while parallel tests may bind that port); it now asserts nothing answers SOCKS there.

## Remaining callers of apps/browser-helper (audit at `e47d2d89f24`)

| Area | Where | What it does | Cutover step |
|---|---|---|---|
| Host spawn | `crates/goat2-host/src/server.rs:409` | the only place a host builds a Node helper client (`BrowserHelperClient::new`) | now only with `=0` or a fake-engine host with an entry; removed in NE-3 |
| Host supervisor | `crates/goat2-host-screen/src/screen/browser_helper/{inner,io,generation,discovery}.rs`, Node parts of `client.rs`, `config.rs` (`from_env`, `discover`, `helper_args`), `browser_helper.rs` env names | Node child lifecycle and JSONL protocol | NE-3: delete; keep `FallbackTabPort`, `lazy_install.rs`, `for_direct_cdp` (rename the module) |
| Host tests | `crates/goat2-host-core/src/screen/browser_helper_host_tests.rs`, `screen/browser_helper/{tests,wire_tests,protocol_tests,discovery_tests}.rs` | need `node` and the helper entry | NE-3: port the whole-Host test to DirectCDP, delete the Node wire tests |
| Compile-time include | `crates/goat2-host-kit/src/chromium.rs:451` | `include_str!` of `apps/browser-helper/src/browserDiscovery.ts` in a test | NE-3: compare against the `direct_cdp::process::resolve_browser` lists instead |
| Env scrub | `crates/goat2-engine-api/src/process.rs:30,682` | `GOAT2_BROWSER_HELPER_*` in the host runtime keys | keep the names DirectCDP still reads (`GOAT2_BROWSER_HELPER`, `_EXECUTABLE`, `_SANDBOX`); drop `_ENTRY`, `_NODE`, `_RUN_AS_NODE` in NE-3 |
| Desktop | `apps/desktop/src/backend/browserHelperEnv.ts` (+ tests), `apps/desktop/src/main.ts:307`, `apps/desktop/src/mainReady.ts:50` | sets `GOAT2_BROWSER_HELPER_ENTRY` for the packaged helper | NE-3 |
| Packaging | `scripts/stage-browser-helper.sh`, `scripts/build-dev-app.sh` (helper staging and checks), `scripts/build-goat2-server-archive.sh:59`, `crates/goat2-host-service/src/update/server_archive.rs:25`, `scripts/release/release-types.ts:26`, `scripts/install-goat2-server.sh`, `scripts/install-goat2-server.ps1`, `scripts/test-install-goat2-server.sh`, `scripts/verify-electron-fuses.ts:371` (+ test), `scripts/release/package-mac-release.test.ts` | ships `resources/browser-helper` in the app and the server archive | NE-3: drop from every bundle; the updater keeps accepting archives without it |
| CI | `.github/workflows/ci.yml` (helper typecheck/build/test, TS job list), `goat2-release.yml`, `goat2-windows-release.yml` (staging and load checks) | builds, tests and ships the helper | NE-3 |
| Ratchet allowlists | `scripts/lib/spawn-guard-allowlist.ts:15`, `scripts/lib/os-side-effect-allowlist.ts:10`, `scripts/lib/ratchet-source.ts:21` | entries for helper files | NE-3: remove with the files |
| Docs and comments | `README.md`, `apps/browser-helper/PROTOCOL.md` (documents `GOAT2_BROWSER_HELPER_SANDBOX`, cited by `ci.yml`), `docs/parity/goat2-browser-differences.md`, `crates/goat2-contracts/src/screen_relay.rs:649` and the generated `ScreenBrowserPolicy.ts` / `HostFrame.schema.json`, `crates/goat2-contracts/src/blocked_browser_hosts.rs:8`, `apps/desktop/src/preview/automation/egressGuard.ts:1` | describe the helper | NE-3: move the sandbox opt-out doc next to `direct_cdp/process.rs`; regenerate contracts after the comment edit |
| Workspace | `apps/browser-helper/**`, `pnpm-lock.yaml` | the package | NE-3: delete |

## Cutover plan

1. **NE-1 (this branch).** Default on, `=0` fallback, logs/fetch/upload/live_frame/human_* and popup adoption in Rust.
2. **NE-2: soak and cross-OS.** Run the `direct_cdp::` suite (with `GOAT2_DIRECT_CDP_TEST_BROWSER` pointing at
   chrome-headless-shell as well) on Linux (`lidge` CI slot) and Windows 11, then run real hosts with the default for a
   nightly cycle: watch for `unsupported_op`, `redaction_refused` and `tab_limit` answers from headless tabs, compare
   memory against the Node helper, and exercise a real OAuth popup flow.
3. **NE-3: delete.** After NE-2 is clean, remove the `=0` escape hatch and every row of the audit table in one PR: code,
   tests, packaging, CI, desktop env, docs, lockfile.
4. **NE-4 (optional).** Rename the remaining `GOAT2_BROWSER_HELPER_*` variables DirectCDP reads, accepting the old
   names for one release.

## Open (deletion blockers and residuals)

- B1: Linux and Windows runs of the new ops and popups; a soak with the default on (NE-2).
- B2: `logs` while a JavaScript dialog is open is refused `redaction_refused`; the helper answers (with static rules
  only).
- B3: console messages from out-of-process iframes are not recorded (main tab session only). Whether Playwright's
  `page.on("console")` in the helper covers them is NOT RUN.
- Residual (not a blocker, below the helper's own gap): a sensitive value a script sets, logs and clears within one
  synchronous turn is not in the seen set, so its log text is masked by the static rules only.

## Verification

Observed on a macOS lane machine (system Chrome; chrome-headless-shell 1255 from the Playwright cache where named),
branch tip `67427707ce4`:

- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: exit 0.
- `cargo test -p goat2-host-screen`: 539 passed, 0 failed, 1 ignored (pre-existing); doc tests 1 passed.
- `cargo test -p goat2-host-screen --lib direct_cdp::`: 105 passed, 0 failed with `GOAT2_HEADLESS_CDP_DIRECT` unset,
  `=0` and `=1`, and with `GOAT2_DIRECT_CDP_TEST_BROWSER` set to chrome-headless-shell 1255.
- Popup tests 10 runs each on system Chrome and chrome-headless-shell (on `0adde9bd5d7`): 20 of 20 passed.
  `direct_cdp::` 20 consecutive runs after the socks test fix: 20 of 20 passed.
- `cargo check -p goat2-host --all-targets`: exit 0 (on `de4bfd751a1`).
- `pnpm check:ratchets`: exit 0. `pnpm check:parity`: 0 findings.
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: Linux and Windows builds and runs of this branch; a live host driving a screen cell with the new default; a
real OAuth popup flow; a memory comparison against the Node helper; the Node helper test suite (unchanged).

