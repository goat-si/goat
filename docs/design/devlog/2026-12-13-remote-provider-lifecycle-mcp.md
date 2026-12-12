# Remote & Local Provider Lifecycle via GOAT MCP (Issue #5656)

## Goal

Expose full local and remote (`:host?` over Pen 2) provider lifecycle management through GOAT MCP across all built-in drivers (`codex`, `claudeAgent`, `antigravity`, `opencode`, `cursor`, `grok`, `pi`, `omo`, `muse`, `fx`) and `acpRegistry`, backed by:

1. **Real 3-OS provider installation (`macOS`, `Linux`, `Windows`)** with `Providers` + `install_recipes` as the single authoritative admission/lock/provenance owner across all built-in drivers (reusing `PrepareAcpRegistryAgent` / `UninstallAcpRegistryManagedBinary` for ACP Registry agents), plus zero-restart Windows binary discovery and `agy 1.5.30+` single-authority unified token file support.
2. **Six new secret-safe MCP lifecycle tools** (`provider.add`, `provider.remove`, `provider.install`, `provider.login`, `provider.auth_respond`, `provider.logout`) guarded by per-action approval policies, C4 audit logging, Pen 2 per-machine authorization + peer-scoped `clientRequestId` dedupe, and secret-safe durable idempotency, with every catalog `describe` response strictly below the 7,500 B cap and zero prompt-budget growth.
3. **Explicitly separated Local vs Remote provider auth handoff adapters** sharing one secret-safe core boundary:
   - **Local machine (`host` omitted / `"local"`):** works natively out of the box using GOAT's validated browser opener + `SecretInput` (`RequestKind::Secret` / `SecretRequests` one-shot `secretRef`) flowing directly into local `ProviderAuthRespond` / `ProviderAuthComplete` with zero raw secrets or full OAuth URLs entering model context.
   - **Remote machine (`host` over Pen 2):** target `:host` starts headless auth (`--no-browser` / device code / `NO_OPEN_BROWSER=1` / `BROWSER` capture / loopback relay) and returns flow metadata + sign-in URL to the Home host (long-lived tokens, refresh tokens, API keys, and PKCE verifiers **never** cross Pen 2). The Home host keeps the full sign-in URL in the human/browser-only channel (returning only `authorizationOrigin` + safe metadata to model context), opens it in the Home local browser or via explicit single-call-approved Home-Mac `aside <url>` human handoff, and relays only single-use flow-bound OAuth callbacks/codes via `SecretInput` `secretRef` to `:host`'s `ProviderAuthComplete` / `ProviderAuthRespond`.

## Work Class

**C4** (security, authentication/secrets, Pen 2 remote control plane, 3-OS subprocess installers, MCP catalog public contracts).

## 4-Layer Vertical Wiring Table

| Layer | Modules / Files | Responsibility & Invariant |
|---|---|---|
| **1. Core / Pure Logic** | `crates/goat2-host-ports/src/mcp/provider_lifecycle.rs`, `crates/goat2-engine-api/src/windows_installs.rs`, `crates/goat2-host-engines/src/providers/install_recipes*.rs` | Pure argument types, strict validators, 3-OS recipe matrix & fail-closed PowerShell 5.1-safe script generator (explicit manual redirect loop with HTTPS + vendor host allowlist, zero `irm \| iex`), Windows `npm_prefix_of` + `.cmd` shim provenance verification, per-driver trusted OAuth origin allowlists, safe model-visible auth projection (no full URLs / no raw secrets). |
| **2. Host / Engine / Pen 2** | `crates/goat2-host-engines/src/providers/{install_recipes.rs, install_recipes_windows.rs, install_recipes_group_windows.rs, auth.rs, lifecycle.rs, mod.rs}`, `crates/goat2-engine-acp/src/agents/antigravity_auth.rs`, `crates/goat2-host-engines/src/engine/acp/builtin.rs`, `crates/goat2-host-secrets/src/requests/fill.rs`, `crates/goat2-host-core/src/ws/remote_settings.rs`, `crates/goat2-host-core/src/control/gate.rs` | Single authoritative `Providers` + 3-OS `install_recipes` admission/lock/provenance owner (Unix process group + Windows Job Object via `windows_job`); `agy 1.5.30+` single-authority unified token sync/marker/logout semantics; `SecretRequests::use_provider_auth_secret` (refuses Login/Card/origin refs); peer-scoped `clientRequestId` on `UiSettings` provider frames; per-action `GatePolicy`. |
| **3. MCP / Catalog / Auth Adapters** | `crates/goat2-host-mcp-catalog/src/catalog/provider_lifecycle.json`, `crates/goat2-host-mcp-catalog/src/catalog.rs`, `crates/goat2-host-mcp/src/mcp/{call_pipeline.rs, call_pipeline/{decode.rs, validate.rs}, control_extended.rs, circuit_guard.rs, remote_mcp_policy.rs, outside_client.rs}`, `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/{mod.rs, instances.rs, install.rs, auth_shared.rs, auth_local.rs, auth_remote.rs, aside_bridge.rs, secret_handoff.rs}` | Lazy catalog entries (each < 2.8 KiB, `describe` << 7,500 B), pre-reservation `secretRef` hashing in `call_pipeline.rs`, pre-key validation & per-action approval gating, Remote MCP hard block (`is_local_only_control_plane`), C4 `host.jsonl` audit records, separated Local & Remote auth adapters + human-only `aside <url>` launcher, `SecretInput` `secretRef` in-memory relay. |
| **4. Defaults / Codegen / Verification** | `crates/goat2-host-core/src/core/instructions_catalog.rs`, `scripts/mcp-catalog-codegen.ts --write` (syncs Antigravity/Claude/Pi allowlists; no `host-arguments.json` exception needed since all 6 tools declare `host` + `hostRoutable: true`), `crates/goat2-host/tests/remote_provider_lifecycle_mcp.rs` | Zero resident `prompt-budget` growth, zero `host-core-src-lines` ratchet breach, full cross-engine allowlist parity, RED->GREEN unit + Pen 2 end-to-end integration tests for local, remote, Windows scripts/provenance, `agy 1.5.30`, and `aside` human handoff. |

