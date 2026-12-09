# 2026-12-09 Remote live access opt-out (S1 + S2) and server computer-use consent (S10, #4146)

Branch `goat2_live_access_s1_s2_s10`, base `origin/goat2` @ `95d7eba3ee`. Class C4 (security, Pen 2 live access,
contracts). Owner policy 2026-12-09: default allow all (opt-out). Out of scope (cc-05 S11-S13 and updater lanes):
`DeviceSettingsScreen.tsx`, USB `allowControl` default, `resolve_caller_project`, `fleet_updater`, `runtime_install*`.

## Audit (origin/goat2 95d7eba3ee, read from code)

- Remote desktop and browser live view: `/mesh/panel_stream` arms `SubscribePreviewFrames`, `LiveViewTakeControl`,
  `LiveViewReleaseControl`, `LiveViewInput` (`crates/goat2-host-ws/src/ws/peer/panel_stream.rs:252-362`), gated only by
  peer trust (`panel_peer_allowed`, ControlThreads) and viewer caps. Takes and inputs run later on the per-connection
  `LiveViewControlQueue` worker (`crates/goat2-host-ws/src/ws/live_view_control.rs:73`), which drains buffered ops even
  after the connection drops its sender.
- Paired phones: live view frames on the phone `/ws` are gated by `MobileLiveView` (env `GOAT2_MOBILE_LIVE_VIEW`,
  default browser view only) and scopes (`crates/goat2-host-ws/src/ws/phone.rs:123`, `:611`).
- Remote devices: `device_settings` `phoneFrame` / `phoneInput` over `PeerRpcBody::UiSettings`
  (`crates/goat2-host-core/src/ws/remote_settings.rs:745`), executed by `core/commands/device_settings.rs:86-99`.
- Paired phones and devices on a goat2 owner: the phone router mounts only `/ws`, speech, voice, assets, uploads and
  artifacts (`phone.rs:505-536`); `/api/device/*`, `/api/device-hub/*` and their media tickets accept only the UI
  bearer token (`crates/goat2-host-device/src/device/proxy.rs:256`, `:703`); phone `device_settings` is
  `LocalUiOnly` (`phone.rs:1159`). The mobile `useDeviceHubAccess` bearer/DPoP media-ticket path
  (`packages/v1/client-runtime/src/state/deviceHubAccess.ts`) only works against GOAT 1 (legacy relay) owners. So on a
  goat2 owner a paired phone reaches no device route, ticket or socket today; this slice pins that by test so any future
  phone device route must pass the fence.
- #4146: `computerUseEnabled` is agent-writable both ways (`crates/goat2-host-ports/src/control/settings.rs:768`,
  `build_update_frame` `:909`); a remote agent write goes `environment.settings_update {host}` -> sender
  `validate_patch` -> `PeerRpcBody::UiSettings` (`crates/goat2-host-core/src/control/settings.rs:88`). The owner cannot
  tell an agent-origin UiSettings frame from a person's (same as every other person-only key today).
- Ratchets at base: `rust-file-lines-over-1000` 230/230 (no file may cross 1000), `host-core-inner-fields` 61/61 (no new
  Inner field), `host-core-src-lines` 170133/170313, `goat2-host-src-lines` 14353/14355.

## Plan

### S1 contracts
- New `crates/goat2-contracts/src/live_access.rs`: `LiveAccessMode` (`off|view|control`, default `control`, ordered),
  `LiveAccessSurface` (`devices|desktop|browser`), `RemoteLiveAccess { devices, desktop, browser }` (each
  `#[serde(default)]` = control), `RemoteLiveAccessPatch` (all optional, deny unknown, at least one field),
  `LIVE_ACCESS_CAPABILITY = "live_access/1"`, helpers `mode(surface)`, `apply(patch)`, `lowered(prev, next)`.
- `HostSettings.remote_live_access: RemoteLiveAccess` (serde default, TS optional), read in the settings file decoder.
- `ClientFrame::UpdateSettings.remote_live_access: Option<RemoteLiveAccessPatch>` (skip when none, null refused) and
  `Command::UpdateSettings` mapping; applied in `execute_8_9_14.rs`.
- Person-only: `remoteLiveAccess` in `PERSON_ONLY_KEYS` + descriptor (`agent_writable: false`) + reason; never in
  `build_update_frame`. A remote full peer person changes it through `update_settings` over `UiSettings`
  (`ManageSettings`); phones cannot (`UpdateSettings` is LocalUiOnly for phones, `phone.rs:1538`).
