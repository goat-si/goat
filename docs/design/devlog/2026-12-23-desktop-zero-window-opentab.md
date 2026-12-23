# 2026-12-23 Desktop Zero-Window `screen.openTab` Hang & Definite Fast-Fail (#7090)

- **Class:** C3 (crosses desktop main/preload/automation/relay and host `TabRelay`/`FallbackTabPort`/`ws` boundaries; no wire-breaking schema changes).
- **Base commit:** `aac231cf0d` (`origin/goat2`; initial exploration started at `612f3c7dc0`, fast-forwarded cleanly before PR open).
- **Issue:** #7090 (`bug(desktop,browser): screen.openTab hangs 30s -> unknown_outcome when desktop app has zero open windows`).

## Problem & Root Cause (inferred from code pinned to `612f3c7dc0`)

1. `apps/desktop/src/preview/automation/AutomationPorts.ts:372-441` (`openAgentTab`) delegates tab creation to `deps.renderer.open(...)` and awaits guest attachment for `openWaitMs` (30s).
2. `apps/desktop/src/preview/Manager.ts:719-725` calls `emitAgentTab(...)`, which forwards through `apps/desktop/src/preview/ipc.ts:677` into `forwardEvents` (`apps/desktop/src/mainSubsystemInstall.ts:495-499`). When zero desktop windows exist (`liveAppWindows().length === 0`), `forwardEvents` loops zero times and silently drops the IPC while `renderer.open` still returns `true`.
3. After 30s, `AutomationPorts.ts:431-438` sees `!tab.seen`, removes the tab, and returns `{ kind: "unknown", requestId, reason: "not_in_ledger" }`, which `crates/goat2-host-screen/src/screen/tabs/relay_send.rs:126-135` surfaces to agents as `unknown_outcome` (`effectStarted: true`, poisoning subsequent calls in the cell).
4. Meanwhile, `crates/goat2-host-screen/src/screen/headless_browser/fallback.rs:284-311` computes `desktop_ready()` from `self.desktop.serves() && self.desktop.is_attached()`, so `screen.run` `availability.tab` reports `available: true` even when the desktop cannot host tabs.
5. `apps/desktop/src/main.ts:644-650` logs nothing to `desktop.log` when a main window closes (`closed`) or its `webContents` is destroyed (`destroyed`).

## Architecture Decision: Option A vs Option B

We evaluated the two design options against the live codebase:

| Dimension | Option A: Desktop Hidden Background Window Auto-Bootstrap + Definite Fast-Fail | Option B: Mark 0-Window Desktop Unavailable & Route to `FallbackTabPort` (`HeadlessBrowser`) |
|---|---|---|
| **Login sessions & profiles** | Preserves Electron `BrowserSession` partitions (`persist:...`), cookies, logins, and named `profileId` tabs. | Separate Chromium profile with no desktop logins; `fallback.rs:593-609` explicitly refuses `FillSecret`, `FillLogin`, `FillCard`, and named `OpenWithProfile` with `UnsupportedOp`. |
| **UI & tab ownership continuity** | Opening GOAT later (`activate`, tray, deep link) reveals the same hidden window in place with all agent tabs mounted in `Goat2BrowserHost`, visible in right-panel surfaces, and supporting Take Over / Return. | Once the desktop window reopens (`desktop_ready() == true`), `fallback.rs:543-590` routes `ListTabs` only to `Desktop`, hiding still-live `Headless` tabs from `listTabs()` and making them invisible to the desktop UI. |
| **No system Chrome / helper off** | Works with GOAT Desktop's bundled Electron renderer even when `GOAT2_BROWSER_HELPER=0` or no Chrome is installed. | Fails with `browser_not_installed` / `helper_unavailable` even though GOAT Desktop is running. |
| **Focus & cross-OS safety** | `BrowserWindow({ show: false })` with `stayHidden` suppresses `revealOnLaunch` on `ready-to-show` and Linux `did-finish-load`; never calls `show()`/`showInactive()`/`focus()`. | No desktop window created, so never steals focus. |
| **Failure / unavailability path** | If bootstrap cannot create a window or becomes unavailable (quitting, creation failure, crash/close before ready), returns definite `AutomationRefusal` (`nothingSent: true`) immediately without waiting 30s and updates relay capability `"tabs_unavailable"` so `FallbackTabPort` reflects true availability (and can fall back to `HeadlessBrowser` when desktop genuinely cannot host tabs). | Always falls back to `HeadlessBrowser` when 0 windows are open. |

