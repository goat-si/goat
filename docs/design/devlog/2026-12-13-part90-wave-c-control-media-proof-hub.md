# 2026-12-13 — PRD Part 90 Wave 90-C: Zero-`/ws` Binary Media Streaming, Chaptered Proof Playback, and Unified Control 3-Tab Hub

- **Branch**: `goat/607e107d` (base `6deac2c68d` on `goat2`)
- **Scope**: PRD Part 90 Wave 90-C (non-overlapping with Wave 90-A PR #5907 and Wave 90-B G-06/H-08/G-11)
- **Strict boundaries verified**:
  - `crates/goat2-host-core/src/`: 0 lines touched
  - `crates/goat2-host/src/`: 0 lines touched
  - `apps/mobile/`: 0 lines touched
  - PR #5907 files (`ComputerUseSettingsPage.tsx`, `ComputerUseInputGuardsCard.tsx`, `settings.computerUse.json`, `crates/goat2-contracts/src/settings.rs`): 0 lines touched

## Architecture & Key Decisions

### 1. Zero-`/ws` Dedicated Binary Media Streaming (`ControlMediaStreamHub`)
- **17-byte big-endian binary envelope** (`crates/goat2-host-screen/src/screen/control_media/envelope.rs` & `packages/goat2-client/src/controlMediaEnvelope.ts` exported as `@goat2/client/control-media-envelope` in Zone A): fixed 17-byte header (`version`, `surface`, `codec`, `flags`, `seq`, `width`, `height`, `timestamp_delta_ms`, `cadence_stage`) + raw payload capped at 512 KiB.
- **Dual-queue backpressure & atomic wipe/revocation** (`crates/goat2-host-screen/src/screen/control_media/backpressure.rs`): lossless priority control signal queue + 1-slot latest-only media buffer (`clear_slot_atomic`, lock-free `trigger_revoke_lockfree`, sticky `undelivered_private`).
- **Adaptive cadence & deduplication** (`crates/goat2-host-screen/src/screen/control_media/cadence.rs`): 4-stage cadence (`100ms / 250ms / 1000ms / 2500ms`) with SHA-256 frame deduplication and instant wake/reset.
- **Dedicated HTTP/WS routes mounted in `goat2_host_ws::auth_routing_router`** (`crates/goat2-host-ws/src/ws/control_media.rs`, `crates/goat2-host-ws/src/lib.rs`, `crates/goat2-host-kit/src/http_guard.rs`):
  - `POST /api/control/media/ticket`, `POST /api/control/media/revoke`, `GET /ws/control/media` behind `HttpGuard` with `OPTIONS` preflight, Origin CORS, `no-store`, dedicated scoped single-use HMAC `WsTicketStore` (`scope = "control_media"`), `PreviewHostSlot` cap, and shared `next_live_view_conn_id()` allocator.
  - Subscribes directly to existing `LiveFramesHub` / `BrowserLiveFramesHub` so `DisplayMaskPolicy`, `LiveStateSignal` generation fencing, sticky `undelivered_private`, and `#5907` capture gates are inherited without a duplicate capture loop.
  - Routes takeover input strictly through `LiveViewControlQueue` (`ControlAlive`, lease cleanup on drop).
  - **Binding Condition A**: Fail-closed refusal (`403` / `not_allowed`, `phone_surface_refused`) for `surface = "phone"` and numeric `surface = 2` on ticket mint, upgrade, and inbound input frames.
  - **Remote-only `LiveAccessFence`**: Lock-free `on_lowered` listener attached only for remote sessions, re-checked immediately after listener registration (closing upgrade TOCTOU), with pinned `writer_task` teardown and zero-flush mid-send cancellation (dropping `sink` on mid-send cancel; clean `CloseFrame(4401)` on pre-send revocation).
  - **Web client wiring**: `apps/web/src/preview-sessions/controlMediaStream.ts` wired into `apps/web/src/preview-sessions/livePictureSource.ts` and `apps/web/src/browser/RemoteBrowserLiveView.tsx` for local browser live views, preserving `viewportWidth`/`viewportHeight` and exact camelCase `PreviewFrameNoPicture` `unavailable` reasons.

### 2. 3-Use Unified Chapter Proof Playback (`ChapteredProofRecorder` + `ProofTimelineCard`)
- **Recorder** (`crates/goat2-host-screen/src/screen/proof_recorder.rs`): Bounded ref-counted in-memory store (`16 MiB` global cap, LRU eviction clearing dangling refs, `purge_thread`, per-thread chapter membership check). Unconditionally drops all frames before hashing/storing whenever `secret_fill || private_surface_hit || status != Completed`.
- **Dispatch hook** (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/screen_run.rs`): Records chapters out-of-band without bloating thread `goat.jsonl` logs.
- **HTTP routes** (`crates/goat2-host-ws/src/ws/control_proofs.rs`, `crates/goat2-host-ws/tests/route_wire_classification.rs`): `GET /api/control/proofs/{thread_id}` and `GET /api/control/proofs/{thread_id}/frames/{frame_ref}` classified as `Wire::NoStore` with Bearer auth, `no-store`, CORS preflight, hex-64 validation, and per-thread membership verification.
- **Lazy UI** (`apps/web/src/timeline/proofTimelineStore.ts`, `apps/web/src/timeline/ProofTimelineCard.tsx`, `apps/web/src/components/chat/ScreenRunMetaStrip.tsx`): Placed outside `apps/web/src/components/`, zero `useEffect` (uses `useSyncExternalStore` + `lifecycleEpoch` blob URL cleanup), module-scope `React.lazy`, hidden for remote threads, and honest session-scoped empty state.

### 3. Unified `Settings -> Control` 3-Tab Hub
- `apps/web/src/settings/ControlSettingsPage.tsx`, `apps/web/src/settings/SettingsMode.tsx`, `apps/web/src/settings/SettingsRouteContent.tsx`:
  - `/settings/control` resolves via `resolveSettingsRoute` (`?tab=computer|browser|devices`, preserving `?scopeMachine=`) to the 3 canonical pages while keeping `SETTINGS_GROUPS` at 5 groups · 15 pages.
  - Wraps the 3 existing lazy pages cleanly via `controlTabForPath` using `SettingsSegmentTabs` with nav-matched labels (`settings.section.computerUse`, `settings.section.browser`, `settings.section.phoneDevices`) and monochrome status pills, leaving PR #5907 files untouched.
  - Full 9-locale i18n (`settings.control.json`, `proofTimeline.json`) excluded from eager `coreCatalog.ts`.

## Audit & Review History
- **Dual A-Gate**: `antigravity / gemini-4-neon` (PASS) + `codex / anthropic/claude-opus-5-5` (Round 2 PASS with Binding Condition A).
- **Dual C-Gate Round 1**: Caught 1 P0 (mid-send writer teardown / buffered pixel flush on cancel) + 4 P1s (`unavailable` reason delivery, remote `LiveAccessFence` upgrade TOCTOU, sticky `carry_private` wipe on decode/encode error, `viewportWidth`/`viewportHeight` forwarding) + P2 hardening (`next_live_view_conn_id`, numeric `surface: 2`, in-cell LRU ref retention, StrictMode `lifecycleEpoch` blob URL guard). All fixed and covered by new tests.
- **Dual C-Gate Round 2**: Both `antigravity / gemini-4-neon` and `codex / anthropic/claude-opus-5-5` returned **PASS** (0 P0, 0 P1).

## Verification
- `scripts/disk-preflight.sh`: PASS (`183 GB` free, kache 2.4.0 healthy, `0` `.dSYM` bundles)
- `cargo fmt --check`: PASS
- `cargo clippy --all-targets -p goat2-host-kit -p goat2-host-screen -p goat2-host-ws -p goat2-host-mcp-dispatch -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-host-screen -- control_media proof_recorder`: PASS (7/7)
- `cargo test -p goat2-host-ws -- control_media`: PASS (3/3)
- `cargo test -p goat2-host-ws --test route_wire_classification`: PASS (4/4)
- `cargo test -p goat2-host-ws --test wire_budget`: PASS (6/6)
- `cargo test -p goat2-host-kit -- http_guard`: PASS (18/18)
- `cargo check -p goat2-host-mcp-dispatch --all-targets`: PASS
- `python3 scripts/check-layers.py --manifests`: PASS (65 crates, 0 violations)
- `pnpm -r typecheck`: PASS (all workspace packages)
- `pnpm lint:oxlint`: PASS (0 warnings, 0 errors across 12,144 files)
- `pnpm check:i18n`: PASS (9 locales, 10,609 keys, 0 missing, 0 hardcoded)
- `pnpm check:ratchets`: PASS (0 unwired seams, 0 React Compiler bailouts, `goat2-host-src-lines` 14339/14339, `web-components-dir-files` 711/711, `client-runtime-nonshim-prod-files` 353/353)
- `pnpm --filter @goat2/client exec vitest run src/controlMediaEnvelope.test.ts`: PASS (3/3)
- `pnpm --filter @goat2/web exec vitest run` (Wave 90-C + Settings/i18n regression suites, including `unit-compiled`): PASS (all tests green)
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: PASS (`entry JS`: `1,417,096 B` gzip; `first-frame JS, threads`: `2,867,635 B` gzip `< 2,960,000 B`; `lazy English keys`: `0`)
- NOT RUN: full workspace `cargo test --workspace`, full Playwright E2E suite, `apps/mobile` simulator/emulator builds (0 lines touched in `apps/mobile/`), and `ci:full` (per Merge Freeze / fast-only PR policy).
