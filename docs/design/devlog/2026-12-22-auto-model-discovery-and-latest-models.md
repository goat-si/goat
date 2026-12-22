# 2026-12-22 — Zero-Touch Auto Model Discovery & Latest Models (Opus 5.6 / Sonnet 5.6 / Future-Proofing)

- **Branch:** `feat/auto-model-discovery-and-opus-5-6`
- **Base SHA:** `5c96095c4fe` (`origin/goat2`)
- **Work Class:** C3 (shared model selection contracts, cross-engine model discovery, host provider refresh lifecycle)
- **Authority:** `authority.merge = false` (push branch, open PR against `goat-si/goat` base `goat2`, hand off `READY_TO_MERGE`)

---

## 1. Phase P — Ground-Truth Audit (4 Sources)

### 1.1 Live Local Mac Observations (`2026-12-22`)

- Installed CLIs on host:
  - `claude`: `2.1.354 (Claude Code)`
  - `codex`: `codex-cli 0.179.0`
  - `grok`: `grok 2.0.21` (unified binary)
  - `opencode`: `1.19.6`
  - `pi`: `1.11.0`
- Live `provider.list` state:
  - `codex` (ready, signed in, 24 models) and `pi` (ready, api_key, 24 models) **already expose** `anthropic/claude-opus-5-6` and `anthropic/claude-sonnet-5-6` because they route through OpenCodex's live catalog cache.
  - `antigravity` (ready, signed in, 6 models) exposes `gemini-4-neon`, `gemini-4-carbon`, `gemini-helium`, `gemini-4-hydrogen`, `gemini-pro-orchestrator-neon`, `gemini-pro-orchestrator`.
  - `claudeAgent` shows `status: "error"`, `login: "logged_out"`, and only 4 static manifest models: `["claude-opus-5-5", "claude-sonnet-5-5", "claude-fable-5-2", "claude-haiku-5-5"]`.
- Why `claudeAgent` showed `logged_out` + only `5-5` on this Mac:
  1. **Isolated `CLAUDE_CONFIG_DIR`:** `crates/goat2-engine-claude/src/probe/auth_status.rs` intentionally runs GOAT's default Claude instance in `<dataDir>/claude-home` rather than `~/.claude`. Terminal `claude auth status` is signed in (`claude.ai`, `max_20x`), while GOAT's isolated `claude-home` was not signed in, so `probe_with_usage_budget` skipped the `initialize` probe and served `manifest_models(Some("2.1.354"))` (`CatalogFreshness::CuratedFallback`).
  2. **Even when `claudeAgent` IS signed in and Claude Code serves Opus 5.6 / future Opus 6.0**, GOAT 2 has **6 compounding bugs** in `crates/goat2-engine-claude` + host refresh that prevent new models from ever appearing or working properly without manual code edits.
  3. Live `claude 2.1.354` `initialize` control response already returns rich per-model capability metadata:
     `value`, `resolvedModel`, `displayName`, `description`, `overflow`, `supportsEffort`, `supportedEffortLevels`, `supportsAdaptiveThinking`, `supportsFastMode`, `supportsAutoMode`, `supportsThinkingOff`.

### 1.2 T3 Code (`pingdotgg/t3code`) Model Discovery & Selection Analysis

Inspected local corpus `9252e3a7342` plus upstream commits up to `3180281ef2` (including `#62362` `4c102a8ba2`, `#58586` `cc8cfd8591`, `#59315` `11bf6265d4`, `#51120` `3e9ce2748b`, `#61609` `921bd0efd6c`):

1. **Manifest-plus-Live Architecture (`ModelManifest.ts`, `ModelCatalog.ts`):**
   - T3 Code pairs a bundled `model-manifest.json` (`updatedAt`, `currentModels`, per-provider `defaults`, `profiles`, `models`) with atomic disk caching and TTL refresh (`60m` background / `5m` on-demand / `5m` failure backoff, rejecting older `updatedAt`).
   - Commit `4c102a8ba2` (`2026-12-21`, `#62362`) updated `model-manifest.json` and `packages/contracts/src/model.ts`:
     - Added `claude-opus-5-6` (`Claude Opus 5.6`, aliases `["opus", "opus-5.6", "claude-opus-5.6"]`, 1M context, effort `low..max` + `ultracode` + `ultrathink`) as `defaults.chat` and `DEFAULT_MODEL_BY_PROVIDER.claudeAgent`.
     - Added `claude-sonnet-5-6` (`Claude Sonnet 5.6`, aliases `["sonnet", "sonnet-5.6", "claude-sonnet-5.6"]`, 1M context, same effort profile).
     - Moved `"opus"` / `"sonnet"` aliases off `5-5` onto `5-6`.
2. **Claude Family-Alias Unwrapping (`ClaudeModelCatalog.ts`, `#51120` & `#59315`):**
   - When `initialize` returns a family row (`value: "opus" | "sonnet" | "haiku" | "fable"`) whose `resolvedModel` is NOT in the static catalog, T3 Code extracts `resolvedModel` instead of letting `known.has("opus")` swallow it, and preserves the best `displayName` label.
3. **Codex Per-Tier Current/Legacy Classification (`codexModelCatalog.ts`, `ModelCatalog.ts`, `#58586`):**
   - `classifyCatalogModels` + `applyCatalogDefault` keeps the latest model per tier current (`gpt-6.3-astra`, `gpt-6.2-sol`, `gpt-6.1-terra`, `gpt-6-luna`), marks older versions in the same family as `isLegacy: true`, and moves `isDefault` + aliases to the newest flagship.

### 1.3 OpenCodex (`lidge-jun/opencodex`) Auto-Update Mechanism

Inspected `src/codex/catalog-auto-refresh.ts`, `src/codex/catalog-auto-refresh-sources.ts`, `src/providers/model-discovery.ts`, `src/adapters/cursor/live-models.ts`, `src/claude/intercept/cli-catalog.ts`:

