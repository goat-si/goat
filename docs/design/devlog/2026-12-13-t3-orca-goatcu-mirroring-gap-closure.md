# T3 Code, Orca, `goat-cu-src`, and GOAT 1 Mirroring Feature-Gap Closure

## Goal
Systematically audit `origin/goat2` against the latest `goat-si/goat-cu-src`, GOAT 1 (`origin/dev`), `pingdotgg/t3code`, and `stablyai/orca`, and close every real, high-value, non-overlapping feature gap via clean, bounded Ready PRs (`merge=false`, `0 ci:*` labels), starting with 3-Use Mirroring / `goat-cu-src` visual polish and Chrome Extension Bridge discovery/install UX, then delivering T3 Code and Orca daily-driver parity slices.

## Baseline & Audit Evidence

### Pinned Reference Commits (observed 2026-12-13)
| Repository / Ref | Pinned Commit | Notes |
|---|---|---|
| `goat-si/goat` (`origin/goat2`) | `7b98ba5019` | Base branch HEAD (fast-forwarded from `9efbae794a`; includes `#5930`, `#5931`, `#5932`, `#5933`, `#5935`) |
| `goat-si/goat` (`origin/dev`) | `bd37d35b33` | GOAT 1 reference (`Overlay.swift`, `PreviewSessionThumbnail.tsx`, `ScreenCursorPhases.ts`) |
| `goat-si/goat-cu-src` (`main`) | `d81cd27af4` / `fb258d52` (`cua-driver-rs-v0.73.1-goat.13` pinned in `crates/goat2-host-cua/src/cua/pin.rs:13`) | `cursor-overlay/src/session_badge.rs`, `cua-driver-core/src/cursor_events.rs`, `cua-driver-core/src/cursor_bridge.rs`, `platform-windows/src/overlay.rs`, `platform-linux/src/overlay.rs` |
| `pingdotgg/t3code` (`main`) | `9a0bb3da59` | Latest T3 Code upstream |
| `stablyai/orca` (`main`) | `abe61481754` | Latest Orca upstream |

### Zero-Overlap Verification Against Landed & Open PRs (observed 2026-12-13 via `gh pr list`)
Explicitly excluded to avoid duplicating or colliding with in-flight work:
- Landed: `#5905` (Browser Use Part 4-02), `#5907` (Wave 90-A), `#5928` (Codex hook approval).
- Open: `#5930` (Wave 90-C `ControlMediaStreamHub`, `ChapteredProofRecorder`, `Settings -> Control` 3-tab hub, touches `RemoteBrowserLiveView.tsx`, `livePictureSource.ts`, `ControlSettingsPage.tsx`), `#5931` (Files base folder switcher), `#5932` (Mobile dock spring), `#5933` (Memory Dreaming fixes), `#5935` (Wave 90-B `G-06`/`H-08`/`G-11`), `#5936` (`#5820` Linux phone sidecar ABI), `#5937` (`#5921` Mobile Memory settings), 3-Office Viewer (`thr_1f5e375f`).

### Code-Level Gap Matrix