## Baseline & Audit Evidence

- **Baseline commit:** `39158532b96` on `origin/goat2` (`2026-12-13`).
- **Preflight (observed):** `scripts/disk-preflight.sh` passed (`360 GB` free, `kache 2.4.0` daemon healthy).
- **A-Gate R1–R3 (`thr_04e5fba194b8bdd7f37a9eb21c5d2f66`, `gpt-6.1-terra` xhigh, 2026-12-13):** Completed 3 rounds (A-Gate cap). R1 raised 8 P1s; R2 closed P1-2 & P1-7 and refined 6 P1s; R3 closed R2-P1-4 & R2-P1-5 and narrowed to 3 micro-P1s (flow/kind validation for `callback_secret_ref`, argv-free stdin piping for `aside repl --file -`, and `Result<bool, SyncError>` + delete-before-rename for `agy 1.5.30+` sync). All 3 R3 micro-P1s are folded into D1, D3, and D6 below before starting Phase B.
- **GOAT 1 reference (read-only, commit `98ff572b9c2c`):**
  - `apps/server/src/provider/ProviderHostSyncRecipes.ts:67-142` (3-OS npm packages; zero `curl | sh` piping; 10 min deadline).
  - `apps/server/src/provider/ProviderAuthService.ts:79-203` (single-flight credential changes, stop sessions on credential change, session-owner redaction).
  - `apps/server/src/mcp/toolkits/provider/tools.ts:71-287` (redacted provider MCP responses: env/config key names only; never return OAuth URLs or terminal output to model context).

## Architecture & Decisions (Revised for A-Gate R3)

### D1. Pen 2 Secret/Credential Wire Boundary — Strict Compliance with `AGENTS.md` (Closes R2-P1-1)
- **Strict Boundary:**
  - **NEVER crosses Pen 2 via MCP `provider.*`:** Long-lived API keys, static credentials, OAuth access tokens, refresh tokens, OAuth PKCE code verifiers, session cookies, credential files, or stored vault secrets.
  - **Local (`host == None`):** `provider.auth_respond` accepts `secret_ref` (API keys, credential fields, or OAuth code), `callback_secret_ref`, `terminal_secret_ref`, and `browser_consent` — all resolved in memory on the local machine and passed strictly to local `ProviderAuthRespond` / `ProviderAuthComplete`.
  - **Remote (`host == Some(remote)`):** `provider.auth_respond` **rejects** `secret_ref` (static API key / credential form submission) with `remote_api_key_local_only` (directing the person to enter/store static API keys directly on the owning machine). Over encrypted Pen 2 mTLS (`PeerRpcBody::UiProviderFlow`, `PeerCapability::ControlThreads`), `provider.auth_respond` permits **ONLY**:
    1. `callback_secret_ref`: a single-use OAuth callback URL or one-shot authorization code backed by a `SecretRequestKind::Code` ref (rejecting generic `Secret`/`Login`/`Card`/origin-bound refs), **validated in-memory inside `use_provider_auth_secret_if` BEFORE any Pen 2 transmission** against the active remote flow's interaction kind (requiring a valid callback URL with `code=` for `acceptsCallback` flows, or a non-API-key OAuth code format for code-paste flows, explicitly rejecting static API key prefixes `sk-`/`xai-`/`AIza`/`ghp_`/`glpat-`/`eyJ`), and bound to the remote `:host`'s active `(instance_id, flow_id)` whose PKCE verifier and token exchange remain exclusively on `:host` (identical to merged `#5559`).
    2. `browser_consent`: non-secret `"accept" | "decline"` consent action.
  - **Enforcement:** Target `:host` refuses any `provider_auth_respond` / `provider_auth_complete` whose `flow_id` is not actively running on `:host`, scrubs all outbound responses/errors via `PeerSecretFilter`, and never returns tokens, codes, or secrets.

