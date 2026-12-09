# 2026-12-10 — Antigravity Native Video Input

- **Branch**: `goat2_antigravity-native-video-input`
- **Base**: `3fa5fbeaa68`
- **Status**: Complete (A-Gate + C-Gate `APPROVE`, ready for PR)

## Summary

Wired end-to-end native video input for Antigravity Gemini models over the standard ACP
embedded binary resource wire format, paired with explicit capability reporting so Web,
Desktop and Mobile show honest delivery hints (`Path only` when a model, format or size
falls back to a workspace path).

## Design Decisions & Vertical Wiring

1. **Contracts (`crates/goat2-contracts/src/probe.rs`, `packages/contracts-rs`, `packages/v1/contracts/src/model.ts`)**:
   - Added optional `VideoInputCapabilities { maxBytes, maxTotalBytes, mimeTypes }` to `ModelCapabilities`.
   - Regenerated `packages/contracts-rs/` TS bindings and JSON schemas (`HostFrame`, `ProviderProbeResult`, `ServerProviderEntry`).
   - Promoted `packages/v1/contracts/src/model.ts` to `adapted:` in `scripts/v1-lift.d/contracts.txt`.
   - Kept `crates/goat2-host-core/src` untouched (net line delta 0) and left `crates/goat2-host-assets/src/assets/uploads.rs` upload MIME matching untouched to avoid breaking `resolve_unlocked` equality checks on draft and remote sends.

2. **ACP Engine (`crates/goat2-engine-acp`)**:
   - `antigravity_prompt.rs`:
     - Modern runtimes advertising `promptCapabilities.embeddedContext` inline validated videos (`video/mp4`, `video/quicktime`, `video/webm`, `video/x-msvideo`, with `.m4v` folded to `video/mp4` and generic MIME fallback inferred from extension) as ACP `ContentBlock::Resource` (`BlobResourceContents`) on all operating systems including Windows.
     - Enforces a 20 MiB per-video limit and a 30 MiB cumulative inline-media cap for videos (pre-reserving image and audio bytes in the same turn) while preserving existing 10 MiB image error and 20 MiB audio / 50 MiB total behavior.
     - Validates container headers (`ISOBMFF` with leading `wide`/`free`/`skip`/`mdat`/`pnot`/`uuid`/`meta` boxes, `EBML` + `webm` DocType, `RIFF`/`AVI `) and fails closed to path-only before charging the byte budget if a file is empty, malformed, oversized or unsupported.
     - Preserves legacy `1.4.5` `resource_link` delivery for `video/mp4` off Windows, leaves `is_qualified_release` unchanged for `antigravity.rs`, leaves PDF `resource_link` intact, and keeps `audio/webm` routed as audio.
   - `flavor.rs`, `engine/factory_handshake.rs`, `agents/antigravity.rs`, `agents/antigravity_account.rs`:
     - Threaded `InitializeInfo.prompt_embedded_context` through handshake into `AntigravityAccounts` profile state so `video_input` survives initial sign-in, catalog thinking probes and live `config_option_update` refreshes.

3. **Shared Client & UI (`packages/goat2-client`, `apps/web`, `apps/mobile`)**:
   - `providerSanitize.ts`: Preserves valid `videoInput` capabilities and drops only malformed `videoInput` without discarding the model.
   - `videoInput.ts`: Shared `resolveModelVideoInput` (matching slug, alias and `-default` fallback) and `classifyVideoDelivery`.
   - Web (`ComposerPromptEditor.tsx`, `ComposerAttachmentStrip.tsx`, `V1ThreadComposer.tsx`, all 9 locale `composer.json` files):
     - Included video files in Finder/Explorer paste `attachOnly` handling so pasting a video attaches the file without inserting its filename.
     - Added subtle monochrome `Path only` pill with tooltip when a video falls back to path-only delivery.
   - Mobile (`composerImages.ts`, `attachmentUpload.ts`, `penHttpTunnel.ts`, `ComposerAttachmentStrip.tsx`, `ThreadComposer.tsx`):
     - Normalized generic MIME types and non-MIME Apple UTIs (e.g. `public.mpeg-4`) to canonical `video/*` before upload.
     - Added optional `lane?: PenHttpLane` on `uploadPenFile` and passed `lane: "video"` for video attachments.
     - Rendered video attachment tiles even when `onPressVideo` is absent and wired the `Path only` pill from `resolveModelVideoInput`.

## Review & Verification

- **A-Gate**: Completed 2 rounds of independent review; closed P0 (`uploads.rs` MIME mismatch), P1s (`providerSanitize`, `v1-lift`, 30 MiB budget isolation, 4-format allowlist, `uploadPenFile` lane, `1.4.5` compat, catalog refresh persistence of `prompt_embedded_context`), and P2s (Apple UTI stripping, video-only 30 MiB check, legacy `total` accounting, malformed `videoInput` drop-only).
- **C-Gate**: Independent fresh pre-merge review returned `APPROVE` (0 P0, 0 P1; follow-up P2 noted for cumulative 30 MiB multi-file UI classification; added >20 MiB single-file unit assertion).
- **Automated checks (PASS)**:
  - `cargo test -p goat2-contracts --test generated` (6/6)
  - `cargo test -p goat2-engine-acp --lib -- antigravity_prompt antigravity_account` (28/28)
  - `cargo check --workspace --all-targets`
  - `cargo clippy -p goat2-contracts -p goat2-engine-acp -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-sdk --all-targets -- -D warnings`
  - `cargo fmt --check`
  - `pnpm --filter @goat2/client typecheck` + `vitest run src/videoInput.test.ts src/providerSanitize.test.ts` (8/8)
  - `pnpm --filter @goat2/web typecheck` + `vitest run --project unit src/v1/seam/goat2/composer/videoAttachment.test.tsx src/v1/seam/goat2/composer/V1ThreadComposer.test.tsx src/v1/seam/goat2/providerPort.test.ts` (24/24)
  - `pnpm --filter @goat/client-runtime typecheck` + `vp test run src/goat2/providersConfig.test.ts` (11/11)
  - `pnpm --filter @goat/mobile typecheck` + `vp test run --project unit src/lib/composerImages.test.ts src/lib/attachmentUpload.test.ts src/hermesRuntimeSafety.test.ts src/colorClassCoverage.test.ts` (62/62)
  - `pnpm check:i18n` (9 languages, 0 missing keys, 0 new hard-coded UI strings)
  - `python3 scripts/v1-lift.py --check` (0 problems)
  - `pnpm check:ratchets` (all touched ratchets PASS; `host-core-src-lines` net delta 0; 2 pre-existing `apps/desktop` `file-lines-over-1000` regressions on base `3fa5fbeaa68`)
- **Live protocol / media checks**:
  - Verified live `agy acp` `initialize` advertises `promptCapabilities: { image: true, audio: true, embeddedContext: true }`.
  - Generated real synthetic `mp4`, `mov`, `webm`, `avi` clips via `ffmpeg` and verified container headers align with the Rust validator.
- **NOT RUN**:
  - Authenticated live `session/prompt` round-trip (requires active Antigravity profile; avoided touching live `~/.goat2/userdata`).
  - Cross-platform Windows/Linux CI (runs on PR).
