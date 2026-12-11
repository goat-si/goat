# Media Gen BYOS CLI & OpenCodex Local Routing

- **Date**: 2026-12-11
- **Branch**: `goat2_feat-media-gen-byos-opencodex-routing`
- **Base SHA**: `c445fc82c85` (merged `origin/goat2` at `4501a5b370c`)
- **Work Class**: C4 (contracts, subprocess/sandbox security, loopback routing, keyed MCP visibility gating, Web & Mobile UI)
- **Phase**: C (Verification & C-Gate Review Round 2)

## Goal

Add 100% ToS-safe media generation routes alongside existing BYOK Vault APIs:
1. **Official subscription CLI subprocesses** (`codex_cli`, `antigravity_cli`):
   - `codex_cli`: `codex login status` probe (exit 0 + `"Logged in"`); `codex exec --skip-git-repo-check --ephemeral --json -s read-only -C <isolated_temp_dir> -- <prompt>` execution. **OpenCodex coexistence**: even when OpenCodex routing is configured on the machine, if `codex` reports ChatGPT logged in, `codex_cli` stays enabled and invokes `codex` along its normal configured route untouched. Parses `thread.started` JSONL event, validates `thread_id` as a safe single segment, and reads the generated image through anchored component-walk `openat` + `O_DIRECTORY | O_NOFOLLOW` + `fstat` (and Windows canonical containment + reparse-point refusal) strictly under `<CODEX_HOME>/generated_images/<thread_id>/` or tempdir; supports generate, edit, and verified RGBA transparent PNG; rejects mask/GIF/SVG upfront.
   - `antigravity_cli`: ACP-env-stripped (`AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_TOKEN_STORAGE`, `AGY_ACP_FORCE_FILE_STORAGE`, `GEMINI_HOME`, `ANTIGRAVITY_APP_DATA_DIR`, `ANTIGRAVITY_*`, `GOAT2_*`) `agy login --status` probe (`Signed in as ...`, exit 0) and least-privilege execution **`agy --sandbox --mode plan --output-format json --print-timeout 150s -p <framed_prompt>`** — **NEVER passes `--dangerously-skip-permissions`** and **NEVER passes `--disable-slash-commands`** (which disables `--mode plan`). Fixed non-slash prompt framing prevents slash-command expansion at position 0. Empirically verified on local `agy`: `--sandbox --mode plan` auto-denies `command` (`Bash`), `read_file`, `write_file`, and `edit_file` in headless mode (emitting `denied_actions`), while permitting the built-in `image-generator` subagent. Parser rejects runs with `denied_actions` when no image was produced. Validates `conversation_id` as a safe single segment and reads generated images via the same anchored component-walk + `fstat` reader strictly under `<tempdir>` or `~/.gemini/antigravity-cli/brain/<conversation_id>/`. Supports generate and edit (<=3 refs, 7 aspect ratios); rejects `transparentBackground`, `mask`, `svg`, and video upfront; maps `AGY_ERROR` (`429 RESOURCE_EXHAUSTED`, `503 UNAVAILABLE`, `DEADLINE_EXCEEDED`) cleanly without silent paid BYOK failover.