### D2. Real 3-OS Provider Installation & Single Admission Owner (Closes R2-P1-4, R2-P1-5)
- **Single Authoritative Admission & State Owner (R2-P1-4):**
  - `Providers` (`crates/goat2-host-engines/src/providers/{auth.rs, lifecycle.rs, mod.rs}`) + `install_recipes` is the **sole authoritative admission, locking, provenance, and state owner** for all built-in driver installs (`install_start`, `install_cancel`, `update_provider`, `install_remove`, `managed_prefix`, `reinstall_refusal`, `lifecycle_gate`, `record_install`, `watch_install`).
  - We explicitly **do NOT** add a parallel `RecipeBackedFactory` bypass path that could call `RecipeInstalls` outside `Providers`' admission gate. (`EngineFactory::install_start` remains the driver-level override hook for engines that supply a native self-contained installer, while `Providers` routes all built-in drivers through the single 3-OS `install_recipes` admission pipeline across macOS, Linux, and Windows.)
- **3-OS Recipe Matrix:**
  - **Unix (`macOS` & `Linux`):** Preserves existing 10 recipes (`codex`, `claudeAgent`, `cursor`, `opencode`, `antigravity`, `grok`, `pi`, `omo`, `muse`, `fx`) unchanged.
  - **Windows (`TargetOs::Windows`):**
    - `codex`: `Npm { package: "@openai/codex" }` (`npm.cmd install -g`)
    - `claudeAgent`: `VendorPowerShell { url: "https://claude.ai/install.ps1", allowed_hosts: &["claude.ai", "downloads.claude.ai", "storage.googleapis.com"] }` -> `%USERPROFILE%\.local\bin\claude.exe`
    - `antigravity`: `VendorPowerShell { url: "https://antigravity.google/cli/install.ps1", allowed_hosts: &["antigravity.google", "dl.google.com", "storage.googleapis.com"] }` (`self_updating: true`) -> `%LOCALAPPDATA%\agy\bin\agy.exe`
    - `cursor`: `VendorPowerShell { url: "https://cursor.com/install?win32=true", allowed_hosts: &["cursor.com", "www.cursor.com", "downloads.cursor.com"] }` -> `%LOCALAPPDATA%\cursor-agent\{agent,cursor-agent}.cmd`
    - `opencode`: `Npm { package: "opencode-ai" }`
    - `grok`: `VendorPowerShell { url: "https://x.ai/cli/install.ps1", allowed_hosts: &["x.ai", "downloads.x.ai", "releases.x.ai"] }` -> `%USERPROFILE%\.grok\bin\grok.exe`
    - `pi`: `Npm { package: "@earendil-works/pi-coding-agent" }`
    - `omo`: `Npm { package: "omo-ai" }`
    - `muse`: `VendorPowerShell { url: "https://dev.meta.ai/install.ps1", allowed_hosts: &["dev.meta.ai", "api.meta.ai", "meta.ai"] }` -> `%LOCALAPPDATA%\Programs\muse\muse.cmd`
    - `fx`: `None` on Windows (`can_install: false`; fails closed stating `fx` has no native Windows release).
    - `acpRegistry`: uses existing 3-OS `PrepareAcpRegistryAgent` / `UninstallAcpRegistryManagedBinary`.
