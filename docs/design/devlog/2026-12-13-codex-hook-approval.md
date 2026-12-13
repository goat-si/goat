# Codex Hook Approval & Trust Review (C4)

- **Date:** 2026-12-13
- **Branch:** `goat/07c3245c` (base `e49a42c11df`)
- **Work Class:** C4 (Security / Trust Boundary / Public Wire Contracts / Multi-Surface UI)
- **Merge Freeze:** Active for `20261213.4` — open Ready PR with 0 `ci:*` labels and `merge = false`.

## Reference Parity Summary

1. **codex-rs (`0.177.4`, min supported Codex CLI with `hooks/list` RPC; older versions map `-32601` to `status: "unsupported"`):**
   - `hooks/list` (`HooksListParams { cwds, thread_id }` -> `HooksListResponse { data: Vec<HooksListEntry> }`). Note: on a short-lived app-server process (which has no loaded threads), GOAT always passes `cwds` (resolved server-side for `threadId`) and never forwards a GOAT thread ID (`catalog_processor.rs:662-684`).
   - `HookMetadata`: `key` (`{source_path}:{event}:{group}:{handler}`), `eventName` (14 events), flattened `HookHandlerMetadata` (`command { command, async }`, `mcpTool { server, tool }`, `prompt`, `agent`), `matcher`, `timeoutSec`, `statusMessage`, `additionalContextLimit`, `sourcePath`, `source` (11 sources), `pluginId`, `environmentId`, `displayOrder`, `enabled`, `isManaged`, `currentHash` (may contain `/` for `declaration/content`), `trustStatus` (`managed | untrusted | trusted | modified`).
   - `config/batchWrite`: upstream TUI sends ONE atomic `ConfigEdit` with `keyPath: "hooks.state"`, `mergeStrategy: "upsert"`, `value: { "<raw_key>": { "trusted_hash"?: "...", "enabled"?: bool }, ... }`, `filePath: null`, `expectedVersion: null`, `reloadUserConfig: true` (`tui/src/hooks_rpc.rs:64-98`, `tui/src/app/background_requests.rs:1424-1450`).
   - `config_manager_service.rs:477-505`: splits `trusted_hash` on `/` into `trusted_hash` (declaration) + `trusted_content_hash` (content); returns `status: "okOverridden"` when another config layer overrides the write.
   - `bypass_hook_trust`: runtime override / `--dangerously-bypass-hook-trust` CLI flag only (NOT a `config.toml` key, so `config/read` is NOT needed). Derived from `CodexEngineOptions::extra_args` / instance launch args; GOAT never passes it in `start_params().config` in any `RuntimeMode`.
   - Strict-MCP sessions (`protocol/client.rs:555-562`) disable `features.hooks` and `features.codex_hooks`; the banner is hidden on strict-MCP threads.
2. **ChatGPT Desktop (`26.1209.41427`):**
   - Composer review trigger filters `enabled && !isManaged && (trustStatus === "untrusted" || trustStatus === "modified")` for the active workspace `cwd`.
   - `HookReviewDialog`: checkboxes for selective approval (`Allow selected`), `Allow all`, `Not now`, `New` / `Modified` badges, expandable `Details` (Source, Hook type, Command or MCP server+tool, Matcher, Timeout, Source path), `okOverridden` error copy, and `You can change this later in settings` link.
   - Settings > Hooks: warning banner (`Hooks run outside of the sandbox and may be unsafe`), `Reload hooks`, `Trust all`, grouped by source (`From Projects`, `From Config`, `From Plugins`, `Other sources`), per-hook `Trust` CTA for untrusted/modified hooks, toggle disabled until trusted or while managed, warnings/errors accordion.

## 4-Layer Vertical Wiring Table (Updated after Dual A-Gate Round 1)

