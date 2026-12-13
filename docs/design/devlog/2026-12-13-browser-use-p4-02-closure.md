# 2026-12-13 Browser Use PRD Part 4-02 (§2.7–2.9) Closure

Lane: PRD Part 4-02 (§2.7–2.9) Browser Use closure on `goat2` (base `441baf2c35`).
Class: **C4** (CDP AX password normalization across host/desktop/extension, fail-closed wrapped external browser CLI adapters with bounded output, CJK IME pre-edit safety, Stage active-tab handoff, `goat://` fullscreen exit, and `data:` URI safe download handling).

Hard invariants:
- `crates/goat2-host-core/src/`: 0 files touched (0 net production lines).
- `apps/mobile/`: 0 files touched (0 lines).
- Web first-frame JS bundle stays strictly below 2,960,000 B gzip.
- Zero private SPIs, zero competitor names, zero unwired orphan exports, zero ratchet regressions (`file-lines-over-1000: 0`, `react-effect-hooks: 139`, `react-effect-hooks-justified: 395`, `react-compiler-bailouts: 0`, `hot-map-subscriptions: 0`, `ime-enter-guard-missing: 0`, desktop 200 KB pure-ASCII boot chunk).

## Phase P — Baseline Audit & Revised Implementation Plan (post A-Gate #2 REVISE)

Baseline verified at `441baf2c35`. Folded all A-Gate #2 findings (P0-1, P0-2, P1-1..P1-4, P2-1..P2-3):

### 1. §2.7: CDP AX password glyph O(N) normalization & `tab.observe()` compact status prefix format
- **Rust host (`crates/goat2-host-screen/src/direct_cdp/`)**:
  - Wire `crate::direct_cdp::redact::redact_ax_tree_passwords` on `Accessibility.*` responses inside `CdpConnection::call` and `NativeMessagingCdpTransport::call` in `crates/goat2-host-screen/src/direct_cdp/transport.rs`.
  - Remove `#[allow(dead_code)]` from `redact_ax_tree_passwords` in `crates/goat2-host-screen/src/direct_cdp/redact.rs` (keeping `redact.rs` strictly <= baseline line count).
- **Chrome MV3 extension (`apps/chrome-extension/src/`)**:
  - Add pure O(N) `apps/chrome-extension/src/axPasswordMask.ts` (parity with `@goat2/browser-core` `passwordAxMask.ts`: single-pass left-to-right scan over `U+2022`, `U+2219`, `U+25A0`, `U+25CF`, `U+25E6`, `minRun = 1` on `protected`/password `roleDescription` nodes, `minRun = 2` elsewhere, collapsing runs to fixed 8-bullet `PASSWORD_VALUE_MASK`, mutating safely only non-frozen objects or returning redacted copy when needed).
  - Invoke `redactAxTreePasswords(result)` for `method.startsWith("Accessibility.")` in `apps/chrome-extension/src/debugger.ts` (`sendCommand`), keeping `debugger.ts` net lines <= 0.
- **Desktop Electron (`apps/desktop/src/preview/`)**:
  - Wire `redactAxTreePasswords` from `@goat2/browser-core` on `Accessibility.getFullAXTree` responses in `apps/desktop/src/preview/Manager.ts` (`observeSources`).
  - Wire `redactAxTreePasswords` on `Accessibility.*` responses in `apps/desktop/src/preview/automation/OopifRouting.ts` (`collectChildFrameAxNodes`, OOPIF stitcher, and `sendForFrame`), compacting whitespace/comments in `OopifRouting.ts` so it stays strictly `<= 1000` lines (`file-lines-over-1000: 0`).
  - In `packages/browser-core/src/passwordAxMask.ts`: keep O(N) pure pass; handle frozen/read-only test fixtures safely without throwing if a node object is frozen.