#### Bucket 1 — `goat-cu-src` & GOAT 1 Mirroring / 3-Use Live Polish
| ID | Gap & Code Evidence in `origin/goat2 @ 9efbae794a` | Reference Evidence | Target Slice |
|---|---|---|---|
| **G1-1** | **Rich Live Browser & Phone Mirroring Overlays Missing:** `crates/goat2-contracts/src/cursor.rs:67-82` (`AgentCursorSnapshot`) lacks optional `action` (`looking`/`clicking`/`typing`/`scrolling`/`swiping`/`navigating`), `model`, `targetBounds` (`{fx, fy, fw, fh}`), and `swipeTrail` (`{from, to}`). `crates/goat2-host-screen/src/screen/tabs/cursor.rs:114-145` parses observed element `bounds` (`x, y, width, height`) then discards `width`/`height`! `crates/goat2-host-screen/src/screen/child/phone_call.rs` emits zero cursor/action snapshots to `ScreenCursorPhases`. `apps/web/src/preview-sessions/PreviewSessionPicture.tsx:599-611,664-688` only mounts `<AppPictureAgentCursor>` for `card.kind === "desktop"`, leaving both `browser` and `device` (phone) live mirroring frames with zero cursor, action badge, tap ripple, swipe trail, or target bounding box highlight. | GOAT 1 `PreviewSessionThumbnail.tsx` + `Overlay.swift`; `goat-cu-src` `cua-driver-contract/src/cursor.rs` (`CursorAction`) + `cursor-overlay/src/session_badge.rs`; `orca` `browser-pane/agent-cursor/` | **Slice 1** |
| **G1-2** | **Windows/Linux Cursor Label Parity:** `goat-cu-src/rust/crates/cua-driver-core/src/dispatch_identity.rs:154-173` and `cursor_events.rs:99-111` derive the native Windows/Linux `SessionBadgeLayout` text from the public `session` identifier (sanitized to `MAX_SESSION_LABEL_CHARS = 28` in `cursor-overlay/src/session_badge.rs:21,173-200`). In `origin/goat2`, `crates/goat2-host-cua/src/cua/cursor_sync.rs:41-51` passes raw `"goat-host"` / `"goat-host-<gen>"` as the driver session name, so Windows/Linux native badges display opaque internal IDs instead of a sanitized display label (while macOS `Overlay.swift` receives `cursorLabel` from `NativeOverlayBridge`). `HostCursorFrame` in `cua-driver-core/src/cursor_bridge.rs:49` uses `#[serde(deny_unknown_fields)]`, so label parity must flow cleanly through `session` / `HostCursorConfig` without breaking strict daemon frame decoding. | `goat-cu-src` `cursor_events.rs:99-142`, `dispatch_identity.rs:154-173`, `session_badge.rs:21-200` | **Slice 1** |
| **G1-3** | **Static `"Built-in"` Chrome Extension Stub in `BrowserSettingsPage`:** `crates/goat2-host-screen/src/chrome_bridge/installer.rs` already implements 3-OS `status()`, `doctor()`, `install()`, `uninstall()` (10 macOS, 9 Linux + Flatpak/Snap checks, 4 Windows `HKCU` browsers), and `broker.rs:254` exposes `connected_profiles()`. Yet no host HTTP/WS route exposes it, and `apps/web/src/settings/BrowserSettingsPage.tsx:91-153` renders a static `"Built-in"` pill telling users to run CLI commands manually. | `crates/goat2-host-screen/src/chrome_bridge/{broker.rs,installer.rs}` + `docs/design/devlog/2026-12-11-chrome-mv3-extension-bridge.md` | **Slice 2** |

#### Bucket 2 — T3 Code (`pingdotgg/t3code @ 9a0bb3da59`) Parity Gaps
| ID | Gap & Code Evidence in `origin/goat2 @ 9efbae794a` | Reference Evidence | Target Slice |
|---|---|---|---|
| **G2-1** | **Composer Multi-Line List Indent / Outdent (`Tab` / `Shift+Tab`):** `apps/web/src/composer/ComposerPromptEditor.tsx:344-350` only intercepts `Tab` for ghost-suggestion acceptance on an empty editor; pressing `Tab` or `Shift+Tab` on single or multi-line Markdown list items (`-`, `*`, `1.`, `- [ ]`) does not indent/outdent the selected list lines. | `t3code` `#54832` (`3fef0d0625`: `composer-list-continuation.ts`) | **Slice 3** |
| **G2-2** | **Empty Routines / Scheduled Tasks Starter Templates:** `apps/web/src/settings/RoutinesSettingsPage.tsx:511-526` renders a bare empty state with only a single "Create routine" button and no starter examples. | `t3code` `#53221` (`ce4877b74a`: empty Scheduled tasks offers 3 starter tasks) | **Slice 3** |
| **G2-3** | **Thread Context Menu Keyboard Shortcuts & Thread Group PR Count:** Sidebar thread context menus omit keyboard shortcut hints for the open thread, and thread group headers do not show a compact count of linked pull requests in the group. | `t3code` `#53166` (`048060a11a`), `#51377` (`54bf99c63c`) | **Slice 3** |