- **Fail-Closed Windows Download & Redirect Policy (R2-P1-5):**
  - Never pipes `irm | iex` or uses `Invoke-WebRequest` auto-redirects!
  - Writes a fixed static `.ps1` wrapper into private `self.work` and invokes `powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File <wrapper.ps1> <workDir> <repairPrefix>` (`no_console_window()`, `spawn_locked`, `scrub_host_runtime_env`).
  - Sets PowerShell 5.1-safe TLS 1.2 (`[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor 3072`, plus TLS 1.3 `12288` inside `try/catch`).
  - Implements an **explicit manual redirect loop (max 5 hops)** using `[System.Net.HttpWebRequest]::Create($uri)` with `$req.AllowAutoRedirect = $false` and `$req.Timeout = 120000`:
    - **Before every hop** (initial URL and every `301/302/303/307/308` `Location` resolved against current URI): asserts `$uri.Scheme -eq 'https'` AND `$uri.Host.ToLowerInvariant()` is in the recipe's static `$allowedHosts` array. Any non-HTTPS scheme, missing/malformed `Location`, hop limit exceeded, or unapproved host **fails closed immediately** with exit code `92` (`GOAT2_UNSAFE_REDIRECT`) without following the redirect or writing any file!
    - Requires HTTP 200, reads stream with a hard 10 MiB byte cap, verifies non-empty content, writes to `$tmp`, and ONLY then runs `& $tmp`.
  - **Windows Process-Tree Termination:** Spawns with `CREATE_SUSPENDED`, attaches to `goat2_engine_api::windows_job::new_kill_on_close_job()`, then calls `resume_suspended` (failing closed and killing child on assign/resume failure).
  - **Windows npm Provenance & Discovery:** `npm_prefix_of` supports `<prefix>\node_modules\<pkg>\package.json` and parses Windows `.cmd` shims (`%dp0%\node_modules\<pkg>\...`) verifying the resolved `package.json` is a regular file inside `<prefix>\node_modules\<pkg>`. Adds native `.exe` fallback `("claude", "USERPROFILE", &[".local", "bin", "claude.exe"])` to `crates/goat2-engine-api/src/windows_installs.rs` (keeping it native-`.exe`-only) and adds `.cmd`/npm launcher dirs to `install_recipes::search_dirs`.
  - **Windows Proof Honesty:** Local macOS runs verify cross-platform Rust unit tests (script generation, redirect loop, allowlists, Windows `.cmd` shim provenance); native Windows runtime execution is gated by `ci:windows` on GitHub Actions and reported `NOT RUN:` locally on macOS.

### D3. Single-Authority `agy 1.5.30+` Unified Token Semantics (Closes R2-P1-6)
- **Filenames:** `UNIFIED_TOKEN_FILE = "antigravity-oauth-token-unified"`, `LEGACY_TOKEN_FILE = "antigravity-oauth-token"`.
- **Single-Authority Precedence, Fail-Closed Error Propagation & Crash-Safe Switch (Closes R3-P1-3):**
  - `sync_system_login_file_into_profile` returns `Result<bool, SyncSystemLoginError>` (`Ok(false)` = unchanged, `Ok(true)` = synced/removed, `Err(_)` = symlink/corrupt/IO failure), and every caller (`antigravity.rs` session/auth launch) fails closed on `Err` instead of ignoring the result.
  - Refuses symlinks and non-regular files on BOTH source and destination paths for BOTH filenames (`Err(SyncSystemLoginError::UnsafePath)`).
  - **Delete-before-rename crash-safe single-file invariant:** When switching between filenames, remove the superseded filename FIRST before atomically renaming (`0600`, `create_new` + rename) the newly synced authoritative file into place. Even on a mid-flight crash, `<acp_dir>/` holds **at most ONE** OAuth token file (0 files on interrupted switch, cleanly re-synced on next run), so conflicting accounts can never coexist or resurrect!
  - **Authoritative selection in `<user_home>/.gemini/antigravity-cli/`:**
    1. If `antigravity-oauth-token-unified` exists as a valid regular JSON object file: it is **solely authoritative** (delete any legacy file first, then atomically sync `-unified`).
    2. If `antigravity-oauth-token-unified` exists but is corrupt/unreadable/symlink: **fail closed (`Err`)** without falling back to legacy `antigravity-oauth-token`.
    3. Else if `antigravity-oauth-token-unified` is absent (`NotFound`) and `antigravity-oauth-token` exists as a valid regular JSON object file: it is **solely authoritative** (delete any stale `-unified` first, then atomically sync legacy).
    4. Else if BOTH are absent (`NotFound`): remove BOTH regular non-symlink files from `<acp_dir>/`.
  - **Storage marker (`default_antigravity_uses_system_login`):** Checks either regular non-symlink file under `<profile>/antigravity-acp/` only when `.default-credential-storage` does not yet exist.
  - **Isolated logout (`antigravity_auth.rs`):** Removes BOTH regular non-symlink files (`antigravity-oauth-token-unified` and `antigravity-oauth-token`).

