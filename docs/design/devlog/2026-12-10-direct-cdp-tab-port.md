# Direct Rust CDP tab backend (DirectCdpTabPort, Phase 2A)

## Goal

Headless agent tabs (no desktop attached) are served from Rust over the Chrome DevTools Protocol
instead of the Node `apps/browser-helper` daemon, behind `GOAT2_HEADLESS_CDP_DIRECT=1`. That
removes the helper's Node process (and its memory and dependency) once the direct backend reaches
parity. Phase 2A is a working vertical slice with the helper's security behavior. The Node helper
stays the default until Phase 2B parity and a soak.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `c4a7d510bc` (2026-12-10).
- Wiring point (observed): `crates/goat2-host-core/src/core/host_open.rs` builds
  `FallbackTabPort::new(relay, opts.browser_helper)` with a concrete `BrowserHelperClient`. host-core
  stays unchanged, so the flag lives in `BrowserHelperClient::new_direct`, chosen in
  `crates/goat2-host/src/server.rs`.
- Security references ported (observed): `apps/browser-helper/src/egressPolicy.ts` (IP classes,
  SOCKS5 policy proxy), `contextEgressGuard.ts` (Fetch per request and redirect hop, per-context
  proxies, loopback by agent intent), `launchPolicy.ts` (proxy, `--host-resolver-rules`, WebRTC),
  `observation.ts` / `screenshotRedaction.ts` (field and text redaction, capture freeze),
  `dynamicSecrets.ts` (DOM-wide sensitive values), `packages/secret-redaction/src/evaluateGuard.ts`,
  `tabActions.ts`, `tabWait.ts`, `conditions.ts`, `tabWitness.ts`, `tabExtraActions.ts`.
- Ratchets (observed in pre-build research): `production-pre-exec` max 0 and
  `unlocked-spawns-and-pipes` max 0 rule out a DevTools pipe on fds 3/4 through `pre_exec` +
  `libc::pipe`. `windows-visible-child` needs `NoConsoleWindow`. JS assets must parse as
  expressions (`unwired-stub-placeholders` parses every `.js`).

## Decisions

- Transport: one flattened CDP WebSocket on an ephemeral loopback port (`--remote-debugging-port=0`,
  URL from stderr). A pipe launch through `posix_spawn` file actions under the spawn lock is the
  follow-up, so no local process can reach a debugging port.
- Every target starts paused (`setAutoAttach` with `waitForDebuggerOnStart` at browser and session
  level) and runs only after `Fetch.enable`. A session the guard does not know gets every request
  failed. Popups are closed and never resumed (adoption is Phase 2B).
- Each thread context and each incognito tab gets its own `Target.createBrowserContext` with its
  own SOCKS5 policy proxy (`proxyServer`). The browser-wide proxy never allows loopback.
- Outcomes are built as JSON in the helper's wire shape and parsed into `ScreenTabOutcome`, the same
  parse `client.rs` applies to helper answers.
- Screenshots: viewport PNG only. Collect boxes, freeze page scripts, watch mutations, capture,
  collect again, refuse on any change, mask in Rust (`png_mask.rs`).
- Not served in 2A (answer `unsupported_op` before any effect): logs, fetch, upload, network,
  ws_frames, analyze, wait_for_download, export_har, route/unroute, live_frame, human_*, fill_*
  (the fallback refuses fills for the helper too), screenshot region/jpeg, wait_for_function.

## Work

Branch `goat2_overnight-direct-cdp-rust-port`:

- `43693acf37` cycle 1: transport, Chromium lifecycle, egress and SOCKS proxy, PNG masking.
- `abef17e2f1` cycle 3a: browser core, Fetch guard, port, read ops.
- `56e4a70b84` cycle 3b: input, wait, emulate, clear_storage, dialog, evaluate, pdf.
- `79bdf21c17` cycle 4: wiring behind `GOAT2_HEADLESS_CDP_DIRECT=1`.
- Review fixes (gpt-6.1-terra xhigh, 11 rounds, every P0/P1 fixed with a regression test that failed
  before its fix):
  - `697925b5ea` R1: DOM-wide secret sweep, dialog cookies, screenshot script freeze and mutation
    watch, close confirmation.
  - `3c24fc05f9` R2: same-origin frame secrets, animations paused during capture, closed shadow
    roots in the pdf check.
  - `b6e1ec4de7` R3: closed-root hosts masked in screenshots; pdf frozen through the print, checked
    under print media with generated content.
  - `f762383442` R4: every node inside a closed root masked (overflow, `display: contents`).
  - `75acd62916` R5: incomplete sweeps fail closed; only the browser's no-layout answer skips a node.
  - `0854cf51cb` R6: no partial secret lists on observe or after evaluate.
  - `66ec251a90` R7: dialog text withheld, echoed secrets masked in screenshots, titles redacted
    dynamically.
  - `9e638c8110` R8: URLs redacted dynamically.
  - `5027c6e39b` R9: dialog-time URL withheld; secrets split across adjacent nodes.
  - `b6cfdd2dbb` R10: split secrets around attributes and across DOM order. R11 returned 0 P0/P1
    (further fragment-reordering variants ranked P2: neither the helper nor the desktop
    reconstructs them).

## Verification

Observed on cc-03 (Linux, Playwright Chromium 1255 present):

- `cargo test --offline -p goat2-host-screen --lib direct_cdp::`: 92 tests, including real-Chromium
  end-to-end tests: metadata/private/file URLs refused; a `data:` page's image and fetch to a
  loopback server never reach it (server saw 0 requests); incognito tab gets no cookie from the
  shared context; popup target closed and never loaded; password field pixels masked gray at DPR 1;
  policy change closes the open tab and refuses new opens; zero processes left in the browser's
  process group after shutdown and after drop; every input op changes the page; emulate applies and
  resets; pdf prints and refuses a page with a card number; evaluate hides an httpOnly cookie value
  the page copied and refuses cookie reads.
- Every review-round regression test failed before its fix and passes after (stash-and-rerun).
- `cargo test --locked -p goat2-host-screen`: see the final receipts in the PR (542+ passed, 1 ignored,
  pre-existing).
- `cargo clippy --locked -p goat2-host-screen -p goat2-host --lib -- -D warnings`: clean.
- `pnpm check:ratchets`: no regressions. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0.

NOT RUN: macOS and Windows builds of the new code (Windows takes the same port path; the process
group kill is Unix-only, Windows relies on `ProcessTree`'s job). NOT RUN: a live host with
`GOAT2_HEADLESS_CDP_DIRECT=1` driving a screen cell end to end. NOT RUN: memory comparison against
the Node helper. `scripts/disk-preflight.sh` refused (38-43 GB free, below 40); per the owner's
cc-03 rule (clean only below 30 GB), only per-crate builds ran.

## Open

- Dialog messages are withheld while a dialog is open (the field values they could quote cannot be
  read then); a cached pre-dialog sweep would let them show.
- Fragment-reordering variants beyond adjacent, attribute-split and visual-order joins (ranked P2).
- Exact parity of the sensitive-subframe domain list (`observation.ts` names external sites; the
  port uses the existing blocked-hosts policy plus generic prefixes).
- Dynamic redactor equivalence audit (UTF-16 lengths, numeric forms) and httpOnly-aware cookie
  handling (the port treats every cookie as sensitive, which redacts more).
- Pipe transport, popup adoption, the 2B ops above, a soak with the flag on.