#### Bucket 3 — Orca (`stablyai/orca @ abe61481754`) Parity Gaps (Provider-TOS Compliant)
| ID | Gap & Code Evidence in `origin/goat2 @ 9efbae794a` | Reference Evidence | Target Slice |
|---|---|---|---|
| **G3-1** | **Inline Context Percentage Beside Composer Context Ring:** `apps/web/src/threads/ContextUsageRing.tsx:188-245` only renders the 14px SVG ring; users must hover/click to read the current context percentage. | `orca` `#65003` (`de78c95f143`: `NativeChatContextUsageRing.tsx`) | **Slice 4** |
| **G3-2** | **Browser Load-Failure Auto-Retry with Backoff & Online Recovery:** Built-in browser views show a static error when a local dev server is still booting instead of automatically retrying with bounded backoff (`1s, 1s, 2s, 3s, 5s`), pausing when hidden/offline, and resuming on `online`. | `orca` `browser-pane/navigate/browser-load-failure-auto-retry.tsx` | **Slice 4** |
| **G3-3** | **Settings Shortcuts & Bridge Search Synonyms + Electron IPC Error Prefix Normalization:** `apps/web/src/settings/settingsSearch.ts` misses `keybind`/`keymap`/`chrome extension`/`native messaging`/`mirroring` discovery keywords; desktop IPC error messages can leak Electron's `Error invoking remote method '...'` wrapper into toasts. | `orca` `#65100` (`f114136f162`), `#66960`/`#66905`/`#66837` | **Slice 4** |

## Decisions
- **Zero-conflict slicing & ratchet discipline:** Keep `crates/goat2-host-core/src/` net production lines `<= 0` and `crates/goat2-host/src/` net lines `<= 0` (`14339 / 14339` ceiling). Keep every touched/new Rust and TS file `< 1,000` lines (`RemoteBrowserLiveView.tsx` stays at 979 lines). Keep `apps/web/src/components/` file count flat (`711 / 711`).
- **Backward-compatible contract extensions (Slice 1 Dual A-Gate):** Every new field on `AgentCursorSnapshot` (`action`, `targetBounds`, `swipeTrail`) uses `#[serde(default, skip_serializing_if = "Option::is_none")]` and `#[ts(optional)]` so older clients and hosts interop cleanly. Per Dual A-Gate (Opus R1 P1-4, Neon R2 P1-1), we intentionally **did not** add an unwired `model` field on `AgentCursorSnapshot`; instead `apps/web` resolves the active per-run model reactively from `run.accepted` (`actualExecution.model` / `requested.model`) -> `run.started` + `input.accepted` (`modelOverride.selection.model`) -> `ThreadCard.engine.modelSelection.model` keyed by `snapshot.identity.runId`.
- **Secret-fill privacy & viewport clipping (Slice 1 Dual A-Gate):** Browser `FillSecret` / `FillLogin` / `FillCard` / `FillOneTimeCode` emit only a generic `Typing` action via `phases.track_with_action` and never resolve or emit target field coordinates or `targetBounds`. Element `targetBounds` require an exact `(frame_id, backend_node_id)` match and are clipped to the viewport via `AgentCursorBounds::from_viewport_rect` (`fx + fw <= 1.0`, `fy + fh <= 1.0`).
- **Phone target-ID isolation (Slice 1 Dual A-Gate):** Added `isPhoneCursorTargetId` / `extractPhoneDeviceIdFromCursorTargetId` in `packages/goat2-client/src/agentCursor.ts` and excluded phone targets from every desktop CUA consumer (`isDesktopComputerUseCursor`, `isDesktopAppCursorTargetId`, `useComputerUseSessions.ts`, `ThreadComputerUseStrip.tsx`) so future phone cursor snapshots can never hijack desktop preview cards or status strips. Full phone producer wiring (`phone_call.rs` + `phone_engine_batch.rs` + `PreviewSessionPicture` device branch) is cleanly deferred to Slice 3A now that `#5935` has merged.
- **Honest Windows/Linux `goat-cu-src` cursor label prerequisite (G1-2):** Dual A-Gate confirmed that pinned `cua-driver-rs-v0.73.1-goat.13` (`crates/goat2-host-cua/src/cua/pin.rs:13`) enforces `#[serde(deny_unknown_fields)]` on `CursorBadgeSelection` / `SetAgentCursorBadgeInput` (`vendor/cua-driver-contract/src/inputs.rs:547-561`) and has no `display_label` field on `StartSessionInput` (`:312`); Windows/Linux native badges read solely from the driver lookup key `session` (`goat-host-<gen>`), which cannot be overwritten per run/bot without breaking `DF-704` generation scoping and fail-closed `confirm_cursor_hidden_for` checks. Rather than shipping a dead host-side stub, G1-2 is recorded as requiring an upstream `goat-cu-src` `display_label` contract addition + attested driver release pin bump.
- **Slice 2 zero-line-growth & remote-machine plan (Dual A-Gate R1):** Wire `ChromeBridgeBrokerHandle` with 0 lines in `goat2-host/src` and 0 lines in `goat2-host-core/src` via `ExternalTabEngine` -> `ChromeExtensionEngine` -> `TabPort` -> `RoutingTabPort` -> `Supervisor` -> default `WsHost::chrome_bridge_broker()` (`crates/goat2-host-ports/src/api.rs`). Derive `BridgeChannel` server-side, return HTTP `409 { code: "owned_by_other_install" }` unless explicit takeover is requested, support remote machines over Pen 2 (`?machine=` via `peer_http_proxy.rs`), serialize mutations with `tokio::sync::Mutex`, and serve UI-shaped redacted paths + localized doctor keys.
- **Zero new `useEffect` / manual memo hooks in `apps/web`:** All new web UI state uses `useSyncExternalStore`, stable React 19 ref cleanup callbacks, and event handlers (`react-effect-hooks: 139/139`, `manual-memo-hooks: 25/25`, `react-compiler-bailouts: 0`).
- **Provider TOS compliance:** No consumer OAuth token harvesting or credential forwarding from Orca is included.

