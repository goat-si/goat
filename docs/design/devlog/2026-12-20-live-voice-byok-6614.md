# Live Voice BYOK Providers: ElevenLabs, OpenAI, Gemini & Grok (xAI) (#6614)

- **Date:** 2026-12-20
- **Issue:** #6614 (expanded per owner directive to all 4 BYOK API-key providers)
- **Branch:** `feat/live-voice-byok-elevenlabs-openai-gemini-grok-6614`
- **Base SHA (`origin/goat2`):** `829cc85f6f3b391fb3d05bb7e280c85ac1f9bc6d`

## Summary

Adds Bring Your Own Key (BYOK) Live Voice support for **ElevenLabs**, **OpenAI API Key**, **Gemini API Key**, and **Grok (xAI) API Key** across Hearing (STT), Speaking (TTS), and direct Realtime voice transports, wired end-to-end across Host (`goat2-contracts`, `goat2-host-speech`, `goat2-host-ws`), Web/Desktop Settings & Runtime (`apps/web`), and Mobile Settings & Runtime (`apps/mobile`). Users without a ChatGPT OAuth sign-in or a local speech model can now store an explicit API key in GOAT's encrypted host vault and use Live Voice immediately from desktop, web, iOS, or Android.

## 4-Layer Vertical Wiring

| Layer | Files | Responsibility |
|---|---|---|
| **1. Core Secrets & Adapters** | `crates/goat2-host-speech/src/speech/realtime/{auth_guard,byok_vault,modular_stt,modular_tts,grok_realtime,byok,gemini,byok_http,mod,ws,http}.rs`, `v2/{media,startup}.rs`, `v2.rs`, `settings.rs` | `ManagedSecretsVault`-backed storage (`0600` `.bin`, env fallback) for `ELEVENLABS_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `XAI_API_KEY`; positive format validation + OAuth/JWT/injection deny-list; sensitive headers (`xi-api-key`, `Authorization: Bearer`, `x-goog-api-key`); ElevenLabs Scribe STT + streaming TTS + live `/v1/voices`; OpenAI/Gemini/Grok Modular STT & TTS; OpenAI/Gemini vault-first Realtime; Grok Realtime WSS (`wss://api.x.ai/v1/realtime`, manual reqwest HTTPS upgrade, fail-closed `tools: bool`, `SelectScope` rebind guard). |
| **2. Contracts & Settings Access** | `crates/goat2-contracts/src/{realtime_voice,live_voice_v2,codegen}.rs`, `packages/contracts-rs/src/generated/**`, `packages/contracts-rs/schema/**` | `LiveVoiceByokProvider` (`openai \| elevenlabs \| gemini \| xai`), `LiveVoiceHearingProvider`, `LiveVoiceSpeakingProvider`, `LiveVoiceKeySource`, `LiveVoiceVoiceOption`, `LiveVoiceProviderStatus`, `LiveVoiceSettings`, `LiveVoiceByokConfigSnapshot`, `LiveVoiceKeySetRequest` (redacted `Debug`), `LiveVoiceTtsRequest`, `LiveV2Transport::XaiPcm`, `LiveV2Provider::{Xai,Elevenlabs}`. Blessed via `GOAT2_CONTRACTS_BLESS=1`. Non-secret settings stored in `speech/settings.json` (`0600`, covered by person-only `speech` in `SETTINGS_ACCESS`); zero lines added to `crates/goat2-host-core/src`. |
| **3. Host HTTP & Paired-Phone Routes** | `crates/goat2-host-speech/src/speech/relay/mod.rs`, `crates/goat2-host-ws/src/ws/{phone,phone_live_voice}.rs` | Authenticated `/api/speech/live/providers`, `/api/speech/live/settings`, `/api/speech/live/providers/{provider}/key` (`PUT`/`DELETE`), `/api/speech/live/providers/{provider}/voices`, `/api/speech/live/tts` on loopback (bearer + CORS) and paired-phone Pen router (`orchestration:operate` for reads/TTS; `settings:write` + non-`TemporaryWeb` for key/settings mutations). |
| **4. Web/Desktop & Mobile UI + Runtime** | `apps/web/src/settings/{VoiceSettingsPage,LiveVoiceByokCard}.tsx`, `apps/web/src/voice/{liveVoiceByokApi,liveVoiceTts,liveVoicePreferences,liveVoiceCapabilities,liveVoiceV2,liveVoiceSession,LiveHeader}.ts*`, `apps/web/src/i18n/translations/*/{settings.voice,liveVoiceOrb}.json`, `apps/mobile/src/connection/liveVoiceByokApi.ts`, `apps/mobile/src/features/settings/{LiveVoiceSettingsSection,SettingsMicrophoneRouteScreen,settings-search}.*`, `apps/mobile/src/features/voice-input/{liveRtc,liveConversation,liveV2,LiveCallSheet}.*`, `apps/mobile/src/state/liveCall.ts` | Web Recessed Precision BYOK card (`INV-01..10`, `PHIL-01..07`, stable uncontrolled password ref, IME-safe form, masked vault/env status, voice picker + ElevenLabs voice refresh + voice preview, Hearing/Speaking selectors, Grok Live transport option, Modular TTS playback with barge-in/mute stop). Mobile Android & iOS Settings -> Microphone BYOK section (multi-host selector, encrypted Pen writes, zero local secret storage), OpenAI BYOK WebRTC (`byok_realtime`), Modular BYOK TTS playback with per-reply `AbortController` + timeout + device fallback, and actionable `setup_needed` error copy instead of opaque `"Couldn't start the call."`. |