| Layer | Files | Responsibility |
|---|---|---|
| **1. Core Logic** | `crates/goat2-engine-codex/src/hooks.rs`, `crates/goat2-engine-codex/src/engine/factory.rs`, `crates/goat2-engine-codex/src/engine/session.rs`, `crates/goat2-engine-api/src/lib/session.rs` | `list_hooks(options, target, cwds)` spawns bounded short-lived Codex app-server (reusing `probe_workspace` process hygiene), calls `hooks/list` (no `config/read` needed), maps JSON-RPC `-32601` to `CodexHooksStatus::Unsupported`, computes opaque `hookId = codex_hook_<sha256_hex_32(raw_key)>` so raw `key` (which embeds `source_path` / private home) NEVER leaves the host, and scrubs `sourcePath`, `command`, `statusMessage`, `warnings`, `errors` via `Redactor::for_layout` (`apply()` + `diagnostic()`). `update_hooks` validates inputs (unified cap: **<= 512 updates** and **<= 256 KiB** payload; `trustedHash` printable ASCII non-whitespace/non-control `<= 512` B allowing `/`), runs a fresh `hooks/list` on the owning instance, maps each `hookId` back to its live raw `HookMetadata`, **refuses** unknown `hookId`, **refuses** any write to `isManaged == true` hooks, **refuses** stale `trustedHash != live.current_hash` (TOCTOU conflict, returning refreshed hooks), then writes ONE atomic `config/batchWrite` edit (`keyPath: "hooks.state"`, `mergeStrategy: "upsert"`, `value: { <host_verified_raw_key>: { ... } }`, `reloadUserConfig: true`), detects `okOverridden`, and returns refreshed redacted entries. Tracks per-**resolved canonical config-home** `hooks_generation` (`Arc<AtomicU64>`), bumped on `status == "ok"`, so `EngineSession::program_status()` returns `Stale` across EVERY Codex instance sharing that symlinked `config.toml` (docs updated in `goat2-engine-api/src/lib/session.rs`). |
| **2. Contracts & Host** | `crates/goat2-contracts/src/codex_hooks.rs`, `crates/goat2-contracts/src/subscribe/*`, `packages/contracts-rs/` (regenerated), `crates/goat2-host-ports/src/api.rs`, `crates/goat2-host-engines/src/providers/codex_hooks.rs`, `crates/goat2-host-ws/src/ws/codex_hooks.rs`, `crates/goat2-host-ws/src/ws/connection.rs`, `crates/goat2-host-ws/src/ws/phone_policy.rs`, `crates/goat2-host-ws/src/ws/remote_settings.rs`, `crates/goat2-host-ws/src/ws/remote_panel/mod.rs`, `crates/goat2-host-ws/src/ws_remote/remote_settings.rs`, `crates/goat2-host-ws/src/ws_remote/remote_panel/mod.rs`, `crates/goat2-host-peer/src/peer.rs`, `crates/goat2-host-peer/src/remote_settings.rs`, `crates/goat2-host-peer/src/remote_panel.rs` | Single `ClientFrame::CodexHooks { reqId, clientRequestId, machine?, request: CodexHooksRequest }` (`list { instanceId?, cwd?, threadId?, forceRefresh? }` / `update { instanceId?, cwd?, threadId?, updates }`), `CommandValue::CodexHooks(CodexHooksResult)`, `host_status.codexHooks` capability flag. Served via `WsHost::codex_hooks()` (**0 lines touched in `crates/goat2-host/src/`**, **<= 0 net prod lines in `crates/goat2-host-core/src/`**). `CodexHooksService` in `goat2-host-engines` provides a 30s TTL cache keyed by `(resolved_config_home, canonical_cwd, generation)`, single-flight deduplication, bounded concurrency (semaphore = 2 for reads, per-config-home mutex for writes), and calls `ProvidersHost::restart_stale_sessions` for ALL Codex instances sharing that resolved config home after an `ok` write. **Remote Pen 2 boundary:** (a) provider/global (`threadId: None, cwd: None, machine: Some(m)`) travels via `PeerRpcBody::UiSettings` (`ManageSettings`, `ALLOWED_SETTINGS_TYPES`, `skills_mcp_refusal` rejects any `cwd` or `threadId`, rebuilt with `cwd: None, thread_id: None`, peer-scoped `client_request_id`, `is_mutating_settings_frame` = `true` for `Update` / `false` for `List`, `PeerSecretFilter` applied to response, gated by `MESH_CAP_UI_REMOTE_CODEX_HOOKS` with `remote_outdated_error` for older peers); (b) thread-scoped (`threadId: Some(tid), cwd: None, machine: Some(m)`) travels via `PeerRpcBody::UiThreadPanel` (`ControlThreads`, full peers only; `cwd` always stripped; target resolves card locally, verifies `card.machine.is_none()` and Codex driver, resolves `cwd` server-side, redacts via `PeerSecretFilter`, gated by `MESH_CAP_UI_REMOTE_CODEX_HOOKS`). **Phone policy (`phone_policy.rs`, exhaustive match):** `machine: Some(_)` -> `LocalUiOnly`; local `List` -> `Scope("orchestration:read")`; `Update` -> `LocalUiOnly`. |
| **3. Client / UI** | `packages/goat2-client/src/codexHooks.ts` (+ tests), `apps/web/src/codexHooks/*`, `apps/web/src/composer/ThreadComposerBannerStack.tsx`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx`, `apps/web/src/providers/ProviderDetail.tsx` (<= 994 lines), `apps/web/src/providers/CodexHooksSection.tsx`, `apps/web/src/host/fake-host/*`, `apps/web/src/i18n/translations/{en,ko,ja,zh,de,es,fr,pt-BR,ru}/*` | Pure Zone A helpers in `@goat2/client` (0 growth in `apps/web/src/host/client.ts` or `apps/web/src/host/client/` or `packages/client-runtime`). Shared external store consumed via `useSyncExternalStore` (**0 new `useEffect`**, **0 `useMemo`/`useCallback`**, **0 new files in `apps/web/src/components/`**, **0 native `title` tooltips**). **Trust All (`전체 승인`) first-class:** Composer banner (hidden on strict-MCP threads or when `bypassHookTrust` is true) shows hook count + source breakdown summary, one-click `Trust all` (commits exact `(hookId, currentHash)` pairs from displayed snapshot), `Review hooks` (opens lazy-loaded `CodexHookReviewModal`), and `Not now`. Modal shows checkboxes, `New` / `Modified` badges, expandable details, `Allow selected`, `Allow all`, `Not now`, `Settings` link, `okOverridden` error, and stale-hash refresh banner. Settings > Providers > Codex mounts `<CodexHooksSection e={e} />` (grouped by source, `Trust all`, per-hook `Trust`, enabled toggle disabled while untrusted/managed, "Applies from the next turn" hint when toggling off, `Reload hooks`, warnings/errors). Desktop inherits Web UI. Mobile: deferred fail-safe (untrusted hooks do not run). |
| **4. Verification & Dogfooding** | Rust unit + `fake_codex` + WS/peer/phone security tests, contracts codegen parity, Vitest unit + browser tests, Light & Dark UI screenshots via `scripts/pr-evidence-upload.sh` | RED -> GREEN proof for opaque `hookId` (no private-home leak), atomic `hooks.state` table upsert (up to 512 hooks), server-side `isManaged` & stale-hash TOCTOU refusal, multi-instance shared-`config.toml` session staleness, `okOverridden`, `-32601` unsupported, `start_params().config` never carrying `bypass_hook_trust`, remote `UiSettings`/`UiThreadPanel` boundary & `PeerSecretFilter`, phone policy (`machine: Some(_)` refused), and UI banner/modal/settings flows. Zero net line growth in `crates/goat2-host-core/src/` AND `crates/goat2-host/src/`. All repo gates green (`cargo fmt`, `cargo clippy -D warnings`, `pnpm -r typecheck`, `oxlint`, `check:i18n`, `check:ratchets`, `check-layers.py`, `check-discipline.ts`, `check-entry-bundle.mjs` < 2,960,000 B gzip). |

## Security Threat Model (C4, Revised after A-Gate 2)

1. **Consent & Transport Write Gate (with honest residual boundary):**
   - `CodexHooksRequest::Update` is exposed ONLY on authenticated local UI WebSocket (`WsHost::codex_hooks`) and owner-trusted full-peer Pen 2 RPCs (`ManageSettings` for `UiSettings`, `ControlThreads` for `UiThreadPanel`; never `Worker`, `Voter`, or paired phones).
   - Zero agent MCP tools expose hook trust/enable writes (`goat2-host-mcp-dispatch` untouched).
   - Paired phone policy: `machine: Some(_)` is `LocalUiOnly`, `Update` is `LocalUiOnly`, local `List` requires `orchestration:read`.
   - `RuntimeMode::FullAccess` NEVER sets `bypass_hook_trust` (verified by unit test on `start_params().config`).
   - *Residual local boundary:* a local `FullAccess` agent with unrestricted shell/filesystem permissions can still edit `~/.codex/config.toml` directly on disk; GOAT's UI write gate enforces explicit person consent over GOAT's own RPC/MCP/phone/peer surfaces and never silently auto-trusts hooks.
2. **Opaque `hookId` + Host-Verified Raw Keys + Atomic `hooks.state` Table Upsert:**
   - Clients never see raw `hook.key` (preventing private provider-home path leakage) and never supply TOML `key_path` strings.
   - Host re-lists live hooks on `Update`, maps `hookId -> live HookMetadata`, refuses unknown `hookId`, refuses `isManaged` hooks, and refuses any `trustedHash != live.current_hash` (server-side TOCTOU protection).
   - Host writes ONE atomic `config/batchWrite` edit with `keyPath: "hooks.state"`, `mergeStrategy: "upsert"`, and JSON object keyed by host-verified raw keys (`<= 512` entries, `<= 256 KiB`), eliminating custom TOML key-path escaping injection risk completely.
3. **Secret & Path Redaction:**
   - `Redactor::for_layout` (`apply()` + `diagnostic()`) scrubs private home paths and credential patterns from `sourcePath`, `command`, `statusMessage`, `warnings`, and `errors`.
   - Remote Pen 2 answers additionally pass through `ws_remote`'s `PeerSecretFilter` (`redact_str` / `redact_host_value`).
4. **Remote Machine Boundary:**
   - Remote `UiSettings` (`ManageSettings`) refuses `cwd` and `threadId` (`skills_mcp_refusal`), rebuilding with `cwd: None, thread_id: None`.
   - Remote `UiThreadPanel` (`ControlThreads`) requires `threadId: Some(_)`, unconditionally strips `cwd`, resolves the thread card locally (`card.machine.is_none()`, Codex driver), and resolves the thread's workspace `cwd` server-side.
   - Credentials and tokens never cross Pen 2.

## Phase Log

- **Phase P:** Complete (2026-12-13).
- **Phase A Round 1:** Dual A-Gate (Opus 5.5 Architecture + Security) returned `CHANGES_REQUESTED` (5 Arch P1s + 3 Sec P1s). All P1s and P2s incorporated above.
- **Phase A Round 2:** Both A-Gate reviewers (Opus 5.5 Architecture & Parity + Security C4) returned **APPROVED** (0 P0/P1).
- **Phase B:** Implemented all 4 vertical layers end-to-end:
  - Contracts (`crates/goat2-contracts/src/codex_hooks.rs`, generated schemas/TS in `packages/contracts-rs/`).
  - Engine & Host (`crates/goat2-engine-api`, `crates/goat2-engine-codex/src/hooks.rs`, `crates/goat2-host-engines/src/providers/codex_hooks.rs`, `crates/goat2-host-ports`, `crates/goat2-host-peer`, `crates/goat2-host-ws`, `crates/goat2-host-core`).
  - Line-budget compliance: `crates/goat2-host/src/` untouched (+0 lines); `crates/goat2-host-core/src/` net **-43 prod lines** (+98 / -141) by deduplicating repeated `hello.hello.capabilities.iter().any(...)` checks in `crates/goat2-host-core/src/mcp/remote_dispatch/peer_handshake.rs` onto the existing `has(...)` helper.
  - Client & Web UI (`packages/goat2-client/src/codexHooks.ts`, `apps/web/src/codexHooks/*`, `apps/web/src/composer/ThreadComposerBannerStack.tsx`, `apps/web/src/providers/CodexHooksSection.tsx`, `apps/web/src/providers/ProviderDetail.tsx` at 994 lines, 9-locale `codexHooks.json` translations, FakeHost `?fake=codex-hooks` scene, Playwright E2E `apps/web/e2e/codex-hooks.spec.ts`). Note: `ThreadColumn.tsx` did not need edits because `V1ThreadComposerBannerStack` resolves Codex driver & host capability directly from the thread card and `HostProvider`.
  - Mobile (`apps/mobile/`): deferred fail-safe (untrusted hooks do not run; zero `apps/mobile/` runtime edits).
- **Phase C (Dual C-Gate — Opus 5.5 x2):**
  - **C-Gate 1 (Architecture & Parity):** **APPROVED** (0 P0/P1).
  - **C-Gate 2 (Security C4):** **APPROVED** (0 P0/P1; all 4 C4 invariant groups verified).
  - Applied C-Gate P2/P3 polish before final commit:
    1. `phone_policy.rs`: restricted `CodexHooksRequest::List { cwd: Some(_), .. }` to `LocalUiOnly` so paired phones cannot probe arbitrary host folders.
    2. `providers/codex_hooks.rs`: included `instance_id` in `CacheKey` (prevents cross-instance `bypassHookTrust` / redactor leakage on shared homes), added RAII `InFlightGuard` drop cleanup for cancelled single-flight leaders, and released the per-home write lock prior to `restart_stale_sessions`.
    3. `engine-codex/src/hooks.rs`: defaulted app-server `launch_cwd` to `config_home` (fallback `temp_dir`) when `cwds` is empty so global Settings reads never scan the host process's current working directory.
    4. `apps/web/src/codexHooks/store.ts`: added monotonic `reqSeq` per scope record so older in-flight `list` answers never overwrite newer `update` results.

## Verification Proof (Pre-PR)

- `cargo fmt --check`: PASS
- `python3 scripts/check-layers.py --manifests`: PASS (65 crates, 0 violations)
- `cargo check --workspace --all-targets --locked`: PASS
- `cargo clippy --locked -p goat2-contracts -p goat2-engine-api -p goat2-engine-codex -p goat2-host-engines -p goat2-host-ports -p goat2-host-peer -p goat2-host-ws -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: 0
- `cargo test --locked -p goat2-contracts --test generated --test roundtrip`: PASS (6/6 + 45/45)
- `cargo test --locked -p goat2-engine-codex --lib hooks::tests`: PASS (7/7)
- `cargo test --locked -p goat2-host-engines --lib codex_hooks::tests`: PASS (1/1)
- `cargo test --locked -p goat2-host-peer --lib remote_settings`: PASS (14/14)
- `cargo test --locked -p goat2-host-ws --lib phone_policy`: PASS (1/1)
- `pnpm --filter @goat2/client test src/codexHooks.test.ts`: PASS (6/6)
- `pnpm --filter @goat2/web exec vitest run src/codexHooks/codexHooks.test.tsx src/composer/ThreadComposerBannerStack.test.tsx`: PASS (4/4 + 5/5)
- `pnpm --filter @goat2/web exec playwright test e2e/codex-hooks.spec.ts` (Light & Dark screenshots inspected): PASS (1/1)
- `pnpm -r typecheck`: PASS
- `pnpm lint:oxlint`: PASS (0 warnings, 0 errors)
- `pnpm check:i18n`: PASS (9 locales, 10645 keys, 0 missing, 0 hard-coded UI text)
- `pnpm check:ratchets`: PASS (0 violations)
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs`: PASS (`2,915,015 B` gzip < `2,960,000 B`)

## NOT RUN / Deferred Follow-ups

- `NOT RUN: live Codex CLI 0.177.4 end-to-end hook trust write against real ~/.codex/config.toml` (tested via in-memory JSON-RPC app-server protocol harness mirroring `codex-rs` 0.177.4 `hooks/list` & `config/batchWrite`).
- `NOT RUN: live two-machine Pen 2 integration test` (covered by unit tests in `goat2-host-peer/src/remote_settings_tests.rs` and compile/clippy verification of `ws_remote`).
- `NOT RUN: cargo test --workspace` (Merge Freeze active; targeted crates + workspace `cargo check` + `clippy` run locally).
- `NOT RUN: apps/mobile iOS/Android build` (no files under `apps/mobile/` modified; mobile hook review deferred fail-safe).
- Follow-ups from C-Gate P2 notes: unknown-variant fallbacks on `CodexHookTrustStatus`/`RawHookHandler` for future Codex versions, `okOverridden` warning vs error semantics when higher layers override unrelated `hooks.state` entries, and `onOpenSettings` navigation wiring in the review modal.