1. **Default-On Periodic Background Refresh (`catalog-auto-refresh.ts`):**
   - Explicitly designed so overnight provider releases appear without manual sync (`DEFAULT_INTERVAL_MS = 60m`, `MIN_INTERVAL_MS = 15m`, `INITIAL_DELAY_MS = 3m`, `inFlight` single-flight guard, generation counter to drop stale publishes, fan-out to connected clients when catalog changes).
2. **Bounded Multi-Source Best-Effort Gathering (`catalog-auto-refresh-sources.ts`):**
   - Per-source timeout (`15s`) with `AbortController` so one hung source never blocks convergence or publishes late.
3. **Live Upstream Discovery with Bounded Retry:**
   - Queries provider `/models` endpoints (e.g. Anthropic, OpenAI, Cursor `GetUsableModels`), validating bounded response sizes and retrying transient transport/timeout errors once while never retrying deterministic auth/decode errors. This is why OpenCodex already cached `anthropic/claude-opus-5-6` and `anthropic/claude-sonnet-5-6` in `~/.codex/models_cache.json` with zero manual edits.

### 1.4 Frontier CLIs / SDKs / ACP & Peer ADE Corpus

- **Claude Code (`202_claude-deobf` + live `2.1.354`):** Exposes `initialize` control response `models[]` with `value`, `resolvedModel`, `displayName`, `description`, `overflow`, `supportsEffort`, `supportedEffortLevels`, `supportsAdaptiveThinking`, `supportsFastMode`, `supportsAutoMode`, `supportsThinkingOff`.
- **Codex (`203_openai-codex` + live `0.179.0`):** `model/list` RPC returns live models with `isDefault`, `hidden`, `defaultReasoningEffort`, `supportedReasoningEfforts`, `serviceTiers`, `inputModalities`, `multiAgentVersion`, `upgradeInfo`; refreshes `models_cache.json` asynchronously on startup.
- **Antigravity (`201_antigravity-deobf`):** ACP session `configOptions` (`category: "model"` + `category: "thought_level"`) + `_meta` per-model thinking metadata; `probe_antigravity` runs a bounded disposable catalog check without blocking status probes.
- **Grok (`205_grok-build` + live `2.0.21`):** `grok models` CLI + ACP `initialize` `_meta.modelState` with per-model `reasoningEfforts`.
- **Cursor (`204_cursor-deobf`):** `cursor-agent --list-models` (`<slug> - <label> (default)`).
- **OpenCode (`104_opencode` `models-dev.ts`) & OpenCode 2 (`goat2-engine-opencode`):** Periodic `models.dev` refresh (`5m` TTL + file lock) and `GET /api/model` with dynamic release-line supersession (`release_line` marks older models in same family `isLegacy: true`).
- **Pi / OmO / Muse (`114_oh-my-pi`, `goat2-engine-sdk`):** Live RPC `get_available_models` (Pi/OmO) and `model/list` (Muse).
- **Peer ADEs (`216_synara` `providerModelDiscoveryCache.ts`, `217_orca` `agent-model-catalog-ownership.ts`):**
  - Synara: fresh TTL (`30m`), stale TTL (`24h`), failure TTL (`30s`), single-flight `Deferred`, cache key includes `runtimeVersion` + `binaryPath` + `configFingerprint`.
  - Orca: `EXPIRING_AGENT_MODEL_LISTING_TTL_MS = 15m` specifically because OpenCode, Codex, and Pi change advertised models server-side without modifying local binaries.

---

## 2. Provider-by-Provider Comparative Gap Matrix (GOAT 2 Today)