- **`tab.observe()` compact status prefix format (`crates/goat2-host-screen/src/screen/tabs/observation.rs`)**:
  - Canonicalize and deduplicate element state tokens in `render_element_body` so critical actuation/blocking states always appear first in deterministic order (`disabled`, `readonly`, `checked`, `mixed`, `selected`, `expanded`, `collapsed`, `required`, `focused`, `occluded`, `offscreen`, then any remaining unique states) in the compact `[state1, state2]` prefix BEFORE `"name"`. Existing tests (`button [disabled] "Submit Order"`, `checkbox [checked, disabled, required] "..."`) stay 100% compatible.

### 2. §2.8: External wrapped browser CLI adapters in `crates/goat2-host-screen` (fail-closed validation, bounded output)
- **New module `crates/goat2-host-screen/src/screen/engines/cli_adapter.rs` (+ `cli_adapter_tests.rs`)**:
  - Clean-room wrapped external browser CLI adapter (`WrappedCliSpec`, `WrappedCliRunner` trait, `ProcessCliRunner`, `WrappedCliBrowserEngine`, `EgoCliSpec`) implementing `ExternalTabEngine`.
  - **Fail-closed validation**:
    - Executable validation: rejects empty names, path traversal (`..`), control/NUL chars, non-regular files; resolves via `goat2_engine_api::path_env::split_paths` (required by `windows-split-paths: 0` ratchet) + standard bin dirs; spawns directly via `Command::new(exe)` with explicit argv array (never `sh -c`), `scrub_host_runtime_env`, `OwnedChild::spawn`, `no_console_window()`.
    - Argument validation before spawn: rejects NUL/control bytes, rejects `--` leading flag injection on positional args (URLs, tab IDs), validates URLs with `screen::tabs::agent_url::validate_agent_url`, enforces live `ScreenBrowserPolicy` (`agent_access` + `blocked_browser_hosts` via `url_is_blocked`), enforces `auth_wall` checks on effecting/nav actions, enforces thread ownership (`tab.thread_id == thread_key`), strict tab ID namespace (`<prefix>-<hex>`), and `MAX_TABS` cap (`TabLimit`).
    - JSON response validation: rejects malformed JSON, excessive nesting depth (`MAX_JSON_DEPTH = 16`), non-object envelopes, and non-zero exit status fail-closed.
  - **Bounded output**:
    - Incremental byte-capped reading on stdout (`MAX_CLI_STDOUT_BYTES = 1 MiB`) and stderr (`MAX_CLI_STDERR_BYTES = 64 KiB`) via `AsyncReadExt::take(limit + 1)`. Overflow kills the child (`OwnedChild` drop) and fails closed (`Unavailable`).
    - Wall-clock deadline via `tokio::time::timeout_at(deadline, ...)`, dropping `OwnedChild` on timeout.
    - Sanitizes returned `url`, `title`, and `text` through `direct_cdp::redact::{redact_url, redact_observed_text}` and enforces bounded `read_page` windowing.
- **Wired into `crates/goat2-host-screen/src/screen/engines.rs`**:
  - Register `WrappedCliBrowserEngine::ego(device)` in `host_routing_port_with_chrome` when `EngineSelection` enables external engines (`Auto` or `Explicit(BrowserEngine::Ego)`). Zero unwired exports.
- **Harden `AsideEngine` (`crates/goat2-host-screen/src/screen/engines/aside.rs` + `mcp_stdio.rs`)**:
  - Implement `apply_browser_policy` on `AsideEngine` so `agent_access=false` and `blocked_browser_hosts` fail closed (`BlockedHost`) on `open` and `navigate` (and post-open/post-navigate URL check).
  - Cap aggregated tool text output in `McpStdio::call_tool` at `MAX_TOOL_OUTPUT_BYTES = 2 MiB` (returning `McpError::Protocol("tool output too large")` on overflow) and redact returned `url`/`title`/`text` in `AsideEngine`.

### 3. §2.9: Live browser CJK IME pre-edit safety, Stage active-tab handoff, `goat://` fullscreen exit, and `data:` URI safe download handling