- Regenerate `packages/contracts-rs` (`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`).

### S2 owner-side enforcement and generation fence
- `goat2-host-kit/src/live_access.rs`: `LiveAccessFence` (Arc; current modes + per-surface generation in a
  `watch`). `admit(surface, need) -> Result<LiveAccessTicket, LiveAccessDenied>`, `ticket.is_valid()` (generation
  unchanged and mode still >= need), `subscribe()`. A generation is bumped only when its surface is lowered
  (control->view, any->off). `SettingsStore` owns the fence and bumps it inside `update` / `import_if_absent` before
  publishing, so a reader of the new settings always sees the new generation (no lag task).
- `WsHost::live_access() -> Option<LiveAccessFence>` (default None = host serves no settings = no enforcement, no
  advertisement); `Host` returns its store's fence. `live_access/1` is added to the peer hello
  (`hello_for_host`) and the phone hello only when `live_access()` is Some.
- `/mesh/panel_stream`: `SubscribePreviewFrames` needs the surface at `view`; take/input need `control` (release always
  allowed). Refusal reasons `live_access_off` / `live_access_view_only`. Takes and inputs carry their ticket into the
  `LiveViewControlQueue` op; the worker re-checks it right before `take_control` / input, so an op admitted before a
  lowering never runs after it (local UI ops carry none). The stream's select loop watches the fence: on a lowering it
  revokes all live control of the stream (`revoke_all_thread_tokens` + `revoke_and_rotate`) and drops preview subs of
  surfaces now `off` with an error frame.
- Paired phone `/ws`: `PhoneSession::frame_allowed` also admits live view frames through the fence (min of
  `MobileLiveView` and the setting; the env switch stays as is), takes/inputs carry tickets into the queue; a lowering
  closes the phone stream (`wait_closed`), which drops its subs and control; the phone reconnects under the new policy.
- Peer `device_settings`: `phoneFrame` needs devices `view`, `phoneInput` needs `control`, checked in the
  `UiSettings` arm before the command. In-flight: the ticket rides a task-local scoped around the command;
  `device_settings::run` re-checks it right before `relay_phone_input` and after `relay_phone_frame` (pixels of a frame
  that finished after a lowering are dropped). A test pins that the task-local reaches `run` (stale ticket -> refused).
- Untouched: lockscreen / secure-screen withholding, `blockSensitiveApps`, emergency stop (`stop_computer_use` from
  peers and phones stays allowed in every mode), peer trust checks.

### S10 (#4146)
- Owner decision: `computerUseEnabled` stays default true (servers included); agents can turn it off but never on.
  `validate_value_for_key` refuses `true` with `PermissionDenied` / `setting_person_only_enable` (local and remote
  agent paths both validate on the sending host); descriptor text says so. OS grants, per-app admission, audit,
  privacy and stop are unchanged. Remaining gap (documented): an older sending host or a shell agent holding the UI
  token (`goat2 computer-use on`) is not an agent-surface caller; the owner cannot tell origin on `UiSettings`.

## Tests (red first)
- contracts: defaults (missing field -> all control), file round trip, patch refusals (empty, null, unknown).
- host-kit: fence admit/deny, lowering bumps only that surface, raise does not, ticket invalid after lowering.
- host-ports: `remoteLiveAccess` is person-only for `validate_patch`; `computerUseEnabled: true` refused, `false` ok.
- host-ws panel stream / phone: subscribe refused when off; take/input refused in view; an admitted queued input is
  dropped after a lowering; hello carries `live_access/1`.
- two-host `crates/goat2-host/tests/remote_devices.rs`: phoneFrame refused when devices off, phoneInput refused in view,
  allowed by default.
- phone router does not serve `/api/device*` (pin).

## A-gate (Grok 4.7 xhigh, owner directive 2026-12-09: Grok for new subagents)

Round 1 FAIL, three P1s, all taken into the build (no second plan round; the C-gate reviewed the result):

1. Paired-phone live view runs on the local UI loop (`ws/mod.rs`), not a phone loop: the phone branch now admits
   there, puts tickets on takes and inputs, registers the synchronous revoker and drops previews of surfaces now `off`.
2. Device input was fenced before awaits and the hub write runs in a spawned task (task-locals do not follow): the
   ticket is passed explicitly into `relay_phone_input_fenced` and checked right before `phys.send_input` and right
   before each hub message (a refused swipe sends its closing message so nothing stays pressed).