## Active Branches/SHAs
| Branch | Slice | Scope | Tip / PR Status (date) |
|---|---|---|---|
| `goat/e64ee19c` | Slice 1 (`G1-1` browser + phone target-ID isolation, `G1-2` honest prerequisite) | Live browser mirroring overlays (`action` + per-run model badge, target bounding box, drag/swipe trail, positionless `Looking`/`Navigating` status pill, viewport-edge badge flip, secret-fill coordinate suppression, phone target-ID desktop isolation) | **PR #5940 MERGED** (`015e83497a`, 2026-12-13) |
| `feat/slice2-chrome-bridge-settings-ui` | Slice 2 (`G1-3`) | Live Chrome extension bridge discovery, 1-click Install/Repair/Takeover/Uninstall UI & Pen 2 remote proxy | **PR #5945 Ready, Fast CI GREEN** (`4827676f23`, 2026-12-13) |
| `feat/slice3-t3code-daily-driver-parity` | Slice 3 (`G2-1`, `G2-2`, `G2-3`) | Composer Markdown list Tab/Shift+Tab indent, empty Routines starter gallery, active-thread menu shortcuts & sidebar open-PR count badge | **PR #5954 Ready, Fast CI GREEN** (`cc4489ade5`, 2026-12-13) |
| `feat/slice4-orca-parity` | Slice 4 (`G3-1`, `G3-2`, `G3-3`) | Inline monochrome context %, browser load-failure bounded backoff auto-retry across remounts, bilingual settings search synonyms & IPC error prefix strip | **PR #5955 Ready, Fast CI GREEN** (`1e240d8387`, 2026-12-13) |
| `feat/slice3a-phone-mirror-cursor-producer` | Slice 3A (`G1-1` phone producer + device live overlay) | Live phone mirroring cursor/action/bounds/swipe-trail producer (`goat2-phone`, `phone_cursor.rs`, `phone_call.rs`, `phone_engine_batch.rs`) + `<PhoneLiveMirrorCursor>` inside `<PreviewSessionPicture>` (`FittedScreen`) | Built, locally verified + Light/Dark visual proof; entering Dual C-Gate (2026-12-14) |