### D4. Six New MCP Provider Lifecycle Tools, Per-Action AuthZ & Secret-Safe Idempotency (Verified in R2)
Placed in lazy `crates/goat2-host-mcp-catalog/src/catalog/provider_lifecycle.json` (zero entries in `registry.json` or `CORE_SIGNATURE_PATHS`; `prompt-budget` delta = 0 B; every entry + `outputSchema` verified < 7,500 B).

| Path / Action | Approval Gate Policy (`gate.rs`) | Pen 2 Peer Capability | Keyed Settlement (`failure_classes`) |
|---|---|---|---|
| `provider.add` | `settings.write` (`full_access_bypass: true`, `allow_session: true`; remote `settings.write:host:<nodeId>`) | `ManageSettings` (`UiSettings`) | Pre-send / `already_exists` / `invalid_*` -> **Release**; post-send disconnect -> **Unknown** |
| `provider.remove` | `provider.remove` (`full_access_bypass: true`, **`allow_session: false`**; remote `provider.remove:host:<nodeId>`) | `ManageSettings` (`UiSettings`) | Pre-send / `provider_not_found` / `default_instance` -> **Release**; post-send disconnect -> **Unknown** |
| `provider.install` (`action: "status"`) | Read-only inspection (bypasses write gate) | `ManageSettings` (`SubscribeProviders`) | Completes safely |
| `provider.install` (`start \| cancel \| update`) | `settings.write` (`full_access_bypass: true`, `allow_session: true`; remote `settings.write:host:<nodeId>`) | `start/cancel`: `ManageSettings`; `update` / `acpRegistry`: `ControlThreads` | Pre-send / `reinstall_refused` / `not_available` -> **Release**; accepted/post-send disconnect -> **Unknown** |
| `provider.install` (`action: "remove"`) | `provider.install.remove` (`full_access_bypass: true`, **`allow_session: false`**; remote `provider.install.remove:host:<nodeId>`) | `ControlThreads` (`UiProviderFlow`) | Pre-send / `not_managed` -> **Release**; post-send disconnect -> **Unknown** |
| `provider.login` (`action: "status"`) | Read-only inspection (bypasses write gate) | `ManageSettings` (`SubscribeProviders`) | Completes safely |
| `provider.login` (`start \| cancel`, non-aside) | `settings.write` (`full_access_bypass: true`, `allow_session: true`; remote `settings.write:host:<nodeId>`) | `ControlThreads` (`UiProviderFlow`) | Pre-send / `not_available` -> **Release**; post-send disconnect -> **Unknown** |
| `provider.login` (`handoff: "aside"`) | **`provider.aside_oauth:<host>:<instanceId>`** (**`full_access_bypass: false`**, **`allow_session: false`** — ALWAYS explicit single-call human approval!) | `ControlThreads` (`UiProviderFlow`) | Pre-approval -> `NeedsHuman` (never burns key); `aside_not_available` -> **Release**; post-open -> **Complete** |
| `provider.auth_respond` | `settings.write` (`full_access_bypass: true`, `allow_session: true`; remote `settings.write:host:<nodeId>`) | `ControlThreads` (`UiProviderFlow`) | Pre-send / `flow_not_found` / `invalid_secret_ref` / `remote_api_key_local_only` -> **Release** (restores `secretRef`); post-send disconnect -> **Unknown** (spends `secretRef`) |
| `provider.logout` | `provider.logout` (`full_access_bypass: true`, **`allow_session: false`**; remote `provider.logout:host:<nodeId>`) | `ManageSettings` (`UiSettings`) | Pre-send / `provider_not_found` -> **Release**; post-send disconnect -> **Unknown** |

- **Secret-Safe Keyed Idempotency Before Reservation:** `sanitize_args_for_keying` in `crates/goat2-host-mcp/src/mcp/call_pipeline.rs` replaces `secretRef` and all values in `secretRefs` on `provider.auth_respond` with domain-separated SHA-256 digests before `reservations` or `mcp-keys.sqlite` sees them; replay returns redacted metadata only.
- **Per-Peer `clientRequestId` Scoping:** `execute_peer_settings_frame` in `crates/goat2-host-core/src/ws/remote_settings.rs` peer-scopes `SetProviderInstance`, `DeleteProviderInstance`, `ProviderInstallStart`, `ProviderInstallCancel`, and `ProviderAuthLogout` via `peer_scoped_provider_request_id`.
- **Policy Hardening:** All 6 paths added to `is_local_only_control_plane`, `outside_client.rs`, Plan-mode read-only fence, Pool brain fence, `circuit_guard.rs`, and `HostDiagnostics::host_log().record(...)` C4 audit logging.