| Provider / Layer | Live Discovery Today? | Root Gaps Blocking Zero-Touch New Models | Planned Fix |
|---|---|---|---|
| **Claude (`goat2-engine-claude`)** | Partial (`initialize` `models[]` merged onto static manifest) | 1. **Swallowed family-alias upgrades:** `known` contains manifest aliases (`opus`, `sonnet`, `haiku`, `fable`), so `{value: "opus", resolvedModel: "claude-opus-5-6"}` is dropped.<br>2. **`default` ignored:** `default.resolvedModel` never updates `is_default`.<br>3. **Dropped live metadata:** ignores `supportsFastMode`, `supportsAdaptiveThinking`, `supportsThinkingOff`, `overflow`.<br>4. **Broken `compile()` for unknown slugs:** unlisted future models (`claude-opus-5-6`, `claude-opus-6-0`) get no `ultracode`/`ultrathink`/effort-map/1M defaults.<br>5. **Wrong sort order:** newly discovered models appended at the very bottom after legacy 4.5 models.<br>6. **Stale baseline manifest:** stuck at `claude-opus-5-5` / `claude-sonnet-5-5`. | New `src/model_infer.rs`: full `ReportedClaudeModel` parsing, family-alias unwrapping, live-first + family/semver capability inference, dynamic `is_default` promotion & `is_legacy` supersession, flagship-first sorting, fallback runtime profile in `catalog.rs::compile()`, and verified `claude-opus-5-6` / `claude-sonnet-5-6` manifest sync. |
| **Codex (`goat2-engine-codex`)** | Yes (`model/list` RPC + `models_cache.json` wait) | 1. **Hardcoded downgrade:** `PREFERRED_DEFAULT_MODELS = ["gpt-6-astra", "gpt-5.6-sol", "gpt-5.6-terra"]` overwrites live `isDefault: true` on `gpt-6.3-astra` / future `gpt-6.4-astra` back down to `gpt-6-astra`.<br>2. **Fragile closed enums in `ModelShape`:** new `inputModalities` (`"pdf"`, `"video"`), `multiAgentVersion` (`"v3"`), or `cyber` values fail the **entire** catalog.<br>3. **No dynamic legacy supersession:** older GPT siblings (`gpt-6-astra` alongside `gpt-6.3-astra`) stay non-legacy. | New `src/probe/model_selection.rs`: non-downgrading default selection (respects newer live `isDefault` and picks highest semver in preferred family), forward-compatible enum decoding (`#[serde(other)] Unknown` + parse `pdf`/`video`), dynamic legacy marking for `hidden` / superseded family versions. |
| **Antigravity (`goat2-engine-acp`)** | Yes (ACP `configOptions` + disposable catalog check) | 1. **Stale `CatalogCheck::Done` across `agy` updates:** if `agy` binary updates while host runs, `AntigravityAccounts` never detects the binary change unless manual `refreshModels: true`.<br>2. **`context_limits.rs` hardcoded to `claude-opus-5-5`:** misses `claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2`, and future Claude 5.x/6.x models. | Track runtime binary fingerprint/version in Antigravity catalog check so updates re-trigger discovery; generalize `context_limits.rs` for Claude 5.5+/6+ 1M context models. |
| **Grok (`goat2-engine-acp`)** | Yes (`grok models` + ACP `initialize` `_meta.modelState`) | Does not stamp `catalog_freshness` (`Live` vs `CuratedFallback`) or `catalog_fetched_at`; relies on host refresh for updates. | Stamp explicit `CatalogFreshness::Live` / `CuratedFallback` + `catalog_fetched_at`; covered by host auto-refresh. |
| **Cursor (`goat2-engine-cursor`)** | Yes (`cursor-agent --list-models`) | Does not stamp `catalog_freshness` / `catalog_fetched_at`; relies on host refresh for updates. | Stamp `CatalogFreshness::Live` + `catalog_fetched_at`; covered by host auto-refresh. |
| **OpenCode / OpenCode 2 (`goat2-engine-opencode`)** | Yes (`GET /api/model`, dynamic `release_line` supersession) | Relies on host refresh for periodic/binary-change updates. | Covered by host auto-refresh + post-update `refresh_models: true`. |
| **Pi / OmO / mhc / Muse (`goat2-engine-sdk`)** | Yes (`get_available_models` / `model/list`) | Do not stamp `catalog_freshness` / `catalog_fetched_at`; rely on host refresh for updates. | Stamp `CatalogFreshness::Live` / `CuratedFallback` + `catalog_fetched_at`; covered by host auto-refresh. |
| **fx / ACP Registry (`goat2-engine-acp`)** | Yes (`fx models --json` / ACP `session/new` live config) | Post-sign-in and post-install refreshes call `refresh` with `ProbeOptions::default()` (`refresh_models: false`), so cached registry catalogs don't reload. | Pass `refresh_models: true` on post-sign-in, post-install/update, and auto-refresh triggers. |
| **Host Refresh Lifecycle (`goat2-host-engines`)** | **MISSING** (`catalog_cache.rs` TTL & `binary_fingerprint` unused!) | 1. **Zero periodic refresh:** once `initial_refresh` finishes, host never re-probes automatically.<br>2. **No binary-drift detection:** CLI auto-updates overnight go unnoticed.<br>3. **No transient error/auth-recovery backoff:** startup timeout or external `claude auth login` stays stuck until manual Refresh.<br>4. **Pricing table hardcoded:** misses `claude-opus-5-6`, `claude-sonnet-5-6`, `gpt-6.3-astra`, and future Claude versions. | New `crates/goat2-host-engines/src/providers/auto_refresh.rs` (wired from `Providers::initial_refresh` -> **net +0L in `goat2-host` & `goat2-host-core`**): periodic tick checking binary fingerprint drift (fast `stat`), provisional/steady TTL expiry, and bounded exponential error-recovery backoff. Update `pricing.rs` with 5.6/6.3 + family fallback. |
| **Contracts & Defaults (`packages/contracts`, `goat2-host-kit`)** | Static defaults table | `DEFAULT_MODEL_BY_PROVIDER[claudeAgent]` pinned to `"claude-opus-5-5"` (both `packages/contracts/src/model.ts` and `crates/goat2-host-kit/src/lightweight_model.rs`). | Update both to `"claude-opus-5-6"` (matching T3 Code `#62362` and passing `lightweight_model_tests` drift guard). |

---

## 3. 4-Layer Vertical Wiring Plan (Revised After Phase A Round 1)

### Layer 1 — Pure Logic (`crates/goat2-engine-api`, `crates/goat2-engine-claude`, `crates/goat2-engine-codex`, `crates/goat2-engine-acp`, `crates/goat2-engine-cursor`, `crates/goat2-engine-sdk`)
- `crates/goat2-engine-api/src/lib/session.rs`:
  - Add `pub skip_heavy_spawn: bool` (with `.with_skip_heavy_spawn(bool)`) to `#[non_exhaustive] ProbeOptions` (default `false`). When `true` and `refresh_models == false`, heavy-bundle drivers like Antigravity MUST NOT auto-spawn a disposable catalog session (not even on `observed_account().is_none()` or retry after failure).
- `crates/goat2-engine-claude/src/model_infer.rs` *(new)*:
  - Claude slug parser `(family, major, minor)` supporting `claude-(opus|sonnet|haiku|fable)-<maj>(-<min>)?` (after stripping `[1m]`, `-YYYYMMDD`, and Bedrock/Vertex decoration).
  - Live capability builder (`build_reported_model_capabilities`): derives capabilities **strictly from live CLI-reported metadata** (`supports_effort`, `supported_effort_levels`, `supports_fast_mode`, `supports_adaptive_thinking`, `supports_thinking_off`) — never inventing `fastMode`, `ultracode`, or unverified `1_000_000` context windows for unlisted future models. Context window is set to `1_000_000` for an unlisted live model ONLY when the reported slug/resolvedModel explicitly carries `[1m]`; otherwise left `None` (honest unknown).
  - Clean display label normalization, dynamic `is_default` promotion (following live `default.resolvedModel` when present), `is_legacy` marking (`overflow: true` or older version superseded by a newer live model of the same family), family-alias transfer, and flagship-first ordering.