## Slice 3A Decisions (Dual A-Gate R2 Approved)
- **Honest viewport geometry:** Added optional `viewport_width`/`viewport_height` to `goat2_phone::Observation` and `observe_receipt`, populated by `MockPhoneDriver::observe` (`390×844` / `844×390`), plus PNG IHDR fallback requiring iOS `scale_factor > 1.0 && !scaleFactorEstimated` (or Android pixel-space) and `!imageReencoded`, falling back honestly to positionless action badges rather than hardcoded screen sizes.
- **Fail-closed privacy & same-turn taint recovery:** Pinned phone `ScreenTargetRef.generation = 1`, excluded `PhoneFillSecret` / `PhoneFillLogin` / `PhoneWaitAuth` / `PhoneReleaseControl` / `PhoneReleaseHid` / `PhoneEmergencyStop` (including targetless/`all: true`) from `track_with_action` with pre-dispatch cache purge + `paused`, enforced strict `== Some(false)` checks on `locked`, `secureScreenDetected`, `privacyCurtainActive`, `isSecure` and `elementsMalformed != Some(true)`, and used non-terminal `paused(..., Takeover)` on `Effect::Unknown` / `tainted_session` so a clean `PhoneObserve` later in the same turn resumes cursors at a strictly higher wire generation.
- **Per-step `phone_batch` telemetry after preflight:** Added `PhoneBatchCursorObserver` / `PhoneCursorBatchHook` on `PhoneCallCtx` invoked strictly after `preflight_batch_step` succeeds and after in-batch `Observe` replies, plus halted-batch refusal code hiding.
- **Live Web device overlay & isolation:** Enabled `agentCursor` for `card.kind === "device"` in `PreviewSessionStack.tsx`, mounted `<PhoneLiveMirrorCursor>` inside `<FittedScreen>` in `PreviewSessionPicture.tsx`, added case-insensitive UDID matching in `selectDeviceAgentCursor` strictly isolated from desktop/browser cursors via `isPhoneCursorTargetId`, and added `0` lines in `crates/goat2-host/src` and `crates/goat2-host-core/src`.

## Verification Proofs (Slice 3A — Fresh Runs on Working Tree)
- `cargo fmt --all -- --check`: **PASS**
- `cargo clippy --all-targets -p goat2-phone -p goat2-host-screen -p goat2-host-device -- -D warnings`: **0 warnings, 0 errors**
- `cargo test -p goat2-phone --lib`: **133 passed, 0 failed**
- `cargo test -p goat2-host-screen --lib phone_`: **93 passed, 0 failed** (including 6 new `phone_cursor::tests` covering real `MockPhoneDriver` observe -> tap bounds + swipe trail, fail-closed secure/locked/curtain/null stripping, PNG IHDR iOS scale/reencode guards, error code mapping + same-turn taint recovery, `phone_batch` per-step telemetry, and targetless `PhoneEmergencyStop` + cache clear)
- `cargo test -p goat2-host --test remote_phone --no-run`: **compiled cleanly (0 warnings)**
- `git diff --stat crates/goat2-host/src crates/goat2-host-core/src`: **0 lines**
- `pnpm --filter @goat2/web exec vitest run src/preview-sessions/PreviewSessionDevicePicture.test.tsx src/preview-sessions/BrowserLiveMirrorCursor.test.tsx`: **9 passed, 0 failed**
- `pnpm --filter @goat2/client test`: **260 files / 2,431 passed, 0 failed**
- Visual verification: Light & Dark Playwright captures of `<PhoneLiveMirrorCursor>` (Tap target-bounds highlight + click ripple + Clicking badge; Swipe dashed trail + destination ripple + Swiping badge) inspected directly.
- `NOT RUN:` Physical iPhone/Android hardware live E2E, full workspace `cargo test --workspace`, and `lane=full` CI (PR opens with `0 ci:*` labels and fast PR checks only).

