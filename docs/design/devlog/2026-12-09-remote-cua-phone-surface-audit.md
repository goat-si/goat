# 2026-12-09 Remote CUA and Phone Use live views: 3-surface wiring audit and Cycle 1 (web remote CUA cards)

Lane: goat2_remote_cua_phone_surface_cycle1. Base: `d4036f5e68`.

## Audit: CUA x Phone x (Desktop / Web / Mobile) x (Local / Remote)

Desktop (Electron) and Web (non-Electron) share the `apps/web` UI; Electron differs only for the local GOAT browser
(`<webview>`), not for CUA or devices. A CUA live view has no right-panel surface by design (v1 parity): it is the
agent card stack (PiP) on the chat canvas. "Before" is the state at `d4036f5e68`.

| Surface | Client | Mode | Layer that breaks | Evidence | Sev | State |
|---|---|---|---|---|---|---|
| CUA | Desktop + Web | Local | none | `apps/web/src/v1/seam/goat2/preview-sessions/livePictureSource.ts:142`, `crates/goat2-host-ws/src/ws/preview.rs:118` | - | wired |
| CUA | Desktop + Web | Remote | UI card collection | `preview-sessions/useComputerUseSessions.ts:74` (`!card.machine`) dropped every remote card; host relay `crates/goat2-host-ws/src/ws/remote_panel/stream.rs:513` and `apps/web/src/host/client/watches.ts:258` already carried `machine` | P1 | **fixed in Cycle 1** |
| CUA | Desktop + Web | Remote | Stop / Take over / Stop all targeted this host | `preview-sessions/surfaceStopControls.ts:86` called local `stopComputerUse`; `AgentScreenCardsToggle.tsx:36` counted any desktop card as local | P1 (once cards show) | **fixed in Cycle 1** |
| CUA | Desktop + Web | Remote | per-card Esc for a remote desktop card; global Esc stays this host only by design | `PreviewSessionStack.tsx:622` | P2 | **fixed in Cycle 1** (Esc on a focused remote card stops its machine, also while this host's desktop is active; the capture-phase global Esc still stops this host first) |
| CUA | Desktop + Web | Remote | agent cursor overlay of a remote desktop: remote cursor frames are not relayed to the person's host | `useComputerUseSessions.ts` cursor subscription (`subscribeAgentCursor`) only sees local runs | P2 | open |
| CUA | Desktop + Web | Remote | Resume after a remote stop is not offered on the card (the thread view offers it: `apps/web/src/threads/thread-mode/computerUse.ts:16`) | `PreviewSessionStack.tsx` `showResume` | P2 | open |
| CUA | Mobile | Local | none | `apps/mobile/src/features/threads/thread-work-log.tsx:982` opens `ThreadBrowserPreview` with `surface: desktop`; `apps/mobile/src/features/browser/useGoat2LiveView.ts:252` | - | wired |
| CUA | Mobile | Remote | none in code: the wire scopes remote ids (`packages/v1/client-runtime/src/goat2/wire.ts:488`), remote stop carries `machine` (`BrowserPreviewRouteScreen.tsx:402`) | covered by `liveViewMethods.test.ts:203` | - | wired, NOT RUN on a device |
| Browser | Desktop + Web | Remote | right panel auto-open for a remote `screen.tab()` | `apps/web/src/v1/seam/goat2/browser/` | P0 | other lane (macbookpro2 6A UI), untouched |
| Browser | Mobile | Remote | none in code | `BrowserPreviewRouteScreen.tsx:180` | - | wired, NOT RUN on a device |
| Phone | Desktop + Web | Local | none | `preview-sessions/DevicePreviewCard.tsx:177`, `apps/web/src/v1/seam/goat2/device/hevcStreamClient.ts` | - | wired |
| Phone | Desktop + Web | Remote | host: no relay of a remote machine's device stream, sessions, input, Esc, FLAG_SECURE curtain or waitAuth; only `device_settings` crosses machines (`crates/goat2-contracts/src/subscribe/client_frame_thread_lifecycle.rs:496`). UI: `apps/web/src/v1/seam/goat2/device/V1DeviceTab.tsx:4` and `:23` show "not available yet"; card stack reads only this host's devices (`PreviewSessionStack.tsx:731`) | P1 | other lanes (6C-3 UI, `crates/goat2-phone/`, device host), untouched |
| Phone | Mobile | Local (paired host's devices) | none | `apps/mobile/src/features/devices/DevicePreviewRouteScreen.tsx:140` | - | wired |
| Phone | Mobile | Remote | same host gap: device hub access is the paired host's only (`DevicePreviewRouteScreen.tsx:418` `useDeviceHubAccess`) | P1 | needs the host relay first; mobile work needs simulator evidence |

## Cycle 1

Change (`apps/web/src/v1/seam/goat2/preview-sessions/` only): remote active cards enter the session projection; a
remote thread's `screen.app()` targets become desktop cards whose `threadId` is the store key (`threadKey`, so
`HostClient.subscribePreviewFrames`, `liveViewTakeControl`, `handoff_take_over` route to that machine) and which
carry `machine`. Remote browser tabs and the unresolved placeholder stay out (browser lane). The hook subscribes only
local threads (`ids`); a remote card appears once the open thread loaded its view. Card Stop, Take over, Esc and
the header Stop all (which in a remote thread no longer stops this host's desktop, browser cards or devices) send `stop_computer_use` with `machine` (the frame `thread-mode/computerUse.ts` already uses);
this host's emergency stop no longer pauses or blanks another machine's card; the info button names the machine with
the remote dot.

Red first: 9 new tests (2 added after review round 1 P1s: Stop all in a remote thread with this host's desktop active; Esc on a remote card with this host's desktop active; 1 after round 2: Stop all in a remote thread with this host's browser card and device session active) failed on `d4036f5e68` (3 in `useComputerUseSessions.test.tsx`, 3 in
`PreviewSessionStack.test.tsx`, 3 in `AgentScreenCardsToggle.test.tsx`, the last one showing Stop all called this
host's `stopComputerUse` for a remote card). One old assertion that pinned remote cards out of the projection was
updated to the new contract.

Checks run: `vitest run src/v1/seam/goat2/preview-sessions/` (plus `src/threads/ThreadMode.cua.test.ts`) 23 files / 157 tests pass; `pnpm typecheck` (apps/web) passes for this diff, its only
errors are 4 in `src/app/Workspace.tsx` already red on base `324369849a` (#4568); `pnpm check:ratchets` pass.

NOT RUN: two-host live check (remote `screen.app()` on a second Mac with this web build); Electron dev app; mobile
remote CUA/browser on a simulator (no mobile code changed); browser project tests (`*.browser.test.tsx`).

## Review (Codex gpt-6.1-terra xhigh, 2 rounds, cap reached)

- Round 1 FAIL, 2 P1: remote-thread Stop all also stopped this host's active desktop; Esc on a remote card with this
  host's desktop active skipped the remote stop. Both fixed with tests (\`865f4b4054\`).
- Round 2 FAIL, 2 P1. Fixed: remote-thread Stop all still stopped this host's browser cards and paused its device
  sessions (now scoped to the remote machine, test added). Kept by decision: Esc on a remote card also triggers the
  capture-phase global Esc, which stops this host's desktop when it is active. That listener is the emergency stop for
  an agent moving this person's own mouse; making a focused remote card suppress it trades a local safety stop for a
  narrower key scope, so it stays, and the card's own Esc additionally stops the remote machine. Esc on an expanded card
  collapses it first (existing behavior for every card kind); Stop stays one click away.
