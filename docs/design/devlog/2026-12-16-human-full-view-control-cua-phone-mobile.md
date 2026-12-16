# Owner full live view and control: Computer Use, Phone Use, paired phones

## Goal

The authenticated owner sees and controls everything on every surface (desktop app, owner web, remote
peer, paired phones) for Computer Use (desktop), Phone Use (Device tab) and Browser live view. Owner
mandate 2026-12-16: "사람은 모든곳에서 다보고 컨트롤이 되어야된다고. 컴퓨터 유즈랑 폰유즈도 마찬가지야".
AI-agent privacy fences stay as they are. Browser `live_frame` capture (`direct_cdp/ops_live.rs`,
`LiveFrameCapture.ts`) belongs to a sibling PR and is not touched here.

## Baseline & Audit Evidence

Baseline `origin/goat2` 054e7b82d2 (2026-12-16). Read in code at that commit:

- `crates/goat2-host-ws/src/ws/phone_live_view.rs`: `MobileLiveView::parse(None)` was `BrowserView`:
  paired phones got browser frames only, no desktop frames, no takeover or input, and
  `LiveViewNavigate` was always refused for paired phones ("Rule 6"). Only account-verified hosted web
  got browser control and navigation (`admits_for_client`).
- `crates/goat2-host-cua/src/cua/live_frames/mod.rs` `frame_gate`: owner desktop frames closed as
  `Private` on OS secure input or a private-browsing title, and as `AppNotApproved` for credential or
  security apps. The Swift helper (`Frames.swift`, `HelperSafety.swift`) refused the same cases inside
  the `frames` RPC, so opening the Rust gate alone did not render frames.
- `crates/goat2-host-cua/src/cua/engine/live_providers.rs`: owner takeover and every owner input were
  refused with `private` on secure input or a private-mode window.
- `crates/goat2-host-device/src/device/phone_relay.rs`: the remote Device tab got no pixels and its input
  was refused while a phone was locked, showed `FLAG_SECURE` or its state was unknown;
  `apps/web/src/device/RemoteDeviceView.tsx` replaced the picture with "Screen hidden". The local Device
  tab (`apps/web/src/components/device/DeviceStreamView.tsx`, `deviceStreamSession.ts`) cleared and
  hid the canvas after a secure-screen input refusal. Physical iOS (`physical_ios/`) refused operator
  capture and input on lock and under the privacy curtain.
- Mobile (`apps/mobile/src/features/browser/`): browser and desktop live view and take-control are
  already gated on the host capabilities (`liveViewStatus.ts` `requiredPreviewFrameCapability`,
  `requiredLiveControlCapability`) and on `remoteLiveAccess` (`liveAccessPreviewGate`), so no mobile
  change is needed for view and control. The mobile route has no URL bar.

## Decisions

- Paired phones default to `MobileLiveView::Full`; `browser` keeps browser view plus browser control
  and navigation; `0/off/false/no` turns phone live view off. One `admits` serves phones and owner web;
  scopes (`orchestration:operate` for control and navigation) and `live_access::admit`
  (`remoteLiveAccess`) still apply downstream (`connection/dispatch.rs`).
- CUA owner frames keep Stopped, Paused (emergency stop, pause, screen lock: ScreenCaptureKit cannot
  picture the lock screen), Unsupported, WindowUnknown/Gone, ScreenRecordingNotGranted, app approval and
  the GOAT/driver own-window exclusion (capture feedback loop). The helper `frames` RPC takes an explicit
  `ownerView: true` (advertised as hello feature `framesOwnerView`); an older helper ignores it, gets
  `privateMode: true` and keeps refusing (fail-closed). The cross-OS live-frames driver session uses an
  owner mask with only the GOAT/driver bundle exclusion.
- Owner CUA takeover and input drop the secure-input and private-window refusals and keep stop, pause,
  lock, plan mode, revocation, exact `(pid, window_id)` targeting, app identity (now also re-checked per
  input), forbidden shortcuts, Rule 3 and Rule 4.
- Device tab: owner relay and local stream always return the picture the OS supplies; secure state is an
  informational `secureScreen`/`reason` beside the frame (contract docs updated, wire shape unchanged).
  Physical iOS gets an explicit `InputSource::{Agent, Operator}` derived from the authenticated route
  principal (never from the wire); only `Operator` skips lock, secure-screen and privacy-curtain
  refusals. Agent principals and all default entry points stay `Agent`.
- Paired-phone URL navigation is admitted on the host; a mobile URL bar is a follow-up (below).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this lane's GOAT worktree branch | coordinator thread + two Astra workers (CUA, Device) | all of the above | see PR (2026-12-16) |

## Verification Proofs

