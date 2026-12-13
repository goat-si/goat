# Live Voice Orb, Composer Morphing & Coordinator Context Redesign

## Goal

Redesign GOAT 2's Live Voice and Composer interaction across Threads, GOAT Bots, and Agent Detail so that:
1. **Strict Live Voice / Composer isolation**: Spoken user and assistant transcripts in Live Voice (`Thread Live` and `Bot Live`) never enter any text composer draft. The text composer remains dedicated to typed input and works concurrently during an active Live Voice session.
2. **Unified 2-control morphing composer action bar** (Threads, Bots, and Agent Detail): Eliminate the awkward 3-button right cluster (`[Live] [Dictate] [Send]`). Keep subtle `[Dictate]` beside ONE persistent `28x28` circular primary action button (`0.0px` horizontal shift) that morphs cleanly across `Live` (empty idle composer), `Live Active` (empty composer while Live is running — focuses/expands the Orb), `Send` (any typed text/attachments, including while Live is active), and `Stop` / `Stopping` (active run with empty draft or stopping).
3. **Persistent, draggable Live Voice Orb**: Lift the Live Voice Orb host to the workspace root (`apps/web/src/app/Workspace.tsx` -> `LiveVoiceWorkspaceHost.tsx` -> lazy `LiveVoiceOrbHost.tsx`, 26 KB JS + 11 KB CSS lazy chunks) so active calls survive thread/bot/tab navigation. Render an atmospheric, audio-reactive 2D Canvas luminous sphere (`connecting`, `listening`, `user_speaking`, `thinking`, `assistant_speaking`, `muted`, `error`) with zero idle `requestAnimationFrame` burn, `prefers-reduced-motion` static fallback, Light/Dark palettes, `@goat2/bot-face` identity badge for `Bot Live`, and seamless **Expanded Orb Stage <-> Docked Draggable Floating Orb Pill** modes (viewport-clamped with WCO topbar inset safety, pointer drag + keyboard nudge, persisted position).
4. **Coordinator-grade workspace & thread visibility + safe tools**: Feed bounded, secret-redacted, `<UNTRUSTED_WORKSPACE_CONTEXT>`-framed active-thread/bot metadata, recent turns, and sibling active threads digest into `initialItems` at session start; push debounced mid-session `append_context` updates over `/ws/speech/live/{session_id}` -> non-blocking Codex bridge actor (`ConversationTextRole::User`, never `Developer`); wire BYOK `oai-events` DataChannel `session.update` + read tools (`list_active_threads`, `peek_current_thread`, `read_thread_status`, `end_call`) + explicit in-Orb confirmation-gated write tools (`steer_current_thread`, `delegate_to_thread`); gate async sibling-thread completion announcements via `LiveVoiceHeldWorkQueue` (`>= 400ms` local mic quiet + speaker idle, head re-queue if barged in at `playedMs === 0`).
5. **Paired-phone Composable Live route parity & Mobile contract**: Expose authenticated paired-phone Live Voice routes (`crates/goat2-host-ws/src/ws/phone_live_voice.rs`, forcing `remote_audio = Some(true)` and attaching `spawn_phone_cancel_watcher`) and pin the canonical Orb state machine and HTTP/WS contract below for `apps/mobile` parity.

## Baseline & Audit Evidence

- **Initial baseline commit**: `3d207004354c` (`origin/goat2`, 2026-12-14); fast-forwarded onto `9c0b9e1923a` (`#5978` + `#5979`, which also resolved the pre-existing `BotChat.test.tsx:450` lazy slash menu timing flake).
- **Root causes resolved**:
  - **Composer pollution**: Removed `activeOnTranscript` injection into composer `insertTextAtCursor` from `apps/web/src/voice/liveVoiceSession.ts`; all spoken user and assistant turns stream exclusively into `liveSnapshot.captions` rendered inside `LiveVoiceOrbHost.tsx`.
  - **Awkward 3-button cluster**: Replaced `<ComposerLiveVoiceControl />` (retired) with `useComposerLiveAction.ts` + `ComposerPrimaryActionButton.tsx` across `ThreadColumn.tsx`, `BotChat.tsx`, and `AgentDetail.tsx`.
  - **Navigation teardown**: Lifted Live Voice workspace coordination into `LiveVoiceWorkspaceHost.tsx` mounted once in `Workspace.tsx`; calls survive thread/bot/tab switches and auto-stop on `workspaceBlocked`, host endpoint change, or `pagehide`.
  - **Live Voice workspace blindness**: Populated bounded `initialItems` in `liveVoiceContext.ts`, added non-blocking `append_context` WS forwarding in `crates/goat2-host-speech/src/speech/realtime/{mod,ws}.rs`, shrank `StreamingPcmEncoder` default frame duration from `1000ms` to `100ms`, and wired BYOK `oai-events` DataChannel before `setRemoteDescription`.

