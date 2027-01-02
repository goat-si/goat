# 2027-01-02: 3-Layer Self-Origin Protection & User-Reachable Local/VPN Sites

## Scope & Classification
- **Specs**: `L2-P1-03 + L1-P0-09`
- **Work class**: `C4` (security boundary across Chrome extension + host Chrome bridge + headless DirectCDP egress; UI: No)
- **Baseline commit**: `926123a41d`
- **Owned production files**:
  - `apps/chrome-extension/src/ipHostPolicy.ts`
  - `apps/chrome-extension/src/urlGuard.ts`
  - `apps/chrome-extension/src/debuggerCommandExec.ts`
  - `apps/chrome-extension/src/selfOriginDomGuard.ts` (extracted helper for Layer 1 custom self-origin registry & Layer 2 isolated-world DOM marker verification)
  - `crates/goat2-host-screen/src/chrome_bridge/broker_allowlist.rs`
  - `crates/goat2-host-screen/src/chrome_bridge/broker_scope.rs` (extracted Layer 3 scope state & URL policy helper)
  - `crates/goat2-host-screen/src/direct_cdp/egress.rs`
- **Disjointness**: Zero edits to `apps/chrome-extension/src/{background.ts,auth.ts,popup/popup.ts}`, `crates/goat2-host-screen/src/screen/engines/chrome*`, or `crates/goat2-host-core/src/**`.

## Research Gate (`RESEARCH-GATE-01`)
- **Lane 1 (`3e8ff65f-863d-49c6-a8ed-9eb8c928662c`, Architecture Researcher)**:
  - Verified authoritative GOAT control UI origins (`app.trygoat.ai`, `nightly.app.trygoat.ai`, `auth.trygoat.ai`, `relay.trygoat.ai`, `app.goat.si`, `pair.goat.si`, `goat2.app`; NOT `docs.goat.si`), control ports (`3873`, `3874`, `3875`, `5733`, `17831`), schemes (`goat2:`, `goat2-dev:`, `goat2-nightly:`), and DOM markers from boot (`index.html` `/theme-boot.js`, `[data-boot-shell]`, `.goat-boot`) through mounted React (`[data-host-shell] [data-host-app]`, `[data-goat2-composer]`, `[data-goat2-timeline-root]`, etc.) with zero overlap with `controlBar.ts` closed shadow root.
- **Lane 2 (`d9155547-9410-4498-ab85-13a491060ac3`, Threat & Caller Auditor)**:
  - Audited all callers of `ipHostPolicy.ts`, `urlGuard.ts`, `debuggerCommandExec.ts`, `broker_allowlist.rs`, and `egress.rs`.
  - Surfaced key bypass vectors: `Page.captureScreenshot` & read-only commands bypassing `guardPage`; cross-origin iframe embedding of GOAT UI; `normalize_secret_origin` returning `None` for plain `http://` private/VPN origins in `broker_allowlist.rs`; `egress.rs` missing `metadata.azure.internal`, `blob:` inner origin checks, and unconditional GOAT control origin blocking when Vault fence is off.
- **Alternatives compared**:
  1. Static-only port/origin blocklist (rejected: misses reverse-proxied/custom-domain GOAT UIs).
  2. Blanket private-IP blocking with manual allowlist (status quo; rejected: breaks seamless localhost/RFC1918/VPN sites in user-connected browsers).
  3. **Chosen**: 3-layer fail-closed self-origin protection (Layer 1 origin/port/metadata policy + Layer 2 isolated-world DOM marker probe with cross-layer origin poisoning + Layer 3 host bridge-scope verification & fail-closed headless DirectCDP egress) while enabling user-reachable localhost/RFC1918/CGNAT/ULA/VPN sites by default in connected browsers.

