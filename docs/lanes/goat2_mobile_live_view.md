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

### Unified Frame & Control Transport

Rather than opening raw `ws://` sockets from a React Native WebView (which fails over Pen 2 `http://pen.invalid` and duplicates auth/mesh routing), live browser frames (S2) and live CUA frames (S3) reuse GOAT 2's hardened, authenticated frame transport:
- **Wire framing**: `ClientFrame::SubscribePreviewFrames` + `HostFrame::PreviewFrame` (`crates/goat2-contracts/src/preview_frames.rs`), extended backwards-compatibly with optional `surface?: "desktop" | "browser"` (default `"desktop"`) and `tabId?: string`, and bounded interactive resolution (`<= 960px` width when interactive, `<= 256 KiB` decoded JPEG, latest-only 1-slot `PreviewFrameSlot` + `LiveStateSignal` fence + sticky `Private` wipe).
- **Auth & Mesh**: Local UI WS (`/ws`), Phone Pen WS (`phone.rs`, Noise E2EE + `Phones::lists` + `PhoneGate`), and remote-machine relay over `PEER_PANEL_STREAM_PATH` (`ui_remote_panels.preview/1`, `peer.rs:1142`, `remote_panel/stream.rs:305`), keeping principal separation modeled after `goat2-host-device`'s `PhysicalIosProxyState` (read-only default, operator/phone-only control, instant revocation).
- **Takeover input (S4)**: `LiveViewTakeControl` / `LiveViewReleaseControl` / `LiveViewInput` + `HostFrame::LiveControlChanged` routed to the owning machine (local or remote over `PEER_PANEL_STREAM_PATH` / `PEER_RPC_PATH`), targeting Desktop `TabRelay` / headless `FallbackTabPort` for browser tabs and `CuaAppEngine` for admitted CUA windows.

### Slices

| Slice | Scope | Class & Landing Path | Status |
|---|---|---|---|
| **S0** | Docs-first roadmap, provenance, privacy spec, sibling lane boundaries (`docs/lanes/goat2_mobile_live_view.md`) | Docs-only (lands with S1) | **DONE** |
| **S1** | **Phone renders screenshots / `screen_cell` images inline today**: emit full snapshot on live `screen_cell` `item.completed`/`item_started` (`threadMethod.ts`, preserving log-`seq` order for host `ordinal: 0`), register `screen_cell.images[].attachmentId` in `recordGoat2AttachmentThread` (replay, live, resume), verify capability-gated remote-machine asset forwarding (`scopeRemoteThreadCommand` / `remoteAssets`), render `ThreadScreenCellCard` inline without expand and unburied from collapsed work/run folds (`hasScreenCellImages` prominent + `LegendList` `getFixedItemSize`), add optional `liveView` hook prop. | C2 TS-only; light check -> self-land `scripts/lane-merge.sh` | **IN PROGRESS (R2)** |
| **S2** | **Live frames from GOAT browser to phone**: persistent fail-closed `RecordingRedaction` / `screenshotRedaction` frame capture on Electron desktop (`ScreenRelay` / `Screencast`) + headless `browser-helper`; `BrowserLiveFramesHub` in `goat2-host-screen`/`goat2-host-core` wired into `SubscribePreviewFrames { surface: "browser", tabId? }` + `phone.rs` + `PEER_PANEL_STREAM_PATH`; mobile live browser viewer in `apps/mobile/src/features/live-view/` + `ThreadBrowserFloat` (title/URL OFF, remote masked-until-open). | C4 Rust+contracts+desktop (full review -> READY Desk A) + C2 mobile slice (self-land) | **PENDING** |
| **S3** | **Live frames of Computer Use (admitted apps only)**: harden `LiveFramesHub` / `EngineLiveControlProvider` / `Frames.swift` admitted-app & fail-closed privacy checks; unblock `SubscribePreviewFrames { surface: "desktop" }` on `phone.rs` (local + remote); mobile CUA live strip & full-screen viewer (admitted apps only, remote masked-until-open, sticky `Private`/disconnect wipe). | C4 Rust+host (full review -> READY Desk A) + C2 mobile slice (self-land) | **PENDING** |
| **S4** | **Person input from phone (tap/drag/scroll/type/keys) routed to owning machine**: `LiveViewTakeControl` / `LiveViewReleaseControl` / `LiveViewInput` + `LiveControlChanged` contracts, host/desktop/browser-helper/CUA execution, paired-person-only enforcement (MCP/agent blocked), `"You are controlling"` banner + one-tap `"Give back"`, auto-release on disconnect/revocation, mobile interactive touch/scroll/IME keyboard viewer. | C4 Rust+contracts+desktop (full review -> READY Desk A) + C2 mobile slice (self-land) | **PENDING** |
| **S5** | **Web desktop parity**: enable remote CUA & browser live view cards in `apps/web/src/v1/seam/goat2/preview-sessions/` (masked until opened for remote machines), headless/remote streamed browser viewer, and interactive takeover (`"You are controlling"` + `"Give back"`) matching mobile. | C2–C3 TS-only (light/full check -> self-land `scripts/lane-merge.sh`) | **PENDING** |

## Verification & Status Log

- `2026-12-06` — Disk preflight passed (`769 GB free`, `kache 2.4.0` healthy on `juns-MacBook-Pro`). Research complete across `AGENTS.md`, `PART1.md`, `~/Developer/codex`, GOAT 1 `origin/dev` (`98ff572b9c2`), and GOAT 2 (`fa370539a8d`). Boundary aligned with `goat2_chat_media_parity` (`thr_3e5a4b5bd4b142aa950d674032d15bd4`).
- `2026-12-06` — **S1 R1 review (`d6de59ed9eab`, `thr_a8f6293482482ab2d5077641d4b62e55`)**: `CHANGES_REQUESTED` — 1 P1 (host persists `ScreenCell` with `ordinal: 0`, so direct `turn-item.updated` teleports live screenshots to index 0; fix by emitting full snapshot on live `screen_cell` `item.completed`/`item_started` and reverting `threadStreamCache.ts`) + 1 P2 (`canExpand` dead chevron on inline screenshot rows). Both fixed and verified with host-realistic `ordinal: 0` regression test; sending R2 review on Antigravity Neon.
