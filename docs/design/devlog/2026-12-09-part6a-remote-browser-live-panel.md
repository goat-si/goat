# Part 6A: remote-thread Browser tabs and live browser frames in the right panel

Opened 2026-12-09. Lane branch `goat2_part6a_remote_browser_live_panel`, base `d4036f5e68` (origin/goat2).

## Problem

Reported by the coordinator: when an agent on a thread that runs on another machine calls `screen.openTab()` /
`screen.tab()`, `open_tab`, `keep_tab` and `observe` succeed there, but this desktop's right panel shows no Browser
tab and no live picture.

## Evidence (read at `d4036f5e68`)

- The host already relays browser live view for remote threads: `ClientFrame::SubscribePreviewFrames` with `machine`
  and `surface: browser` maps to `StreamKind::BrowserPreview` and requires the peer capability
  `ui_remote_panels.browser_preview/1` (`crates/goat2-host-ws/src/ws/remote_panel/stream.rs:510-560,1089,1397-1440`);
  an older peer gets `remote_outdated`, a lost peer `remote_unreachable`, and the preview fails closed
  (`crates/goat2-host/tests/remote_thread_view.rs`, `remote_browser_preview_fails_closed_on_older_peer_without_browser_preview_capability`).
  A machine without a browser frame hub answers `Unavailable { reason: Unsupported }` (`crates/goat2-host-ws/src/ws/preview.rs:73`).
- The web client already sends that frame with `machine` once host status says `remotePreview`
  (`apps/web/src/host/client/watches.ts:258-305`), and turns a stream error into `unavailable: unsupported`
  (`apps/web/src/host/client/frames.ts:614-625`).
- The gap is the UI (inferred from code): local agent tabs reach the panel only through the desktop bridge
  (`Goat2BrowserHost.tsx` `handleAgentTab`), which a remote machine's browser never drives; browser tab owner frames are
  local only (`crates/goat2-host-ws/src/ws/thread_feed.rs:93`); and `V1BrowserTab` always mounts a local `<webview>`.
  Remote threads' `goat_screen_run` cells do carry their tab targets (`outputMeta.screenRun.targets`, host supervisor
  `note_tab_url`).

## Decisions

- `apps/web/src/v1/seam/goat2/browser/remoteBrowserTabs.ts`: an app-lifetime watcher (mounted in
  `Goat2BrowserHost`, with or without the desktop bridge) reads remote threads' active-run `goat_screen_run` tab targets
  and adds each new tab as a right-panel Browser surface in the background, once per tab per app session (a tab the
  person closed does not come back). Local threads are left to the bridge. No local webview is created for these tabs.
- `RemoteBrowserLiveView.tsx`: `V1BrowserTab` renders it for a remote thread. It subscribes to
  `subscribe_preview_frames` (`surface: browser`, the tab id, the thread's machine) only while visible, shows the JPEG
  frames, the remote engine pill, and a status line for every no-picture state: host cannot relay (`remotePreview` off),
  disconnected, connecting, live view off or unsupported (switch off, older peer, unreachable: the client collapses
  those codes into `unsupported`), waiting, closed, private, paused, stopped, capture failed.
- `livePictureSource.ts` `useLiveDesktopFrame` passes an optional `machine` (by node id and name primitives).
- Files touched stay inside the lane's ownership (`browser/`, `preview-sessions/`) plus the browser i18n catalogs.

## Proof

- Red first (`ea01abb9ee`, test only): `RemoteBrowserTab.test.tsx` 4 of 5 failed on base behavior (no surface added;
  local Browser chrome mounted for a remote thread; no subscription).
- Green (`8442d71534`): the same file 5/5; web unit run over `browser`, `preview-sessions`, `rightPanel`, `i18n`
  (45 files, 307 tests) passed; `pnpm --filter @goat2/web typecheck` passed; `pnpm check:ratchets` passed;
  `node scripts/check-web-i18n.ts` 0 missing keys; `node scripts/check-discipline.ts` 0 findings.
- Screen check with GOAT `screen.tab()` on the prototype web build and fake host (`?fake=artifacts`, the remote
  "Mac Studio" thread given a running run and a `goat_screen_run` cell naming `example.com`, host status
  `remotePreview` on, a synthetic JPEG frame): base shows an empty right panel; head shows the Browser tab added,
  "Connecting…", the live frame, and the live-view-off notice.

NOT RUN: a live two-machine run against real linked peers.
NOT RUN: `pnpm --filter @goat2/web test:browser` (vitest browser project).


## Review (2026-12-09)

Codex `gpt-6.1-terra` xhigh on head `540d823fe5`: PASS, no P0/P1. Fixed before the PR: a panel with nothing selected
now selects the first background tab, and a tab's site label follows later cells. Left open (P2): a remote run that
finished before the thread was viewed opens no tab (the watcher reads only the active run); a host without
`subscribe_host_status` stays on "Connecting" instead of the relay-off notice; tabs with no http(s) URL carry no tab
target, so they open no surface.