## Cycle 1 Dual A-Gate Resolutions

All P0, P1, and P2 findings from Cycle 1 Dual A-Gate (Architecture/Security + Design/Perf/Parity) were resolved before Cycle 2 verification:
- **P0 (Write-tool prompt injection)**: `steer_current_thread` and `delegate_to_thread` never auto-dispatch; they open an explicit in-Orb confirmation card showing target thread title, machine name (if remote), and exact message text before calling `HostClient.command({ type: "send_input", ... })`.
- **P0 (Untrusted context privilege escalation & frame flooding)**:
  - Host injects fixed `COORDINATOR_CONTEXT_PROMPT` establishing `<UNTRUSTED_WORKSPACE_CONTEXT>...</UNTRUSTED_WORKSPACE_CONTEXT>` as read-only reference data; client `initial_items` never receive `ConversationTextRole::Developer` (downgraded to `User`/`Assistant`) and embedded closing markers are neutralized.
  - Hard server caps enforced in `crates/goat2-host-speech/src/speech/realtime/mod.rs`: `MAX_INITIAL_ITEMS_COUNT = 32`, `MAX_INITIAL_ITEMS_TOTAL_BYTES = 24 KiB`, `MAX_APPEND_CONTEXT_BYTES = 4 KiB`, `MAX_APPEND_CONTEXT_UPDATES_PER_SESSION = 64`.
- **P1 (Dictation / Live Voice mic collision & Escape collision)**:
  - `ComposerVoiceControl.tsx` subscribes to `useLiveVoiceSnapshot`, disables Dictate button and `Alt+Space` while Live Voice is active, registers a canceller for mutual exclusion, and checks `escapeOwnedAbove` + `isImeComposingEvent`.
  - Bare `Escape` never terminates a `docked` call; while `expanded`, bare `Escape` (when not IME-composing and not owned by a higher overlay) collapses `expanded -> docked` (or dismisses `error`).
- **P1 (Non-blocking bridge actor & non-fatal `append_context`)**:
  - Replaced `std::sync::Mutex<Option<CodexRealtimeBridge>>` with a bounded `mpsc` bridge actor (`BRIDGE_COMMAND_QUEUE_CAPACITY = 8`, `APPEND_CONTEXT_TIMEOUT = 3s`, `BRIDGE_STOP_TIMEOUT = 5s`). Soft drops (empty/non-BYOS/cap exceeded) return `false` without emitting fatal `LiveVoiceServerEvent::Error`.
- **P2 (Perf, ratchets, lazy bundle & zero effects)**:
  - Zero `useEffect` hooks in `apps/web/src/voice/` (React 19 cleanup ref callbacks + `useSyncExternalStore` 1 Hz clock).
  - High-frequency audio RMS (`liveVoiceAudioMeter.ts`) and pointer drag (`LiveVoiceOrbHost.tsx`) stay strictly imperative outside React renders; `LiveVoiceOrbHost` splits into a 26 KB lazy JS chunk + 11 KB lazy CSS chunk.
  - All modified/new files in scope stay `<= 1,000` lines (`Workspace.tsx`: 991, `BotChat.tsx`: 992, `liveVoiceSession.ts`: 973, `tests.rs`: 980); `crates/goat2-host-core/src/` net production lines = `0`.

## Shared State Machine & Paired-Phone Contract (Mobile Parity)

### Canonical Orb Visual State Precedence (`apps/web/src/voice/liveVoiceStateMachine.ts`)
- Non-rendered session states: `idle`, `closed` -> `null` (Orb hidden, 0 animation loops).
- Active visual precedence (highest first):
  1. `sessionState === "error"` -> `error`
  2. `sessionState === "connecting"` -> `connecting`
  3. `muted === true` -> `muted`
  4. `vadActive || inputLevel >= 0.08` -> `user_speaking`
  5. `sessionState === "speaking" || outputLevel >= 0.08` -> `assistant_speaking`
  6. `sessionState === "thinking"` -> `thinking`
  7. Otherwise (including post-barge-in `interrupted` or `listening`) -> `listening`
