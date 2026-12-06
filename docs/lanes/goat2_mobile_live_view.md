# Lane `goat2_mobile_live_view`

Thread: `thr_41b0bedd97234f579e8abb3064032206` (Antigravity Gemini 4 Neon, `juns-MacBook-Pro`, GOAT-managed worktree).
Coordinator: `thr_bade90721cd44c92b8bf56bc75375404`.
Base: `origin/goat2` @ `fa370539a8d` (2026-12-06).
Work class: **C4** on Rust/contracts/redaction/auth slices (full independent review on Antigravity Neon, max 2 rounds, READY to Desk A `thr_9f2b03b53dda496a97c9a54ef4ff5644`); **C2–C3** on TS/mobile-only slices (light check, self-land via `scripts/lane-merge.sh`).

## Goal

Deliver T3-level live view and interactive takeover on the phone (with web desktop parity):
1. Screenshots and `screen_cell` captures render inline on the phone immediately (fixing the owner-reported failure where the phone showed only text).
2. Live frames stream from the GOAT browser (desktop Electron `<webview>` and headless `@goat2/browser-helper`) to the phone over the authenticated Pen transport.
3. Live frames stream from Computer Use (admitted desktop apps only) to the phone locally and across remote Pen machines.
4. The paired person can take over from the phone (tap/click, drag, scroll, IME/UTF-8 text typing, navigation/control keys) routed to the owning machine, with an unmistakable **"You are controlling"** state and one-tap **"Give back"**.
5. Web desktop viewer reaches parity for remote CUA/browser live viewing and interactive takeover.

## GOAT 1 & Existing GOAT 2 Provenance

| Surface | GOAT 1 (`origin/dev` @ `98ff572b9c2`) | GOAT 2 (`origin/goat2` @ `fa370539a8d`) |
|---|---|---|
| Mobile browser float & viewer | `apps/mobile/src/features/browser/{ThreadBrowserFloat.tsx,BrowserPreviewRouteScreen.tsx,PreviewStreamWebView.tsx,preview-stream.browser.ts}` | Lifted files exist in `apps/mobile/src/features/browser/`, wired to v1 server-browser HTTP/WS URLs (unreachable over Pen `http://pen.invalid`). Unmerged lane `origin/goat2_browser_preview_phone` (`0f11f475f7c`) adds host-backed `browser_tab_owner` + title/URL-stripped phone card. |
| Mobile device stream viewer | `apps/mobile/src/features/devices/{DevicePreviewRouteScreen.tsx,DeviceStreamWebView.tsx,device-stream.browser.ts}` | Lifted; host device proxy (`crates/goat2-host-device/src/{device/proxy.rs,physical_ios/stream_proxy.rs}`, `MediaTicketStore`, `HttpGuard`, `Operator`/`Agent`/`MediaTicket` principal separation, read-only default) landed in `76ada98318d` & `24f0821d01c`; WebCodecs HEVC client landed in `03051850f47`. |
| CUA live frames | `apps/server/src/preview/DesktopFrames.ts:75-468`, `apps/desktop/native/computer-use-helper/Frames.swift:63-295` | Already implemented on host in `crates/goat2-contracts/src/preview_frames.rs`, `crates/goat2-host-cua/src/cua/live_frames/{mod.rs,hub.rs,helper_source.rs}`, and relayed across remote machines over `PEER_PANEL_STREAM_PATH` (`crates/goat2-host-ws/src/ws/peer.rs:1142`, `remote_panel/stream.rs:305`). Currently blocked on phones by `crates/goat2-host-ws/src/ws/phone.rs:1136` (`LocalUiOnly`). |
| Browser screenshot redaction | `apps/desktop/src/preview/CaptureRedaction.ts` | Fail-closed capture redaction (`redaction_refused`) in `apps/desktop/src/preview/{CaptureRedaction.ts,Screencast.ts,RecordingRedaction.ts}` and `apps/browser-helper/src/{screenshotRedaction.ts,tabActions.ts}`. |
| `screen_cell` inline thumbnails | `apps/server/src/cua/ComputerUseCallApps.ts` | Web renders inline thumbnails (`apps/web/src/v1/seam/goat2/timeline/screenCellThumbnails.tsx`). Mobile has `ThreadScreenCellCard.tsx` but 4 defects prevented screenshots from appearing (detailed in S1 below). |

