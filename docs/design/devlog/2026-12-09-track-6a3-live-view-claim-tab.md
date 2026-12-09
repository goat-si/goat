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


## B: what changed (commit on this branch)

- `browserClaimPaletteItem.tsx`: enabled with the preview bridge or a connected host (`palettePort.connected`).
- `RemoteBrowserLiveView.tsx`: takes `machine | null`; `useHostBrowserThread` picks a host-local thread when there is no
  preview bridge; no relay gate for the host's own view; engine pill reads `latestBrowserEngineForTab`, `isRemote` from
  the machine; header names the host machine (`browser.live.thisHost` fallback, 9 locales). Subscribe-only.
- `V1BrowserTab.tsx`: routes host-local threads to that view when there is no bridge; the desktop path is unchanged.
- `remoteBrowserTabs.ts` / `Goat2BrowserHost.tsx`: `includeHostThreads` when there is no bridge.
- `browserEngineChoice.ts` (new), `useComputerUseSessions.ts`, `PreviewSessionStack.tsx`: cards carry
  `engine`/`engineChoice`; the pill gets them plus `isRemote` and the card machine's name.

## C: verification (this branch, cc-04, Linux)

- Red-first: `HostBrowserLiveView.test.tsx` 3/3 failed with the four implementation files stashed and passed with
  them; `browserClaimPaletteItem.test.tsx` WS case failed before the fix; the two engine/isRemote cases in
  `useComputerUseSessions.test.tsx` and `PreviewSessionStack.test.tsx` failed before the fix (`builtin` vs `aside`).
- Web unit: `src/v1/seam/goat2/browser`, `preview-sessions`, `components/preview`: 37 files, 251 tests passed. Wider
  run (`src/v1/seam/goat2`, `components/preview`, `src/host`): 3287/3288; the one failure
  (`projectSettingsMenu.test.tsx`, a 1.7 s timing case) passed 3/3 alone and does not touch this diff.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (after removing two `useMemo` that broke
  `manual-memo-hooks` 85/83), `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings): pass.
- Rust (no Rust changed): `cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`,
  `RUST_TEST_THREADS=4 cargo test -p goat2-host-ws --lib mobile_live_view` (3), `cargo test -p goat2-host --test
  phone_ws` (22): pass.
- Screenshots: Light and Dark of the web-only host live view, Chromium via vitest browser mode (scratch test, not kept).
- C-Gate (codex xai/grok-4.7 xhigh): APPROVE, no P0/P1. P3: GOAT 1 `browser.claim` (v1 `browserClaimPaletteItem.tsx:11`
  -> `browserClaimRequest.ts:33`, consumed by `YourBrowserSection.tsx:48`) also queues a claim of the person's own
  browser window (picker, attach, end/revoke); GOAT 2 has no host API for that yet, so this slice opens the Browser
  panel only. Follow-up.

NOT RUN: cargo clippy (no Rust crate touched). NOT RUN: web `browser` project suite beyond the screenshot render.
NOT RUN: a packaged hosted-web session against a live host. Seam baseline unchanged (no entry names these files).

## D

Pushed for review, not merged. Follow-ups: 6A-1 to fill `ScreenCell.engine` / `ScreenRunResult.engine` in
`screen_run.rs`; a host API for claiming the person's own browser window (GOAT 1 parity).


## Merge of origin/goat2 after #4845 (Browser 4.1 P3-11)

#4845 makes the host record the engine and `engineChoice` on each `screen_cell` row and adds `ThreadBrowserEnginePill`
(the thread's latest engine). Conflicts in `RemoteBrowserLiveView.tsx`, `V1BrowserTab.tsx` and
`PreviewSessionStack.tsx` were resolved by keeping both sides. `browserEngineChoice.ts` now also reads the cell's
`engineChoice`, so the per-tab engine is live data, not fixture-only. Cards with a per-tab engine use
`BrowserEnginePill` with it; other cards use `ThreadBrowserEnginePill`, both with `isRemote` and the card machine.
The live view uses the tab's engine, falling back to `latestThreadBrowserEngine` on the panel thread's lines. The
desktop toolbar keeps #4845's `ThreadBrowserEnginePill`. `scripts/ratchets.json` is identical to origin/goat2.
Verified after the merge: targeted web unit 38 files / 256 tests (new case: choice read from the screen_cell row),
`pnpm -r typecheck`, `check:i18n`, `check:ratchets`, `v1-lift --check` pass; check-discipline in the push step.