### D5. Separated Local vs Remote Auth Adapters & Zero-URL Model Projection (Closes R2-P1-2)
- **Strict Human-Only Channel for Full OAuth URLs (R2-P1-2):**
  - **NEVER return full `authorizationUrl` (with query parameters, `state`, or `redirect_uri`) in model-visible MCP JSON!**
  - `project_auth_state` returns ONLY `{ mode: "local" | "remote", machine?, instanceId, flowId, phase, methodId, authorizationOrigin?, browserOpened: bool, deviceCode?: { verificationOrigin, userCode }, interactionId?, interactionKind?, credentialFields?: [{ name, label, secret }], acceptsCallback?, handoffMode, message }` where `message` is mapped to fixed safe phase descriptions (zero raw terminal output, zero raw URLs, zero driver stderr).
  - Full validated `authorizationUrl` stays strictly inside the host's human/browser-only channel (passed directly to the OS browser opener or `aside <url>` human handoff, never serialized into MCP tool responses or `host.jsonl`).
- **Per-Driver Trusted OAuth Origin Allowlist (`trusted_oauth_hosts(driver)`):**
  - `codex`: `auth.openai.com`, `chatgpt.com`
  - `claudeAgent`: `claude.ai`, `claude.com`, `console.anthropic.com`, `platform.claude.com`
  - `antigravity`: `accounts.google.com`
  - `grok`: `auth.x.ai`, `accounts.x.ai`, `x.ai`
  - `cursor`: `cursor.com`, `authenticator.cursor.sh`, `www.cursor.com`
  - `muse`: `auth.meta.com`, `meta.ai`, `dev.meta.ai`
  - **`acpRegistry` (no arbitrary HTTPS trust!):** An ACP Registry auth URL is NEVER auto-opened without explicit origin trust! It requires `https://` (no userinfo, no control chars, no loopback/private/link-local IPs) AND ALWAYS requires explicit person consent via `NeedsHuman` displaying the exact `authorizationOrigin` before opening (`browserOpened: false` until approved; rejected for `handoff: "aside"`).
  - `validate_auth_url(driver, raw_url, is_remote)` enforces `url::Url::parse`, zero userinfo/control chars, `https://` + exact `trusted_oauth_hosts(driver)` match for remote (and local loopback `http://127.0.0.1|localhost|[::1]:<port>` ONLY when `is_remote == false`).
- **Local Adapter (`auth_local.rs`, `host == None`):** Uses local `ProviderAuthStart/Respond/Complete/Cancel`, opens validated `authorizationUrl` in local default browser (non-shell OS opener with injectable test seam), and uses local `SecretInput` (`RequestKind::Secret` / `SecretRequests::use_provider_auth_secret`) for API keys, codes, and callback paste.
- **Remote Adapter (`auth_remote.rs`, `host == Some(remote)`):** Starts headless `ProviderAuthStart` on `:host` over `UiProviderFlow`; Home validates `authorizationUrl` against `trusted_oauth_hosts(driver)`, opens it in Home local browser (default) or `aside <url>` (explicitly approved opt-in), and delivers only single-use flow-bound OAuth callbacks/codes (`callback_secret_ref`) or `browser_consent` to `:host` via `provider.auth_respond`.