## Sibling Lane Boundaries

- **`goat2_chat_media_parity` (`thr_3e5a4b5bd4b142aa950d674032d15bd4`, agreed 2026-12-06)**:
  - `goat2_mobile_live_view` lands **S1** first (`screen_cell` live emission + `recordGoat2AttachmentThread` + inline collapsed `ThreadScreenCellCard` + remote-asset forwarding test), then owns live-view streaming, interactive takeover, and live-view strip/sheet/modal (`apps/mobile/src/features/live-view/`, `apps/mobile/src/features/browser/`).
  - `goat2_chat_media_parity` owns general chat media rendering on web + mobile (user/assistant attachments, markdown images/videos, non-`screen_cell` tool output images, unified full-screen lightbox/viewer, video playback, error/retry polish) and preserves optional `liveView?: { active: boolean; kind: "browser" | "desktop"; onOpenLiveView: () => void }` on screen-run/screen-cell rows.
  - Both lanes (plus `goat2_mobile_perf_long_threads`) coordinate before using shared simulator `GOAT Dev iPhone`.
- **`goat2_browser_preview_card` (`thr_dabf6866b2da4788b5f2b3f292c3fc73`)**:
  - Owns `goat2_browser_preview_phone_host` (`b72948fe8d6`) and `goat2_browser_preview_phone` (`0f11f475f7c`) — host-authoritative `browser_tab_owner` frames with page title and URL stripped for phones. Our slices preserve this title/URL privacy rule strictly.

## Non-Negotiable Privacy & Security Invariants (C4 Full Review on Each)

1. **Secret redaction fail-closed on every frame**:
   - Browser live frames MUST run through the same capture-time secret redaction as screenshots (`RecordingRedaction.ts` / `CaptureRedaction.ts` on Electron desktop; `screenshotRedaction.ts` on headless `@goat2/browser-helper`). Any failure to install/verify masks, active secret-fill taint, DevTools open, or unverified navigation MUST discard pixels and emit `Unavailable { reason: Private }` (fail closed: never emit an unredacted frame).
   - CUA live frames MUST pass `frame_gate` (`DisplayMaskPolicy`, `secure_input_active`, `private_mode`, helper `AXSecureTextField` / private-title checks) with synchronous `LiveStateSignal` generation fencing and sticky `Private` wipes (never resurrect pre-private or pre-disconnect pixels).
2. **Only admitted CUA apps**:
   - CUA live frames AND CUA human takeover input MUST strictly verify the target app/window is admitted for that thread/run and never excluded (never GOAT itself, credential managers, System Settings, or unapproved/denied/revoked apps).
3. **Person input ONLY from paired person, NEVER from agents/MCP**:
   - All live-view takeover and input frames (`LiveViewTakeControl`, `LiveViewReleaseControl`, `LiveViewInput`) live strictly on operator UI WS (`/ws`, `ui_token`) and Phone Pen Router (`phone.rs`, Pen Noise + `Phones::lists` + `PhoneGate` + `orchestration:operate`), and peer-forward only with operator/human authority over `PEER_PANEL_STREAM_PATH` / `PEER_RPC_PATH`.
   - Structurally unreachable from `/mcp`, `McpHost`, `goat_describe`/`goat_call`, `goat_screen_run`, and `code_run`. Every Rust slice proves this with negative auth tests.
4. **Visible "You are controlling" state & one-tap give-back**:
   - Interactive live view defaults to **read-only watching** (matching `PhysicalIosProxyState` read-only default).
   - Taking control switches to an unmistakable persistent **"You are controlling"** banner with a prominent one-tap **"Give back"** button (`>= 44px` tap target on mobile), sets browser `controller = "human"` (breaking active agent leases) or pauses/yields agent CUA on that app, and auto-releases safely on disconnect or phone revocation.
5. **Remote-machine frames stay masked unless the person opens them**:
   - For any thread owned by a remote machine (`machine != null` / `decodeRemoteMachineThreadId(threadId) !== null`), neither the phone floating card nor the web session stack auto-subscribes or displays remote pixels. It displays a masked placeholder naming the machine and subscribes **only** when the person explicitly opens the live view, immediately unsubscribing and wiping pixels on close, background, or disconnect.