2. **OpenCodex local loopback route** (`opencodex`, lean/YAGNI):
   - Read-only discovery of loopback `hostname`, `port`, and `pid` from `$OPENCODEX_HOME/runtime-port.json` (default `~/.opencodex/runtime-port.json`; fallback `ocx.pid` for `pid`), never reading secrets/attestation/OAuth files.
   - **Verified loopback peer identity (fail closed, zero secret extraction)**:
     1. Anchored symlink-safe read of `runtime-port.json` verifying regular file, owned by current UID (`fstat` uid == `geteuid()` on Unix), and non-world-writable (`mode & 0o002 == 0`).
     2. Requires a live `pid` (if absent or dead, fail closed).
     3. **Connected-socket kernel peer verification** (`LoopbackPeerVerifier::verify_connected_peer`):
        - Connects a dedicated loopback `TcpStream` to the exact IPv4 (`127.0.0.1`) or IPv6 (`::1`) `SocketAddr`, then verifies BEFORE writing a single HTTP byte over that same stream that `pid` (owned by current UID) owns that exact established TCP 4-tuple `(server_peer -> client_local)`.
        - Linux: parses `/proc/net/tcp` (IPv4) or `/proc/net/tcp6` (IPv6, plus IPv4-mapped IPv6 only when connecting over IPv4) for `TCP_ESTABLISHED` (`01`), UID == `geteuid()`, exact `(local_addr == server_peer, rem_addr == client_local)`, and verifies `/proc/<pid>/fd/*` holds `socket:[<inode>]`.
        - macOS: spawns `/usr/sbin/lsof -nP -a -p <pid> -iTCP:<port> -sTCP:ESTABLISHED -F pun` via `ProcessTree` + `spawn_locked`, verifying UID match and exact `n<server_peer>-><client_local>` tuple.
        - Platforms without connected-socket peer verification fail closed (`false`).
     4. Strict loopback-only address parsing (`127.0.0.1`/`localhost` -> IPv4, `::1`/`[::1]` -> IPv6; non-zero port; no redirects, no proxy, bounded HTTP/1.1 over the verified stream).
     5. Strict JSON response fingerprinting: `/healthz` must return HTTP 200 JSON object, `/v1/models` must return HTTP 200 JSON with `object == "list"` and valid `data[]` array.
     6. Image generate (`POST /v1/images/generations`) and image edit (`POST /v1/images/edits` with JSON `images: [{ image_url: "data:..." }]`), forwarding `aspect_ratio` and mapped `size`; image only (video returns 404).
3. **Composite `(provider, model)` identity everywhere**:
   - Eliminates model ID collisions between OpenCodex, BYOS CLIs, and paid BYOK APIs.
   - `MediaStudioDraft` stores both `provider: string | null` and `modelId: string | null`.
   - `resolveMediaStudioModel` matches `(provider, modelId)` strictly; reusing a library item copies both `provider` and `model`; picker keys and active checks use `${provider}:${modelId}`.
   - Host `validate.rs` resolves `(provider, model)` against live route readiness: explicit `provider` resolves ONLY within that route; explicit `model` without `provider` refuses ambiguity (`ParamConflict`) if active on multiple routes; unconfigured/unavailable explicit selections return `AuthMissing` / `Provider` and NEVER silently bill a different provider.
4. **Pre-spawn security invariants & execution-time cache revalidation**:
   - Enforced in `service.rs` BEFORE any probe, CLI spawn, or HTTP call (verified with negative call-counter tests asserting 0 CLI spawns and 0 HTTP calls):
     1. `validate_thread_id` (when `thread_id.is_some()`).
     2. Studio `output_path` denial (`thread_id.is_none() && args.output_path.is_some()` -> `PathDenied`).
     3. Plan-mode refusal (`ctx.is_plan_mode` -> `PathDenied` before any probe/CLI/HTTP call).
     4. Paired-phone `output_path` denial (`ctx.is_phone_caller` via `SavePathPolicy`).
     5. Offline parameter validation + `validate_output_path` BEFORE any provider/CLI call.
   - On execution-time `AuthMissing` or `Provider` failure on a BYOS/OpenCodex route, `service.rs` immediately invalidates the shared 15s live capability cache so subsequent `goat_describe`, `tools/list`, and `/api/media-gen/capabilities` revalidate immediately.
5. **Shared single-flight live capabilities cache & unified async MCP/HTTP gating**:
   - `SharedMediaRuntime` (keyed by canonical `data_dir` in `SHARED_RUNTIMES`) holds a single-flight `tokio::sync::Mutex<CachedLiveProbe>` (15s TTL) shared across all `MediaGenService::new(assets, data_dir)` instances (MCP and HTTP).
   - `Switches::resolve(host).await` computes `MediaToolGate` asynchronously across all 5 async MCP entry points (`handlers.rs`, `server_handler.rs::list_tools`, `server_handler.rs::call_tool`, `code_run.rs`, `remote_mcp_policy.rs`), keeping `crates/goat2-host-core` at **+0 lines/deps/fields/locks**.
   - Hidden `media.*` tools (0 configured models for that operation) are excluded from `goat_describe` (`surface`, `resource`, `path`, `paths`, `query`, `nearest`) AND `tools/list` (`full` listing).
   - Visible `media.*` tools dynamically narrow `inputSchema.properties.provider.enum` to `["auto", ...configured_providers]` and inject `availableModels` (ONLY logged-in/configured models) across exact, `paths`, `resource`, `search`, and `full` tool listing schemas (`prompt-budget +0 B`).
