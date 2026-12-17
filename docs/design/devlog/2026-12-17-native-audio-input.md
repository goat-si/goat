# 2026-12-17 — Native Audio Input Across Codex, Antigravity/ACP & Composer Surfaces

- **Branch**: `goat/7a32e75e`
- **Base**: `ef62e52a1ff` (`origin/goat2`)
- **Work Class**: C4 (wire/contracts + Codex/ACP engine prompt serialization + Web/Mobile composer input surfaces)
- **Status**: Complete — Dual C-Gate `APPROVE` (0 P0 / 0 P1), ready for Draft PR (mobile Release Hermes simulator handoff)

## Problem & Audit Summary

GOAT 2 already parsed `inputModalities.audio` from Codex `model/list`, parsed ACP `promptCapabilities.audio`, and validated audio uploads in `goat2-host-assets`, yet native audio attachments did not flow end-to-end:

1. **Contracts & Capability Discovery**:
   - `ModelCapabilities` exposed `videoInput: Option<VideoInputCapabilities>` but lacked `audioInput: Option<AudioInputCapabilities>` describing per-file byte caps, cumulative caps, and canonical supported MIME types.
   - `goat2-host-engines` did not fold `audio_input` into `supports_audio_input` or project `audioInput` in `provider.list` MCP metadata.
   - `AntigravityAccounts` did not persist `InitializeInfo.prompt_audio` and hardcoded `input_modalities.audio = None` on all Antigravity models even when the runtime advertised `promptCapabilities.audio: true` and the model was Gemini.
   - Generic ACP discovery (`probe_models.rs` / `probe_registry.rs`) ignored `InitializeInfo.prompt_audio`, so generic ACP agents that inline audio via `shared_prompt.rs` advertised no `audioInput` metadata.
2. **Codex Engine (`crates/goat2-engine-codex`)**:
   - `protocol::client::UserInput` lacked `LocalAudio { path }` and `Audio { url }` wire variants defined in the Codex app-server v2 schema.
   - `attachments::codex_input` sent only `LocalImage` for images and never attached native audio for audio-capable models (such as `gpt-6.3-astra` and `gpt-6.2-sol`).
3. **ACP Engine (`crates/goat2-engine-acp`)**:
   - `antigravity_prompt.rs` did not gate inline audio by model capability (allowing non-Gemini or unknown `None` models to receive `ContentBlock::Audio`), did not check `size == 0` or a deterministic 30 MiB cumulative inline media budget across audio+video, did not canonicalize MIME aliases or infer generic binary MIME from extensions, and did not validate audio container headers before emitting `ContentBlock::Audio`.
   - `shared_prompt.rs` checked only `mime.starts_with("audio/")` without MIME canonicalization, generic-MIME extension fallback, strict-first budget reservation, or header validation on known formats.
4. **Shared Client, Web & Mobile (`packages/goat2-client`, `apps/web`, `apps/mobile`)**:
   - No shared `audioInput` resolver/classifier or `providerSanitize` validator for `audioInput`.
   - Web `ComposerPromptEditor` Finder/Explorer paste `attachOnly` included images and videos but not audio files.
   - Web and Mobile `ComposerAttachmentStrip` showed `Path only` delivery hints for video but none for audio attachments.
   - Mobile `resolvePickedFileMimeType` normalized video MIME/UTIs but left picked audio files with generic MIME or Apple UTIs unnormalized.

## Audio Input Provider Matrix