6. **Phone browser card title/URL rule stays**:
   - Phone browser live-view cards, headers, and frame metadata NEVER expose page titles or URLs (chrome shows generic `"Browser"` and `"in GOAT browser · <machine>"`).

## Slice Plan & Transport Architecture

### Unified Frame & Control Transport (Behind `GOAT2_MOBILE_LIVE_VIEW` Switch)

Rather than opening raw `ws://` sockets from a React Native WebView (which fails over Pen 2 `http://pen.invalid` and duplicates auth/mesh routing), live browser frames (S2) and live CUA frames (S3) reuse GOAT 2's hardened, authenticated frame transport AND reuse GOAT 1's lifted mobile viewer/gesture/IME/PiP code (`apps/mobile/src/features/browser/PreviewStreamWebView.tsx:336,484`, `preview-stream.browser.ts:32,272,527,557,620`) over a React Native ↔ WebView Pen transport bridge:
- **Rollout switch**: Host gates phone preview-frame admission and capability advertisement (`"preview_frames"`, `"browser_preview_frames"`, `"live_view_control"`) behind `GOAT2_MOBILE_LIVE_VIEW` (`PhoneServices.mobile_live_view`, default `false` while split slices land; flipped on in the final slice once host + phone + input are all landed and verified). Phone gates UI on those host capabilities.
- **Wire framing**: `ClientFrame::SubscribePreviewFrames` + `HostFrame::PreviewFrame` (`crates/goat2-contracts/src/preview_frames.rs`), extended backwards-compatibly with optional `surface?: "desktop" | "browser"` (default `"desktop"`) and `tabId?: string`, bounded resolution (`16..=960px` browser / `16..=480px` CUA, `<= 256 KiB` decoded JPEG, interval `100..=5000ms` default `250ms`), latest-only 1-slot `PreviewFrameSlot` + `LiveStateSignal` fence + sticky `Private` wipe.
- **Auth & Mesh**: Local UI WS (`/ws`), Phone Pen WS (`phone.rs`, Noise E2EE + `Phones::lists` + `PhoneGate` + `orchestration:read` / `orchestration:operate`), and remote-machine relay over `PEER_PANEL_STREAM_PATH` (`ui_remote_panels.preview/1`, `peer.rs:1142`, `remote_panel/stream.rs:305`).
- **Takeover input (S4 — Browser first, CUA second)**: `LiveViewTakeControl` / `LiveViewReleaseControl` / `LiveViewInput` + `HostFrame::LiveControlChanged` / `HostFrame::LiveViewProbeResult` routed to the owning machine (local or remote over `PEER_PANEL_STREAM_PATH` / `PEER_RPC_PATH`), targeting Desktop `TabRelay` / headless `FallbackTabPort` first, then `CuaAppEngine` for admitted CUA windows.

## References Learned (Corpus + Public Releases + GOAT 1)

Read-only audit of `/Users/jun/Developer/codex` and public `pingdotgg/t3code` / `stablyai/orca` release notes (2026-12-05) & GOAT 1 `origin/dev`:

### What They Do
- **GOAT 1 (`origin/dev`, lifted in GOAT 2)**: Already ships full phone browser live view with Take/Release control, touch tap/pan-scroll/drag, mouse hover/click, iOS/Android soft keyboard & Korean/CJK IME, visual-viewport keyboard resize, editable-target probe cache, and iOS Picture-in-Picture (`apps/mobile/src/features/browser/PreviewStreamWebView.tsx:336,484`; `preview-stream.browser.ts:32,200-220,272-281,452-590,611-691`; `packages/v1/client-runtime/src/preview/serverBrowserStream.ts:88-130,503-566` `createPreviewFramePainter` with `setSuppressed` generation fence).
- **T3 Code (`pingdotgg/t3code`, MIT)**: Browser & simulator streaming only, 0% OS CUA (`/Users/jun/Developer/codex/200_ade/218_t3code/090_t3code_vs_goat2_architecture_comparison.md:33-33`). Headless Chromium runs 30 fps screencast over WS (`ServerBrowserStream.ts`) with adaptive ACK window (`PreviewFrameWindow.ts`: `MAX_FRAMES_IN_FLIGHT = 6`, `STALE_AFTER_MS = 2000`, `FRAME_INTERVAL_MS = 33`, probe-vs-frame RTT tracking; drops slow viewers at `MAX_SOCKET_BUFFER_BYTES = 8 MiB`, `/Users/jun/Developer/codex/200_ade/218_t3code/060_terminal_pty_workspace_watcher_and_editor_integration.md:155-156`). Enforces `rejectMcpClientAudience`, `sessions.awaitInvalidation` instant revocation kick, `isComposing || keyCode === 229` IME guard, and `150ms` speculative mobile resume race (`/Users/jun/Developer/codex/200_ade/218_t3code/020_desktop_electron_web_ui_and_contracts.md:100-101`, `070_web_ux_state_desktop_electron_ipc_and_remote_auth.md:96-106`, `096_t3code_delta_20261205.md:63-64`; public `v0.1.14-nightly.20261205.5772` PRs `#49425`, `#49284`, `#48711`).
- **Orca (`stablyai/orca`, MIT)**: Single-shot CLI screenshots only (`ScreenshotEncoding.swift`, 900 KB cap), no live frame stream or overlay (`/Users/jun/Developer/codex/400_computeruse/050_orca_and_oss/01_stablyai_and_gnome_orca.md:125-130`, `060_domains/05_overlay_cursor_and_pip_ux.md:163,399-405`). Uses `browser_user_composing` IME write guard, `kqueue` `EVFILT_READ` disconnect hangup detection (`060_domains/04_focus_lease_and_concurrency.md:413-414`), and paired E2EE v2 mobile WS racing LAN vs relay (`200_ade/217_orca/020_orca_mobile_notifications.md:27-29`, `050_orca_delta_20261204.md:23,33`; public `v1.4.291` / `#51636` / `#51960`).
- **Aside (behaviour-only)**: Dual-budget pipeline (`computerUse.preview` JPEG `960x960` with `500ms` macOS / `1000ms` Windows TTL cache and adaptive JPEG quality step-down; `RemoteControlMux` `100 KB` envelope cap + static RPC allowlist; 5-tuple lease fencing + `"queued generation revoked"`; 4-stage capture-time redaction; visible `"Aside is controlling your screen"` pill, `/Users/jun/Developer/codex/400_computeruse/040_aside_cu/02_daemon_sea_native_and_windows.md:107-109,177`, `050_aside_v2_deep_teardown_20261205.md:56-57,200-203`, `060_domains/04_focus_lease_and_concurrency.md:268,310-311`, `060_domains/05_overlay_cursor_and_pip_ux.md:299,391-393`).
- **GOAT 2 `H6` & OSS peers**: `H6` (`1a2cedfce1e`) already gives latest-only `PreviewRelay` + 1 s heartbeat + `PREVIEW_SILENCE = 3s` Private wipe (`/Users/jun/Developer/codex/200_ade/200_goat2/050_goat2_delta_20261205.md:120-122`); `Synara` uses RAII `InputGate` drain on EOF (`050_orca_and_oss/03_omo_peekaboo_windowsmcp_pomerado_oss.md:127,134`); `ego-lite` splits `sharedObservation` takeover from `privateHumanStep` blackout (`050_orca_and_oss/02_vercel_agent_desktop_and_browser.md:166-169`); `c41a6239` proved browser text must use CDP `Input.insertText` for Korean/CJK (`400_browser_use/01_browser_use_primitives_cdp_mv3_oopif.md:100-101`).

