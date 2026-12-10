# 2026-12-10 — Interactive Remote & Hosted Browser Live View (`goat2_remote-browser-interactive-liveview`)

## Work Class & Base
- **Class**: C4 (additive wire contract `ClientFrame::LiveViewNavigate`, `/mesh/panel_stream` peer capability `ui_remote_panels.browser_navigate/1`, `phone.rs` account-verified hosted-web admission, `BrowserLiveFramesHub` open/navigate + takeover handling, `@goat2/client`, interactive `RemoteBrowserLiveView` UI).
- **Base SHA**: `3aaaf1a367ffbcca143b21259acb17186612971a` (`origin/goat2`).
- **Non-overlap guarantees**:
  - Zero edits to `apps/desktop/src/browser/Input.ts`, `apps/web/src/v1/seam/goat2/browser/Goat2BrowserHost.tsx`, `apps/browser-helper/`, or `packages/v1/`.
  - Zero net line growth in `crates/goat2-host-core/src/` (all new Rust code lives in `goat2-contracts`, `goat2-host-peer`, `goat2-host-screen`, `goat2-host-ws`).

## 4-Layer Vertical Wiring Table

| Layer | Files | Responsibility & Proof |
|---|---|---|
| 1. Core / Pure Logic | `crates/goat2-host-screen/src/screen/live_control.rs`, `crates/goat2-host-screen/src/screen/live_frames.rs`, `apps/web/src/v1/seam/goat2/browser/remoteBrowserInput.ts` | `LiveControlTable::open_or_navigate` (HTTP/HTTPS-only validation, open when missing or `open_new_tab`, FIFO release->navigate->re-acquire when controlling, wake capture viewers immediately, fail closed on another viewer / local desktop owner); pure `object-contain` letterbox coordinate mapper & keyboard/wheel/pointer translation helpers. |
| 2. Contracts & Host Relay | `crates/goat2-contracts/src/subscribe/client_frame_machines.rs`, `packages/contracts-rs/`, `crates/goat2-host-peer/src/peer.rs`, `crates/goat2-host-peer/src/remote_panel.rs`, `crates/goat2-host-ws/src/ws/live_view_control.rs`, `crates/goat2-host-ws/src/ws/mod.rs`, `crates/goat2-host-ws/src/ws/phone.rs`, `crates/goat2-host-ws/src/ws/remote_panel/stream.rs`, `crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs`, `crates/goat2-host-ws/src/ws/peer/panel_stream.rs` | Additive `ClientFrame::LiveViewNavigate { reqId, clientRequestId, threadId, machine?, tabId?, url, openNewTab? }` returning `CommandValue.liveViewControl` (with resolved `tabId` + viewport dims); peer cap `MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE = "ui_remote_panels.browser_navigate/1"` (older peers return `remote_outdated` without closing stream); hosted-web (`client.account_verified`) admission in `phone.rs` for browser live control & navigate (still gated by `live_access` & `orchestration:operate` & `MobileLiveView != Off`, paired phones unchanged). |
| 3. Client & Web UI | `packages/goat2-client/src/watchCommands.ts`, `packages/goat2-client/src/hostClient/watches.ts`, `packages/contracts-rs/src/remoteThreadOps.ts`, `apps/web/src/v1/seam/goat2/browser/RemoteBrowserLiveView.tsx`, `apps/web/src/host/fake-host/commands-threads.ts`, `apps/web/src/i18n/translations/*/browser.json` (9 locales) | `HostClient.liveViewNavigate(...)`; full interactive remote/hosted browser toolbar (Back, Forward, Reload + Shift-click hard reload, editable URL bar with Enter to open/navigate even from `windowGone`/`waiting`, New Tab button, engine/host pill, Live/Controlling badge); Take Control / Release banner; pointer down/move/up/drag, double-click, wheel scroll (non-passive React 19 ref cleanup — zero new `useEffect`), keyboard + special keys + clipboard paste (`text` event) mapped through exact `object-contain` math. |
| 4. Verification & Dogfooding | `crates/goat2-contracts`, `crates/goat2-host-screen`, `crates/goat2-host-ws`, `crates/goat2-host`, `packages/goat2-client`, `apps/web` vitest + Playwright/GOAT browser visual verification | RED-first Rust + TS unit/integration tests covering `object-contain` letterboxing, open/navigate/history/reload, takeover acquire/input/release, remote Pen 2 relay & outdated-peer fallback, hosted-web `account_verified` admission; ratchets + i18n + v1-lift + discipline checks + before/after visual screenshots. |

## Key Design Decisions & Security Invariants