### Choice: **Option A (Primary) + Truthful `tabs_unavailable` Capability Fallback Bridge**

- **Primary path (Option A):** When `openAgentTab` runs with 0 open windows, main-process `createAgentTabHost` (`apps/desktop/src/window/agentTabHost.ts`) single-flight creates a hidden background main window (`show: false`, `stayHidden: true`, zero focus steal across macOS/Linux/Windows) with a temporary `backgroundThrottling` hold and waits (bounded by `deadlineAt` / timeout) for the renderer's `Goat2BrowserHost` to signal `PREVIEW_AGENT_TAB_READY_CHANNEL` (`{ active: true }`, mirroring `PREVIEW_PERMISSION_DOCK_READY_CHANNEL`).
- **Definite fast-fail:** If no window can be created, the app is quitting, or the hidden window closes/crashes/fails to become ready before anything is dispatched to the renderer, `openAgentTab` returns `AutomationRefusal` (`kind: "refused", nothingSent: true`, reason `"unavailable"` or `"expired"`) immediately — never waiting 30s (`openWaitMs`) and never returning `unknown`.
- **Availability alignment (clean interop with `FallbackTabPort`):** `ScreenRelay` advertises `"tabs_unavailable"` in the existing open `ScreenRelayCapabilities` list whenever desktop tab hosting is unavailable (e.g., hidden-window bootstrap failed or disabled, or app quitting). `TabRelay::tabs_available()` and `FallbackTabPort::desktop_ready()` respect this flag so `screen.run` `availability.tab` never reports false `available: true` (and `FallbackTabPort` can even fall back to `HeadlessBrowser` if available while desktop cannot host windows). Once a window becomes ready again, `ScreenRelay` re-attaches without `"tabs_unavailable"`.
- **Observability:** Structured, secret-free `desktop.log` lines record main window creation (`hidden` flag), `closed`, `render-process-gone`, and `webContents` `destroyed` events with numeric IDs and remaining window counts.

## Plan (Files & Verification)

- **Desktop:**
  - `apps/desktop/src/preview/mainChannels.ts`, `channels.ts`, `preload.cts`: extracted boot-chunk preview channels to stay within the 200 KB boot bundle budget; added `PREVIEW_AGENT_TAB_READY_CHANNEL` readiness signal ref-counted from `onAgentTab` subscribe/unsubscribe.
  - `apps/desktop/src/window/agentTabHost.ts` + `agentTabHost.test.ts`: pure, unit-testable single-flight hidden-window bootstrap & readiness state machine with temporary `backgroundThrottling` hold, immediate abort on `closed`/`destroyed`/`render-process-gone`/non-retryable `did-fail-load`/quitting/relay cancel, and `AGENT_TAB_READY_DEADLINE_HEADROOM_MS = 500` reply headroom before `deadlineAt`.
  - `apps/desktop/src/preview/automation/relayDeadline.ts`, `AutomationPort.ts`, `AutomationPortsContract.ts`, `AutomationPorts.ts`, `ZeroWindowOpenTab.test.ts`, `Manager.ts`: `onRelayRequestCancelled`, `renderer.ensureReady(...)`, and immediate `"unavailable"` definite refusal (`nothingSent: true`) without waiting 30s (`openWaitMs`).
  - `apps/desktop/src/window/attachMainWindow.ts`, `main.ts`, `mainReady.ts`, `mainIpcHandlers.ts`, `mainQuit.ts`, `mainSubsystems.ts`, `mainSubsystemInstall.ts`: hidden bootstrap window wiring, Dock/tray/deep-link reveal preserving saved maximized state, bounds-save guard for hidden windows, quit-state hooks, and structured `desktop.log` lifecycle logging (`created`, `closed`, `webContents destroyed`, `render-process-gone`).
  - `apps/desktop/src/screen/ScreenRelay.ts`: `canHostTabs` / `setTabHostAvailable`, `lastSentTabsAvailable` flush after initial attach ack, `hostSupportsCapUpdate` negotiation from `host_status.screenRelayCapUpdate` (so a new desktop never sends a destructive repeat `desktop_screen_attach` to an older host), and `if (!wasAttached)` guard on `resetAgentBrowserPolicyFloor()`.