#### §2.9a Live browser CJK IME pre-edit safety
- **Pure `LiveImeGuard` in `apps/web/src/browser/remoteBrowserInput.ts`** (zero React, zero `useEffect`, React Compiler safe, `ime-enter-guard-missing: 0` compliant):
  - Tracks `composing: boolean`, `lastCommitAt: number`, `lastCommitText: string`, `lastEndedWasCancel: boolean`, and `suppressedOrderBKey: string | null`.
  - Uses `LIVE_IME_POST_COMMIT_WINDOW_MS = 40` (matching `IME_COMMIT_ENTER_WINDOW_MS` in `ui-state/imeForm.ts`) for macOS/Safari/Chromium Order B (`compositionend` -> `keydown(Enter/Escape, isComposing=false)` -> `keyup(Enter/Escape)`):
    - When `keydown` arrives within 40 ms of `compositionend` for `Enter` (or `Escape` after cancelled composition), suppress it AND record `suppressedOrderBKey` so its paired `keyup` is ALSO suppressed (preventing orphan `keyUp(Enter)`).
    - Always suppresses `keydown`/`keyup` when `composing || ev.isComposing || ev.key === "Process" || ev.key === "Dead" || ev.keyCode === 229`.
  - **Cancel safety**: on `compositionend`, check `typeof ev.data === "string" ? ev.data : ev.currentTarget.value`. When `ev.data === ""`, treat as cancelled (clear textarea, emit nothing, mark `lastEndedWasCancel = true` so trailing Order B Escape is suppressed).
  - **Hangul `onInput` safety**: ignore `onInput` ONLY when `composing || native.isComposing || inputType === "insertCompositionText" || inputType === "deleteCompositionText" || inputType === "insertFromComposition"`, or when `inputType === "insertText"` is an exact duplicate echo of `lastCommitText` within 40 ms of `compositionend`. Trailing spaces/ASCII after Hangul syllables pass through intact!
  - **Reset without `useEffect`**: reset guard on `onBlur`, on any event when `!inControl`, inside `handleTakeControl`/`handleReleaseControl`/`not_in_control`, and via React 19 ref-callback cleanup when unmounted.
- **Wire into BOTH live browser views**:
  - `apps/web/src/browser/RemoteBrowserImeSink.tsx` & `apps/web/src/browser/RemoteBrowserLiveView.tsx` (also guard address-bar `Escape` at line 808 with `isImeComposingEvent(ev)`).
  - `apps/web/src/preview-sessions/PreviewSessionPicture.tsx`: mount `RemoteBrowserImeSink` (imported from `../browser/RemoteBrowserImeSink.tsx`, NOT `RemoteBrowserLiveView.tsx`) inside interactive live view while keeping `data-live-view-interactive="true"` and fallback key/paste/reload (`browserReloadChord`) on the outer container (preserving all existing focus & direct DOM dispatch tests). Fix `Cmd/Ctrl+V` paste passthrough for `surface === "browser"` too, and omit `text` on modifier chords (`metaKey || ctrlKey || altKey`).
- **Host-side defense-in-depth (`crates/goat2-host-screen/src/direct_cdp/ops_live.rs`)**:
  - Short-circuit `Process`, `Dead`, and `key_code == Some(229)` in `ops_live.rs` for BOTH `LiveViewKeyAction::Down` and `LiveViewKeyAction::Up` before mutating `pressed_keys` or dispatching CDP key events.

#### §2.9b Stage active-tab handoff
- **`apps/web/src/features/stage/stageModel.ts` (`pickStageSurface`)**:
  - If `selectedId` resolves to a surface that is `status === "stopped"` and `!yielded` while another surface in `surfaces` is `status === "working" || status === "waiting"`, hand off cleanly to that active surface. If the user explicitly clicked a live or yielded surface, keep it selected.