### What We Adopt
1. **Reuse GOAT 1's `PreviewStreamWebView.tsx` + `preview-stream.browser.ts` + `createPreviewFramePainter` AS-IS** for touch slop, probe cache, visual-viewport keyboard resize, `isComposing || keyCode === 229`, Android `SENTINEL`/`keySent` IME, and PiP — replacing ONLY the raw v1 WS with a GOAT 2 Pen bridge (`SubscribePreviewFrames` + `LiveViewTakeControl`/`LiveViewReleaseControl`/`LiveViewInput`).
2. **Latest-only 1-slot delivery + bounded size/rate**: `<= 960px` width, `<= 256 KiB` decoded JPEG with quality step-down + iterative downscale, `100..=5000ms` frame interval (default `250ms` passive watch, stepping up to `100ms` during active takeover), zero persistence to `goat.jsonl`/SQLite, zero capture when 0 viewers remain, and `H6` `PREVIEW_SILENCE = 3s` fail-closed Private wipe.
3. **Synchronous generation fencing + disconnect auto-release**: Shared `LiveStateSignal` across `BrowserLiveFramesHub`, `LiveFramesHub`, `PreviewFrameSlot`, and `PreviewRelay`; static allowlist of paired-person live-view frames; RAII/disconnect auto-release of takeover lease and held inputs when WS drops or phone is revoked.
4. **Atomic UTF-8/CJK text commit**: Route mobile keyboard/IME text via CDP `Input.insertText` / Playwright `insertText` (never OS AX key-by-key); keep `dispatchKeyEvent` for navigation/control keys.

### What We Reject (and Why)
1. **Unredacted 30 fps `Page.startScreencast` (T3 Code)** — violates Rule 1; every live frame MUST pass capture-time secret redaction (`CaptureRedaction` / `screenshotRedaction`) and fail closed to `Private`.
2. **Full-desktop unmasked capture, OS keychain cookie scraping, or `approved_apps: None` wildcards (T3 / Windows-MCP / old `EngineLiveControlProvider`)** — violates Rule 2; CUA live view & input strictly bind the exact admitted app key and `DisplayMaskPolicy`.
3. **Exposing browser/live-view input endpoints to MCP or agents (T3 14 `preview_*` MCP tools / `browser-harness`)** — violates Rule 3; input frames live strictly on paired-person UI/Phone/Peer channels and are structurally absent from `/mcp` and `screen_run`.
4. **Zero-indicator silent takeover (Orca) or hard-kill turn abort on takeover** — violates Rule 4; unmistakable `"You are controlling"` banner + one-tap `"Give back"` + clean auto-release on disconnect.
5. **Eager background remote streaming or retaining stale pixels on error/silence (Orca unencrypted push / un-wiped canvases)** — violates Rule 5; remote threads stay masked with 0 frame subscriptions until explicitly opened, and clear `<canvas>` (`setSuppressed(true)` + `width=0`) immediately on `Private`/disconnect/close.
6. **Sending page `title` or `url` to phone browser live view (T3 `BrowserAddressBar` / `ServerBrowserPage`)** — violates Rule 6 (owner decision b); `live_frame` omits `url`/`title` and mobile chrome shows generic `"Browser"` + `"in GOAT browser · <machine>"`.

### Slices (Prioritized: S2 Browser Live + S4 Browser Input First, CUA Second)