| Provider / Driver | Native Audio? | Audio-Capable Models | Wire Block | Supported Canonical MIMEs | Limits |
|---|---|---|---|---|---|
| **Codex** (`goat2-engine-codex`) | Yes | Dynamic via `model/list` `inputModalities` containing `"audio"` (e.g. `gpt-6.3-astra`, `gpt-6.2-sol`) | `UserInput::LocalAudio { path }` for native extensions (`.wav`, `.mp3`, `.m4a`, `.webm`, `.ogg`); `UserInput::Audio { url: "data:<mime>;base64,..." }` capped at **8 MiB** raw for alias/extensionless files (`.weba`, `.oga`, `.bin`, etc.) | `audio/wav`, `audio/mpeg`, `audio/mp4`, `audio/webm`, `audio/ogg` | 50 MiB/file & 50 MiB cumulative audio for `localAudio`; 8 MiB raw cap for inline `audio` data URL fallback (larger alias files stay path-only) |
| **Antigravity** (`goat2-engine-acp`) | Yes | Gemini models when `promptCapabilities.audio == true` (Claude & `None` fail-closed) | ACP `ContentBlock::Audio` (`type: "audio"`, base64 + canonical `mimeType`) | `audio/wav`, `audio/mpeg`, `audio/mp4`, `audio/webm`, `audio/ogg`, `audio/flac`, `audio/aac` (`.opus` / `audio/opus` canonicalized to `audio/ogg`) | 20 MiB/file, 30 MiB cumulative inline media (images + audio + video; image-only prompts preserve existing 10 MiB/img & 50 MiB total contract) |
| **Generic ACP** (`goat2-engine-acp`, `shared_prompt.rs`) | Yes | Agent-advertised (`promptCapabilities.audio == true`) | ACP `ContentBlock::Audio` (`type: "audio"`, base64 + canonical `mimeType`) | `audio/wav`, `audio/mpeg`, `audio/mp4`, `audio/webm`, `audio/ogg`, `audio/flac`, `audio/aac`, `audio/aiff` + pass-through for other declared `audio/*` subtypes | 20 MiB/file, 30 MiB cumulative inline media (strict declared attachments admitted before opportunistic extension-inferred audio) |
| **Claude / Cursor / Grok / OpenCode** | No | None | Path-only fallback | N/A | N/A |
| **Pi / OpenCodex** | External proxy gap | Separate proxy metadata patch needed to advertise `"audio"` in `modelInputModalities` for `gpt-6.3-astra` / `gpt-6.2-sol` / `gemini-4-*` | N/A in this PR | N/A | N/A |

## Implemented 4-Layer Vertical Wiring

### Layer 0 — Shared Audio Sniffer (`crates/goat2-engine-api/src/audio.rs`)
- Shared by `goat2-engine-codex` and `goat2-engine-acp`, aligned with `crates/goat2-host-assets/src/assets/mod.rs`:
  - `canonical_audio_mime(raw_mime, name, allow_generic_ext_fallback)` normalizes allowlisted explicit audio MIMEs and maps generic binary MIMEs from `.wav`, `.mp3`, `.m4a`, `.weba`, `.ogg`, `.oga`, `.opus`, `.flac`, `.aac` (keeping generic `.webm` video).
  - `is_valid_audio_header(canonical_mime, prefix)` inspects a bounded 256-byte prefix (`RIFF`+`WAVE`, `ID3`/MPEG frame sync, ISO BMFF, EBML+`webm`, `OggS`, `fLaC`/`ID3`, ADTS/`ADIF`/`ID3`/ISO BMFF).

### Layer 1 — Contracts & Host Manifest (`crates/goat2-contracts`, `packages/contracts-rs`, `packages/contracts`, `crates/goat2-host-engines`, `crates/goat2-engine-sdk`)
- `crates/goat2-contracts/src/probe.rs`: added `AudioInputCapabilities { max_bytes, max_total_bytes, mime_types }` with `safe_u64` serde bounds and optional `ModelCapabilities.audio_input`. Regenerated `packages/contracts-rs/` TS types and JSON Schemas (`HostFrame`, `ProviderProbeResult`, `ServerProviderEntry`).
- `packages/contracts/src/model.ts`: mirrored `AudioInputCapabilities` and `ModelCapabilities.audioInput`.
- `crates/goat2-host-engines/src/providers/{capability_manifest.rs, mcp_list.rs}`: folded `audio_input` into `supports_audio_input` and projected `audioInput` in `project_model_capabilities`.
- `crates/goat2-engine-sdk/src/pi/probe.rs`: updated exhaustive `ModelCapabilities` literal (`audio_input: None`).

