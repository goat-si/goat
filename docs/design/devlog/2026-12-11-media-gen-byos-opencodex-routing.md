# Media Gen BYOS CLI (`codex_cli`, `antigravity_cli`, `grok_cli`) & Studio Providers

- **Date**: 2026-12-11
- **Branch**: `goat2_feat-media-gen-byos-opencodex-routing`
- **Base SHA**: `c445fc82c85` (merged `origin/goat2` at `4501a5b370c`)
- **Work Class**: C4 (contracts, subprocess/sandbox security, keyed MCP visibility gating, Web & Mobile UI)
- **Phase**: C (Owner Revision Round — OpenCodex removal, `grok_cli` BYOS, Gemini 4-point star logo, Mobile Account Menu entry)

## Goal

Add 100% ToS-safe official subscription CLI (BYOS) media generation routes alongside existing BYOK Vault APIs, with inline Media Studio provider/key management and strict logged-in/configured visibility across MCP (`media.*`), Web, and Mobile:

1. **Official subscription CLI subprocesses ONLY (`codex_cli`, `antigravity_cli`, `grok_cli`)** — zero OAuth/keychain/token file extraction, and no separate `opencodex` HTTP media route:
   - `codex_cli`: `codex login status` probe (exit 0 + `"Logged in"`); `codex exec --skip-git-repo-check --ephemeral --json -s read-only -C <isolated_temp_dir> -- <prompt>` execution. **OpenCodex coexistence**: even when OpenCodex routing is configured on the machine, if `codex` reports ChatGPT logged in, `codex_cli` stays enabled and invokes the official `codex` CLI along its normal configured route untouched. Parses `thread.started` JSONL event, validates `thread_id` as a safe single segment, and reads the generated image through anchored component-walk `openat` + `O_DIRECTORY | O_NOFOLLOW` + `fstat` (and Windows canonical containment + reparse-point refusal) strictly under `<CODEX_HOME>/generated_images/<thread_id>/` or tempdir; supports generate, edit, and verified RGBA transparent PNG; rejects mask/GIF/SVG upfront.
   - `antigravity_cli`: ACP-env-stripped (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_STORAGE`, `GEMINI_HOME`, `ANTIGRAVITY_APP_DATA_DIR`, `ANTIGRAVITY_*`, `GOAT2_*`) `agy login --status` probe (`Signed in as ...`, exit 0) and least-privilege execution **`agy --sandbox --mode plan --output-format json --print-timeout 150s -p <framed_prompt>`** — NEVER passes `--dangerously-skip-permissions` and NEVER passes `--disable-slash-commands`. Fixed non-slash prompt framing prevents slash-command expansion at position 0. Validates `conversation_id` as a safe single segment and reads generated images via the anchored component-walk + `fstat` reader strictly under `<tempdir>` or `~/.gemini/antigravity-cli/brain/<conversation_id>/`. Supports generate and edit (<=3 refs, 7 aspect ratios); rejects `transparentBackground`, `mask`, `svg`, and video upfront; maps `AGY_ERROR` cleanly without silent paid BYOK failover.
   - `grok_cli`: `grok whoami` auth probe (exit 0 + `"Logged in"`, bounded 2s timeout, never logs account email/PII, never reads `~/.grok/auth.json`, `~/.progrok/auth.json`, or Keychain tokens). Scrubs `OCX_*`, `OPENCODEX_*`, and proxy base-URL override env vars before spawning, passes `-m auto` so native Grok Build `GenerateImage` stays reachable even when `~/.grok/config.toml` has custom models, and enforces OS-backed `--sandbox enabled --permission-mode acceptEdits --disable-web-search --no-subagents --no-memory --no-plan --max-turns 4 --deny "Shell(*)" --disallowed-tools "Shell,Execute,Delete,Task" --output-format stream-json -p <prompt>` inside an isolated `tempfile::TempDir`. Empirically verified against local `grok 2.0.15`: `--disallowed-tools "Shell,Execute,Delete,Task"` removes all four tools with zero warnings and denies shell commands (`SHELL_DENIED`), and `-m auto` discovers and calls `GenerateImage` (`image_gen`). Reads generated images strictly under `<workdir>` via anchored `read_confined_file_under_root` / `find_and_read_generated_image`; supports image generate and edit (<=8 refs, 5 aspect ratios); rejects `transparentBackground`, `mask`, `svg`, `gif`, and video upfront with zero silent paid `xai` BYOK failover. (Live `GenerateImage` backend RPC on the test account returned upstream `"Failed to generate image, error: Error"` on both `grok -p` and `grok agent -m auto stdio`; video generation via `GenerateVideo` is not wired.)
2. **Composite `(provider, model)` identity & implicit-default pinning**:
   - `MediaStudioDraft` stores both `provider: string | null` and `modelId: string | null`.
   - `resolveMediaStudioModel` matches `(provider, modelId)` strictly; reusing a library item copies both `provider` and `model`; picker keys and active checks use `${provider}:${modelId}`.
   - Web and Mobile `capabilitiesStore.ts` pin any active implicit default BEFORE every capabilities update (including key saves and refresh errors) so adding a BYOK key or recovering from a transient refresh error never silently jumps from a CLI model to a higher-precedence paid BYOK model.
   - Host `validate.rs` resolves `(provider, model)` against live route readiness with zero cross-route failover.
3. **Pre-spawn security invariants & single-store vault CRUD**:
   - Enforced in `service.rs` BEFORE any probe, CLI spawn, or HTTP call: `validate_thread_id`, studio `output_path` denial, Plan-mode refusal, paired-phone `output_path` denial, and offline parameter/path validation.
   - `provider_prefs.rs` serializes read-modify-write toggles per canonical `data_dir` and fails closed on corrupt/unreadable existing files.
   - `service.rs::set_provider_api_key` mutates ONLY `ManagedSecretsVault` (single atomic store, never overriding an explicitly OFF provider preference).
   - Execution-time `AuthMissing` / `Provider` failures on BYOS CLI routes immediately invalidate the shared 15s live capability cache.
4. **Shared single-flight live capabilities cache & unified async MCP/HTTP gating**:
   - `SharedMediaRuntime` (keyed by canonical `data_dir`) shares a single-flight 15s TTL `LiveProbeCache` across MCP and HTTP.
   - `Switches::resolve(host).await` computes `MediaToolGate` across all 5 async MCP entry points (`crates/goat2-host-core` +0).
   - Hidden `media.*` tools (0 configured models) are excluded from `goat_describe` and `tools/list`; visible tools narrow `provider.enum`, `model.enum`, `availableModels`, and `x-availableModels` (`prompt-budget` below ceiling).
5. **Web & Mobile Media Studio UX (`$dev-design`)**:
   - Primary pickers show ONLY `configured === true` models, grouped neutrally by `Subscription CLI` and `API key`.
   - Right-side Providers panel (Web) and Providers sheet (Mobile) toggle `Codex (ChatGPT)`, `Antigravity (Gemini)`, `Grok` CLIs and `OpenAI`, `Google Gemini`, `xAI` BYOK API keys ON/OFF, with inline Vault key save/remove (`Key saved` vs `From environment` vs `Not set`).
   - Official Google Gemini 4-point star logo (`GeminiBrandIcon`, unique `useId` gradient) for `google` in Web Media Studio; `MediaStudioTrigger.tsx` and `AntigravityIcon` untouched.
   - Mobile Media Studio entry point moved from far-right `LibraryTabScreen` header into `AccountMenuPopover` (beside `Pull requests` / `Usage`).

## 4-Layer Vertical Wiring Table

| Layer | Crates / Packages | Key Files | Contract / Behavior | Verification |
|---|---|---|---|---|
| **L1 Core** | `goat2-host-media-gen` (Layer 2; `goat2-host-core` +0) | `src/byos/{mod,probe,codex_cli,antigravity_cli,grok_cli}.rs`, `src/provider_prefs.rs`, `src/validate.rs`, `src/service.rs`, `src/inputs.rs`, `src/byos_tests.rs` | `ByosCliRunner` DI trait; `ProcessTree`/`spawn_locked`/`resolve_program`; sandboxed `codex exec -s read-only`, `agy --sandbox --mode plan`, `grok --sandbox enabled --disallowed-tools Shell,Execute,Delete,Task`; anchored component-walk + `fstat` reads; shared 15s single-flight cache; single-store Vault key CRUD; serialized fail-closed prefs | `cargo test -p goat2-host-media-gen` |
| **L2 Contracts & Host** | `goat2-contracts`, `packages/contracts-rs`, `goat2-host-mcp-catalog`, `goat2-host-mcp`, `goat2-host-ws` | `crates/goat2-contracts/src/media_gen.rs`, `crates/goat2-host-ws/src/media_gen_http.rs`, `crates/goat2-host-mcp/src/mcp/{describe.rs,describe/discovery.rs,media_gen.rs,handlers.rs,server_handler.rs,code_run.rs,remote_mcp_policy.rs}`, `crates/goat2-host-mcp-catalog/src/catalog/media.json` | `MediaRouteKind::{Byok, ByosCli}`, `MediaProviderChoice::{CodexCli, AntigravityCli, GrokCli}`, `GET /api/media-gen/capabilities` + `PATCH /providers/:provider` + `PUT/DELETE /providers/:provider/key`; async `MediaToolGate` across describe + `tools/list` (`x-availableModels`) | `cargo test -p goat2-contracts --test generated`, `cargo test -p goat2-host-mcp`, `cargo test -p goat2-host-ws media_gen_http`, `python3 scripts/check-layers.py --manifests` |
| **L3 Client & UI** | `@goat2/client`, `apps/web`, `apps/mobile` | `packages/goat2-client/src/{mediaGen,mediaStudioDraft}.ts`, `apps/web/src/media-gen/{icons,MediaStudioOptions,MediaProvidersPanel,useMediaStudioController,capabilitiesStore,studio}.ts*`, `apps/mobile/src/features/media-gen/*`, `apps/mobile/src/features/workspace/{AccountMenuPopover,LibraryTabScreen}.tsx`, 9 Web + 9 Mobile locale catalogs | Composite `(provider, modelId)` draft + implicit-default pinning across updates & refresh errors; configured-only pickers; inline Providers panel/sheet; official Gemini 4-point star logo; Mobile entry in `AccountMenuPopover` | Targeted client/web/mobile unit tests, Web browser test, `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` |
| **L4 Proof & Delivery** | Gates, Review, Evidence | `docs/design/devlog/2026-12-11-media-gen-byos-opencodex-routing.md`, PR #5279 evidence | Independent `gpt-6.1-terra` review rounds (0 P0/P1), `check-discipline.ts`, exact-head Web Light/Dark + Mobile iOS Simulator screenshots uploaded via `scripts/pr-evidence-upload.sh` | Ready PR #5279 targeting `goat2` (no merge) |

## GOAT 1 Parity Disposition

- GOAT 1's `provider-opencode` adapter tracks running background image jobs across WebSocket reconnects. That reconnect-resumption protocol is explicitly **out of scope** for this slice (tracked as a follow-up); GOAT 2 already persists completed library outputs and preserves `clientRequestId` idempotency with in-flight deduplication and output stash recovery in `crates/goat2-host-media-gen/src/service.rs`.

## Audit Log

- **A-Gate Rounds 1-2 (`thr_37e9954fde5bc7119bfa6a02e9c39a7c`, `gpt-6.1-terra` high)**: Resolved `agy` sandbox (`--sandbox --mode plan`), composite `(provider, model)` identity, anchored symlink-safe output reads, pre-spawn Plan/phone/path guards, and single-flight cache lifecycle.
- **C-Gate Rounds 1-4 (`thr_8dbfc7996fb0025bfb431c63854442d6`, `gpt-6.1-terra` high)**: Iteratively resolved prefs RMW locking & fail-closed corruption, implicit-default pinning across key saves & refresh errors, `x-availableModels` paired `tools/list` schema, env-key vs saved-key labels, and single-store atomic `set_provider_api_key`; reached **PASS (0 P0 / 0 P1)** at `4050abf70b5`.
- **Owner Revision Round (on PR #5279)**: Removed `opencodex` media provider (`providers/opencodex.rs`, contracts, MCP, Web, Mobile, i18n), added `grok_cli` BYOS (`grok whoami` + sandboxed `grok -p -m auto --disallowed-tools Shell,Execute,Delete,Task`), added official Google Gemini 4-point star logo (`GeminiBrandIcon`), moved Mobile Media Studio entry from `LibraryTabScreen` to `AccountMenuPopover`, and scheduled Terra Round 2 re-review on `thr_8dbfc7996fb0025bfb431c63854442d6`.

## Verification Proofs (Revision Round — Local Mac)

- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 violations
- `cargo test -p goat2-contracts --test generated`: 6/6 PASS
- `cargo test -p goat2-host-media-gen`: 28/28 PASS
- `pnpm --filter @goat2/client exec vitest run src/mediaGen.test.ts src/mediaStudioDraft.test.ts`: 12/12 PASS
- `pnpm --filter @goat2/web exec vitest run src/media-gen/MediaStudio.test.tsx`: 8/8 PASS
- `pnpm --filter @goat2/web exec vitest run --project browser src/MediaStudio.browser.test.tsx`: 2/2 PASS (light + dark screenshots inspected)
- `pnpm --dir apps/mobile exec vp test run src/features/media-gen/ src/features/workspace/AccountMenuPopover.test.tsx src/features/workspace/LibraryTabScreen.test.tsx src/i18n/catalogs.test.ts`: 59/59 PASS
- `pnpm check:i18n`: PASS (9 languages, 9308 keys, 0 missing)
- `pnpm check:ratchets`: PASS (`prompt-budget 15109/15206`, `host-core-* +0`, `react-compiler-bailouts 0/0`)
- `pnpm -r typecheck`: PASS (all packages)
- `NOT RUN`: repo-wide `cargo test --workspace` (per local Mac constraint; covered by CI), Windows live reparse-point test (covered by Windows CI), real live network calls to paid BYOK APIs, `grok` `GenerateVideo` (not wired), live `grok` `GenerateImage` image file round-trip (remote backend RPC returned upstream generic `"Error"` on this test account; mock-CLI end-to-end verified in `byos_tests.rs`).
