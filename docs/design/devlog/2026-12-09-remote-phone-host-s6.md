# 2026-12-09 Remote Phone Use over Pen 2: `screen.phone({ host })` (S6 / Track 6C-3)

Branch `goat2_remote_phone_host`, base `origin/goat2` @ `551538beee` (#4818 `dfe170a3a8` is in it). Class **C4**
(remote device control, peer wire contract, secrets invariant). Lane brief: "Remote Device Offloading S6 / Track 6C-3".
Not touched: `crates/goat2-phone/src/cover.rs` (#4828), the emergency-stop lines of
`crates/goat2-host-device/src/device/mod.rs` (W4-3), `crates/goat2-host-core/src/{worktree,appearance,projects,channels,bot}/`,
`remote_dispatch_pen2.rs` (Slice 2).

## Goal

An agent on machine A drives an iOS Simulator or Android emulator attached to a trusted peer B with
`screen.phone({ host: "<B>" })` inside `goat_screen_run`, over the existing Pen 2 `/mesh/rpc` link. B decides:
its `remoteLiveAccess.devices` (#4818: `off` refused, `view` read-only, `control` full), its own agent device
access setting, its device pause / read-only / emergency stop, and a fail-closed rule for physical phones.

## Audit (origin/goat2 551538beee, read from code)

- `screen.phone()` today: guest `__phoneQuery` takes only `deviceId | device_id | target`
  (`crates/goat2-screen-cell/src/prelude.js` `__phoneQuery`); the cell asks the supervisor's single
  `Arc<dyn PhoneEngine>` (`crates/goat2-host-screen/src/screen/child/phone_call.rs`), checks one cached
  `readiness(thread)` per cell first, and keeps the host-owned `PhoneBinding {deviceId, controlEpoch}` in its
  binding table (`child/bindings.rs`). With no local engine every call is `phone_unavailable`.
- The production engine `Goat2PhoneEngine` (`screen/phone_engine.rs`) checks the attached `PhoneAccessPolicy` on
  each call: readiness for reads, `check_mutation` for input. Host policy `HostPhoneAccessPolicy`
  (`crates/goat2-host-core/src/core/phone_policy.rs`): CU emergency stop, device support, agent access by the
  thread's project (a thread unknown here falls back to the host default), device known, not paused, physical
  needs `allowControl`.
- No `screen.*({ host })` exists. Agent-origin peer ops live in `PeerRpcBody` (`crates/goat2-host-peer/src/rpc.rs`),
  sent by `open_and_handshake_peer_rpc` + `send_peer_rpc` (`goat2-host-core/src/mcp/remote_dispatch/`), served by
  `route_peer_rpc_body` / `handle_peer_rpc_body`; capability strings in `goat2-host-peer/src/peer.rs`, advertised by
  `hello_for_host` (`goat2-host-ws/src/ws/peer/mod.rs`), which adds `live_access/1` only when the host enforces it.
- #4818: `LiveAccessFence` (`goat2-host-kit/src/live_access.rs`) `admit(surface, need)` -> ticket, `ticket.check()`
  after awaits; `WsHost::live_access()`.
- Secrets: `phone.fillSecret(handle)` resolves a host secret ref from **this cell's** vault reservation
  (`PhoneCallCtx::secret_requests`, `phone_engine.rs` `handle_fill_secret`); the plaintext exists only on the cell's
  machine. Sending it to B would put a plaintext secret on the peer wire (INV-4).
- Ratchets at base: `host-core-src-lines` 170083 / 170313, `rust-file-lines-over-1000` count must not grow.

## Design

1. **Wire contract (`goat2-contracts/src/remote_phone.rs`)**. `RemotePhoneMethod`: closed enum of the 16 methods
   that may cross (bind, describe, observe, tap, type, swipe, press, pressKey, openApp, waitFor, waitGone, waitStable,
   claimControl, releaseControl, releaseHid, emergencyStop). **No fill-secret variant and no waitAuth.**
   `RemotePhoneRequest {method, deviceId?, controlEpoch?, args, imageBytes, returnBytes, timeoutMs}`
   (`deny_unknown_fields`), `args` checked against a per-method key allowlist (the keys the guest sends) and a
   16 KiB cap. `RemotePhoneOutcome = ok {value, effect, image?} | refused {code, message, nextStep?, effect, ...}`.
   `need()`: view for bind/describe/observe/waits, control for input and claim; release, releaseHid and
   emergencyStop need nothing (they only stop or give back). INV-4 proofs: a `compile_fail` doctest naming a
   fill-secret variant, decode tests refusing `fill_secret` / `wait_auth` / a `handle` or `secret` arg, and the
   sender's exhaustive `PhoneMethod -> RemotePhoneMethod` map that has no arm producing one from `PhoneFillSecret`.
2. **Capability** `MESH_CAP_REMOTE_PHONE = "remote_dispatch.phone/1"` (`goat2-host-peer/src/peer.rs`), advertised in
   `hello_for_host` only beside `live_access/1` (a host without the fence never serves it). `PeerRpcBody::PhoneCall
   {callerThreadId, request}`; `is_agent_write` = input methods (brain-fenced like other agent writes);
   `is_mutating_peer_rpc` = input methods (a closing stream never cuts a swipe in half).
3. **Sender (`goat2-host-screen/src/screen/phone_remote.rs`)**. `RoutingPhoneEngine` wraps the optional local engine
   and a late-bound `RemotePhoneTransport`. `phone_bind` with `host`: the transport resolves it (this machine ->
   local engine), else the bind goes to B and the minted `PhoneBinding` carries `host`; every later call of that
   binding goes to B. Refused unsent before any dial: `fillSecret` (`secret_fill_remote_refused`, INV-4),
   `waitAuth` (`remote_phone_unsupported`), input while this machine's phones are emergency-stopped. The cell's
   per-cell local readiness gate applies to local calls only (B checks its own). Transport failures before the
   request is written are `NotSent`; after it, input is `Unknown` (taint abort, never retried). B's error codes come
   back as `SafeRefusalCode` tokens; messages are interned into a bounded static table so `PhoneError` keeps
   `&'static str` fields. Observe `targetRef` generation bump and the image (base64 -> `AppImage`) are rebuilt on A.
4. **Owner (B)**. `serve_remote_phone_call` (`phone_remote.rs`, pure over traits) runs: peer may
   `RemoteDispatch` (host-core arm), fence admit `devices` at `need()`, physical gate on the device B's
   `DeviceService` lists (`Virtual` ok; `Physical` only when B's owner set `remoteAgentPhysicalDevices`; unknown
   refused), then B's own engine under a synthetic caller thread `peer.<node>.<callerThread>` (B's agent device
   access host default, pause, read-only, emergency stop all apply; leases are owned per remote caller). After the
   call the ticket is re-checked: a read whose ticket was lowered meanwhile is dropped (`live_access_revoked`).
5. **Owner switch** `remoteAgentPhysicalDevices` (device `config.json`, default false, false after an unreadable
   file), set only through B's local `POST /api/device/configure` (UI bearer); not in the remote `device_settings`
   contract, so no peer and no agent can raise it.
6. **Docs/catalog**: `goat_describe` text for `screen.phone({ host })` (`goat2-host-mcp-catalog`), `phone-use/SKILL.md`
   (`goat2-host-skills`).

## Tests (red first)

- contracts: method set has no fill-secret (doctest `compile_fail`), decode refusals, arg allowlist, need levels.
- host-screen: routing (bind with host -> remote, later calls follow the binding, host = this machine -> local);
  INV-4 negative (fill_secret on a remote binding never reaches the transport, `nothingSent`); serve: off / view /
  control, physical refused unless allowed, unknown device refused, stop allowed when off, lowered mid-read dropped;
  a cell test that `screen.phone({ host })` passes the guest and the local readiness gate.
- two-host `crates/goat2-host/tests/remote_phone.rs` (real `/mesh/rpc` over the loopback Pen harness, fake phone
  engine on B): off/view/control, physical fail-closed + owner switch, fill_secret never sent, worker without remote
  dispatch refused, older owner -> `remote_outdated`.

## Out of scope (stated)

Remote `phone.waitAuth` and `fillSecret` (refused); a Settings toggle for `remoteAgentPhysicalDevices` (S7 UI);
revoking a remote caller's held lease at the moment of a lowering (each later call is refused instead).

## A-gate (codex `xai/grok-4.7` xhigh, thread `thr_28ed8fffa9bb86379fb6704fb514e406`)

Round 1 **FAIL**, four P1s, all folded into the build (no second plan round; the C-gate checks them in code):

| # | Finding | Fold |
|---|---|---|
| P1-1 | `RemoteDispatch` alone admits `PeerRole::Worker` | `required_peer_rpc_capability(PhoneCall) = ControlThreads` (`goat2-host-peer/src/access.rs`), and the host-core handler asks `RemoteDispatch` **and** `ControlThreads`; two-host test for worker, voter and phone roles |
| P1-2 | Targetless stop and `auto` bind skip the physical gate | Remote `emergencyStop` names its phone (`deviceId` required, `all` refused on the sender); the owner decides the target before its engine (`auto` = a booted simulator or emulator only, `remote_default_virtual_device`) and runs the physical / unknown gate for **every** method, stops included |
| P1-3 | Live-access ticket checked after the engine, reads only | `admit` now runs after every await of the checks and immediately before the engine call (a lowering during the checks refuses with nothing sent, unit test); release / releaseHid / stop are not admitted (never `admit(Off)`) |
| P1-4 | Effect / taint across the wire | The transport records whether the request was written: dial, handshake, missing `remote_dispatch.phone/1` or `live_access/1`, brain fence = `NotSent`; after the write every non-read method is `Unknown` (taint abort); an owner refusal frame (`ok: false`) is pre-run = `NotSent`; the owner's effect is copied as is |

P2s taken: B's Phone Use skill switch (`skill_disabled`) checked on the owner; caller thread id bounded (`[A-Za-z0-9_.-]`, 1-128) under the `peer:<node>:` prefix; the owner's refusal **text** never becomes a sender string (fixed table by code; only `^[a-z][a-z0-9_]{1,63}$` tokens are interned, capped at 256); `is_agent_write` = control-level methods only, so a fenced-out bot can still stop or release; the owner switch is a local-bearer setter (`set_remote_agent_physical_devices`), not a `DeviceConfigureInput` field.
P2s recorded, not changed: INV-4 is a wire proof for **secrets** (no fill method, no handle/secret key on any method); `phone.type` / `pressKey` / `waitFor` text is keystrokes the model already has, not a vault channel. Pre-existing: a thread launched on B with `LaunchThread` (RemoteDispatch) drives B's phones as a local thread, outside `remoteLiveAccess`; this slice does not change that path.
Invariant 5 of the device plan ("agents never reach take/release/input") is about the person live-view surfaces; this slice is the agent route, gated by the same owner level.

## C-gate (codex `xai/grok-4.7` xhigh, thread `thr_965e371c0e13cda9a2c1fca67f270e68`)

Round 1 **FAIL** on one P1; the reviewer confirmed all four A-gate folds in code. Fixed without a second round (repo
rule: round 2 only after a P0/P1 and at most two; the fix is covered by new red tests below):

| # | Sev | Finding | Fix |
|---|---|---|---|
| 1 | P1 | A `PhoneCall` could inject input under another holder's lease: the owner copied the peer's `controlEpoch`, the phone guards check the epoch number only, a missing epoch is adopted, and a view-level bind disclosed the lease epoch | Owner reads its own lease (`PhoneEngine::control_lease`, `Goat2PhoneEngine` from `adapter.lock_state`); tap, type, swipe, press, pressKey and openApp need the lease owned by `screen-cell:peer:<node>:<thread>` and run under **its** epoch (the request's is ignored); otherwise `control_not_held`, nothing sent. Another holder's `owner` / `controlEpoch` are stripped from bind `control` and describe `locks`. Tests: `input_needs_the_callers_own_lease_and_answers_never_leak_anothers` (epoch N, wrong epoch, none), two-host `input_under_another_holders_lease_never_reaches_the_phone` |
| 2 | P2 | An error frame after the handler ran (`payload_too_large`) was reported `NotSent` | Only pre-run refusals (`not_allowed`, `bad_frame`, `invalid_request`, brain fence) are `NotSent`; any other error frame is "sent" (`Unknown` for non-read methods) |
| 3 | P2 | Machine A's computer use emergency stop did not halt remote input | The transport refuses control-level calls before dialing while A's `computer_use_state.emergency_stopped` is set (`computer_use_emergency_stopped`, nothing sent), with or without a local phone engine |

Admission order on the owner is now: early `admit` (accurate reason) -> device class -> own lease -> final `admit`
immediately before the engine (no await between) -> engine.
GOAT 1 (reviewer): `device.*` are `hostRoutable: false` (`packages/v1/contracts/src/agentSurface/entries/device.ts:15`);
v1 also boots/attaches and closes a simulator per thread (`device.ts:48-90`). This slice drives an already booted
simulator or emulator on the peer; remote `device.open` / `device.close` stay follow-up work.