- **Contracts & Host (Rust):**
  - `crates/goat2-contracts/src/subscribe/host_frame_status.rs` (+ regenerated `packages/contracts-rs/`): added optional `HostFrame::HostStatus::screen_relay_cap_update: bool` (omitted when false).
  - `crates/goat2-host-ws/src/ws/feeds_status.rs`, `conn_support.rs`, `tests.rs`: advertises `screen_relay_cap_update` when relay is served; parses `TABS_UNAVAILABLE_CAPABILITY` and applies in-place capability updates on same-connection/same-epoch `desktop_screen_attach`.
  - `crates/goat2-host-screen/src/screen/relay.rs`, `relay/tab_relay.rs`, `relay/tests.rs`, `headless_browser/fallback.rs`, `headless_browser/tests.rs`, `tabs/args.rs`, `tabs/tests.rs`: `TABS_UNAVAILABLE_CAPABILITY`, `TabRelay::tabs_available()`, in-place `TabRelay::update_attachment_caps(...)`, `FallbackTabPort::desktop_ready()`, and accurate `"unavailable"` `refusal_step`.
  - `crates/goat2-host-core/src/core/commands/ws_host.rs`: aligned `screen_relay_ready` with `tabs_available()`.

## Progress, Audits & Verification Log

- **Red-first reproduction (at `612f3c7dc0` before fix):** `node --test apps/desktop/src/preview/automation/ZeroWindowOpenTab.test.ts` failed all 3 tests with `actual: 'HUNG'`, confirming the 30s hang when no renderer window is attached.
- **Independent Codex Review Round 1 (FAIL — 2 P1, 1 P2 -> all fixed):**
  1. P1 deadline race between `agentTabHost` wait and `TabRelay::reply` timeout -> fixed with `AGENT_TAB_READY_DEADLINE_HEADROOM_MS = 500` + unit test.
  2. P1 repeated `desktop_screen_attach` replacing `Attachment` and poisoning live tabs/pending calls/permission guides -> fixed with in-place `TabRelay::update_attachment_caps` + `conn_support.rs` wiring + Rust unit test.
  3. P2 `ScreenRelay.setTabHostAvailable` losing transitions while `!attached` -> fixed with `lastSentTabsAvailable` flush on attach ack + unit test.
- **Independent Codex Review Round 2 (FAIL — 1 P1 -> fixed):**
  - P1 new desktop connected to an older host without in-place capability update would trigger destructive detach on repeated `desktop_screen_attach` -> fixed via optional `HostStatus.screen_relay_cap_update` capability negotiation (`goat2-contracts` + `goat2-host-ws` + `ScreenRelay.ts`), plus `if (!wasAttached)` guard on `resetAgentBrowserPolicyFloor()`, plus older-host & WS regression tests.
- **Fast-forward to `aac231cf0d`:** Fast-forwarded branch cleanly onto `origin/goat2` (`#7057`) and re-blessed `packages/contracts-rs/`.
- **Independent Codex Review Final (`aac231cf0d`): `VERDICT: PASS (0 P0/P1)`**, with 1 P2 (`agentTabHost.ts`: track hidden-bootstrap ownership per window via `WeakSet` instead of per initiating waiter so cancelling the initiating request doesn't prevent `bootstrapBlocked` when a shared hidden window fails) — fixed immediately.
- **NOT RUN:**
  - `NOT RUN:` Live packaged Electron GUI manual tray/Dock smoke test on macOS/Windows/Linux desktop displays (this lane runs on a headless Linux build host; hidden-window reveal, focus suppression, bounds persistence, preload readiness, and `desktop.log` lifecycle wiring are covered by unit/VM/source-contract tests).
  - `NOT RUN:` Full `cargo test --workspace` (scoped to changed crates `goat2-contracts`, `goat2-host-screen`, `goat2-host-ws`, `goat2-host-core`; `ci:rust-test`, `ci:rust-full`, and `ci:web` labels will run CI across the repo).
  - Note: earlier full `pnpm --filter @goat2/desktop test` ran 2,247 tests (2,238 pass, 8 skipped, 1 pre-existing unrelated Linux host `EPERM` in `apps/desktop/src/passkeys/PasskeyBridgeServer.test.ts:593` attempting `rmSync('/run/user/1000')`).
