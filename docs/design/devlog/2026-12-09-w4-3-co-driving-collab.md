# W4-3: co-driving yield across browser, desktop and phone

## Goal
A person who clicks, taps or types on a surface the agent drives (a built-in browser tab, a desktop
window, a phone) never ends the agent's run. The surface yields: agent mutations are refused with
nothing sent and a `retryAfterMs` hint while the person is active (750 ms after a click or tap,
3,000 ms after typing), and the agent resumes on its own after a fresh observation. One emergency
stop halts browser, desktop and every phone session (physical, simulator, emulator, another host).
Escape has one owner per key press, and a live preview keeps its picture between screen cells.

## Baseline & Audit Evidence
Baseline `origin/goat2` ae6a3d309475 (2026-12-09). Read from code at that commit:

- Browser already yields 750/3,000 ms and requires a fresh observe after an incidental episode
  (`apps/desktop/src/preview/Input.ts`, `AutomationCollabGuards.ts`); field values never appear in
  observations, so nothing stopped a resumed `set_value` from overwriting the person's text.
- Phone: no person-input path reached the phone engine; agent taps and preview taps interleaved.
- Desktop: any uncovered human input set the host-wide `ScreenPause::paused_at`, refusing every app
  call until a person pressed Resume (`crates/goat2-host-cua/src/cua/leases.rs` `human_input`).
- Web emergency stop armed only for desktop or device sessions
  (`ComputerUseEmergencyStopCoordinator.tsx`); `useComputerUseSessions({ trackPreviewExpiry: false })`
  never saw browser sessions.
- `DeviceService::emergency_stop_physical_sessions` paused only `physical` devices and their threads.
- Device preview Escape handled in React bubble phase, so window listeners behind it still saw it.
- A completed cell turned a popup browser card `stopped` with `keepLive: false` at once, dropping
  its live picture until the next cell's first frame.

## Decisions
- One pure state machine, `crates/goat2-host-screen/src/screen/collab.rs`: `SurfaceCollabState`
  (`CONTINUE`, `YIELD`, `SOFT_PAUSE`, `BLOCKED`, `HARD_STOP`), `HumanYieldClock`, `CollabBoard`,
  `LiveCollabBoard`. Phone and desktop gates use it; the browser keeps its existing Input.ts clock with
  the same constants.
- Phone: `Goat2PhoneEngine` refuses tap/type/swipe/press/openApp/fillSecret/pressKey with
  `human_input_active` + `retryAfterMs` while yielding and `stale_reference` until a fresh
  `phone.observe()`; `phone.describe()` reports `collabState`. Person input reaches it from the
  device-hub preview sockets (`device/hub_human_input.rs`: touch start, button, key down, text) and
  the physical iOS input socket for operator and input-ticket principals (never the agent token).
  The first tap of a person's episode on a physical iPhone calls `release_hid` after the finger
  lifts, so the phone's own keyboard and AutoFill come up.
- Browser compare-and-write: the guards remember the value the agent knows a text field holds (its
  own write, or empty from an observation), freeze it when a person starts an episode, and check it
  with `matchElementValue` before `type_text` / `set_value` / `select`. A changed field refuses
  `user_edited_field` once, nothing sent; the next write goes through. Sensitive fields that cannot
  be compared are not blocked.
- Desktop (delegated to a Codex child, reviewed here): an uncovered human event yields only the
  window the agent is driving (open input's window, else the most recent, else every window),
  refusing `screen_paused` NotSent with `retryAfterMs`, then requiring an observation of that
  window. Reads and other windows continue. Ordinary input no longer sets the host-wide pause; the
  Resume-card path stays for an explicit hold (`hold_for_person`, test-only today).
- Emergency stop: the web coordinator arms for `browserActive || desktopActive || device`
  (`hasActiveBrowserControl`); the host halts every device with a live session on any host.
- Escape: `apps/web/src/v1/seam/goat2/cua/escapeCoordinator.ts` defines nine tiers; the emergency
  stop chords and the device preview register with it, and a claimed key stops there.
- Preview: a scoped browser card keeps watching for `CELL_END_LINGER_MS` (5 s) after its cell ends;
  a device preview off screen (IntersectionObserver) stops streaming.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/b27fd179 | W4-3 lane | all of the above | see the PR |

## Verification Proofs
Red first: each new test was run against the code without its fix and failed (phone tap yield,
host e-stop for simulator/emulator/remote, physical iOS release, browser compare-and-write,
device Escape and off-screen pause, CUA window yield), then passed with it.
Gate results are recorded in the PR description.

## Open Gaps
- Desktop has no production "explicit hold" entry point any more; the Resume-card machinery is
  reachable from tests only. An explicit desktop Take over should call `hold_for_person`.
- The hub-socket classifier is unit-tested; the proxy wiring around it has no socket-level test.
- Only the emergency-stop and device-preview layers use the Escape coordinator so far; other
  Escape handlers keep their own listeners.