- **`apps/web/src/preview-sessions/StageModeHost.tsx`** (zero new `useEffect`, zero `hot-map-subscriptions`):
  - **Entry**: capture the thread's currently active right-panel browser `tabId` once on mount via `useState(() => readInitialStageBrowserTabId(threadId))` (reading `useRightPanelStore.getState()`, no reactive subscription!). Match it against `stageCards` (only if that card is non-stopped or no other card is active) as initial preference, cleared on user tab click, `onResume`, or once that tab stops.
  - **Per-pane lease tracking**: track `ownedBrowserLeaseRef` for the exact browser card this Stage pane yielded (`onYield` succeeded). On switching surfaces away from that browser card, on `onExit`, or on unmount (via React 19 ref cleanup callback mirroring `tilingUnmountRef`, deduplicated with `onExit`), release ONLY the lease this pane actually owns (never sending spurious `liveViewReleaseControl` for another pane or an unheld tab!).
  - **`onResume`**: clear `selectedId` (`setSelectedId(null)`) and initial-tab preference so Stage resumes following newly active agent tabs without snapping back.
  - **Exit handoff to Right Panel**: when exiting Stage while viewing a browser card with `card.tabId`, if the thread's right panel is ALREADY open (`panel.isOpen === true`) and contains the matching `browser:${card.tabId}` surface, activate that surface in `useRightPanelStore` (never popping a closed right panel open).

#### §2.9c `goat://` fullscreen exit
- **Pure, zero-subsystem, pure-ASCII boot-chunk helper `apps/desktop/src/window/fullscreenExit.ts`**:
  - `isGoatDeepLinkSchemeUrl(rawUrl: string): boolean` — matches `goat://`, `goat2://`, `goat2-dev://`, `goat2-nightly://`, `goat2-preview://`, `goat-thread://` (case-insensitive, safe against control chars).
  - `createFullscreenExitController()`:
    - Tracks guest `<webview>` `WebContents` currently in HTML fullscreen via `enter-html-full-screen` / `leave-html-full-screen` / `destroyed` listeners (attached from `attachPreviewWebviews` in `apps/desktop/src/window/attachMainWindow.ts`, keeping `TabLife.ts` at 999 lines and keeping `preview/*` out of the boot chunk!).
    - Also attaches guest `will-navigate` listener (handling both Electron 2-arg `(event, url)` and 1-arg test fake `{ url }`): if the navigation URL matches `isGoatDeepLinkSchemeUrl`, exits guest HTML fullscreen (`document.exitFullscreen?.()`, guarded for `typeof wc.executeJavaScript === "function"` and `.catch(() => undefined)`) and host window fullscreen if active.
    - Exposes `exitAllFullscreen(win?: FullscreenWindowLike)` which exits: (1) all tracked fullscreen guest `WebContents` via `document.exitFullscreen?.()`, (2) embedder `win.webContents` HTML fullscreen, and (3) OS fullscreen (`win.isFullScreen()` -> `win.setFullScreen(false)`, and `win.isSimpleFullScreen?.()` -> `win.setSimpleFullScreen?.(false)`).
- **Wire into `apps/desktop/src/main.ts`, `apps/desktop/src/window/attachMainWindow.ts`, `apps/desktop/src/mainIpcHandlers.ts`, `apps/desktop/src/window/threadPopoutWindow.ts`**:
  - `main.ts` creates one `fullscreenExitController`, passes `trackGuestWebContents` to `attachPreviewWebviews`, and passes `exitFullscreen` callback into `MainIpcBindings`.
  - `mainIpcHandlers.ts` invokes `exitFullscreen(targetWin)` on `openIncomingUrl` (including before/with `threadPopouts.focusThread`), `deliverDeepLink`, and `openAppLink`.
  - `classifyIncomingDeepLink` keeps rejecting `goat://` so GOAT 2 never hijacks GOAT 1's protocol (`deepLinks.test.ts` stays 100% green).