6. **Logged-in/configured-only Web & Mobile UI (`$dev-design`)**:
   - Primary pickers show ONLY `configured === true` models, grouped neutrally by route kind (`Subscription CLI` / `OpenCodex` / `API key`) with subtle right-aligned route meta text — no colorful pills, no gradients, no side accent bars, semantic tokens only, light & dark AA contrast.
   - Generation/editing unlocks whenever ANY route is configured (`needsKey = false` if BYOS CLI or OpenCodex is active).
   - `MediaStudioTrigger.tsx` and `AntigravityIcon` untouched. All 9 Web + 9 Mobile locale catalogs updated (`pnpm check:i18n` green).

## 4-Layer Vertical Wiring Table

| Layer | Crates / Packages | Key Files | Contract / Behavior | Verification |
|---|---|---|---|---|
| **L1 Core** | `goat2-host-media-gen` (Layer 2; `goat2-host-core` +0; `tempfile` in `[dependencies]`) | `src/byos/{mod,probe,codex_cli,antigravity_cli}.rs`, `src/providers/opencodex.rs`, `src/capabilities.rs`, `src/validate.rs`, `src/service.rs`, `src/inputs.rs` | `ByosCliRunner` + `LoopbackPeerVerifier` DI traits; `ProcessTree`/`spawn_locked`/`resolve_program`; sandboxed `codex exec -s read-only` & `agy --sandbox --mode plan`; anchored component-walk + `fstat` output reads; kernel socket-to-PID OpenCodex peer verification; shared single-flight 15s cache with failure invalidation; pre-spawn Plan/phone/path guards; composite `(provider, model)` resolution with zero silent paid BYOK failover | `cargo test -p goat2-host-media-gen` |
| **L2 Contracts & Host** | `goat2-contracts`, `packages/contracts-rs`, `goat2-host-mcp-catalog`, `goat2-host-mcp`, `goat2-host-ws` | `crates/goat2-contracts/src/media_gen.rs`, `crates/goat2-host-ws/src/media_gen_http.rs`, `crates/goat2-host-mcp/src/mcp/{describe.rs,describe/discovery.rs,media_gen.rs,handlers.rs,server_handler.rs,code_run.rs,remote_mcp_policy.rs}`, `crates/goat2-host-mcp-catalog/src/catalog/media.json` | Additive `MediaRouteKind`, optional `routeKind`/`routeDetail`, `CodexCli`/`AntigravityCli`/`OpenCodex` on `MediaProviderChoice`; `GET /api/media-gen/capabilities` -> `capabilities_live().await`; async `MediaToolGate` across describe + full `tools/list` (`prompt-budget +0 B`) | `cargo test -p goat2-contracts --test generated`, `cargo test -p goat2-host-mcp`, `cargo test -p goat2-host-ws`, `python3 scripts/check-layers.py --manifests` |
| **L3 Client & UI** | `@goat2/client`, `apps/web`, `apps/mobile` | `packages/goat2-client/src/{mediaGen,mediaStudioDraft}.ts`, `apps/web/src/media-gen/{useMediaStudioController,MediaStudioOptions,MediaStudioMode,MediaPromptBar,media-studio.css}`, `apps/mobile/src/features/media-gen/{MobileMediaOptionsSheet,MobileMediaPromptCapsule}.tsx`, 9 Web + 9 Mobile locale catalogs | Composite `(provider, modelId)` draft & picker; primary pickers render ONLY `configured === true` models grouped neutrally by route kind; 0 BYOK keys unlock generation when BYOS/OpenCodex is ready; `MediaStudioTrigger.tsx` and `AntigravityIcon` untouched | Targeted Web + Mobile + client unit tests, `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` |
| **L4 Proof & Delivery** | Gates, Review, Evidence | `docs/design/devlog/2026-12-11-media-gen-byos-opencodex-routing.md`, PR evidence | Independent `gpt-6.1-terra` C-Gate review (0 P0/P1), `check-discipline.ts`, Web Light/Dark screenshots + Mobile `GOAT Dev iPhone` paired E2E screenshot uploaded via `pr-evidence-upload.sh` | Ready PR targeting `goat2` (no merge) |