- `crates/goat2-engine-claude/src/models.rs`:
  - Expand `ReportedClaudeModel` with `supports_fast_mode`, `supports_adaptive_thinking`, `supports_thinking_off`, `overflow`.
  - Unwrap family aliases (`opus`, `sonnet`, `haiku`, `fable`) and `default` when `resolvedModel` points to a model not in the static manifest (stripping Bedrock/Vertex decoration to get the canonical slug for decorated Claude IDs while keeping custom gateway IDs verbatim).
  - **Fix routing order (Phase A P1 #3):** Run `claude_model_routes(&catalog, reported)` **AFTER** merging newly discovered models into `catalog` so Bedrock/Vertex decorated IDs for future models (e.g. `us.anthropic.claude-opus-6-0-v1`, `global.anthropic.claude-opus-6-0-v1[1m]`, or `opus -> global.anthropic.claude-opus-6-0-v1`) get canonical-to-wire route entries and `resolve_routed_model` preserves `[1m]` and actual wire IDs.
- `crates/goat2-engine-claude/src/catalog.rs`:
  - Keep explicit caller selections working for unlisted future Claude slugs (valid effort levels `low..max`, `fastMode`, `thinking`, `ultracode` boolean & legacy `effort: "ultracode"` -> `xhigh` + `ultracode: true`, `ultrathink` prompt prefix, and `[1m]` suffix when selected) without fabricating unverified defaults for non-Claude gateway models.
- `crates/goat2-engine-claude/data/model-manifest.claudeAgent.json`:
  - Add verified `claude-opus-5-6` (`defaults.chat`) and `claude-sonnet-5-6` profiles & entries matching T3 Code `#62362` (`4c102a8ba2`), moving `"opus"`/`"sonnet"` aliases to `5-6` while keeping `5-5` with existing `minVersion`s and `opus-5.5`/`sonnet-5.5` aliases.
- `crates/goat2-engine-codex/src/probe/model_selection.rs` *(new)* + `src/probe/models.rs` + `src/probe.rs`:
  - **Forward-compatible extensible string enums (Phase A P2):** Keep strict structural/type validation on `ModelShape` (missing required fields, wrong JSON types, empty strings, positional arrays STILL fail closed with `"unreadable model"`). For extensible enums (`InputModalityShape`, `CyberAccessProgramShape`, `MultiAgentVersionShape`), tolerate unknown non-empty string values without breaking the entire catalog AND never interpret unknown values as supported capabilities:
    - `inputModalities`: recognize `"text"`, `"image"`, `"audio"`, `"video"`, `"pdf"`; unknown non-empty strings ignored (`None`).
    - `availableAccessPrograms.cyber`: keep only known programs (`standard`, `daybreakBlue`, `daybreakRed`) and ignore unknown non-empty strings instead of failing the catalog.
    - `multiAgentVersion`: `"disabled"` -> `Some(false)`, `"v1" | "v2"` (and `v<positive_int>`) -> `Some(true)`, unknown non-empty strings -> `None`.
  - **Tier-aware non-downgrading default selection:** Rank highest semver within preferred tiers (`astra` > `sol` > `terra`), while preserving Codex's live `isDefault: true` if Codex's default has a strictly higher GPT major version (e.g. `gpt-7-*` over `gpt-6-*`) or no preferred tier is present. This preserves existing `gpt-5.6-sol` over `gpt-6.1-terra` parity while upgrading `gpt-6.3-astra` / future `gpt-6.4-astra` instead of downgrading to `gpt-6-astra`.
  - **Dynamic legacy marking:** Mark `hidden: true` or older versions superseded by a newer sibling in the same GPT tier (or explicit `upgrade_target_slug` present in catalog) as `is_legacy: Some(true)`.
- `crates/goat2-engine-acp/src/context_limits.rs`:
  - Register ONLY verified models (`claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2` at 1M / 256K compaction matching `model-manifest.claudeAgent.json`). Unknown future versions remain `None` (Phase A P1 #4 — never guess unverified limits).
- `crates/goat2-engine-acp/src/probe_antigravity.rs`:
  - Honor `options.skip_heavy_spawn`: when `skip_heavy_spawn && !options.refresh_models`, skip `start_catalog(..., Claim::Due)` so background periodic/recovery refreshes NEVER spawn the 1GB Antigravity bundle unless `agy` binary fingerprint changed (when `refresh_models: true`, `skip_heavy_spawn: false`).
- `crates/goat2-engine-acp/src/probe_grok.rs`, `crates/goat2-engine-cursor/src/probe.rs`, `crates/goat2-engine-sdk/src/{pi,muse}/probe.rs`:
  - Set explicit `catalog_freshness` (`Live` vs `CuratedFallback`) and `catalog_fetched_at`.

### Layer 2 — Host Engine Lifecycle (`crates/goat2-host-engines`, **net <= 0L** in `crates/goat2-host-core/src/` & `crates/goat2-host/src/`)
- `crates/goat2-host-engines/src/providers/auto_refresh.rs` *(new, declared as submodule of `refresh.rs` so `providers/mod.rs` stays <= 997L — Phase A P2)*:
  - Pure decision engine (`AutoRefreshTracker`, testable synchronously with synthetic timestamps):
    - Binary fingerprint drift (`catalog_cache::binary_fingerprint_for_path` fast `stat()`): triggers immediate `ProbeOptions::default().with_refresh_models(true)` (including Antigravity when `agy` binary changes).
    - Transient error / warning / unauthenticated recovery: bounded exponential backoff (`60s -> 120s -> 300s -> 900s`), reset on `Ready`. Uses `skip_heavy_spawn: true` for Antigravity so failed/signed-out Antigravity never re-spawns the 1GB bundle in the background.
    - Provisional catalog (`models.len() <= 1` or `CuratedFallback` while Ready): `PROVISIONAL_TTL_MS` (`30s`) with bounded backoff up to `5m` if unchanged.
    - Steady-state TTL expiry: `STEADY_TTL_MS` (`15m`) for lightweight probes (`refresh_models: true`), and `60m` non-spawning check (`skip_heavy_spawn: true, refresh_models: false`) for `antigravity`.
  - **Lifecycle & Clean Termination (Phase A P1 #1 & #2):**
    - `Providers::start_auto_refresh(&self, host: &dyn ProvidersHost)` starts the loop at most once (guarded by `AtomicBool`), registers with `host.track(&task)`, and stores an explicit `watch::Sender<bool>` + `AbortHandle` inside `Providers`.
    - `Providers::stop_auto_refresh(&self)` signals shutdown on the `watch` channel and aborts the handle, immediately dropping its `Arc<dyn ProvidersHost>` with zero leaked cycles.
    - Wired at async `Host::start()` in `crates/goat2-host-core/src/core/host_lifecycle.rs` (alongside `spawn_stray_scan_loop` / `spawn_forge_spend_log_loop`, preserving `Host::open()`'s sync `Arc::get_mut(&mut host.inner)` invariant, BEFORE any test captures `tracked_tasks()`, and active regardless of whether `initial_refresh` or a manual `refresh_for_command` runs first!) and torn down via `self.inner.providers.stop_auto_refresh()` in `Host::shutdown()`. Compacting 2 redundant comment lines in `host_lifecycle.rs` keeps `crates/goat2-host-core/src/` at net `<= 0L`.
- `crates/goat2-host-engines/src/providers/refresh.rs` + `auth.rs` + `lifecycle.rs`:
  - Add `refresh_with_options(host, only, options)` and pass `ProbeOptions::default().with_refresh_models(true)` for post-sign-in and post-install/update refreshes.
- `crates/goat2-host-engines/src/providers/catalog_cache.rs`:
  - Export `binary_fingerprint_for_path(version: Option<&str>, binary_path: Option<&str>) -> Option<String>`.
- `crates/goat2-host-engines/src/providers/usage_ledger/pricing.rs`:
  - Add ONLY verified models (`claude-opus-5-6`, `claude-sonnet-5-6`, `gpt-6.3-astra`); strictly preserve `is_safe_prefix_suffix`'s no-cross-version numeric fallback invariant (Phase A P1 #4).

### Layer 3 — Contracts & Shared Defaults
- `packages/contracts/src/model.ts`: update `DEFAULT_MODEL_BY_PROVIDER[CLAUDE_DRIVER_KIND]` to `"claude-opus-5-6"`.
- `crates/goat2-host-kit/src/lightweight_model.rs`: update `DEFAULT_MODEL_BY_DRIVER` `("claudeAgent", "claude-opus-5-6")` to match `model.ts`.

### Layer 4 — Client / UI / Verification & Ratchets
- Verify `apps/web/src/providerInstances.ts:219` and `crates/goat2-host-ports/src/bot/models.rs` follow live `isDefault` without clobbering user-pinned selections.
- Verify line-count budget (`< 1000L` per Rust file, net `<= 0L` in `goat2-host/src` & `goat2-host-core/src`).
- Red → Green regression tests covering:
  1. Claude live `initialize` reporting `opus -> claude-opus-5-6`, unknown future `opus -> claude-opus-6-0`, Bedrock/Vertex decorated future models (`us.anthropic.claude-opus-6-0-v1[1m]`, `opus -> global.anthropic.claude-opus-6-0-v1`), `default` promotion, live-only capability synthesis (no invented `fastMode` or 1M context unless reported/suffixed), `compile()` on unknown future Claude models, and custom gateway passthrough.
  2. Codex `model/list` with `gpt-6.3-astra (isDefault: true)` alongside `gpt-6-astra` (no downgrade!), `gpt-6.4-astra` auto-upgrade, `gpt-5.6-sol` vs `gpt-6.1-terra` existing parity, forward-compatible unknown string enum values (`"video"`, `"pdf"`, `"daybreakGreen"`, `"v3"`, `"futureUnknown"` -> `None` not `Some(true)`), strict rejection of wrong types/positional arrays, and dynamic legacy marking.
  3. Antigravity `skip_heavy_spawn: true` guarantees zero bundle spawns on periodic/failed/signed-out background checks, while binary-change (`refresh_models: true, skip_heavy_spawn: false`) triggers catalog check.
  4. Host `AutoRefreshTracker` + lifecycle: starts regardless of manual-refresh-first vs `initial_refresh`, clean termination on `stop_auto_refresh()` (verifying `Arc` refcount drops), binary drift immediate refresh, transient error backoff + reset on `Ready`, steady 15m TTL & provisional 30s TTL.
  5. `context_limits.rs` & `pricing.rs` verified 5.6/6.3 entries + unknown future version stays `None` (no cross-version guessing).
  6. `lightweight_model_tests` drift guard passes with synced `model.ts`.

---

## 4. Phase A — Pre-Build Audit Log

### Round 1 (`thr_1e50bb3a8818a2e896634a3d24f55fa5`, `gpt-6.1-terra` high) — `REVISE_PLAN`
- **P0:** None.
- **P1 #1 (Auto-refresh start path):** `initial_refresh` skipped when manual `refresh_for_command(only: None)` claims `claim_initial_probe()` first -> **Resolved:** start from `Host::open()` via `Providers::start_auto_refresh(self)` (single `AtomicBool` guard), plus manual-refresh-first test.
- **P1 #2 (Loop lifetime & strong `Arc<Host>` leak):** `clone_host()` holds strong `Arc` -> **Resolved:** explicit `Providers::stop_auto_refresh()` (`watch` cancel + `AbortHandle::abort()`) wired in `Host::shutdown()`, plus `host.track(&task)` at `Host::open()` time, verified with refcount/exit test.
- **P1 #3 (Bedrock/Vertex routing order for future Claude models):** `claude_model_routes` ran before merging newly discovered models -> **Resolved:** merge canonical discovered models first, then compute routes after merge, tested with `[1m]`, `default`, and custom gateway IDs.
- **P1 #4 (No cross-version price/context/capability guessing):** Conflicts with `pricing.rs:460` & `context_limits.rs:10` -> **Resolved:** register only verified versions (`claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2`, `gpt-6.3-astra`), leave unverified prices/limits `None`, infer unlisted Claude options strictly from live CLI flags + explicit `[1m]`.
- **P1 #5 (Antigravity non-spawning guarantee):** `probe_antigravity` spawns catalog check when `observed_account().is_none()` or after `CATALOG_RETRY` -> **Resolved:** add `ProbeOptions::skip_heavy_spawn` honored by `probe_antigravity`, tested with spawn-count assertions.
- **P2 (Ratchet line budget & Codex enum strictness):** `providers/mod.rs` is 997L -> **Resolved:** declare `auto_refresh` as submodule of `refresh.rs` (keeping `mod.rs` <= 997L). Codex `multiAgentVersion` unknown string maps to `None` (never `Some(true)`), wrong types/positional arrays still fail closed.

### Round 2 (`thr_1e50bb3a8818a2e896634a3d24f55fa5`, `gpt-6.1-terra` high) — 1 final P1 resolved
- **P0:** None. All Round 1 P1/P2 findings confirmed resolved.
- **P1 (`Host::open()` vs `Host::start()`):** `Host::open()` is synchronous and relies on `Arc::get_mut(&mut host.inner)` -> **Resolved:** start auto-refresh inside async `Host::start()` alongside the existing background loops (`host_lifecycle.rs:130`), stop in `Host::shutdown()`. Ready for Phase B implementation.

---

## 5. OpenCodex (`lidge-jun/opencodex` HEAD `053cb083e9`) Forensic Audit (For Release Coordinator `thr_12a6f0aab1b147d8a8746447bb9b6829`)

Line-by-line audit of 18 core catalog/discovery/capability files (6,824 lines):

### P0 Blockers
1. **Anthropic Opus 5.6+/6.0+ HTTP 400 (`src/adapters/anthropic-model-contract.ts:109, 151, 16-21, 122-127`):** `rejectsForcedToolChoice` (`:109`) and `hasNoThinkingOffSwitch` (`:151`) check exact `parsed.major === 5 && parsed.minor === 5` for Opus (unlike Fable/Sonnet which use `atLeast`). Opus 5.6+ sends invalid forced `tool_choice` and `thinking: {type: "disabled"}` on sidecars -> HTTP 400. New Claude family codenames also fail closed at `:16-21, 122-127`. **Patch:** use `atLeast(parsed, [5, 5])` at `:109, 151`; default unknown `claude-*` `major >= 5` to adaptive thinking & sampling rejection.
2. **Static Anthropic seed maps & hardcoded Claude Code tier pins (`src/providers/registry/model-seeds.ts:19-28, 46-59, 85-87`; `src/claude/context-windows.ts:28-31, 189-204, 289-297`; `src/claude/long-context.ts:52-60`):** Context/output/vision/effort maps are keyed only by static `ANTHROPIC_MODELS`, collapsing new Claude IDs to 128k context / 64k output / no vision / no effort. Worse, `CLAUDE_CODE_NATIVE_TIERS` pins `opus -> claude-opus-5-5`, `sonnet -> claude-sonnet-5-5`, `FABLE_52_MODEL -> claude-fable-5-2`, injecting `ANTHROPIC_DEFAULT_OPUS_MODEL=claude-opus-5-5[1m]` and blocking upgrades! **Patch:** derive Anthropic defaults by parsed `(family, version)` floor and dynamically pick newest discovered 1M model per family.
3. **Codex native discovery rejects rows lacking top-level `base_instructions` (`src/codex/catalog/metadata.ts:238-242, 678-696, 829, 853-886, 920-1003`):** `observedAccountBoundNative*` calls `hasNativeCatalogRowShape` (`:856`) before `withDerivedBaseInstructions`, silently dropping upstream rows shipping only `model_messages.instructions_template` (OpenAI Codex #43604). Also `:858` rejects `comp_hash === undefined` and `:829` omits `o5-*`/`codex-*`. **Patch:** accept `model_messages.instructions_template`, allow `undefined` `comp_hash`, widen prefix regex.
4. **New OpenAI `gpt-6.4-*` clamped to `xhigh` & wrong `ultra` ladder (`src/codex/catalog/effort.ts:59-93, 349-374, 385-391`):** `isGpt56NativeSlug` and `nativeLadderIncludesUltra` check static `SELF_DESCRIBED_NATIVE_OPENAI_MODELS` (or `gpt-5.6-`), clamping `max` -> `xhigh` at `:83` and misapplying old/ultra ladders. **Patch:** treat `discoveredNativeOpenAiRow(slug)` and `gpt-6+` semver as self-described; inspect row `supported_reasoning_levels`.
5. **Static native OpenAI allowlists drop discovered `gpt-6.4-*` on Hubs/cold starts/dashboard (`src/codex/catalog/metadata.ts:118-154, 373-384, 453-465, 571-596, 818-827, 1013-1028`):** `nativeOpenAiSlugs` (`:823`) drops discovered natives when `live.length === 0`; `nativeModelRows` (`:582`) iterates only static `NATIVE_OPENAI_MODELS`; `SUPPORTED_NATIVE_OPENAI_SLUGS` blocks new slugs; `nativeOpenAiMaxOutputTokens` ignores discovered rows. **Patch:** always union `discoveredNativeOpenAiModels()` & `configuredNativeOpenAiModels()` and read discovered `max_output_tokens`.
6. **"Default-on" auto-refresh silently OFF on non-Codex installs & default Hubs skip routed discovery/fanout (`src/codex/catalog-auto-refresh.ts:235-257, 294-321`):** `:241` skips non-Codex/non-Hub installs; `:256` returns early on default Hubs after `refreshHubNativeRoster`, skipping `converge`, `linkFanout` (`:305`), and `clientFanout` (`:311-321`). **Patch:** decouple provider discovery + store convergence + client/link fanout from `CODEX_HOME` writes.
7. **Zero live cross-provider capability inference (`src/providers/model-capability-inference.ts:84-116, 139`; `src/codex/catalog/vendor-context.ts:15-26`; `src/codex/catalog/routed-gather.ts:988-1074`; `src/providers/context-cap.ts:35-38`):** Bare-ID `/models` endpoints collapse new 1M models to 128k; inference ignores live-discovered rich metadata (OpenRouter/AI Studio/Codex rows), lacks `maxOutputTokens`/`maxInputTokens`, and `vendor-context.ts:23` excludes all built-in providers. **Patch:** add live-discovered metadata tier + `maxOutputTokens`/`maxInputTokens` axes + vendor-family fallbacks.
8. **`selectedModels` / preset mode hides new releases under default `newModelPolicy: "on"` (`src/providers/new-model-policy.ts:117-131, 188-195`; `src/codex/catalog/model-visibility.ts:277-317`):** `"on"` keeps `idsToAdmit = []`; preset mode forces `customSelection = false` even under `"admit"`. **Patch:** auto-admit same-family flagship upgrades and re-evaluate dynamic family presets on each discovery tick.

### P1 Blockers
9. **`openai-api` static policy starves `gpt-6.4-*` and overwrites live metadata** (`src/codex/catalog/routed-gather.ts:907-986`, `model-seeds.ts:227-255`).
10. **`new-model-policy.ts:9, 88, 107, 196`** never deletes reappearing IDs from `baseline.removed`, and `overflow` above 2,000 union IDs permanently freezes new-model tracking on large aggregators (OpenRouter).
11. **xAI OAuth fast-lane hardcoded to `grok-4.7`** (`src/providers/xai-fast-model.ts:17-32`, `model-visibility.ts:192-200`) -> new `<base>-build-fast` leaks and Fast mode falls back to 5.9x `priority`.
12. **Antigravity effort-family collapsing requires exact `low+medium+high` triad** (`src/providers/antigravity-effort-families.ts:10-42`) -> misses `-max`/`-ultra` or 2-level families.
13. **Hub admission (`src/codex/catalog/effort.ts:88, 547-571`)** rejects the ENTIRE Hub catalog if any new model introduces an unknown effort rung; `reasoning-capabilities.ts:101-128` ignores live metadata.
14. **Secondary providers use static allowlists or `liveModels: false`** (`model-seeds.ts:447-486, 617-729, 911-981, 1090-1149, 1333-1506`).

### P2 Blockers
15. **`catalog-auto-refresh.ts:25-27, 36, 294-298, 322-324`:** 60m default cadence, 1s lock timeout defers 1h without short retry, silent `catch {}`.
16. **`model-visibility.ts:145-172`:** hyphenated ISO dates (`-YYYY-MM-DD`) not matched as dated variants; `<= 29` year ceiling.
17. **`model-ids.ts:41-183`:** cold-start slash-bearing slug decode lacks fallback to persisted `modelDiscovery.knownModels`.

---

## 6. Phase B Implementation & Phase C Verification

### Implemented Slices
1. **Claude (`crates/goat2-engine-claude`, `packages/contracts/src/model.ts`, `crates/goat2-host-kit/src/lightweight_model.rs`):**
   - Added `src/model_infer.rs` for semver/family parsing, live-only capability synthesis (no invented `fastMode` or unverified 1M context unless explicitly `[1m]`), dynamic `is_default` promotion, `is_legacy` supersession, alias transfer, and flagship-first sorting.
   - Updated `src/models.rs` to unwrap family aliases (`opus`/`sonnet`/`haiku`/`fable`/`default`), parse full `ReportedClaudeModel` capability fields, and compute Bedrock/Vertex `claude_model_routes` *after* merging canonical discovered models.
   - Updated `src/catalog.rs` so unlisted future Claude models compile cleanly with explicit caller options, `[1m]`, and `ultracode`/`ultrathink`.
   - Synced verified baseline `claude-opus-5-6` (default) and `claude-sonnet-5-6` in `data/model-manifest.claudeAgent.json`, `packages/contracts/src/model.ts`, and `crates/goat2-host-kit/src/lightweight_model.rs`; stamped `catalog_fetched_at` in `src/probe.rs`.
2. **Codex, ACP, Cursor, SDK (`crates/goat2-engine-api`, `goat2-engine-codex`, `goat2-engine-acp`, `goat2-engine-cursor`, `goat2-engine-sdk`):**
   - Added `ProbeOptions::skip_heavy_spawn` in `goat2-engine-api/src/lib/session.rs` and honored it in `goat2-engine-acp/src/probe_antigravity.rs` (0 bundle spawns on periodic/error background checks; spawns only on explicit refresh / binary drift).
   - Added `goat2-engine-codex/src/probe/model_selection.rs` for non-downgrading tier-aware default selection (`astra > sol > terra`, highest semver, respecting strictly newer unlisted live defaults) and dynamic `is_legacy` marking (`hidden_models`, `upgrade_target_slug`, superseded GPT siblings).
   - Made Codex wire enums (`InputModalityShape`, `CyberAccessProgramShape`, `MultiAgentVersionShape`) forward-compatible via `NonEmptyEnumToken` (rejects wrong types/empty strings/positional arrays, maps unknown `multiAgentVersion` to `None`).
   - Added verified `claude-opus-5-6`, `claude-sonnet-5-6`, `claude-fable-5-2` context limits in `goat2-engine-acp/src/context_limits.rs`.
   - Stamped explicit `catalog_freshness` and `catalog_fetched_at` across Codex, Grok, Cursor, Pi, and Muse probes.
3. **Host Auto-Refresh & Pricing (`crates/goat2-host-engines`, `crates/goat2-host-core`):**
   - Added `crates/goat2-host-engines/src/providers/auto_refresh.rs` (submodule of `refresh.rs`, keeping `providers/mod.rs` at 997L): binary `mtime/size` drift immediate refresh, error/unauth exponential backoff (`60s -> 120s -> 300s -> 900s`, reset on `Ready`), provisional 30s TTL, steady 15m TTL / 60m non-spawning Antigravity check, `GOAT2_DISABLE_PROVIDER_AUTO_REFRESH` opt-out, single `AtomicBool` start guard, and clean `watch` + `AbortHandle` shutdown releasing the `Host` `Arc`.
   - Wired `start_auto_refresh` in `Host::start()` and `stop_auto_refresh` in `Host::shutdown()` (`crates/goat2-host-core/src/core/host_lifecycle.rs`, net `0L`).
   - Wired `refresh_models: true` after sign-in, install, update, and remove transitions; cleaned up auto-refresh state on instance deletion.
   - Added verified pricing for `claude-opus-5-6`, `claude-sonnet-5-6`, `gpt-6.3-astra` in `usage_ledger/pricing.rs` (unverified future versions remain `None`).

### Phase C Diff Review & Owner Directive Updates
- **Round 1 (`thr_1e50bb3a8818a2e896634a3d24f55fa5`, `gpt-6.1-terra` high) — `CHANGES_REQUESTED` (0 P0, 3 P1):**
  1. **P1 #1 (Auto-refresh vs manual refresh race):** Added per-instance `in_flight` RAII guard + atomic `try_begin_auto_refresh` verifying `state.gens[id] == expected_gen && state.row_gens[id] == expected_gen` before bumping `gens`, so auto-refresh never clobbers an in-flight manual refresh or settings write (`auto_refresh.rs`).
  2. **P1 #2 (Antigravity full-probe non-spawning & driver-scoped install/remove refresh):** Honored `skip_heavy_spawn && !refresh_models` across `probe_instance_with` and `probe_instance_full` (`probe.rs`, skipping `prepare_probe`, `probe_antigravity_login_status`, catalog `Claim::Due`, and `probe_antigravity_usage`), expanded `antigravity_skip_spawn.rs` to verify 0 spawns on `probe_instance_full`, and added `refresh_driver_with_options` so installing/removing another driver (`auth.rs`, `lifecycle.rs`) never triggers an Antigravity refresh.
  3. **P1 #3 (Codex major-version default protection for all live GPT defaults):** Removed the `preferred_tier().is_none()` exemption and ranked preferred candidates by `(major, tier_rank, minor)` so newer major live defaults like `gpt-7-sol` or `gpt-6.1-terra` are never downgraded to older major models like `gpt-6-astra` or `gpt-5.6-sol` (`model_selection.rs`, `tests/probe.rs`).
- **Owner Directive (JUN 2026-12-22 — Day-0 Previous-Generation Inheritance / Option B):**
  - Since exact patches / remote LiteLLM catalog updates typically land within 24 hours, strictly newer frontier models now inherit previous-generation specs on Day 0 (while live CLI/agent/remote-catalog values still always take precedence):
    - `goat2-engine-claude/src/model_infer.rs`: Unlisted Claude Opus/Sonnet >= 5.5 and Fable >= 5.0 inherit native `1_000_000` context window (even without `[1m]`) and adaptive effort fallback when CLI omits effort metadata.
    - `goat2-engine-acp/src/context_limits.rs`: Unlisted newer Claude (5.5+/6+) and Gemini (4+ Hydrogen/Neon) inherit previous-generation context limits when the agent does not report `usage_update.size`.
    - `goat2-host-engines/src/providers/usage_ledger/pricing_fallback.rs`: Strictly newer frontier models (`claude-opus-6-0`, `gpt-6.4-astra`, `gemini-5-neon`, `grok-5`, etc.) inherit the newest pinned same-tier pricing when not yet covered by user overrides or LiteLLM remote catalog (older unlisted versions like `claude-opus-4-8` and distinct tiers like `gpt-6.4-pro` stay `None`).
- **Round 2 (`thr_1e50bb3a8818a2e896634a3d24f55fa5`, `gpt-6.1-terra` high) — Day-0 Inheritance Boundary Hardening (0 P0, 3 P1 fixed):**
  1. `ReportedClaudeModel::supports_effort` changed from `bool` to `Option<bool>` so explicit `supportsEffort: false` suppresses Day-0 effort fallback (while omitted `None` inherits it).
  2. `context_limits.rs`: Restricted fallback to strictly newer than `KNOWN` (`opus`/`sonnet > 5.6`, `fable > 5.2`, `gemini > 4`) and validated every trailing suffix token against disallowed tier tokens (`-mini`, `-fast`, `-lite`, etc.), rejecting `claude-fable-5-1`, `claude-opus-6-0-mini`, `claude-sonnet-6-0-preview-fast`, `gemini-5-neon-lite`.
  3. `pricing_fallback.rs`: Added `is_safe_fallback_tail` scanning every suffix token so compound tier suffixes like `gpt-6.4-astra-preview-mini`, `claude-opus-6-0-preview-fast`, `gemini-5-neon-preview-lite`, `grok-5-preview-heavy` return `None`.

### Verification Proof (Fresh Runs)
- `cargo fmt --check`: PASS
- `CARGO_BUILD_JOBS=6 cargo clippy -p goat2-engine-api -p goat2-engine-claude -p goat2-engine-codex -p goat2-engine-acp -p goat2-engine-cursor -p goat2-engine-sdk -p goat2-host-kit -p goat2-host-engines -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-engine-claude --lib` + `--test probe`: PASS (196 lib + probe integration tests)
- `cargo test -p goat2-host-kit --lib`: PASS (including `the_tables_match_packages_contracts_model_ts`)
- `cargo test -p goat2-engine-codex --lib` + `--test probe`: PASS (200 lib, 1 ignored + 42 probe integration tests)
- `cargo test -p goat2-engine-cursor --lib`: PASS (52 passed)
- `cargo test -p goat2-engine-sdk --lib pi::probe` + `muse::probe`: PASS (17 + 10 passed)
- `cargo test -p goat2-engine-acp --lib context_limits` + `--lib probe::grok` + `--test antigravity_skip_spawn`: PASS (2 + 8 + 1 passed, incl. full-probe 0-spawn proof)
- `cargo test -p goat2-host-engines --lib providers::`: PASS (194 passed)
- `cargo test -p goat2-host-core --lib providers::host_tests`: PASS (30 passed)
- `pnpm --filter @goat2/contracts typecheck && pnpm --filter @goat2/contracts test`: PASS (152 files, 1,116 tests)
- `pnpm --filter @goat2/web typecheck`: PASS
- `pnpm --filter @goat2/web exec vitest run --project unit --project unit-compiled src/providers/`: PASS (38 files, 253 tests)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `pnpm check:ratchets`: PASS (`rust-file-lines-over-1000` 134/134)
- `NOT RUN:` Full workspace `cargo test --workspace` (scoped to all modified crates + dependents), `@goat2/web` Playwright browser tests (Playwright headless shell not installed in this environment), `goat2-engine-acp` unrelated `agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` (pre-existing >60s hang), live Desktop/Mobile app E2E.