### Layer 2 — Codex Engine (`crates/goat2-engine-codex`)
- `probe/models.rs` & `probe.rs`: populated `audio_input` when `inputModalities` contains `"audio"`; exposed shared `model_turn_capabilities` and `supports_audio_input` (unique slug match only; errors/timeouts/duplicates return `None` and are never cached).
- `protocol/client.rs`: added `UserInput::LocalAudio { path }` and `UserInput::Audio { url }`.
- `attachments_audio.rs`: bounded header/size/budget checks (50 MiB total `localAudio`, 8 MiB `audio` data-URL fallback for alias/extensionless files, unreadable file -> `Err`, empty/oversized/corrupt -> path-only without charging budget).
- `engine.rs`, `engine/actor_audio.rs`, `engine/actor_dispatch.rs`, `engine/actor_internal.rs`, `engine/actor_turns.rs`:
  - `dispatch.input` stays path-only for its entire lifetime; `send_configured_turn_start` clones `dispatch.input` and appends audio only when `audio_supported == Some(true)` (B-1).
  - Adopting foreign turns always send path-only (`Owned.model = None`); active `steer_turn` is cache-only with deduplicated background warm enqueued strictly after `turn/steer` via `tokio::join!` inside `send_steer_with_warm`.
  - Per-instance credential invalidation uses `auth::Rejections::credential_ticket(&self.instance)` (`changed_at` epoch, disabled during an active credential change).

### Layer 3 — ACP Engine (`crates/goat2-engine-acp`)
- `agents/antigravity_prompt.rs`: Gemini-only fail-closed `model_accepts_audio`, 7-MIME `audio_input_capabilities`, single deterministic 3-pass slot-preserving admission (images 10/50 MiB `Err` preserved -> audio 20/30 MiB -> video 20/30 MiB with full-buffer ISOBMFF walk), fail-closed if audio/video file size changes between stat and read (`len != size || !fits(len)`).
- `agents/antigravity_account.rs`, `agents/antigravity_account_models.rs`, `agents/antigravity_flavor.rs`: threaded `PromptMedia { embedded_context, audio }` through sign-in, catalog thinking probes, and live config refreshes.
- `probe_models.rs` & `probe_registry.rs`: threaded `LiveConfiguration.prompt_audio` and applied 8-MIME `generic_acp_audio_input_capabilities()` (including `audio/aiff`) in a final post-pass after `with_learned_model_options` and custom-model merging (B-2).
- `engine/shared_prompt.rs`: canonicalizes known `audio/*`, validates headers on declared known formats, supports opportunistic generic-MIME extension fallback, and admits strict/declared attachments before opportunistic inferred audio while emitting blocks in original attachment order.

### Layer 4 — Shared Client, Web & Mobile (`packages/goat2-client`, `packages/client-runtime`, `apps/web`, `apps/mobile`)
- `packages/goat2-client/src/shared/audio.ts` (`@goat2/client/audio-mime`): allowlist-based `audioMimeType` (rejects `go.mod` `audio/x-mod`, keeps generic `.webm` video).
- `packages/goat2-client/src/audioInput.ts`: `resolveModelAudioInput` and `classifyAudioDelivery`.
- `packages/goat2-client/src/providerSanitize.ts` & `providerManifest.ts`: `sanitizeAudioInputCapabilities` (`Number.isSafeInteger` positive check, drop-only on malformed) and `hasAudio`.
- Web (`composerEditorPerf.ts`, `ComposerPromptEditor.tsx` 997 lines, `V1ThreadComposer.tsx`, `ComposerAttachmentStrip.tsx`, 9 locale `composer.json` files): Finder audio paste + subtle monochrome `Path only` pill with localized tooltips.
- Mobile (`composerImages.ts`, `ThreadComposer.tsx`, `ComposerAttachmentStrip.tsx`): picked audio MIME/UTI normalization + matching monochrome `Path only` badge with `pb-4` spacing.

## Known Limits
- Upstream Codex audio duration limits (not enforced client-side; `maxDurationSeconds` omitted from contract).
- Generic ACP unprobed fallback (`models_from_discovery(None, ...)`) and >8 MiB alias-extension files (e.g. `.weba`) on Codex where UI shows native while runtime falls back to path-only.
- Single-attachment UI hints (`classifyAudioDelivery`) do not account for multi-attachment cumulative inline budgets (same as `classifyVideoDelivery`).

## Gate Log