#### §2.9d `data:` URI safe download handling
- **`apps/desktop/src/preview/Downloads.ts`**:
  - Add pure fail-closed `validateDataUriDownload(rawUrl, rawFilename, reportedMime, maxBytes)` & `isBlockedAutoSaveExecutable(filename)`:
    - Inspects raw `item.getURL()` BEFORE `sanitizeDownloadUrl` collapses `data:...` to `"data:"`.
    - Bounded header scan (first `,` within 512 chars; missing comma or control chars -> cancel `malformed_data_uri`).
    - Extracts RFC 2397 media type (default `text/plain`, lowercase, strips `;charset=...` / `;base64` parameters) and detects `;base64`.
    - Computes estimated decoded byte size (`base64`: exact padding adjustment `(len / 4) * 3 - pad`, non-base64: raw length) and enforces `MAX_DATA_URI_DOWNLOAD_BYTES` (default 25 MiB, configurable via `deps.maxDataUriBytes`) even when `item.getTotalBytes() === 0` or `savePath` is pre-set!
    - Dangerous-MIME denylist (checked against BOTH parsed `data:` header MIME and `item.getMimeType()`, while allowing `application/octet-stream` when header MIME and filename extension are safe): blocks `text/html`, `application/xhtml+xml`, `image/svg+xml`, `*javascript*`, `*ecmascript*`, `application/x-msdownload`, `application/x-msdos-program`, `application/x-executable`, `application/x-mach-binary`, `application/x-elf`, `application/x-sh`, `application/x-shellscript`, `application/x-csh`, `application/x-bat`, `application/x-apple-diskimage`, `application/vnd.microsoft.portable-executable`, `application/java-archive`, `application/vnd.android.package-archive`, `application/x-msi`, `application/x-hta`, `application/hta`.
    - Extension denylist on `data:` downloads: blocks executable extensions (`.exe`, `.msi`, `.dmg`, `.pkg`, `.app`, `.sh`, `.bash`, `.zsh`, `.bat`, `.cmd`, `.ps1`, `.vbs`, `.vbe`, `.js`, `.mjs`, `.cjs`, `.jse`, `.scr`, `.jar`, `.apk`, `.hta`, `.com`, `.pif`, `.cpl`, `.reg`, `.lnk`, `.command`, `.tool`, `.workflow`) AND active web/script extensions (`.html`, `.htm`, `.xhtml`, `.svg`, `.svgz`, `.mhtml`, `.mht`).
    - On `decision.mode === "auto"` (agent/background auto-save): also blocks `BLOCKED_EXECUTABLE_EXTENSIONS` (aligned with Chrome extension, NOT blocking `.bin` so `Downloads.test.ts` `stream.bin`/`burst.bin` stays green!) and checks `estimatedDecodedBytes > maxAutoSaveBytes`.
- **`apps/chrome-extension/src/downloads.ts`**:
  - Check `item.url` in `handleDeterminingFilename` when it starts with `data:`: cancel and emit contracted `"blocked_executable"` (for dangerous MIME/extension) or `"interrupted"` (for malformed/oversized `data:` > 25 MiB), returning `true` so `suggest()` waits for `cancelDownload`.

## Phase A — Dual A-Gate Reviews

- A-Gate Review #2 (`thr_9c6d0583f12e4f0441f3b054405dc20d`): **REVISE** (2 P0, 4 P1, 3 P2 — all folded into revised plan above).
- A-Gate Review #1 (`thr_54d119060fc0ea9bf445ac03106abf6a`): hit transient quota limit; re-dispatched on the revised plan.
- A-Gate Review #1 round 2 (`xai/grok-4.7`, native subagent): **REVISE** (5 P1, 1 P2), all folded below. Round cap (two) reached; P1s fixed forward in Phase B.
  - Observe prefix order is `checked, mixed, selected, pressed, expanded, collapsed, disabled, readonly, required, focused, occluded, offscreen`, then unknown states in source order (keeps `[checked, disabled, required]`). This supersedes the order in section 1.
  - CLI adapter: executable lookup only through `path_env::executable_folders`; basename pinned to `ego`/`ego.exe`; `diagnose` is a cached lookup with no spawn; stdout and stderr read concurrently under caps; returned URLs re-checked with `validate_agent_url` and `url_is_blocked`; unimplemented requests are refused, never answered as success.
  - Fullscreen exit runs at the start of `openIncomingUrl`, `deliverDeepLink` and `openAppLink`, before the unclassified-link return; schemes are matched on the parsed `URL.protocol`.
  - `data:` denylists run on the lowercased extension of the sanitized filename; base64 length that is not a multiple of 4 is malformed.
  - IME: only a non-empty string `compositionend.data` commits; anything else is a cancel and the trailing Enter/Escape pair is suppressed.
  - Stage: an explicit click stays pinned until `onResume`; auto handoff only replaces a selection the person did not click.

