# Part 6A-4 + 6B-1: agent browser access, browser live view by default, strict-guards truth

Date: 2026-12-09. Lane: goat2_part6a4_6b1_browser_egress_strict_guards. Base: origin/goat2 d61e5c523a.
Pre-build audit: gpt-6.1-terra high, 8 rounds, final PASS (blueprint kept in the lane's scratch folder).

## What changed

- **enableAgentBrowserAccess** (person-only HostSettings switch, default true; v1
  packages/v1/contracts/src/blockedBrowserHosts.ts:34). Settings file, update_settings, CLI and the
  settings MCP schema carry it; agents can never write it (PERSON_ONLY_KEYS).
- **Runtime browser gate.** screen::browser_policy::BrowserPolicySource is read at the top of every
  agent tab call (tabs.rs call_impl). Agent access off, or the built-in "browser" skill disabled,
  refuses with browser_disabled (nothingSent) before the tab table, site notes or any browser. The
  supervisor defaults to deny-all; host_open installs SettingsBrowserPolicy over the settings watch,
  so a switch flipped mid-cell applies to the next call. Turn start (permit.rs) drops the browser
  skill with the same policy. The live capability mask in core/actor.rs:209-212 is owned by lane
  C-1/6A-1 and still needs the same term (cross-lane dependency); until then the runtime refusal is
  the truthful backstop.
- **Structured unavailability.** TabPort::unavailable_reason lets the headless browser-helper
  fallback answer browser_not_installed / helper_unavailable instead of the generic
  browser_unavailable ("open the GOAT desktop app").
- **Paired-phone live view** (GOAT2_MOBILE_LIVE_VIEW, now MobileLiveView, read once per phone router):
  unset = browser tab frames only (redacted, fail-closed browser live frames, orchestration:read);
  1/true/on/full = also desktop frames and paired-person takeover/input (unchanged opt-in);
  0/false/off/unknown = nothing. Desktop frames and takeover stay opt-in because they expose
  arbitrary desktop windows or send input, and the CUA takeover slice (S3+S4) has not landed.
- **Viewer caps** for every live preview subscription (ws/mod.rs): 4 per connection, 16 per host
  process, refused with preview_viewer_limit; slots free when the subscription ends.
- **cuaStrictInputGuards truth on mobile.** packages/v1/client-runtime/src/goat2/session.ts projected
  only three host settings, so the v1 decode default (false) showed while the host default is true.
  It now projects cuaStrictInputGuards and enableAgentBrowserAccess with host defaults. The mobile
  description now says what the Rust guards do (paste block; chat send, off-window click and
  table-cell checks; approvals are separate), in all nine catalogs.
- **Blocked browser hosts are not claimed.** GOAT 2 hosts advertise capability
  blockedBrowserHosts: false; the mobile editor says the computer does not block hosts yet.

## Deferred (contract recorded, not built)

Rust enforcement of blockedBrowserHosts needs browser-side interception in the Electron per-session
egress dispatcher (apps/desktop/src/preview/automation/egressGuard.ts) and the helper SOCKS5 proxy
(apps/browser-helper/src/egressPolicy.ts), staged commit with acknowledgements, backend-wide
inventory/close-all, and independently enforceable exclusivity (supervisor-owned spawn ledger with
verified termination, or OS generation fencing) before activation; otherwise activation is refused.

## Verification (head rebased on origin/goat2 a6b732cb14)

- cargo fmt --check clean; cargo clippy -D warnings (all targets) clean on goat2-contracts, goat2-host-screen,
  goat2-host-ws, goat2-host-ports, goat2-host-core, goat2-host-cli, goat2-host.
- cargo test: goat2-contracts (all, incl. generated + p6a_agent_browser_access), goat2-host-screen 319+1,
  goat2-host-ws 273, goat2-host-ports 123, goat2-host-cli 86, goat2-host-core 1468 (3 ignored); goat2-host
  integration tests mcp_control_extended, phone_live_view, remote_settings, remote_settings_mcp, worktree_restore.
- Red first: with the tab gate and reason mapping removed, the four new tab tests failed
  (browser_unavailable instead of browser_disabled / browser_not_installed); with session.ts reverted,
  mobileRpcMethods.test.ts failed (cuaStrictInputGuards false).
- TypeScript: typecheck goat2-client, v1/contracts, v1/client-runtime, mobile, web, contracts-rs clean; vitest
  mobileRpcMethods 15/15; mobile SettingsServerControlsRouteScreen pass; pnpm check:ratchets exit 0.
- origin/goat2 a6b732cb14 is red on apps/mobile src/i18n/catalogs.test.ts for seven MobileBotChatSwitcher.tsx
  strings (not in this change).
- Pre-build audit gpt-6.1-terra high: PASS on round 8. Code review gpt-6.1-terra xhigh: APPROVE, no P0/P1.

Fix forward (P2 from the code review): peer panel preview streams (crates/goat2-host-ws/src/ws/peer/panel_stream.rs)
do not take the viewer caps yet; the unsupported blocked-hosts notice in the mobile editor is English only.
Cross-lane: the live capability mask (crates/goat2-host-core/src/core/actor.rs) needs enable_agent_browser_access
(lane C-1/6A-1). GOAT 1 also has per-project browser overrides (ProviderSessionManager.ts:263-289); this change is
host-wide only.

NOT RUN: macOS and Windows runs; cargo test --workspace; full mobile and web suites; GOAT Dev iPhone simulator
boot and screenshot (Linux build host; required PR evidence for the apps/mobile change, to be done on a Mac); live
phone live-view session end to end. Disk on the build host fell to 35 GB free during the run (below the 40 GB floor).