1. **Both `thread.machine !== null` (remote Pen 2) and `thread.machine === null` (hosted web over WS/Pen)**:
   - Identical wire contract (`live_view_navigate`, `live_view_take_control`, `live_view_release_control`, `live_view_input`).
   - Hosted web connects via Pen `service: "goat2"` (`phone.rs` with `client.account_verified == true`), where default `MobileLiveView::BrowserView` previously blocked `live_view_*` control frames. We admit browser live control & `LiveViewNavigate` for `client.account_verified == true` whenever `mobile_live_view != MobileLiveView::Off`, while keeping `HostSettings.remoteLiveAccess.browser` (`live_access::admit(..., LiveAccessMode::Control)`), `orchestration:operate` scope, and paired-phone (`account_verified == false`) view-only default strictly intact.
2. **Zero edits to `apps/browser-helper/`**:
   - `ScreenTabRequest::Open { url }` and `ScreenTabRequest::Navigate { tab_ref, url }` already exist on both `apps/desktop` and `apps/browser-helper`.
   - Because both backends reject agent `Navigate` while human takeover is active, `LiveControlTable::open_or_navigate` serializes under per-tab `tab_op_lock`: if the same `conn_id` holds control, it releases control -> executes `Navigate` -> re-acquires control (checking `alive.is_alive()` fail-closed). If the tab doesn't exist (`windowGone` / `tab_id: None`) or `open_new_tab: true`, it executes `ScreenTabRequest::Open { url }`, wakes viewers immediately (bypassing the 500ms `NO_TAB_RETRY_MS` idle timer), and returns the new `tab_id` in `LiveViewControlState`.
3. **URL Validation & Policy**:
   - `LiveControlTable::open_or_navigate` strictly enforces `http://` or `https://` scheme (case-insensitive, non-empty host, no whitespace/control chars) before touching any backend; `FallbackTabPort` enforces `blocked_browser_hosts` and desktop/helper egress guards run as usual.
4. **Coordinate Mapping (`object-contain` Letterboxing)**:
   - Rendered `<img>` with `object-contain` can be letterboxed/pillarboxed inside its container (`naturalWidth/naturalHeight` or `frame.width/frame.height` vs container `getBoundingClientRect()`).
   - Pure helper `mapElementPointToViewport(rect, clientX, clientY, frameWidth, frameHeight, viewportWidth, viewportHeight)` computes the exact inner rendered image rect, rejects/clamps cleanly, and scales into `[0, viewportWidth] x [0, viewportHeight]` (using `liveControl.viewportWidth/Height ?? frame.viewportWidth/Height ?? frame.width/Height`).