| Slice | Scope | Class & Landing Path | Status |
|---|---|---|---|
| **S0 + S1** | Docs-first roadmap + **Phone renders screenshots / `screen_cell` images inline today** (`threadMethod.ts`, `ThreadScreenCellCard.tsx`, `thread-work-log.tsx`, `threadActivity.ts`, 9-locale i18n). | C2 TS-only; Neon R2 APPROVE `8c57cc0d030` -> self-landed | **LANDED (`f212607ef7c`)** |
| **Urgent CI Fix** | Deterministic `packages/v1/client-runtime/src/goat2/sessionOverCap.test.ts` (`Random.Random` + `awaitState`/`probesSettled`; `cc-05` 50/50 pass under load). | C2 test-only; Neon light APPROVE `a8bf3e537dd` -> self-landed | **LANDED (`ad401a456fc`)** |
| **S2 (Host)** | **Browser live frames + CUA Rule 2 tightening + `GOAT2_MOBILE_LIVE_VIEW` switch**: `PreviewFrameSurface` + `tabId` + `ScreenTabRequest::LiveFrame` (`goat2-contracts`), fail-closed redacted `live_frame` on Electron desktop & headless `browser-helper`, `LiveStateSignal` + `BrowserLiveFramesHub` (`goat2-host-screen`), CUA `EngineLiveControlProvider` no-wildcard tightening, `ws/mod.rs` + `phone.rs` (behind `GOAT2_MOBILE_LIVE_VIEW` switch) + `peer.rs`/`remote_panel/stream.rs`. | C4 Rust+contracts+desktop+helper; full Neon review -> **READY Desk A** | **IN PROGRESS** |
| **S4-Browser (Host)** | **Browser interactive takeover & input (paired-person only, behind `GOAT2_MOBILE_LIVE_VIEW`)**: `LiveViewTakeControl`/`LiveViewReleaseControl`/`LiveViewInput` (mouse, wheel, key, UTF-8/CJK text, editable probe) + `LiveControlChanged`/`LiveViewProbeResult`, Electron & `browser-helper` execution, MCP/agent structurally blocked, disconnect/revocation auto-release. | C4 Rust+contracts+desktop+helper; full Neon review -> **READY Desk A** | **PENDING** |
| **S2+S4 (Mobile)** | **Reuse GOAT 1 `PreviewStreamWebView.tsx` + `preview-stream.browser.ts` over GOAT 2 Pen bridge**: bridge transport mode in `preview-stream.browser.ts`, `BrowserPreviewRouteScreen` / `ThreadBrowserFloat` / `ThreadScreenCellCard` `liveView` hook, zero title/URL, `"You are controlling"` + `"Give back"`, remote masked-until-open, capability-gated on host switch. | C2 TS-only; light check -> self-land `scripts/lane-merge.sh` | **PENDING** |
| **S3+S4 (CUA)** | **CUA live view & interactive takeover (admitted apps only)**: host CUA takeover/input (`CuaAppEngine` + `CuaDriver` + disconnect auto-release) + mobile CUA live strip/route reusing the same Pen bridge (`surface: "desktop"`). | C4 Rust (full Neon review -> Desk A) + C2 mobile (self-land) | **PENDING** |
| **S5 + Flip** | **Web desktop parity + flip `GOAT2_MOBILE_LIVE_VIEW` ON**: remote-machine cards (masked-until-open), remote/headless browser live view, interactive takeover in `apps/web/src/v1/seam/goat2/preview-sessions/`, flip switch default ON once all slices land. | C2–C3 TS + tiny switch flip | **PENDING** |

## Verification & Status Log

- `2026-12-06` — Disk preflight passed (`769 GB free`, `kache 2.4.0` healthy on `juns-MacBook-Pro`). Boundary aligned with `goat2_chat_media_parity` (`thr_3e5a4b5bd4b142aa950d674032d15bd4`) and `goat2_mobile_perf_long_threads` (`thr_955074ce79dd4bcd9770caadf516dfea`).
- `2026-12-06` — **S0 + S1 LANDED (`f212607ef7c`)**: R1 (`thr_a8f6293482482ab2d5077641d4b62e55`, `d6de59ed9eab`) P1+P2 fixed in `8c57cc0d030`; R2 (`thr_95235f4c73b497229e4b687e19823821`) `APPROVE`; `scripts/lane-merge.sh` passed typecheck, ratchets, v1-lift, and 757/757 mobile test files (7,446 passed, 0 failed).
- `2026-12-06` — **Urgent `sessionOverCap.test.ts` CI flake fix LANDED (`ad401a456fc`)**: Confirmed 0 diff lines vs `24161459006` in session/supervisor/connection files; fixed unseeded `Random.Random` 1/300 `0ms` Full-Jitter flake + fixed `yieldNow` loops in `a8bf3e537dd`; `cc-05` (`thr_a291627f692b4dc2a2f2aee60f7b9069`) proved 50/50 PASS under CPU load; Neon light review (`thr_a43b9462e0a5331b35d848aa1f092910`) `APPROVE`; `scripts/lane-merge.sh` landed `ad401a456fc`.
- `2026-12-06` — Completed `/Users/jun/Developer/codex` corpus audit + public `pingdotgg/t3code` & `stablyai/orca` release notes review; updated slice plan to prioritize S2 browser live + S4 browser input first, behind `GOAT2_MOBILE_LIVE_VIEW`, reusing GOAT 1 `PreviewStreamWebView.tsx` + `preview-stream.browser.ts` over a Pen bridge.