- Signal sources:
  - WebRTC (`codex_webrtc_v3_byos`, `byok_realtime`): WebAudio `AnalyserNode` RMS (`0..1`) on local/remote tracks + server VAD / DataChannel speech events.
  - Composable (`composable_pipeline`, incl. paired phones): worklet PCM RMS (`pushPcmSamplesLevel`) + host `vad` / `state_changed` events (`updateLiveVoiceAudioLevels`).
- Held work announcements (`LiveVoiceHeldWorkQueue`):
  - Enqueues sibling-thread completion summaries (`maxItems = 16`, deduplicated by `id`).
  - `takeWhenLineIdle(localMicQuietMs, speakerIdle)` pops only when `speakerIdle && localMicQuietMs >= 400`.
  - `settleInFlight(playedMs)` re-queues at queue head if barged in before audio playback (`playedMs <= 0`).

### Paired-Phone Live Voice Route Contract (`crates/goat2-host-ws/src/ws/phone_live_voice.rs`)
Mounted on the paired-phone `speech_routes` router behind `require_paired_phone` (Pen 2 Noise proof + admitted phone list) and `require_phone_speech_scope` (`orchestration:operate`):
- `GET /api/speech/live/capabilities` -> `200 OK` JSON `LiveVoiceCapabilitiesSnapshot`.
- `POST /api/speech/live/sessions` -> `201 Created` JSON `LiveVoiceSessionStartResponse`.
  - Body: `LiveVoiceSessionStartRequest` (`<= 256 KiB`). For paired phones without WebRTC, pass `transport: "composable_pipeline"`, `mode: "thread_live" | "bot_live"`, and `threadId` or `botId`.
  - Host unconditionally forces `req.remote_audio = Some(true)` so paired-phone calls never contend with the host's local `AudioCaptureLock`.
- `POST /api/speech/live/sessions/{session_id}/barge-in` -> `200 OK` JSON `LiveVoiceBargeInResponse` (body `<= 16 KiB`).
- `POST /api/speech/live/sessions/{session_id}/stop` -> `200 OK` `{ "ok": true }`.
- `GET /ws/speech/live/{session_id}?sampleRateHz=<8000..48000>` -> WebSocket (`101 Switching Protocols`, max frame `256 KiB`):
  - Attaches `spawn_phone_cancel_watcher(phones, gate, client)` so phone revocation or `PhoneGate` closure stops the session immediately.
  - Client -> Host: binary PCM16 mono frames (100ms chunks at `sampleRateHz`, default `16000`) and JSON control frames `{ "type": "barge_in" | "commit" | "append_context" | "stop", ... }`.
  - Host -> Client: JSON `LiveVoiceServerEvent` frames (`ready`, `vad`, `transcript_delta`, `transcript_done`, `state_changed`, `barge_in_ack`, `turn_started`, `error`, `closed`).

## Cycle 2 Visual Craft Audit & Polish

Captured and inspected 8 Light & Dark Chromium screenshots across all 4 mandatory states (`apps/web/src/voice/LiveVoice.browser.test.tsx`):
1. **Empty composer** (`01-empty-composer-{light,dark}.png`): Clean 2-control right cluster (`[Dictate]` + `[Live]` circle); zero 3-button clutter.
2. **Typed composer** (`02-typed-composer-{light,dark}.png`): `0.0px` horizontal shift morph from `[Live]` to `[↑ Send]`.
3. **Expanded Live Voice Orb Stage** (`03-orb-expanded-{light,dark}.png`): Fixed Cycle 1 transparent scrim and mid-transition opacity by adding `--goat2-backdrop-scrim` + click-outside-to-dock, upgrading `LiveVoiceOrbCanvas.tsx` to an atmospheric horizon-gradient fluid sphere with Fresnel depth and specular catchlight, fixing Dark-mode End Call `×` contrast (`#FFFFFF` on `--goat2-danger`), and settling animations before capture. Verified spoken transcripts never touch the composer textarea (`input.value === ""`).
4. **Docked Draggable Orb + Concurrent Chat** (`04-orb-docked-concurrent-chat-{light,dark}.png`): Refined docked pill to `9999px` floating capsule (`20px` radius when showing confirmation card), verified pointer drag updates `translate3d(...)`, verified Dictate is disabled while Live is active, and verified typing in the composer morphs the primary button to `[↑ Send]` while the Orb remains active.

## Cycle 3 Dual C-Gate Resolutions