On the final head (commands run in the lane worktree):

- `cargo test -p goat2-host-ws --lib`: 493 passed, 0 failed. New
  `default_mode_lets_paired_phones_watch_and_control_browser_and_desktop` and
  `switch_values_parse_with_full_default_and_fail_closed` failed against the base
  `phone_live_view.rs` (assertions at lines 13 and 101) and pass now.
- `cargo test -p goat2-host-cua`: 981 passed, 0 failed (live_frames, live_control, agent observe
  privacy refusals included). Worker-reported: three CUA regressions failed before the fix.
- `scripts/test-computer-use-helper.sh` (worker-run): 159 HelperSafety checks, compile and SPI audits passed.
- `cargo test -p goat2-host-device`: 340 passed, 0 failed. `cargo test -p goat2-host --test remote_devices
  --test phone_ws`: 16 + 22 passed.
- `cargo clippy -p goat2-host-ws -p goat2-host-cua -p goat2-host-device -p goat2-contracts --all-targets
  -- -D warnings`: clean. `cargo fmt --all --check`: clean.
- Web: device Vitest (RemoteDeviceView, DeviceStreamViewGuards, deviceStreamSession) passed;
  `RemoteDeviceView.browser.test.tsx` (real Chromium, light and dark) passes and failed against the base
  component; `pnpm --filter @goat2/web typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`,
  `node scripts/check-web-i18n.ts` clean. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Independent review (Codex gpt-6.3-astra, high): functional APPROVE with P2/P3 only; the reviewer
  declined a security sign-off of the agent boundaries, so the coordinator checked them by reading:
  `InputSource::Operator` comes only from `stream_proxy.rs` principals and `phone_relay.rs`
  (reachable only through `ws_remote/remote_settings.rs` owner UI), media tickets are minted only by the
  bearer-authenticated `device/proxy.rs` `post_ticket` and admit view actions only.

NOT RUN: real macOS capture/input with secure input on, physical iPhone or Android hardware, Windows/Linux
cua-driver, packaged app, GOAT Dev iPhone simulator (no `apps/mobile` production change), CI.

## Open Gaps

1. Mobile URL bar for paired-phone browser navigation (host admits `live_view_navigate`; the GOAT 2 mobile
   route has history and reload only; GOAT 1 had an address bar). Next: wire a navigate method in
   `packages/client-runtime` and the mobile browser route, with a simulator proof.
2. The shared CUA input driver (pinned cua-driver) may still refuse typing into a secure field on its own;
   it has no owner-only argument. Next: a driver option for owner input, then a host flag.
3. Android may blank protected layers and external iPhone services may decline capture or HID while
   locked: OS behavior, shown honestly as "no picture" with buttons still usable.

## Update 2026-12-16 (owner reinforcement: the person completes any authentication on the phone)

Owner: "사람이 휴대폰에서 뭐 인증하거나 이런거 다 할 수 있게 해줘야 한다". Remaining operator-path refusals found
by reading `crates/goat2-host-device/src/physical_ios/` and the Python bridge, and opened for operator
input only (agents unchanged):

- `mod.rs` `execute_action_at_epoch`: incoming call (`IncomingCallActive`) and opt-in sensitive-app
  blocking (foreground bundle, `LaunchApp`, command resolution) now apply to `InputSource::Agent` only, so
  the person can answer a verification call and use banking, wallet and authenticator apps.
- `sidecar.rs`: `blockSensitiveApps` is sent only for agent input and agent launches; new
  `launch_app_for` carries `operatorInput`. `native_backend.rs`: an unknown wait_auth outcome holds
  agents only; operator launches use the operator control path.
- `bridge_script.py`: operator input skips the incoming-call refusal (it already skipped the lock refusal);
  the launch route passes `operatorInput`.
- Mobile `apps/mobile/src/features/devices` hides nothing on lock or secure state and posts the person's
  input to the authenticated `/act` route, which now takes the operator path.

Proof: `operator_input_passes_lock_incoming_call_and_sensitive_apps_while_agents_stay_refused` failed on
the previous head (`operator input refused on incoming verification call: IncomingCallActive`) and passes
now; `cargo test -p goat2-host-device` 341 passed (includes `test_bridge_script_stream.py` with new
operator cases and the updated `phone_relay_local_act_uses_the_authenticated_principal_on_a_locked_phone`);
`cargo test -p goat2-host --test remote_devices` 16 passed; clippy `-D warnings` and fmt clean.

Open: physical Android has no relay input from another machine (`phone_relay.rs` answers `unsupported`;
control rides operator grants on that machine's own screen). That is a missing transport, not a privacy
gate; next step is an adb input path for the relay.
