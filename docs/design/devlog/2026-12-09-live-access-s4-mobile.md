# 2026-12-09 Remote live access S4: mobile read-only modes and honest live previews

Branch `goat2_live_access_s4_mobile`, base `origin/goat2` @ `d04009cf6b` (#4818 `dfe170a3a8` S1+S2+S10 and #4821
`708558a655` Hermes guard included). Class C3 (client contract: a new phone session method; mobile UI). Follows
[2026-12-09-live-access-opt-out-s1-s2-s10](2026-12-09-live-access-opt-out-s1-s2-s10.md).

## Audit (origin/goat2 d04009cf6b, read from code)

- Mobile on a GOAT 2 host is a paired phone. `UpdateSettings` is `LocalUiOnly` on the phone socket
  (`crates/goat2-host-ws/src/ws/phone.rs:1547`) and `serverUpdateSettings` is in
  `GOAT2_PHONE_LOCAL_ONLY_RPC_METHODS` (`packages/v1/client-runtime/src/goat2/phonePolicy.ts:93`), so a phone cannot
  change `remoteLiveAccess` on any machine. `SubscribeSettings { machine: Some(_) }` is `LocalUiOnly` too
  (`phone.rs:1522`): a phone reads only its paired host's settings.
- The phone session projected five `HostSettings` fields into the GOAT 1 `ServerSettings` shape
  (`session.ts` `toV1ServerSettingsInput`); `remoteLiveAccess` never reached the app.
- `phone_hello` carries `live_access/1` only when the host enforces the setting (`phone.rs:758`).
- A refused preview subscription arrives as `Goat2SubscriptionError { code: "live_access_off" }`; a refused take or
  input as a command error with `reason` `live_access_view_only` / `live_access_revoked`
  (`crates/goat2-host-ws/src/ws/live_access.rs:43`). Mobile classified both as a generic "could not load".
- Threads on another machine (`goat2-remote:<node>:<thread>`) are relayed by the paired host and governed by the
  owning machine's setting, which a phone cannot read.

## Decision (origin, 2026-12-09: Option A)

The mission also asked for toggling a peer's modes from Mobile. That would cross #4818's phone boundary, so the origin
chose Option A: read-only modes of the paired host, "update the host" for a host without `live_access/1`, honest
off / view-only / revoked preview states, Take control hidden in view-only. A lower-only phone path (Option B) may come
later as its own C4 host slice; never a phone path that raises access.

## Build

- `packages/v1/client-runtime/src/goat2/remoteLiveAccessMethods.ts`: `goat2.subscribeRemoteLiveAccess` answers
  `outdated` without reading settings when the hello lacks `live_access/1`; otherwise it maps the host's
  `subscribe_settings` feed to the three modes (missing field = `control`, the contract default) and drops repeats.
  Exported as `@goat/client-runtime/goat2/remote-live-access`. It opens its own `subscribe_settings` while a screen
  that needs it is mounted (settings frames are small and rare).
- `apps/mobile/src/features/settings/remoteLiveAccess/`: pure logic (`liveAccessPreviewGate`, copy), the
  `useRemoteLiveAccess` hook (follows reconnects and replaced sessions), and `RemoteLiveAccessSection` on Settings >
  Agent behavior, one per selected machine, environment-wide only. GOAT 1 servers render nothing.
- Browser/desktop live view (`BrowserPreviewRouteScreen.tsx`, 999 lines, under the ratchet): on the paired host's own
  threads, off never opens the stream and names the surface; view keeps frames, hides Take control (Release stays
  while in control) and says it is view only. `liveViewStatus.ts` classifies and describes the three refusal reasons,
  so another machine's refusals read honestly too.
- Device preview (`DevicePreviewRouteScreen.tsx`): off never opens the device stream; view wraps it in
  `pointerEvents="none"`, disables Home/Back/App switcher/Rotate and shows a view-only line; Shut down is disabled
  (and refused in `shutDownDevice`) for both off and view. This gate is
  client-side only: the host fences devices for a peer's `phoneFrame` / `phoneInput`
  (`crates/goat2-host-core/src/ws/remote_settings.rs:749`), not the device-hub path a phone uses, which a GOAT 2
  host does not mount on the phone router (`crates/goat2-host-ws/src/ws/phone.rs:525`).
- 14 new strings in all 9 catalogs.

## A-gate and C-gate (codex xai/grok-4.7 xhigh)

- A-gate PASS (no P0/P1). Confirmed local threads follow the paired host's fence on the phone `/ws` loop and
  `goat2-remote:` threads the owner's `/mesh/panel_stream` fence; `outdated` and the `control` default match the host.
  P2 fixed: view-only device preview also disables Shut down; the devlog no longer claims a host fence on the phone's
  device path. P2 kept: a take or input refused on another machine shows the host's own sentence
  (`liveViewControlQueue.ts` `formatLiveViewActionError`) but does not switch to the view-only notice; doing that needs
  `useGoat2LiveView.ts` (993 lines) to expose the reason. P3 kept: the three rows show without modes while loading.
- C-gate round 1 FAIL on one P1: with devices off the options menu still offered Shut down (`/api/device/shutdown`
  checks only the bearer, `crates/goat2-host-device/src/device/proxy.rs:635`). Fixed: disabled and refused for off
  and view; the device test now renders the menu items with `canShutdown` and fails without the fix. No second round
  (repo rule: only after a P0/P1, at most two; the fix is a one-line condition with a red-first test). P2 kept: until
  the host answers, the device gate stays open (Option A: unknown never blocks). P3 kept: Stop stays in view-only
  (emergency stop is allowed in every mode, #4818); GOAT 1 servers show the loading rows briefly.

## Verification

Observed on mac-studio (macOS), head `d5d1b6cca91`:

- Red first: the client-runtime test failed with the module missing, then passed (4/4). With the screen and status
  changes stashed, the new browser/status tests failed (4 of 17) and the device tests failed (3 of 4); all pass with
  them.
- `apps/mobile` `pnpm run test`: 846 files, 8109 passed, 1 skipped (includes `hermesRuntimeSafety.test.ts` and
  `i18n/catalogs.test.ts`). The first full run caught two screen tests that load dependencies one by one; each now
  mocks the new hook or section.
- `apps/mobile` and `packages/v1/client-runtime` `tsc --noEmit`: exit 0. `client-runtime` `src/goat2` tests: 570 passed.
- `pnpm check:ratchets`: pass (`file-lines-over-1000` 4/4). `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts`: 0 findings.

NOT RUN: Release Hermes build on the `GOAT Dev iPhone` simulator and its PR screenshot (mac-studio has no Xcode, only
Command Line Tools); a live paired phone against a host with each mode; Android.
