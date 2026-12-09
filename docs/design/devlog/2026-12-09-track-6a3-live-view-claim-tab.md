# Track 6A-3: browser live view over Web WS, Claim tab, engine pill data

Branch `goat2_track-6a3-live-view-claim-tab` off `origin/goat2` @ `19bec1be90`. Run as a `$cxc-loop` (P, A, B, C, D).

## P: audit of origin/goat2 @ 19bec1be90

1. `crates/goat2-host-ws/src/ws/phone.rs` `MobileLiveView::parse`: unset or `browser` already means
   BrowserView (redacted browser frames only, `orchestration:read`, paced and capped); `0/false/no/off` and unknown
   values fail closed to Off; `1/true/yes/on/full` adds desktop frames and takeover. Covered by
   `mobile_live_view_switch_gates_capabilities_and_preview_frame_scopes` and `crates/goat2-host/tests/phone_ws.rs`.
   Nothing to change: default ON for the safe browser scope, explicit opt-out honoured, desktop/takeover opt-in.
2. `apps/web/src/v1/seam/components/preview/browserClaimPaletteItem.tsx`: disabled ("Not available in GOAT 2 yet")
   whenever `window.goat2Desktop.preview` is absent, even when the web app is connected to a host over WS.
3. `V1BrowserTab.tsx`: without the desktop preview bridge a local thread's Browser tab only says "This tab is open in
   the GOAT desktop app"; the host's redacted live browser frames (already served to the desktop cards and phones) are
   never shown. `RemoteBrowserLiveView` hardcodes `engine="builtin"`. `remoteBrowserTabs.ts` registers agent tabs
   only for threads on another machine, so a web-only window never gets host-local agent tabs.
4. `PreviewSessionStack.tsx` browser cards hardcode `engine="builtin"`, never pass `isRemote` or the
   `EngineChoice` (`choice`), and name the local machine. The data exists: every `screen_cell` item carries
   `engine` (BrowserEngine) and the host-authored `goat_screen_run` result envelope carries `engine: EngineChoice`
   (`ScreenRunResult.engine`, read the same way as `explicitCellId` in `screenCellThumbnails.tsx`).
5. `scripts/unwired-seams-baseline.json`: no Seam C/D entry names these files (only test-only reset helpers under
   `goat2/browser` and `preview-sessions`), so no honest lowering is expected; recheck after the build.

## Build units

- U1 Claim tab over Web WS: enabled when the preview bridge exists OR the palette port says the host is connected;
  run opens the active thread's Browser panel (same as the desktop path). Disabled with the same copy otherwise.
- U2 Host live view without the bridge: `V1BrowserTab` renders the live browser view for a host-local thread when
  there is no preview bridge and a host client exists (machine omitted, no relay gate, read-only, frames stay
  host-redacted and fail closed); `RemoteBrowserLiveView` becomes `BrowserLiveView` taking `machine | null`.
  `watchRemoteBrowserTabs` also registers host-local threads' agent tabs when there is no bridge.
- U3 Engine data: pure `browserEngineChoice.ts` reads, per screen_run call, the cell's `engine` and the result
  envelope's `EngineChoice` (shape-checked, host-authored part only); `collectComputerUseSessions` puts
  `engine`/`engineChoice` on browser cards; `PreviewSessionStack` passes `engine`, `choice`, `isRemote` and the
  card machine's name; `BrowserLiveView` passes the tab's latest engine/choice and `isRemote = machine !== null`.
  The desktop `<webview>` path keeps `builtin` / local: that surface is the built-in engine on this machine.

## Red-first tests

- `browserClaimPaletteItem.test.tsx`: enabled over WS without bridge; disabled when port says disconnected.
- new `HostBrowserLiveView.test.tsx` (no `window.goat2Desktop`): local Browser tab subscribes
  `{threadId, surface:"browser", tabId}` without machine and draws frames; host-local agent tabs registered.
- `browserEngineChoice.test.ts` + `PreviewSessionStack.test.tsx`/`RemoteBrowserTab.test.tsx`: Aside engine and
  EngineChoice reason reach the pill; remote dot from the card machine.


## A: A-Gate (codex xai/grok-4.7 xhigh), plan audit

FAIL, one P1: audit claim 4 overstated the data. The host writes neither engine field today:
`crates/goat2-host-core/src/core/mcp_ops/screen_run.rs:429` sets `ScreenCell { engine: None }` and the result object
never sets `engine`; nothing constructs `goat2_contracts::EngineChoice`, and no host crate names an Aside or Ego engine
(every cell runs the built-in engine). Claims 1, 2, 3 and 5 were confirmed, including that a web client's frameless
`subscribe_preview_frames` with `surface: "browser"` stays on the local socket (`watches.ts:133`,
`remote_panel/stream.rs:244`, `ws/mod.rs:1774`, `preview.rs:70`) and gets the redacted, fail-closed frames hub.
P3: the local socket still accepts `live_view_input`/takeover from a non-phone client, so the hosted view must stay
subscribe-only.

Decision (plan amended): `screen_run.rs` is Track 6A-1's file, so this slice adds no host write. U3 keeps the web
reader (contract-shaped, host-authored envelope only, shape-checked). Until the host records an engine, pills fall back
to `builtin`, which matches what the host runs. The Aside/EngineChoice rendering is proven on fixtures only. The
`isRemote` and machine-name wiring (card `machine`, live view `machine`) uses live data now. Follow-up for 6A-1:
fill `ScreenCell.engine` and `ScreenRunResult.engine` in `screen_run.rs`; no web change is then needed. The hosted live
view sends no input or takeover (P3 satisfied).