## Design Decisions
1. **Layer 1 (`ipHostPolicy.ts`, `urlGuard.ts`)**:
   - Preserve exact `IpAddressClass` parity with `network-ranges.json`.
   - Allow user-reachable local/VPN/RFC1918/CGNAT/ULA/internal hosts (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10` excl. `100.100.100.200`, `fc00::/7` excl. `fd00:ec2::254`, `.local`, `.ts.net`, `.home.arpa`, `.internal`, `.corp`, `.lan`, `.intranet`, `.vpn`, `.private`, `.localdomain`, single-label intranet names) by default on user-connected browsers.
   - Keep cloud metadata/link-local (`169.254.0.0/16`, `100.100.100.200`, `fe80::/10`, `fd00:ec2::254`, metadata hostnames), unspecified/multicast/reserved/mapped-IPv6 obfuscations, DNS-rebinding of public hostnames, explicit `blockedHosts`, and all GOAT self-origins permanently blocked.
2. **Layer 2 (`selfOriginDomGuard.ts`, `debuggerCommandExec.ts`)**:
   - Run a fresh isolated-world DOM marker probe (`__goat2SelfOriginDomProbe`) on `attachTabLockedHelper`, before every CDP command (including `Page.captureScreenshot`, reads, and mutations), and re-check after navigation races during `Page.captureScreenshot` or `lookAtPage` / `openAgentInputWindow` (binding each probe to pre-probe `(mainLoaderId, navigations)` with no stale cross-command clean cache).
   - Walk committed CDP `Page.getFrameTree` URLs & `securityOrigin`s, inspect same-origin iframes and shadow roots (failing closed if depth/count caps truncate traversal), and probe all admitted child OOPIF sessions before full-tab captures (`Page.captureScreenshot`, `Page.printToPDF`).
   - Fail closed on detection or probe error (after checking `user_in_control` and cleanly surfacing Chrome lost-attachment `"Debugger is not attached"` as `cdp_error` without replay), immediately removing any overlay, poisoning Layer 1 (`urlGuard.addSelfOrigin`), and detaching.
3. **Layer 3 (`broker_allowlist.rs`, `egress.rs`)**:
   - Share canonical GOAT control origin/port/metadata checks from `egress.rs` into `broker_allowlist.rs`.
   - Enforce host bridge-scope verification in `send_cdp_call` (before dispatch, before `NO_SCRIPT` fallback retry, and before returning replies), `follow_navigation` (main + child frames, `Target.attachedToTarget`, `Page.navigatedWithinDocument`), and `may_emit` (dropping all CDP events from self-origin/metadata-tainted tabs), plus dynamic registration of custom/proxied self-origins (`GOAT2_WEB_URL`, `GOAT2_DEV_ALLOWED_ORIGINS`, `register_self_control_origin`, and exact-prefix Layer-2 DOM marker refusal feedback).
   - Keep headless DirectCDP `egress.rs` fail-closed against cloud metadata IPs (including `metadata.azure.internal`), nested `blob:` inner origins (bounded depth), private IPs, and all GOAT control origins.

## C-Gate Security Review History
- **Round 1 (`thr_c627b36024e615ce1841facf89641b5d`, `gpt-6.3-astra`, reviewed `439b83eb19`)**: Verdict `BLOCKED` (0 P0). Addressed all in-scope P1/P2/P3 findings:
  - Removed cross-command clean DOM cache, bound probes to pre-probe `(mainLoaderId, navigations)`, and re-checked post-wait/post-screenshot navigation races (`selfOriginDomGuard.ts`, `debuggerCommandExec.ts`).
  - Verified committed `Page.getFrameTree` URLs/securityOrigins, failed closed on incomplete/truncated DOM traversal, and probed admitted child OOPIF sessions before `Page.captureScreenshot` / `Page.printToPDF` (`selfOriginDomGuard.ts`).
  - Removed overlay before detach on self-origin refusal and checked `assertNotTakenOver` before and after probe (`selfOriginDomGuard.ts`).
  - Enforced `isNonReachableSpecialIp` before `allowlistedPrivateHosts` (`ipHostPolicy.ts`, `urlGuard.ts`).
  - Suppressed all events on tainted tabs in `may_emit`, tracked `Target.attachedToTarget` and `Page.navigatedWithinDocument` in `follow_navigation`, rechecked `verify_bridge_scope` before `NO_SCRIPT` retry and before returning `send_cdp_call` replies, and narrowed `poison_tab_self_origin_from_extension_refusal` to exact DOM-marker prefix (`broker_allowlist.rs`).
  - Bounded `blob:` recursion in `egress.rs` (`is_allowed_subrequest`) and scrubbed test fixture names (`urlGuardSsrf.test.ts`, `broker_allowlist.rs`).
  - Disjointness note: findings referencing `broker.rs`, `screen/engines/chrome.rs`, `browserTargets.ts`, `tabLifecycle.ts`, `networkGuard.ts`, `direct_cdp/ops_nav.rs`, and `direct_cdp/ops_fetch.rs` are outside this lane's owned files (`screen/engines/chrome*` explicitly owned by L2-A/B) and are tracked as out-of-scope follow-ups.

- **Round 2 (`thr_c627b36024e615ce1841facf89641b5d`, `gpt-6.3-astra`, reviewed `edb1e8879c`)**: Verdict `BLOCKED` (0 P0, 4 in-scope P1, 3 P2, 1 P3). Addressed all in-scope findings:
  - P1 #1: `selfOriginDomGuard.ts` probes every frame in `Page.getFrameTree` via `Page.createIsolatedWorld`, counts `contentDocument === null` cross-origin iframes in DOM probe, and fails closed if any cross-origin child frame lacks per-frame verification or admitted child session coverage.
  - P1 #2: Bound entire parent + child verification in `assertNotGoatControlUiDom` to a single `(mainLoaderId, navigations)` generation; `debuggerCommandExec.ts` discards mid-capture navigation results (`Page.captureScreenshot`, `Page.printToPDF`) with `stale_generation` instead of returning changed pixels/PDFs.
  - P1 #3: `broker_allowlist.rs` + `broker_scope.rs` now fail closed on absent tab scope/origin for all content calls and content/observation events while permitting bootstrap/cleanup CDP methods and lifecycle events, and automatically seed `TabScope` from authoritative `Page.getFrameTree` / `Target.getTargetInfo` responses.
  - P1 #4: Post-dispatch rejections after `dispatch_cdp_call` returns `Ok(value)` now return `nothing_sent: false` with zero automatic replay.
  - P2/P3: Embedded-frame DOM marker refusals taint the tab without promoting the parent origin to `custom_self_origins`; `Page.navigatedWithinDocument` checks `frameId == main_frame_id`; added 5s probe deadline (`withProbeDeadline`); scrubbed test comments (`urlGuardSsrf.test.ts`, `egress_tests.rs`).

- **Round 3 (`thr_c627b36024e615ce1841facf89641b5d`, `gpt-6.3-astra`, reviewed `7cc8f5ac51`)**: Verdict `BLOCKED` (0 P0, 2 partial in-scope P1s: #1 cross-origin frame counting & #3 bootstrap `session_id`/empty URL). Addressed both plus P2 attribution:
  - P1 #1: `selfOriginDomGuard.ts` separates same-origin child frames from cross-origin child frames (`securityOrigin` comparison), probes all admitted `runtime.childSessions` across attach and parent commands, and reconciles `unverifiedChildFrameIds` 1-to-1 globally AFTER probing parent + all child sessions (including nested OOPIFs); added mixed-frame and nested OOPIF regression tests.
  - P1 #3: `broker_allowlist.rs` + `broker_scope.rs` pass `session_id` into `ingest_bootstrap_response`, reject empty/unparseable URLs via `verified_bridge_url`, restrict parent identity updates to top-level `Page.getFrameTree` and top-level `type == "page"` `Target.getTargetInfo`, while still tainting the tab on blocked child responses.
  - P2 attribution: `selfOriginDomGuard.ts` marks `matchedInEmbeddedFrame` and includes `[origin=...]` on embedded-frame DOM marker refusals; `broker_allowlist.rs` registers only the extracted child origin hint on embedded refusals without poisoning the parent origin.

- **Round 4 (`thr_c627b36024e615ce1841facf89641b5d`, `gpt-6.3-astra`, reviewed `80a09d3c39`)**: Verdict `BLOCKED` (0 P0, 2 owned P1s + 1 P2 attribution). Addressed all:
  - P1 #1: `selfOriginDomGuard.ts` counts `crossOriginFrames` only on immediate children of each probed frame (never double-counting inside recursive `contentDocument` walks) and reconciles each frame's own `directCrossOriginChildIds` against `allVerifiedFrameIds`; updated mixed-frame fixture to report `crossOriginFrames=1` on root only and added a clean same-origin-wrapper -> verified OOPIF positive regression test.
  - P1 #2 + P2: Added `toCanonicalHttpOrigin` so embedded-frame refusal errors emit only canonical HTTP(S) origins inside IPv6-safe `<origin=...>` delimiters (zero path/query/fragment leakage), never promote shared/unproven origins on recursive matches, and parse `<origin=...>` safely in `broker_scope.rs` (including IPv6 `[::1]:8080`).

## Verification Proofs
- `pnpm --filter @goat2/chrome-extension test`: PASS (17/17 files, 197/197 tests)
- `pnpm --filter @goat2/chrome-extension typecheck`: PASS (`tsc --noEmit`, 0 errors)
- `pnpm --filter @goat2/chrome-extension build`: PASS (`vite build`)
- `pnpm --filter @goat2/chrome-extension lint:bundle`: PASS (chromium MV3 manifest/CSP/artifact check)
- `cargo test -p goat2-host-screen --lib direct_cdp::egress`: PASS (7/7)
- `cargo test -p goat2-host-screen --lib chrome_bridge`: PASS (34/34)
- `cargo test -p goat2-host-screen --lib direct_cdp::guard`: PASS (9/9)
- `cargo test -p goat2-host-screen --lib screen::engines::chrome`: PASS (15/15)
- `cargo clippy -p goat2-host-screen --lib --tests -- -D warnings`: PASS (0 warnings)
- `rustfmt --edition 2024 --check` on modified `.rs` files: PASS
- `node scripts/check-discipline.ts`: PASS (0 findings)
- `NOT RUN:` full `cargo test --workspace` (scoped to Stage 2/3 CI train per landing-speed policy) and live signed-in Chrome browser E2E (unit & harness security tests executed locally).