- **A-Gate Round 1** (Fable 5.2): `REVISE` — 0 P0, 4 P1, 7 P2. All resolved.
- **A-Gate Round 2** (Fable 5.2): `APPROVE` with binding amendments B-1 and B-2.
- **B-Phase & C-Gate Fix Commits**:
  - `62438b82dbb`: Rust Layers 0–3 + `packages/contracts-rs` codegen (Astra 6.3 `high`/`default`).
  - `43db516e1d0`: TS/Client/Web/Mobile Layer 4 + devlog.
  - `4ae3ed6ef2e`: C-Gate Round 1 fixes (`audio/aiff` on generic ACP, strict-first budget reservation in `shared_prompt.rs`, deterministic `tokio::join!` steer-before-warm ordering in `actor_dispatch.rs`, `len != size` check in `antigravity_prompt.rs`).
  - `24720e782b3`: Updated `probe_registry_tests.rs` 8-MIME assertions, added `audio/aiff` (`FORM`/`AIFF`|`AIFC`) to `goat2-engine-api/src/audio.rs`, and scoped `antigravity_prompt.rs` explicitly to its 7-MIME allowlist.
- **C-Gate**:
  - **Fable 5.2** (fresh, `high`): `APPROVE` — 0 P0, 0 P1, 2 P2, 8 P3.
  - **Astra 6.3** (fresh, `high`/`default`): Round 1 `REQUEST_CHANGES` (1 P1 + 4 P2) → Round 2 caught `probe_registry_tests.rs` 7 vs 8 assertion → Final Confirmation `APPROVE` on `24720e782b3` (0 P0, 0 P1).

## Verification

- **PASS (fresh runs)**:
  - `cargo fmt --check`
  - `cargo test -p goat2-engine-api` (123 unit + integration tests, 0 failed)
  - `cargo test -p goat2-contracts` (902 tests incl. generated TS/JSON Schema drift check, 0 failed)
  - `RUST_TEST_THREADS=4 cargo test -p goat2-engine-acp --lib` (779/779 passed, 0 failed)
  - `cargo test -p goat2-engine-codex --lib` (149/149 passed) + `cargo test -p goat2-engine-codex --test engine -- audio` (4/4 passed)
  - `cargo test -p goat2-host-engines` (212 unit + integration tests, 0 failed)
  - `env -i PATH="$PATH" HOME="$HOME" cargo test -p goat2-engine-sdk --test muse_native_session` (13/13 passed; full crate 0 failed)
  - `cargo clippy -p goat2-engine-api -p goat2-contracts -p goat2-engine-codex -p goat2-engine-acp -p goat2-host-engines -p goat2-engine-sdk --all-targets -- -D warnings` (0 warnings)
  - `pnpm -r --workspace-concurrency 4 typecheck` (all 22 packages passed)
  - `pnpm --filter @goat2/client exec vitest run src/shared/audio.test.ts src/audioInput.test.ts src/providerSanitize.test.ts src/providerManifest.test.ts` (13/13)
  - `pnpm --filter @goat2/client-runtime exec vp test run src/goat2/providersConfig.test.ts` (14/14)
  - `pnpm --filter @goat2/web exec vitest run --project unit src/composer/V1ThreadComposer.test.tsx src/composer/ComposerPromptEditor.test.tsx src/composer/audioAttachment.test.tsx src/composer/videoAttachment.test.tsx` (34/34)
  - `pnpm --filter @goat/mobile exec vp test run --project unit src/lib/composerImages.test.ts src/hermesRuntimeSafety.test.ts src/colorClassCoverage.test.ts` (32/32)
  - `pnpm lint:oxlint` on all 12 modified TS files (0 warnings, 0 errors)
  - `pnpm check:i18n` (9 locales, 0 missing keys, 0 new hard-coded strings)
  - `pnpm check:ratchets` (0 unwired seams, all line ratchets passing; `ComposerPromptEditor.tsx` 997 lines)
  - `pnpm check:frontend` + `python3 scripts/check-frontend-layers.py` (0 violations)
  - `python3 scripts/check-layers.py --manifests` (67 crates, 0 violations)
  - `pnpm check:parity` (0 findings)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings)
  - `git diff --check` (0 findings)
- **NOT RUN**:
  - `apps/mobile` Release Hermes iOS Simulator boot & `scripts/pr-evidence-upload.sh` screenshot (`~/.cache/goat2/locks/ios-sim.lock` held by another lane; PR opened as Draft with explicit handoff).
  - Live authenticated Codex (`gpt-6.3-astra`) / Antigravity (`agy acp`) end-to-end audio turn (avoided touching live `~/.goat2` userdata).
  - Web visual before/after browser screenshot capture (verified via DOM unit tests in `audioAttachment.test.tsx` + monochrome semantic token check).