5. **Toolbar & Auto-Control UX**:
   - Even in `closed` (`windowGone`), `waiting`, or `connecting` states, the top navigation bar (Back, Forward, Reload, editable Address Bar, New Tab, Engine Pill) is ALWAYS rendered and usable (disabled only when `offline` or `relay-off`).
   - Submitting a URL from `closed`/`waiting` opens a live tab on the target host and binds the view to the returned `tabId` (updating `useRightPanelStore` when on `browser:new` or a closed tab so the tab surface stays in sync!).
   - Back / Forward / Reload: when already in control, dispatches `live_view_input` (`history` / `reload` with `ignoreCache: shiftKey`); when viewing (not yet in control) and a live frame is present, automatically takes control first and then dispatches the navigation event so the user never hits a dead button!
   - Clicking on the live frame while not in control: either a clear "Take control" CTA in the toolbar AND clicking the live frame while `canTakeControl` shows a subtle prompt or takes control cleanly (let's make clicking the "Take control" button explicit AND allow clicking the frame to take control seamlessly with clear "Controlling <machine> · Release" banner so browsing feels effortless like a local tab — wait: let's confirm with A-Gate whether click-to-take-control could cause accidental agent interruption vs explicit Take Control button; let's check both!).
6. **Ratchet Hygiene**:
   - Zero new `useEffect` hooks in `RemoteBrowserLiveView.tsx` (use React 19 ref cleanup callback for non-passive `wheel` listener, `useSyncExternalStore` for external stores, event handlers for navigation/control!).
   - Zero `useMemo`/`useCallback` manual memo hooks.
   - Zero `packages/v1/` imports.
   - Mobile (`apps/mobile/`) follow-up: `apps/mobile` keeps existing paired-phone Rule 6 view/control semantics unchanged; no edits to `apps/mobile/src/connection/` or `MobileBotLiveStatusFooter`.

## Audit & Verification Log

### A-Gate Round 1 (`thr_5e86f3daa7b7ea86cf0c26ec648a85b1`, `gemini-4-neon` `high`) — `REVISE` (3 P0, 7 P1, 4 P2)
All findings incorporated into the revised build design:

1. **P0-1 (`HumanNavigate` vs `apps/browser-helper/` freeze & desktop race)**:
   - Add host-only `ScreenTabRequest::HumanNavigate { tab_ref, url }` in `crates/goat2-contracts/src/screen_relay.rs` and implement it in `apps/desktop/src/preview/automation/AutomationLiveControl.ts` + `AutomationPorts.ts` + `ScreenTabExtras.ts` + `ScreenTabOps.ts` (zero overlap with `apps/desktop/src/browser/Input.ts`, `Goat2BrowserHost.tsx`, or `apps/browser-helper/`).
   - `humanNavigate` runs inside `createAutomationLiveControl`'s per-tab `enqueueTab` **without** releasing `remoteHumanTakeover` to `"agent"` and **without** tripping agent `collabGuards`, while still enforcing `checkAgentUrlSync` + `checkAgentUrlDns` + `blockedBrowserHosts` and never hijacking a local desktop user (`state.controller === "human"`).
   - On backends returning `UnsupportedOp` (unmodified `apps/browser-helper/` or older desktop): if unleased, try `ScreenTabRequest::Navigate { tab_ref, url }` (succeeds in-place on fresh headless tabs); if refused (`UserInControl`/`StaleGeneration`/`TabClosed`) or viewer currently holds takeover on that backend, open cleanly via `ScreenTabRequest::Open { url }` first, then (only if `Open` succeeded) release the old lease cleanly and return the new `tab_id` with `controller: None` (never mutating lease state on a failed/unknown navigate).
   - Follow-up note: adding `case "human_navigate":` in `apps/browser-helper/src/tabActions.ts` once sibling lanes land will enable in-place controlled navigation on headless tabs with zero protocol changes.
2. **P0-2 (Decouple `LiveViewNavigate` from `LiveViewControlQueue`)**:
   - Do NOT enqueue `LiveViewNavigate` onto the shared 64-slot `LiveViewControlQueue` (which would either hit 3s `CONTROL_OP_DEADLINE` or head-of-line block `"Give back"` across Desktop CUA and Browser).
   - Spawn `LiveViewNavigate` on a dedicated per-connection bounded semaphore (`MAX_IN_FLIGHT_NAVIGATES = 2`, returning `overloaded` when full) with `NAVIGATE_OP_DEADLINE = 20s`, serializing only against the target tab's `tab_op_lock` (none for `Open`), and checking `alive.is_alive()` + `ticket_refusal` both before and after the async op.
3. **P0-3 (`browser:new` / `windowGone` remount & `useLiveViewControl` lookup)**:
   - `Open` returns `LiveViewControlState` with `tab_id: Some(new_tab_id)` and `controller: LiveViewController::None` (never auto-acquiring a lease before remount).
   - Persist submitted URL/label in `remoteBrowserTabs.ts` (`noteRemoteBrowserTabUrl` / `useRemoteBrowserTabUrls`) keyed by `(panelThreadKey, newTabId)` BEFORE switching the right-panel surface.
   - Add `replaceBrowserSurface(ref, oldTabId, newTabId)` in `apps/web/src/v1/rightPanelStore.ts` so navigating from `browser:new` (`null`) or a `windowGone` closed tab replaces the dead surface in place without zombie tabs.
   - Fix `useLiveViewControl` in `livePictureSource.ts` so omitting `target.tabId` matches the highest-generation control state for `(target.threadId, target.surface)`.
4. **P1-1 (`phone.rs` Rule 6 & Desktop CUA isolation)**:
   - Keep `MobileLiveView::admits` & `MobileLiveView::capabilities` unchanged for paired phones.
   - Add `MobileLiveView::admits_for_client(self, frame: &ClientFrame, account_verified: bool) -> bool` used in `PhoneSession::frame_allowed`: `LiveViewNavigate` admitted ONLY when `account_verified && self != MobileLiveView::Off` (always `false` for paired phones even under `Full`); `LiveViewTakeControl`/`Release`/`Input` admitted for `account_verified && self == BrowserView` ONLY when `surface == PreviewFrameSurface::Browser`.
   - Advertise `"live_view_control"` in `PhoneHello` for `client.account_verified && app.mobile_live_view != MobileLiveView::Off` only.
5. **P1-2 (Local thread ownership & `live_access` on `LiveViewNavigate`)**:
   - Add `ClientFrame::LiveViewNavigate { .. }` to `require_local_thread_for_command` in `ws/mod.rs` and enforce `live_access::admit(..., Browser, Control)` when `phone.is_some()`.
6. **P1-3 (Wire routing & capability gating)**:
   - `LiveViewNavigate` returns `None` from `client_request_id()` in `client_frame_impl.rs`.
   - Wire `LiveViewNavigate` through `extract_live_view_req_id`, `panel_thread_id`, `panel_machine`, `clear_panel_machine`, `is_mutating_panel_frame`, `command_lock.rs`, `commands.rs`, `remote_panel/stream.rs`, `peer/panel_stream.rs`, and `remoteThreadOps.ts`.
   - Gate remote `LiveViewNavigate` on `MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE = "ui_remote_panels.browser_navigate/1"` independently in `panel_stream.rs` (older peers return `remote_outdated` without closing the stream).
   - Disable toolbar/URL submit while `isRemote && relays !== true` (including `relays === null`).
7. **P1-4 (`NO_TAB_RETRY_MS` instant wake)**:
   - Add `BrowserLiveFramesHub::wake_viewers_for_thread(&self, thread_id: &ThreadId)` resetting `entry.next_due_at = None` before `self.wake.notify_one()`.
8. **P1-5 (Browser-grade stream cadence & stable `subKey`)**:
   - Pass fixed `{ maxWidth: 960, frameIntervalMs: 125 }` to `useLiveDesktopFrame` in `RemoteBrowserLiveView` (constant across take/release so `subKey` never churns). Size `<img>` with `h-full w-full object-contain`; reject clicks in letterbox margins on `pointerdown`/`wheel`, clamp during active drags.
9. **P1-6 (Queue saturation & explicit Take Control)**:
   - Throttle/coalesce `mouse move` (~40ms) while dispatching `down`/`up`/`key`/`text`/`history`/`reload` immediately; skip `isComposing`/`Process`, forward IME `compositionend` and `onPaste` via `LiveViewInputEvent::Text` (allowing native paste on Cmd/Ctrl+V), enforce client-side `isForbiddenLiveKey`.
   - Keep "Take control" explicit via toolbar CTA; clicking the read-only frame highlights/focuses the "Take control" button instead of silently preempting an agent. Back/Forward/Reload auto-take-control only after verifying `res.ok && res.value?.liveViewControl?.controller === "you"`.
10. **P2-1..4**:
    - Cache stable React 19 wheel ref callback in a `useRef` (reading latest state via `useLatestRef`) -> 0 `useEffect`, 0 `useCallback`, 0 per-frame listener churn.
    - Prefer `frame.viewportWidth ?? liveControl?.viewportWidth ?? frame.width`.
    - Surface backend refusal details (`enable_agent_browser_access = false`, `remote_outdated`, `bad_frame`, `live_access_*`) clearly in toasts.

### A-Gate Round 2 (`thr_5e86f3daa7b7ea86cf0c26ec648a85b1`, `gemini-4-neon` `high`) — `PASS`
- Zero P0/P1 findings remaining. Build-time notes incorporated:
  - Added `ScreenTabRequest::HumanNavigate { tab_ref, .. }` to `request_tab` in both `crates/goat2-host-screen/src/screen/browser_helper/fallback.rs` and `crates/goat2-host-screen/src/screen/relay.rs`.
  - Mirrored bounded navigate semaphore (`MAX_IN_FLIGHT_NAVIGATES = 2`) in `crates/goat2-host-ws/src/ws/peer/panel_stream.rs` via `peer_live_view_queue.spawn_navigate(...)` so slow remote loads never stall `peer_live_view_queue` releases or the 1s `preview_tick` keepalive.

### Build & Implementation Notes
- Implemented `replaceRemoteBrowserSurface` in `apps/web/src/v1/seam/goat2/browser/remoteBrowserTabs.ts` rather than editing `apps/web/src/v1/rightPanelStore.ts`, keeping `python3 scripts/v1-lift.py --check` at 0 problems.
- Extracted `crates/goat2-host-screen/src/screen/live_control/navigate.rs` and `apps/web/src/v1/seam/goat2/browser/RemoteBrowserImeSink.tsx` to keep `live_control.rs` (`1000` lines), `AutomationPorts.ts` (`1000` lines), and `RemoteBrowserLiveView.tsx` (`984` lines) strictly within file-line ratchets.
- Implemented Promise `.then/.finally` control flows in `RemoteBrowserLiveView.tsx` with `useState`-cached React 19 wheel ref callback (`0` new `useEffect`, `0` `useCallback`, `0` React Compiler bailouts).

### C-Gate Reviews (`thr_93fb021bb6984be8867a9947ee82317c`, `gemini-4-neon` `high`)
- **Round 1 (`d65412785dc86359d1d09a0d1ae1337bf1bfb919`)**: `REVISE` (0 P0, 2 P1, 3 P2).
  - Fixed P1-1: updated `AutomationLiveControl.ts` `humanNavigate` + `AutomationPorts.ts` `onAfterNavigate` to compute `canonicalLoopbackOrigin(targetUrl)`, manage `authorizedLoopbackOrigin` / `inFlightAgentNavOrigin` in `try/finally`, and refresh `fence.learnCurrentDoc`, with localhost regression test in `ScreenLiveControl.test.ts`.
  - Fixed P1-2: added `clearLiveViewControl(client, target)` in `livePictureSource.ts`, called on remote tab surface transitions before `replaceRemoteBrowserSurface` and on `live_view_input` `not_in_control` refusals in `RemoteBrowserLiveView.tsx`, with regression tests in `RemoteBrowserInteractive.test.tsx`.
  - Fixed P2-1..3: `notify_revoked_leases` before `HumanReleaseControl` on `Open` fallback in `navigate.rs`; `{ timeoutMs: 25_000 }` on `HostClient.liveViewNavigate` in `watches.ts`; hidden `<textarea data-remote-browser-ime="">` sink in `RemoteBrowserImeSink.tsx` for OS Korean/CJK IME and paste parity.
- **Round 2 (`b45967f71784307ed527a65ea1dbdf4590957c9c`)**: **`PASS`** (0 P0, 0 P1 remaining).

### Verification Proofs (Fresh Runs)
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated && cargo test -p goat2-contracts`: PASS (exit 0).
- `cargo fmt --check`: PASS.
- `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-ports -p goat2-host-screen -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`: PASS (0 warnings).
- `cargo test -p goat2-host-screen live_control`: PASS (7 passed, 0 failed).
- `cargo test -p goat2-host-ws mobile_live_view_mode_tests`: PASS (4 passed, 0 failed).
- `cargo test -p goat2-host --test remote_thread_view remote_browser_live_view`: PASS (3 passed, 0 failed).
- `cargo check --workspace --all-targets --locked`: PASS.
- `node --experimental-strip-types --test apps/desktop/src/screen/ScreenLiveControl.test.ts`: PASS (4 passed, 0 failed).
- `pnpm --filter @goat2/client test src/watchCommands.test.ts`: PASS (12 passed, 0 failed).
- `pnpm --filter @goat2/web exec vitest run src/v1/seam/goat2/browser/remoteBrowserInput.test.ts src/v1/seam/goat2/browser/RemoteBrowserTab.test.tsx src/v1/seam/goat2/browser/HostBrowserLiveView.test.tsx src/v1/seam/goat2/browser/RemoteBrowserInteractive.test.tsx src/v1/seam/goat2/preview-sessions/PreviewSessionLiveView.test.tsx`: PASS (20 passed, 0 failed).
- `pnpm --filter @goat2/web exec vitest run --project browser src/v1/seam/goat2/browser/RemoteBrowserInteractive.browser.test.tsx`: PASS (1 passed, 0 failed; Light/Dark closed-tab + live Take Control visual screenshots captured & verified).
- `pnpm -r typecheck`: PASS.
- `pnpm check:ratchets`: PASS (all ceilings met, 0 compiler bailouts, `host-core-src-lines: 152077 / 152090`).
- `pnpm check:i18n`: PASS (9 languages, 8936 keys, 0 missing, 0 problems).
- `python3 scripts/v1-lift.py --check`: PASS (1571 lifted, 228 bridges, 69 externals, 0 problems).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings).
- `NOT RUN:` full workspace `cargo test --workspace` and Linux/Windows cross-platform CI (covered by GitHub Actions PR fast CI and post-merge full CI); live two-machine Pen 2 hardware E2E (`macmini` / Cloud VM) deferred to QA after PR opens.

### Follow-ups (Stacked / Non-Overlapping)
- Add native `case "human_navigate":` in `apps/browser-helper/src/tabActions.ts` once sibling lane `[Overnight-DirectCDP-1]` lands so controlled headless tabs navigate in-place instead of opening a fresh tab via the `UnsupportedOp` fallback (zero wire protocol changes required).
- `apps/mobile/` preserves paired-phone Rule 6 unchanged; interactive URL bar / `live_view_navigate` for mobile remains a separate follow-up outside `apps/mobile/src/connection/`.
