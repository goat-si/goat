# W4-3: co-driving yield across browser, desktop and phone

## Goal
A person who clicks, taps or types on a surface the agent drives (a built-in browser tab, a desktop
window, a phone) never ends the agent's run. The surface yields: agent mutations are refused with
nothing sent and a `retryAfterMs` hint while the person is active (750 ms after a click or tap,
3,000 ms after typing), and the agent resumes on its own after a fresh observation. An explicit Take
over holds the surface (SOFT_PAUSE) until the person hands it back. One emergency stop halts browser,
desktop and every phone session (physical, simulator, emulator, another host). Escape has one owner
per key press, and a live preview keeps its picture between screen cells.

## Baseline & Audit Evidence
Baseline `origin/goat2` ae6a3d309475 (2026-12-09). Read from code at that commit:

- Browser already yields 750/3,000 ms and requires a fresh observe after an incidental episode
  (`apps/desktop/src/preview/Input.ts`, `AutomationCollabGuards.ts`); field values never appear in
  observations, so nothing stopped a resumed `set_value` from overwriting the person's text.
- Phone: no person-input path reached the phone engine; agent taps and preview taps interleaved.
- Desktop: an uncovered human input set the host-wide `ScreenPause::paused_at`, refusing every app
  call until a person pressed Resume (`crates/goat2-host-cua/src/cua/leases.rs` `human_input`); ordinary
  input is only monitored while a live-view lease is open (`ORDINARY_INPUT_PAUSES = false`).
- A desktop card's Take over called `stopComputerUse` (host-wide emergency stop).
- Web emergency stop armed only for desktop or device sessions
  (`ComputerUseEmergencyStopCoordinator.tsx`).
- `DeviceService::emergency_stop_physical_sessions` paused only `physical` devices and their threads.
- Device preview Escape was handled in React bubble phase, so window listeners behind it still saw it.
- A completed cell turned a popup browser card `stopped` with `keepLive: false` at once.

## Decisions
- One pure state machine, `crates/goat2-host-screen/src/screen/collab.rs`: `SurfaceCollabState`
  (`CONTINUE`, `YIELD`, `SOFT_PAUSE`, `BLOCKED`, `HARD_STOP`), `HumanYieldClock`, `CollabBoard`,
  `LiveCollabBoard`. Phone and desktop gates use it; the browser keeps its Input.ts clock with the same
  constants.
- Phone: `Goat2PhoneEngine` refuses tap/type/swipe/press/openApp/fillSecret/pressKey with
  `human_input_active` + `retryAfterMs` while yielding and `stale_reference` until a fresh
  `phone.observe()`; `phone.describe()` reports `collabState`. Person input arrives from the device-hub
  preview sockets (`device/hub_human_input.rs`: touch start, hardware buttons, key down, text) and the
  physical iOS input socket for operator and input-ticket principals (never the agent token). The first
  tap of a person's episode on a physical iPhone calls `release_hid` after the finger lifts, so the
  phone's own keyboard and AutoFill come up.
  The device service hands that input to the phone engine through a `HumanInputSink` the host binary
  attaches when it builds the engine (`crates/goat2-host/src/server.rs`), which keeps
  `crates/goat2-host-core` at its line ceiling.
- Browser compare-and-write: the guards remember the value the agent knows a text field holds (its own
  write, or empty from an observation), freeze it when a person starts an episode, and check it with
  `matchElementValue` before `type_text` / `set_value` / `select`. A changed field refuses
  `user_edited_field`, nothing sent; the same request id stays refused, a new one goes through. A write
  with no element ref (typing at the focus, a point or a selector) after an episode is refused once.
  Sensitive fields that cannot be compared are not blocked.
- Desktop (implementation delegated to a Codex child, reviewed here): an uncovered human event yields
  only the window the agent is driving (open input's window, else the most recent, else every window),
  refusing `screen_paused` NotSent with `retryAfterMs`, then requiring an observation of that window.
  Reads and other windows continue; `launch_app` waits for any running yield.
- Desktop Take over: a preview card's Take over takes desktop live-view control for the person
  (`apps/web/src/v1/seam/goat2/preview-sessions/desktopHolds.ts`) instead of the emergency stop. The
  agent's calls for that thread's app are refused `user_in_control`, nothing sent, until Resume hands it
  back. A lease from the local UI socket is marked local (`DesktopLiveControl::take_control_local`), so
  the person's own keyboard and mouse only revoke remote viewers (`revoke_remote`). Cards of another
  machine keep the host stop.
  The card's hold flag follows the host: it clears when the host reports the control ended (emergency
  stop, lost driver, closed live view) or the connection drops (C-Gate round 2 P1).
- Emergency stop: the web coordinator arms for `browserActive || desktopActive || device`
  (`hasActiveBrowserControl`); the host halts every device with a live session on any host.
- Escape: `apps/web/src/v1/seam/goat2/cua/escapeCoordinator.ts` defines nine tiers; the emergency stop
  chords and the device preview register with it, and a claimed key stops there.
- Preview: a scoped browser card keeps watching for `CELL_END_LINGER_MS` (5 s) after its cell ends; a
  device preview off screen (IntersectionObserver) stops streaming.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/b27fd179 | W4-3 lane | all of the above | see the PR |

## Verification Proofs
Red first: each new test was run against the code without its fix and failed (phone tap yield, host
e-stop for simulator/emulator/remote, physical iOS release, browser compare-and-write, device Escape and
off-screen pause, CUA window yield and launch, desktop Take over hold), then passed with it. A-Gate and
C-Gate (Codex `xai/grok-4.7`, xhigh) round 1 asked for changes; the fixes are listed above. Gate results
are recorded in the PR description.

## Open Gaps
- Ordinary desktop input still pauses nothing unless a live-view lease is open (owner 2026-12-03); the
  input monitor cannot tell which window a person used, so the yield keys on the window the agent drives.
  The host-wide Resume-card hold is reachable from tests only (`hold_for_person`).
- Browser `user_in_control` carries no `retryAfterMs`; compare-and-write does not cover a field already
  filled when the agent first saw it, nor a `<select>` the agent never set.
- `phone.releaseHid()` is not gated by the yield; `phone.describe()` reports CONTINUE while a fresh
  observe is still owed (mutations are still refused).
- The hub-socket classifier is unit-tested; the proxy wiring around it has no socket-level test.
- Only the emergency stop and the device preview use the Escape coordinator so far.