Both independent C-Gate reviewers audited `a01a7595460` (`0 P0`, `9 P1` combined across security/lifecycle and UX/design/parity). All P1 findings and key P2 findings were resolved and re-verified:
- **Async teardown race (`liveVoiceSession.ts`)**: Re-checked `gen !== activeGeneration` immediately after `await activePeer.setRemoteDescription(...)` and `await fetchWsAuthQuery(...)` with `abandonStarted()` cleanup; verified by a new deterministic stop-during-SDP regression test.
- **Strict untrusted framing (`liveVoiceContext.ts`, `liveVoiceByokChannel.ts`, `liveVoiceSession.ts`)**: Removed `activeBotName` from privileged BYOK instructions; sanitized `branch`, `machine`, `id`, and `needsYou`; introduced `wrapUntrustedWorkspaceContext` (redact + neutralize closing tags + truncate *before* wrapping) across `initialItems`, BYOK `append_context`, and all tool outputs.
- **Stable React 19 ref callbacks (`LiveVoiceOrbCanvas.tsx`, `LiveVoiceOrbHost.tsx`, `LiveVoiceWorkspaceHost.tsx`)**: Created mount-once ref callbacks via `useState(() => ...)` paired with no-cleanup post-commit prop sync callbacks so `thread_switched` 450ms debounce timers are never cancelled on re-renders, `prefers-reduced-motion: reduce` / Retry redraws/resumes cleanly without resetting `startMs` or `smoothedEnergy`, and live captions auto-scroll whenever tail text grows.
- **WCAG 2.2 AA End Call contrast & zero raw hex (`liveVoiceOrb.css`)**: Paired `var(--goat2-danger)` with `var(--fg-on-primary)` (`4.82:1` Light, `6.90:1` Dark, `10.0:1` Dark High Contrast).
- **Mobile state machine alignment (`liveVoiceStateMachine.ts`, `liveVoiceStateMachine.test.ts`)**: Aligned `deriveLiveVoiceOrbState` and `ASSISTANT_SPEAKING_RMS_THRESHOLD = 0.08` 1:1 with the canonical precedence documented above (`error > connecting > muted > user_speaking > assistant_speaking > thinking > listening`).
- **Host robustness (`realtime/mod.rs`, `realtime/ws.rs`)**: Charged `context_updates` quota only after `try_send` succeeds, aborted timed-out `bridge_task` via `abort_handle.abort()`, and raced `wait_for_cancel` around STT awaits.
- **UX & keyboard polish (`LiveVoiceOrbHost.tsx`, `liveVoiceByokChannel.ts`, `ComposerVoiceControl.tsx`)**: Docked Expanded stage when opening Voice settings, enabled IME-guarded `Enter`/`Space`/click-to-expand on the Docked drag handle, re-clamped dock height when confirmation card opens, skipped `response.create` after `stay_silent`/`end_call`, kept Escape active in `error` state (cleaning up on dismiss), and guarded Dictation with `effectiveDisabled`.

- **Round 2 compiled React Compiler verification (`LiveVoiceOrbHost-BwC6nXAZ.js`)**:
  - Reviewer A (`codex/gpt-6.1-terra`, `xhigh`) returned **PASS** (`0 P0 / 0 P1`) on `c65770a931a`.
  - Reviewer B (`antigravity/gemini-4-neon`, `high`) verified 4/6 P1s + all P2s passed and caught that React Compiler dead-code-eliminated `void` dependency statements in `syncVisualProps` and `scrollCaptionsToEnd`. Replaced both with real runtime data flow (`controllerRef.current?.sync({ visualState, muted, active, size })` with change-guard and `lastScrolledTailRef.current !== captionTailKey`) plus only advancing `lastPushedKeyRef` on successful `pushLiveVoiceContextUpdate`; verified directly in the rebuilt `LiveVoiceOrbHost-BwC6nXAZ.js` chunk that both callbacks now carry exact `[active, muted, size, visualState]` and `[captionTailKey]` memoization guards.