## Independent C-Gate Review (Neon x Neon)

- **Round 1:** Found 1 P0 (Grok/Gemini Live ignoring saved per-provider voice and rejecting Web's default `"marin"`) and 5 P1s (`XaiPcm` missing from `SelectScope` rebind guard + `GrokRealtime` missing `tools: bool` fail-closed check; v2 `local_stt` hijacking BYOK hearing + Web Modular TTS not wired into live replies; Mobile BYOK TTS using call-lifetime signal instead of per-reply `AbortController` + missing playback error/timeout guard; Mobile settings hardcoding `environments[0]`; Web inline callback ref clearing password input on re-render).
- **Round 2:** All 1 P0 and 5 P1 findings plus P2/P3 follow-ups fixed and re-verified -> **`VERDICT: PASS (0 P0, 0 P1)`**.

## Verification Evidence

- `cargo fmt --check`: PASS (0 diffs).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=1 cargo clippy --locked -p goat2-contracts -p goat2-host-speech -p goat2-host-ws --all-targets -- -D warnings`: PASS (0 warnings).
- `GOAT2_CONTRACTS_BLESS=1 cargo test --locked -p goat2-contracts --test generated`: PASS (7/7).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked -p goat2-contracts --lib --test generated --test live_voice_v2`: PASS (202 lib + 7 generated + 6 live_voice_v2 = 215/215).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=1 cargo test --locked -p goat2-host-speech --lib -- realtime::`: PASS (85/85 fresh after Round 2 fixes; full `goat2-host-speech --lib` previously 188/188).
- `pnpm --filter @goat2/web exec vitest run src/settings/VoiceSettingsPage.test.tsx src/voice/liveVoiceByokApi.test.ts src/voice/liveVoiceSession.test.ts`: PASS (36/36).
- `pnpm --filter @goat/mobile typecheck`: PASS.
- `pnpm --filter @goat2/web typecheck`: PASS.
- `pnpm --filter @goat2/contracts-rs typecheck`: PASS.
- `pnpm check:i18n`: PASS (9 languages, 12,220 keys, 0 missing, 0 problems, 0 hard-coded UI strings).
- `pnpm check:ratchets`: PASS (`rust-file-lines-over-1000: 134/134`, `host-core-src-lines` 0 lines added, `file-lines-over-1000: 0/0`, `frontend-layer-violations: 0/0`, `react-compiler-bailouts: 0/0`, `os-side-effect-apis: 0/0`, `recessed-precision-web-invariants: 0/0`, unwired seams improved 216/219).
- `node scripts/check-discipline.ts origin/goat2`: PASS (`0 finding(s)`).

## NOT RUN

- `NOT RUN: apps/mobile vp test run` — host runs Node 22.24.0 while `apps/mobile` test runner requires pinned Node 26.12.1 (`scripts/lib/node-runtime.ts`); `apps/mobile` typecheck (`tsc --noEmit`) passed and `apps/mobile/src/features/voice-input/liveVoiceByok.test.ts` is queued for GitHub PR Mobile CI (`ci:mobile`).
- `NOT RUN: Release Hermes iOS Simulator / Android emulator live E2E screenshots` — Linux headless runner has no Xcode/iOS Simulator or Android emulator; PR requires macOS/Android UI screenshot upload from final head (`Settings -> Voice -> Live Voice` in Light/Dark and Mobile `Settings -> Microphone -> Live Voice (BYOK)`).
- `NOT RUN: Live network E2E against ElevenLabs/OpenAI/Gemini/xAI production endpoints` — no live provider API keys provisioned in this sandbox; all 4 adapters verified via deterministic unit/contract/HTTP tests covering auth header construction, voice selection, OAuth rejection, vault persistence, and redacted error handling.
- `NOT RUN: Full workspace cargo test / goat2-host-ws phone_live test execution` — `goat2-host-ws` passed `cargo clippy --locked --all-targets -- -D warnings`; focused `phone_live` runtime execution deferred to GitHub PR Rust CI (`ci:rust-test`) per focused-local-tests directive.

## R2 PR #6862 CI Fixes
- **Wire classification (`route_wire_classification`)**: Classified `/api/speech/live/providers` and `/api/speech/live/providers/{provider}/voices` as `Wire::NoStore` and attached `Cache-Control: no-store` middleware in both `crates/goat2-host-speech/src/speech/relay/mod.rs` and `crates/goat2-host-ws/src/ws/phone.rs` (`4/4` passed).
- **Mobile React Compiler (`LiveVoiceSettingsSection.tsx`)**: Replaced all 5 `try/finally` blocks inside `LiveVoiceSettingsForEnvironment` with explicit `try/catch` state cleanup (`0 bailout(s)`).
- **Web entry bundle (`live-voice-session`)**: Moved modular TTS stop/speak hooks into `liveVoiceAudioMeter.ts` and v2 PCM route/switch-watch helpers into `liveVoiceV2.ts`, dropping `live-voice-session` from `21,076 B` to `20,974 / 21,000 B` gzip while keeping `liveVoiceSession.ts` (990 lines) and `liveVoiceV2.ts` (991 lines) under the 1,000-line ratchet.
- **Test fixture & Mobile i18n**: Replaced synthetic test key fixture in `apps/web/src/voice/liveVoiceByokApi.test.ts` with `el-fixture-key-not-real-12345678`, and added all 17 new mobile `gt(...)` catalog entries across all 9 locales in `apps/mobile/src/i18n/translations/*.json` (0 missing, 0 key/ICU mismatches, Korean `프로바이더` terminology verified).
- **Fresh R2 verification**: `cargo fmt --check`, `cargo test --locked -p goat2-host-ws --test route_wire_classification` (4/4), `cargo clippy --locked -p goat2-host-speech -p goat2-host-ws --all-targets -- -D warnings`, `node scripts/react-compiler-bailouts.ts apps/mobile/src/features/settings/LiveVoiceSettingsSection.tsx` (0 bailouts), `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` (`20,974 / 21,000 B`), `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat/mobile typecheck`, focused web vitest (5 files, 82/82), `node scripts/audit-unwired-seams.ts`, `pnpm check:ratchets` (13,591 files).

## R3 Mobile React Compiler Coverage Fix
- **Root cause (`src/reactCompilerCoverage.test.ts`)**: `LiveVoiceSettingsSection.tsx` line 289 had optional chaining (`signal?.aborted`) inside a `try/catch` block (`Todo: Support value blocks within a try/catch statement`), which Metro's `babel-preset-expo` React Compiler preset rejected with 1 bailout.
- **Fix**: Extracted module-level `runRequest<T>(promise)` wrapper so all async handlers in `MobileProviderRow` and `LiveVoiceSettingsForEnvironment` use linear control flow with zero `try/catch` inside components.
- **Verification**: Exact Metro `babel-preset-expo` compiler harness (`compileLikeMetro` from `reactCompilerCoverage.test.ts`): `4 compiled, 0 bailouts`; `node scripts/react-compiler-bailouts.ts`: `0 bailouts`; `pnpm --filter @goat/mobile typecheck`: PASS; squashed single commit on `origin/goat2` with zero synthetic secret-pattern fixtures anywhere in commit history.