3. The computer-use refusal was planned in `validate_value_for_key`, which the person's `goat2 settings set` shares:
   it lives in `agent_value_refusal`, called only from `validate_patch` and the agent CLI parser.

P2 decisions: re-admit after `validate_peer_thread_cwd` (done); a take that commits during a lowering is given back
(done). Not done, by decision: bumping `HOST_SETTINGS_FILE_VERSION`. An older build that rewrites settings.json drops
`remoteLiveAccess` (back to control); a version 2 file would instead make the older build read every setting as its
default and refuse all updates, which reopens access too and loses every other setting. Downgrade stays documented.

## Build decisions

- The fence lives in `goat2-host-kit` (`live_access.rs`), owned by `SettingsStore` (no new `Inner` field). `set`
  bumps the lowered surfaces' generations and runs `on_lowered` listeners before the store publishes; listeners only
  clear flags and give back this connection's leases (`release_thread_for_connection`, which spawns its own cleanup).
- `WsHost::live_access()` defaults to None (no settings, no enforcement, no `live_access/1`); `Host` returns its fence.
- Refusal reasons: `live_access_off`, `live_access_view_only`, `live_access_revoked` (admitted, then lowered).
- A sending host refuses `remoteLiveAccess` to a peer without `live_access/1` (`remote_outdated`), since an older
  owner ignores the field and would answer ok.
- `MobileLiveView` (`GOAT2_MOBILE_LIVE_VIEW`) stays an extra phone gate; the setting is the owner's opt-out on top.
- `phone_relay.rs` tests moved to `phone_relay_tests.rs` so the file stays under 1000 lines (ratchet 230/230).

## C-gate (Grok 4.7 xhigh)

Round 1 FAIL on one P1: `phone_relay.rs` crossed 1000 lines (fixed as above). P2s fixed: per-message fence on hub
input, live access surface gated on `live_access/1` only, the remote preview test now requires `live_access_off`, and
the phone loop applies a pending lowering before each select (the select is unbiased). P2 kept: a preview frame
already queued on a connection can still be written once after a lowering (control ends synchronously).

Round 2 FAIL on one P1: a hub input cut short sent only its last message, so a shifted iOS key (shift down, key down,
key up, shift up) could leave the key down. Fixed without a third round (repo rule: at most two): a refused input sends
every release still owed, in order (`is_release`: touch end or lift, key up), then closes the socket; unit test
`releases_are_the_lifts_and_key_ups_of_every_hub_protocol`. P2 kept: `/mesh/panel_stream` handles a lowering in its
biased select arm (second, before any write arm), and a physical iOS input is one fenced call.

## Verification

Observed on the lane machine (macOS), branch head at PR time:

- Red first: with enforcement switched off (`Host::live_access` returning None, then `fence_check` always Ok) the new
  tests failed: `phone_live_view_follows_the_owners_remote_live_access`, `a_remote_live_preview_follows_the_owners_remote_live_access`,
  `owner_advertises_live_access_once_it_enforces_it`, `an_input_admitted_before_an_opt_out_never_reaches_the_device`.
  All pass with it.
- `cargo test` for goat2-contracts, goat2-host-kit, goat2-host-ports, goat2-host-ws, goat2-host-core, goat2-host-peer,
  goat2-host-cli, goat2-host-device (test-support): all pass after the count and fixture updates; one load flake
  (`scheduled_tasks::cadence_tests::ticker_loop_backs_off...`) passed on rerun.
- `cargo test -p goat2-host` (all 138 test binaries, RUST_TEST_THREADS=4): one failure,
  `core_behaviour::shutdown_ends_starts_in_flight_and_those_waiting_for_a_slot`, which passed alone on rerun (scheduler
  shutdown, not touched here).
- `cargo clippy --all-targets --locked -D warnings` on the touched crates and `cargo fmt --check`: clean.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, then without bless: pass.
- `pnpm -r typecheck`: pass. `pnpm check:ratchets`: pass (rust-file-lines-over-1000 230/230, host-core-inner-fields
  61/61, host-core-src-lines 170218/170313). `node scripts/check-discipline.ts`: 0 findings. `scripts/v1-lift.py`: 0 problems.

NOT RUN: a live two-machine Pen 2 check with a real desktop, browser tab or device; a paired phone on a device or
simulator (no mobile code changed); Linux and Windows runs; full CI (`scripts/ci-full.sh`).