- **Entry-bundle diet & Fast CI fix (PR #5991)**:
  - `Fast TypeScript checks` on `900dfc64e90` failed strictly on `apps/web/scripts/check-entry-bundle.mjs` (`entry JS` was `4,901,878 B` raw / `1,443,372 B` gzip against `4,877,000 B` / `1,428,000 B`).
  - Split `apps/web/src/voice/liveVoiceStore.ts` (minimal external state store without `IDLE_SNAPSHOT`) and `apps/web/src/voice/LiveVoiceWorkspaceShell.tsx` (lazy-loading `LiveVoiceWorkspaceHost`, `liveVoiceSession`, `liveVoiceContext`, `liveVoiceByokChannel`, `liveVoiceAudioMeter`, and `LiveVoiceOrbHost` only when a Live Voice session activates).
  - Moved `settings.voice.json` into lazy catalog group `groups/settings.ts` (switching 4 forge status badges to core `providers.state.unavailable`), extracted 29 Orb-only strings into lazy `groups/liveVoiceOrb.ts`, and extracted 19 `voiceModels.*` strings into lazy `groups/voiceModels.ts` loaded by `VoiceModelDialog.tsx`.
  - Restored `StreamingPcmEncoder` default frame size to `1_000 ms` (preserving dictation's `ComposerVoiceLive.test.tsx` 32 KiB contract) while `liveVoiceSession.ts` continues passing `100 ms` explicitly for low-latency Live Voice PCM.
  - Result: `entry JS: 4,852,485 B raw` (`/ 4,877,000 B`), `1,427,689 B gzip` (`/ 1,428,000 B`), `first-frame JS (threads with terminal drawer): 2,949,876 B gzip` (`/ 2,960,000 B`), `goat.media-studio: 18,345 / 18,500 B`, `react-compiler-bailouts: 0/0`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or base SHA (date) |
|---|---|---|---|
| `goat/6bf66cb5` | LiveVoice-Orb-UX lane | Web/Desktop Live Voice Orb, morphing composer, host WS `append_context` + paired-phone Live routes, tests | Base `9c0b9e1923a` -> R1 `a01a7595460` -> R2 `c65770a931a` -> R3 `900dfc64e90` -> bundle-diet commit (PR #5991, 2026-12-14) |

## Verification Proofs

- **Rust**:
  - `cargo fmt --check` -> PASS (0 diffs).
  - `cargo test -p goat2-host-speech --lib speech::realtime` -> PASS (17/17, including `initial_items_are_capped_and_framed_as_untrusted_workspace_context` and `append_context_ws_frame_is_non_fatal_when_no_bridge_is_attached`).
  - `cargo test -p goat2-host-ws --lib phone_speech_routes_need_the_operate_scope_and_owners_keep_them` -> PASS (1/1, verifying paired-phone Live Voice scope enforcement, `remote_audio = true` concurrency, WS upgrade, and stop).
  - `cargo test -p goat2-host-ws --test route_wire_classification` -> PASS (4/4).
  - `cargo clippy -p goat2-host-speech -p goat2-host-ws --all-targets -- -D warnings` -> PASS (0 warnings, 0 errors).
- **Web / Monorepo**:
  - `pnpm -r typecheck` + `pnpm --filter @goat2/web typecheck` -> PASS (0 errors).
  - `pnpm lint:oxlint` -> PASS (0 warnings, 0 errors across 12,413 files).
  - `pnpm check:ratchets` -> PASS (0 regressions; `react-compiler-bailouts: 0/0`, `os-side-effect-apis: 0/0`, `ime-enter-guard-missing: 0/0`, `react-effect-hooks-justified: 395/395`, `ts-orphan-exports-and-stubs: 218/219`, `file-lines-over-1000: 0/0`).
  - `pnpm check:i18n` -> PASS (0 problems across 9 locales, 11,073 keys).
  - `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` -> PASS (`entry JS: 4,852,485 B raw / 1,427,689 B gzip`; `first-frame threads+terminal: 2,949,876 B gzip`; `goat.media-studio: 18,345 / 18,500 B`).
  - `pnpm --filter @goat2/web exec vitest run src/i18n/catalogGroups.test.ts src/components/chat/ComposerVoiceModels.test.tsx src/composer/ComposerVoiceControl.test.tsx src/composer/ComposerVoiceLive.test.tsx src/voice/liveVoiceStateMachine.test.ts src/voice/liveVoiceSession.test.ts src/voice/ComposerLiveVoiceControl.test.tsx src/composer/V1ThreadComposer.test.tsx src/bot-home/BotChat.test.tsx` -> PASS (11 test files, 89/89).
  - `pnpm --filter @goat2/web exec vitest run --project browser src/voice/LiveVoice.browser.test.tsx src/composer/ComposerPrimaryActionPolish.browser.test.tsx` -> PASS (7/7).
- **NOT RUN**:
  - `apps/mobile` native iOS/Android builds and simulator E2E (out of scope; owned by parallel `Mobile-LiveVoice-Orb` lane).
  - Full workspace `cargo test --workspace` and full Playwright E2E suite (targeted crate tests + Chromium browser tests run locally; Fast CI runs on PR head).

## Open Gaps

- Push bundle-diet commit to PR #5991 (`0 ci:*` labels, `authority.merge = false`), re-upload all 8 Light & Dark screenshots from the exact new `HEAD`, watch Fast CI to green, and report to origin.