## GOAT 1 Parity Disposition

- GOAT 1's `provider-opencode` adapter tracks running background image jobs across WebSocket reconnects. That reconnect-resumption protocol is explicitly **out of scope** for this slice (tracked as a follow-up); GOAT 2 already persists completed library outputs and preserves `clientRequestId` idempotency with in-flight deduplication and output stash recovery in `crates/goat2-host-media-gen/src/service.rs`.

## Audit Log

- **A-Gate Round 1 (`thr_37e9954fde5bc7119bfa6a02e9c39a7c`, `gpt-6.1-terra` high)**: `CHANGES_REQUESTED` — 5 P1s + 1 P2 + GOAT 1 parity disposition.
- **A-Gate Round 2 (`thr_37e9954fde5bc7119bfa6a02e9c39a7c`, `gpt-6.1-terra` high)**: `CHANGES_REQUESTED` — narrowed to 3 concrete gaps: (1) empirical proof of `agy` least-privilege sandbox (`--sandbox` alone allowed `write_file`, whereas `--sandbox --mode plan` empirically auto-denied `command`/`read_file`/`write_file` while permitting `image-generator`!); (2) OpenCodex kernel socket-to-PID peer binding (`LoopbackPeerVerifier`) instead of PID-liveness alone; (3) explicit pre-spawn Plan/phone/`output_path` guards + execution-time cache invalidation. All 3 resolved and moved into Phase B implementation (verified in C-Gate).
- **C-Gate Round 1 (`thr_8dbfc7996fb0025bfb431c63854442d6`, `gpt-6.1-terra` high, head `be0996cf8cc`)**: `CHANGES_REQUESTED` — 3 P1s + 3 P2s:
  - P1 #1 (OpenCodex connected peer & address-family binding): Replaced disconnected port-listen check + `reqwest` pool with dedicated `TcpStream` HTTP/1.1 verifying the exact established TCP 4-tuple `(server_peer -> client_local)` against `pid` + UID before sending any byte; added listener-swap, address-family mismatch, and live `SystemLoopbackPeerVerifier` kernel tests.
  - P1 #2 (Serialized prefs RMW + fail closed on corrupt/unreadable file): Added per-`data_dir` mutex serialization (`update_prefs`) in `provider_prefs.rs` and fail-closed `MediaProviderPrefs::all_disabled()` when an existing prefs file is corrupt or unreadable; added corrupt-file + concurrent `tokio::join!` toggle tests.
  - P1 #3 (No silent switch to another paid provider on disable/key removal): Removed draft reset on `toggleProvider(_, false)` / `deleteProviderKey` in Web & Mobile controllers (and pinned active implicit defaults) so `resolveMediaStudioModel` returns `null`, prompting explicit `Choose model` with `Generate` disabled until chosen; added Web & Mobile regression tests.
  - P2 #1 (`aspect_ratio` forwarding on OpenCodex): Added `apply_dimensions` forwarding `aspect_ratio` and mapped `size` on both generate and edit, with test assertions.
  - P2 #2 (`tools/list` schema model narrowing): `filter_listed_schema` now narrows both `properties.provider.enum` and `properties.model.enum` to configured routes/models; added test assertions.
  - P2 #3 (Env-provided BYOK key label): Distinguished `"From environment"` (`detected && !hasStoredKey`) from `"Key saved"` (`hasStoredKey`) across Web, Mobile, and all 9+9 locale catalogs; added Web test assertion.