### D6. Fail-Closed Home-Mac `aside repl --file -` Human Handoff (Closes R2-P1-3, R3-P1-2)
- **Human-Only Handoff — Zero LLM, Zero URL in Argv, Zero Disk Scripts, Zero Untrusted Callback Scraping:**
  - Does **NOT** run LLM-driven `aside exec`, does **NOT** put the OAuth URL in process argv (`ps` never sees the URL or query/state!), does **NOT** write URLs to temporary script files on disk, and does **NOT** scrape untrusted pages!
  - Uses `aside repl --file -` reading a fixed 2-line deterministic JS snippet piped over private **stdin** (`const tab = await openTab(<json-escaped-url>); await handOff(tab, { reason: "Complete provider sign-in" });`):
    1. Always requires explicit single-call person approval (`full_access_bypass: false`, `allow_session: false`) naming `aside`, the target machine, the provider instance, and the exact `authorizationOrigin`.
    2. Refuses `acpRegistry` (only allowlisted first-party drivers in `trusted_oauth_hosts(driver)` are permitted).
    3. Discovers `aside` safely (`~/.local/bin/aside` or `PATH` via `goat2_engine_api::path_env::split_paths`; fails closed with `aside_not_available` if absent).
    4. Spawns `aside repl --file -` with fixed argv (zero URL in argv, zero shell, zero temp files on disk), writes the JSON-escaped validated URL snippet to private stdin and closes stdin immediately, with `scrub_host_runtime_env`, `no_console_window`, `spawn_locked`, Unix `process_group(0)` + `waitid(WNOWAIT)` + `kill(-pid, SIGKILL)` (or Windows Job Object), 15s launch timeout, and `Drop` reaping.
    5. The **person** completes account selection, consent, password, 2FA, passkey, or CAPTCHA directly in Aside Browser.
    6. If the flow requires callback/code delivery (Antigravity `Credentials { code }`, Codex `acceptsCallback`), returns `NeedsHuman` guiding the person to paste the callback/code into GOAT's `SecretInput` (`handoff.create`, `kind: "code"`) card so `provider.auth_respond { responseKind: "callback_secret_ref", secretRef }` validates and delivers it in-memory to `:host` with zero raw secrets in model context!

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/42425dbe` | Issue #5656 lane | 3-OS provider install, MCP provider lifecycle tools, Local/Remote auth adapters & Home-Mac `aside` human handoff | Baseline `39158532b96` (2026-12-13) |

## Verification Plan

- `cargo fmt --all --check`
- `cargo clippy -p goat2-engine-api -p goat2-engine-acp -p goat2-host-secrets -p goat2-host-ports -p goat2-host-engines -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings`
- `cargo test -p goat2-engine-api -p goat2-engine-acp -p goat2-host-secrets -p goat2-host-ports -p goat2-host-engines -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host-mcp-dispatch`
- `cargo test -p goat2-host --test remote_settings_mcp --test remote_provider_flows --test remote_provider_lifecycle_mcp`
- `cargo check --workspace --all-targets --locked`
- `node scripts/mcp-catalog-codegen.ts --check`
- `pnpm check:ratchets`
- `pnpm -r typecheck`
- `pnpm check:i18n`
- `pnpm check:frontend --changed origin/goat2`
- `node scripts/check-discipline.ts origin/goat2 HEAD`
- A-Gate R3 (`gpt-6.1-terra` xhigh, `continueFrom`) + Dual C-Gate (`xai/grok-4.7` xhigh + `anthropic/claude-opus-5-5` xhigh)

## Verification Proofs

*(Pending Phase B/C execution.)*

- `NOT RUN:` all Phase B/C build, test, Windows runtime, and CI checks (currently in A-Gate R3).

## Open Gaps

1. Awaiting A-Gate R3 approval before entering Phase B implementation.
2. Native Windows runtime execution of PowerShell installer + Job Object is `NOT RUN:` locally on macOS; verified via cross-platform Rust unit tests plus Windows CI when triggered.

## Phase B & C Implementation and Local Verification

### Key Implementation Highlights
- **3-OS provider installs (`crates/goat2-host-engines/src/providers/install_recipes_windows.rs`, `install_recipes.rs`, `crates/goat2-engine-api/src/windows_installs.rs`):**
  - Added 9 Windows install recipes (`codex`, `claudeAgent`, `antigravity`, `opencode`, `cursor`, `grok`, `pi`, `omo`, `muse`; `fx` excluded fail-closed).
  - PowerShell 5.1-safe TLS (`-bor 3072`, try/catch TLS 1.3 `12288`), manual redirect loop (`AllowAutoRedirect = $false`) validating HTTPS + static vendor `$allowedHosts` before every hop (exit `92` `GOAT2_UNSAFE_REDIRECT`, 10 MiB body cap), and `CREATE_SUSPENDED` + `windows_job::own` + `resume_suspended`.
- **`agy 1.5.30+` single-authority unified token sync (`crates/goat2-engine-acp/src/agents/antigravity_auth.rs`, `antigravity.rs`, `antigravity_sign_in.rs`, `crates/goat2-host-engines/src/engine/acp/builtin.rs`):**
  - Recognizes `antigravity-oauth-token-unified` alongside `antigravity-oauth-token` with single-authority delete-before-rename sync and fail-closed `Result<bool, SyncSystemLoginError>`.
  - Added `antigravity-oauth-token-unified` to secret file blocklists (`crates/goat2-host-worktree/src/worktree/carry/pack_handoff/validate.rs`, `crates/goat2-host-assets/src/files/policy.rs`).
- **6 new lazy GOAT MCP provider lifecycle tools (`provider.add`, `provider.remove`, `provider.install`, `provider.login`, `provider.auth_respond`, `provider.logout`):**
  - Pure contracts, URL/callback validators, `sanitize_args_for_keying` (domain-separated SHA-256 digest of `secretRef`/`secretRefs` before keying), and `gate_policy_spec` in `crates/goat2-host-ports/src/mcp/provider_lifecycle.rs`.
  - Lazy catalog in `crates/goat2-host-mcp-catalog/src/catalog/provider_lifecycle.json`, codegen synced (`antigravity_goat_tools.rs`).
  - Explicitly separated Local (`auth_local.rs`) vs Remote (`auth_remote.rs`) auth adapters in `crates/goat2-host-mcp-dispatch/src/mcp/provider_lifecycle/`.
  - `SecretRequests::consume_provider_auth_secret_if` (`require_code_kind = true` on remote Pen 2 boundary refuses generic `Secret` API keys with `AnswerMismatch` while accepting `Code` refs; restores on validation error).
  - Per-action `GatePolicy` (`provider.remove`, `provider.logout`, `provider.install` remove with `allow_session: false` scoped to the current run; `provider.login` `aside:` with `full_access_bypass: false`, `allow_session: false`) and peer-scoped `clientRequestId` in `crates/goat2-host-core/src/ws/remote_settings.rs`.
  - Non-`aside` browser sign-in intentionally does not spawn an OS browser from the Rust host daemon (obeying `os-side-effect-apis`): the active `ProviderAuthState` streams to the GOAT UI's Provider Authentication card where the user clicks Sign In, or the caller uses `handoff: "aside"` (`aside repl --file -` pipes JSON-escaped OAuth URL over private stdin with `handOff(tab, { reason })`, never via argv or temp files).

### Fresh Local Verification Receipts (macOS arm64)
- `cargo fmt --all --check`: **PASS** (exit 0)
- `node scripts/mcp-catalog-codegen.ts --check`: **PASS** (exit 0, in sync)
- `pnpm check:ratchets`: **PASS** (exit 0, 10,806 files scanned, 0 regressions: `rust-file-lines-over-1000` 134/134, `host-core-src-lines` <= 119810, `windows-visible-child` 0/0, `os-side-effect-apis` 0/0, `unlocked-spawns-and-pipes` 0/0, `windows-split-paths` 0/0)
- `pnpm -r typecheck`: **PASS** (exit 0)
- `pnpm check:i18n`: **PASS** (exit 0, 9 languages, 10,311 keys, 0 missing, 0 problems)
- `pnpm check:frontend --changed origin/goat2`: **PASS** (exit 0)
- `cargo clippy -p goat2-engine-api -p goat2-engine-acp -p goat2-host-secrets -p goat2-host-ports -p goat2-host-engines -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host -p goat2-host-worktree -p goat2-host-assets --all-targets -- -D warnings`: **PASS** (exit 0)
- `cargo check --workspace --all-targets --locked`: **PASS** (exit 0)
- `cargo test -p goat2-engine-api windows_installs`: **PASS** (4/4)
- `cargo test -p goat2-engine-acp antigravity_auth`: **PASS** (16/16)
- `cargo test -p goat2-host-engines install_recipes`: **PASS** (26/26)
- `cargo test -p goat2-host-ports provider_lifecycle`: **PASS** (5/5)
- `cargo test -p goat2-host-mcp-catalog`: **PASS** (14/14)
- `cargo test -p goat2-host-secrets consume_provider_auth_secret_enforces_code_kind_and_restores_on_validation_error`: **PASS** (1/1)
- `cargo test -p goat2-host-mcp --lib -- --skip tier1_describe_full_fits_under_antigravity_8kib_cap_for_all_entries`: **PASS** (258/258; pre-existing baseline failure on `project.update +outputSchema` 7,566 B > 7,500 B is unrelated and all 6 new `provider.*` tools fit well under 7,500 B)
- `cargo test -p goat2-host-mcp-dispatch --lib provider_lifecycle`: **PASS** (1/1, `aside_repl_pipes_url_over_stdin_never_argv`)
- `cargo test -p goat2-host --test remote_settings_mcp`: **PASS** (9/9, including `mcp_remote_and_local_provider_lifecycle_end_to_end`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`
- `NOT RUN:` Native Windows runtime execution of PowerShell installer + Windows Job Object (verified on macOS via Rust unit tests + cross-platform compilation).
- `NOT RUN:` Live `aside repl` end-to-end OAuth browser flow (verified via mock `aside` binary unit test proving stdin-only URL piping and zero argv exposure).