## Verification Proofs (Slice 1 — Fresh Runs on Working Tree)
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`: **6 passed, 0 failed**
- `cargo test -p goat2-contracts -- cursor preview_frames_contract roundtrip`: **0 failed** (all cursor, preview frames, and roundtrip tests green)
- `cargo test -p goat2-host-screen --lib cursor` & `--lib tabs`: **44/44 cursor tests passed, 0 failed** (including `track_with_action_and_pointed_with_meta_preserve_and_clear_on_settle`, `exact_frame_bounds_match_and_cross_frame_omits_bounds`, `drag_emits_swiping_trail_and_secret_fill_emits_no_coordinates`)
- `cargo test -p goat2-host-cua --lib overlay` & `--lib live_frames`: **0 failed**
- `pnpm -r typecheck`: **0 errors** across all 18 workspace packages
- `pnpm --filter @goat2/agent-cursor test`: **35 passed, 0 failed** (5 files, including DOM bounds/trail/badge/status-pill/edge-flip + golden Rust trajectory parity)
- `pnpm --filter @goat2/client exec vitest run src/agentCursor.test.ts`: **8 passed, 0 failed**
- `pnpm --filter @goat2/web exec vitest run src/preview-sessions/BrowserLiveMirrorCursor.test.tsx src/browser/BrowserAgentCursorOverlay.test.tsx src/preview-sessions/PreviewSessionLiveView.test.tsx src/browser/RemoteBrowserInteractive.test.tsx src/preview-sessions/useComputerUseSessions.test.tsx src/host/agentCursor.test.ts src/cua/ThreadComputerUseStrip.flicker.test.tsx`: **51 passed, 0 failed**
- `pnpm check:i18n`: **9 languages, 10,759 keys, 0 missing keys, 0 problems, 0 hardcoded**
- `pnpm check:ratchets`: **PASS** (`rust-production-unwrap-expect: 1943/1943`, `react-effect-hooks: 139/139`, `manual-memo-hooks: 25/25`, `file-lines-over-1000: 0/0`, `goat2-host-src-lines: 14339/14339`, `macos-private-spi-symbols: 0/0`)
- `pnpm lint:oxlint`: **0 warnings, 0 errors** (12,253 files)
- `python3 scripts/check-layers.py --manifests`: **ok, 65 crates, 0 without a layer, 0 layer violations**
- `node scripts/check-surface-parity.ts`: **0 finding(s)**
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: **passed** (entry JS `1,421,207 B` gzip, `0` lazy English keys in entry)
- Visual verification: Light & Dark Playwright captures inspected directly; caught and fixed right-edge action-badge clipping on compact 400px preview cards via viewport-edge flip, then re-captured and verified unclipped.
- `NOT RUN:` Full workspace `cargo test --workspace` and `lane=full` CI (per repo landing rules, PR opens with `0 ci:*` labels and fast PR checks only).

## Open Gaps
1. **Slice 1** (`G1-1` browser overlays + phone target-ID isolation): Entering Dual C-Gate and Ready PR #1.
2. **Slice 2** (`G1-3`): Real Chrome extension profile discovery + 1-click install/repair UI in `BrowserSettingsPage` (Dual A-Gate R1 complete; ready to build after Slice 1 PR opens).
3. **Slice 3A** (`G1-1` phone producer): Live phone mirroring cursor/action/swipe-trail producer (`phone_call.rs` + `phone_engine_batch.rs`) + device frame overlay (now unblocked after `#5935` merged).
4. **Slice 3B** (`G2-1`, `G2-2`, `G2-3`): T3 Code daily-driver parity (composer list indent/outdent, empty Routines starter templates, thread menu shortcuts & PR group count).
5. **Slice 4** (`G3-1`, `G3-2`, `G3-3`): Orca parity (inline context %, browser load-failure auto-retry, settings search synonyms & IPC error normalization).
6. **Upstream `goat-cu-src` follow-up (`G1-2`)**: Add `display_label` to `StartSessionInput` / `SetAgentCursorBadgeInput` in `goat-cu-src` and bump the attested driver release pin in `crates/goat2-host-cua/src/cua/pin.rs`.