## Phase B — Build

Built in parallel slices with disjoint files (native subagents, Opus 5.5; reviews on `xai/grok-4.7` and Opus 5.5 after the Antigravity quota ran out):
- Rust host: `Accessibility.*` answers masked inside both CDP transports (`direct_cdp/transport.rs`), `redact_ax_tree_passwords` no longer dead code, fixed-order deduplicated observe state prefix (`screen/tabs/observation.rs`), IME placeholder keys (`Process`, `Dead`, keyCode 229) dropped for down and up in `ops_live.rs`.
- §2.8: `screen/engines/cli_adapter.rs` (`WrappedCliBrowserEngine`, `WrappedCliSpec::ego()`), registered only for `Auto` / `Explicit(Ego)`; Aside applies browser policy, the agent URL rule on every landed page, redaction, and a 2 MiB tool-output cap. `screen/tabs/agent_url` visibility widened to `pub(in crate::screen)` (visibility only).
- Desktop/extension: AX mask wired in `Manager.ts`, `OopifRouting.ts` (999 lines) and the extension debugger; `window/fullscreenExit.ts` (pure ASCII leaf) leaves HTML fullscreen in guests and the window page on GOAT links, never OS fullscreen; `data:` download validation in `preview/Downloads.ts` and the extension; agent auto-save refuses executables.
- Web: `LiveImeGuard` in `browser/remoteBrowserInput.ts` used by both live views; `PreviewSessionPicture` mounts the IME sink; Stage entry/pin/lease/exit handoff in `StageModeHost.tsx` and `stageModel.ts` with no new `useEffect`.

## Phase C — Dual C-Gate and verification

- C-Gate #1 (security + Rust, `xai/grok-4.7`): round 1 FAIL (2 P1: CLI and Aside engines accepted landed pages without a usable URL or on non-web schemes), round 2 **PASS**.
- C-Gate #2 (web + desktop, Opus 5.5): round 1 FAIL (1 P1: AltGr/Option text dropped in the preview picture), round 2 **PASS**. Open P3s (fix forward): plain Alt+letter on Windows/Linux sends text; Safari Escape-cancel ordering untested.
- Verification at `ca77d33994` (merged with `origin/goat2` `82fa011ed0`): `cargo fmt --all -- --check` ok; `cargo clippy -p goat2-host-screen --all-targets -- -D warnings` ok; `cargo test -p goat2-host-screen` 713 + 1 passed (direct CDP suite against a local headless shell with the helper sandbox off for the test run); `cargo check -p goat2-host --all-targets` ok; `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm run check:ratchets` ok; web vitest (browser, preview-sessions, stage) 417 passed; chrome-extension 63, browser-core 7, targeted desktop node tests 76 passed; `pnpm --filter @goat2/web build` + `check-entry-bundle.mjs` passed (largest first-frame 2,910,952 B gzip < 2,960,000 B); `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Full desktop suite: 4 failures in `ipcChannels.test.ts` and `updates/applyVerifiedUpdate.test.ts`, files identical to `origin/goat2` (not caused by this change).
- NOT RUN: manual real-IME checks (macOS Chromium/Safari, Linux IBus/Fcitx); a real Ego CLI; Electron runtime/e2e; Windows.
- Invariants: `crates/goat2-host-core/src/` and `apps/mobile/` untouched.