- **C-Gate Round 2 (`thr_8dbfc7996fb0025bfb431c63854442d6`, `gpt-6.1-terra` high, head `683a4d497f3`)**: `CHANGES_REQUESTED` — 2 P1s + 1 P2 (connected-socket peer binding, prefs RMW, env-key labels, and aspect_ratio all verified fixed):
  - P1 #1 (Pin implicit default across ALL capabilities updates including key save & remote refresh): Added `onBeforeMediaCapabilitiesUpdate` hook in Web `capabilitiesStore.ts` + `studio.ts` and pre-swap pinning in Mobile `capabilitiesStore.ts` so saving a BYOK key or refreshing capabilities while implicitly on `codex_cli` pins `codex_cli` instead of jumping to higher-precedence paid BYOK; covered in Web `MediaStudio.test.tsx` and Mobile `capabilitiesStore.test.ts`.
  - P1 #2 (Transactional vault key save with preflight & rollback): Added `update_prefs_transactional` in `provider_prefs.rs` and wired `service.rs::set_provider_api_key` to acquire the per-dir lock and validate `provider-prefs.json` strictly BEFORE touching `ManagedSecretsVault`, rolling back on save failure; asserted prior secret unchanged on failure in `byos_tests.rs`.
  - P2 (Structured provider-to-model pairing in `tools/list`): Added `x-availableModels` and active `provider:model` route listing to `filter_listed_schema` in `mcp/media_gen.rs`; covered colliding model IDs in `describe/tests.rs`.
- **C-Gate Final Check (`thr_8dbfc7996fb0025bfb431c63854442d6`, `gpt-6.1-terra` high, head `caa8e92b299`)**: `CHANGES_REQUESTED` — 2 P1s (`x-availableModels` verified fixed):
  - P1 #1 (Zero partial vault mutation on prefs failure): Switched `provider_prefs.rs` + `service.rs::set_provider_api_key` to `update_prefs_before_vault` — validates & writes `provider-prefs.json` BEFORE mutating `ManagedSecretsVault` (and skips prefs write when already enabled), rolling back prefs with distinct error reporting if vault mutation fails; tested corrupt prefs, vault failure rollback to OFF, and read-only `media-gen/` dir aborting before vault write in `byos_tests.rs`.
  - P1 #2 (Pin implicit default across refresh error): Invoked pre-snapshot pinning hook before clearing `data: null` on error in both Web and Mobile `capabilitiesStore.ts`; tested `ready CLI -> refresh error -> ready BYOK+CLI` in Web `MediaStudio.test.tsx` and Mobile `capabilitiesStore.test.ts`.
- **C-Gate Sign-off Fix (`thr_8dbfc7996fb0025bfb431c63854442d6`, `gpt-6.1-terra` high, head `2a88e600349`)**: Eliminated dual-store crash window by design — `service.rs::set_provider_api_key` now mutates ONLY `ManagedSecretsVault` (single atomic store, never flipping an explicitly OFF provider back ON; default-ON providers become `ready = true` immediately on key save while OFF providers stay OFF until toggled ON explicitly). Removed root-dependent conditional `chmod` check in `byos_tests.rs` in favor of deterministic assertions.

## Verification Proofs (Targeted — Local Mac)

- `python3 scripts/check-layers.py --manifests`: 54 crates, 0 violations
- `cargo fmt --all --check`: PASS
- `cargo clippy --all-targets -p goat2-contracts -p goat2-host-media-gen -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-ws -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-contracts --test generated`: 6/6 PASS
- `cargo test -p goat2-host-media-gen`: 30/30 PASS
- `cargo test -p goat2-host-ws media_gen_http`: 9/9 PASS
- `cargo test -p goat2-host-mcp`: 247/247 PASS
- `pnpm --filter @goat2/client exec vitest run src/mediaGen.test.ts src/mediaStudioDraft.test.ts`: 12/12 PASS
- `pnpm --filter @goat2/web exec vitest run src/media-gen/MediaStudio.test.tsx`: 7/7 PASS
- `pnpm --filter @goat2/web exec vitest run --project browser src/MediaStudio.browser.test.tsx`: 2/2 PASS (light + dark screenshots inspected)
- `pnpm --dir apps/mobile exec vp test run src/features/media-gen/MobileMediaPromptCapsule.test.tsx src/features/media-gen/MobileMediaStudioScreen.test.tsx src/i18n/catalogs.test.ts`: 16/16 PASS
- `pnpm check:i18n`: PASS (9 languages, 9312 keys, 0 missing)
- `pnpm check:ratchets`: PASS (`prompt-budget +0 B`, `host-core-* +0`, `react-compiler-bailouts 0/0`)
- `pnpm -r typecheck`: PASS (all 16 packages)
- `NOT RUN`: repo-wide `cargo test --workspace` (per local Mac constraint; covered by CI), Windows live reparse-point test (unit logic compiled/checked, OS execution covered by Windows CI), real live network calls to paid BYOK APIs.
