# 2026-12-21 — P1 Upgrades: `ui_request` Interactive Bridge, Dynamic Mid-Tool MCP OAuth Challenge Handling, `IsolatedGitIndex`, and Destructive Delete Safety Guard

- **Branch:** `feat/ade-ui-request-dynamic-mcp-oauth-and-git-index-iso` (off `origin/goat2` `64ab4253c`)
- **Work Class:** **C4** (Security, Auth, Interactive Control Boundary, Destructive Delete Path Safety)
- **Discipline:** `$cxc-loop` P → A → B → C → D, strict clean-room, zero UI changes, `crates/goat2-host/` untouched (`+0L`), zero new Cargo dependencies, zero production `unwrap()`/`expect()`.

---

## Summary of Changes

### Item 1A: Fail-Closed `ui_request` Interactive Bridge

- **Policy Seam (`crates/goat2-engine-api/src/lib/factory.rs`, `crates/goat2-host-engines/src/providers/policy.rs`, `crates/goat2-host-kit/src/presence_registry.rs`, `crates/goat2-host-core/src/core/host_adapters.rs`, `crates/goat2-host-core/src/core/host_open.rs`):**
  - Added `InteractiveUiEligibility` (`Allowed`, `UnknownThread`, `NonOwnerThread`, `RestrictedOrExternal`, `Headless`), `InteractiveUiPolicy`, and defaulted `EngineFactory::set_interactive_ui_policy`.
  - Installed `HostInteractiveUiPolicy` at host startup beside `SignInValues` (+0 new `Inner` fields). Eligibility requires ALL of: verified thread card, `ThreadKind::User`, no parent/launcher/bot/side-chat ownership, `BoardTrustPartition::Personal`, full `PERSONAL_CAPABILITIES`, and a live interactive client in `PresenceRegistry` (`has_live_client()` — explicitly NOT `cards_tx.receiver_count()`, which is always non-zero due to internal background subscribers).
- **Interactive Bridge (`crates/goat2-engine-claude/src/engine/ui_request.rs`, `engine.rs`, `factory.rs`, `inner_control.rs`, `inner_process.rs`, `session.rs`):**
  - Replaced the hardcoded `"ui_request"` `{"action":"cancel"}` stub with `Inner::on_ui_request`.
  - Fails closed with an explicit typed decline (`{"action":"decline","error":...,"reason":...}`) and zero `RequestOpened` events for: `bot_api_confined`, `strict_mcp_only_tools`, empty/duplicate request IDs, absent/denying `InteractiveUiPolicy`, no active turn, pending cap (`MAX_PENDING_UI_REQUESTS = 8`), unsupported kinds, invalid payloads, or unsafe handoff URLs (rejects `javascript:`, `file:`, non-loopback `http://`, userinfo, fragments).
  - Bridges eligible owner prompts (`confirm`/`dialog`/`approval`/`handoff` → `ApprovalRequest`; `input`/`select`/`choice`/`form` → `UserInputRequest` with `restart_message_eligible: Some(false)`), sanitizing control characters, capping fields/options (`<= 20`), redacting secrets, and enforcing a bounded timeout (`<= 120s`, default `60s`) with RAII `AbortOnDrop` cleanup across answer, cancel, turn end, and process exit.

### Item 1B: Dynamic Mid-Tool MCP OAuth Challenge Handling

- **Challenge Parser & Metadata URL Guard (`crates/goat2-host-mcp/src/oauth/challenge.rs`):**
  - Implemented linear-time RFC 6750 / RFC 9728 `WWW-Authenticate` `Bearer` challenge parsing across all `WWW-Authenticate` response headers and multiple comma-separated auth schemes (UTF-8 char-boundary safe, bounded length, quoted-string unescaping, control-char stripping, `goat2_secret_redaction::redact_text` on `error_description`/`realm`).
  - Enforced strict `resource_metadata` URL validation: permits `https://` public hosts and loopback (`127.0.0.1`, `[::1]`, `localhost`) strictly when `EndpointPolicy::allow_loopback` is true; rejects private RFC1918/CGNAT/ULA, link-local/cloud metadata (`169.254.169.254`, `fe80::/10`), IPv4-mapped/translated private/forbidden IPs, `.local`/`.internal`/`.home.arpa`, non-loopback `http://`, non-HTTP schemes, userinfo, and fragments.
  - Added typed `McpOAuthChallenge` and `McpOAuthReauthAction` (`kind: "mcp_oauth_reauth"`, `server`, `accountId`, `error`, `resourceMetadata`, `requiredScopes`, `retryAfterAuth: true`) plus bounded `PendingChallengeStore` (128 entries, 15m TTL) keyed by `oauth_storage_key(server, account_id)` and bound to `server_url`.
- **Gateway & OAuth Flow Integration (`crates/goat2-host-mcp/src/oauth/gateway.rs`, `flow.rs`, `discovery.rs`, `records.rs`, `mod.rs`):**
  - Intercepts upstream HTTP `401` and RFC 6750 §3.1 HTTP `403` (`error="insufficient_scope"`) while leaving non-OAuth `403` responses untouched.
  - Skips futile token refreshes on `insufficient_scope`, preserves lower-privilege session state (`Connected`) while recording the stepped-up challenge, attaches `Cache-Control: no-store`, and omits `mcp_oauth_reauth` action on `write_auth_retry_required` where refresh succeeded.
  - `begin_login` merges active challenge `resource_metadata` (via `discovery::discover_with_hint`, still verified by DNS-pinned `NetGuard`) and unions stepped-up scopes with prior same-resource scopes (re-registering DCR if scopes widen). `complete_login`, `revoke`, `revoke_account`, and `retire_stale_locked` clear stale challenges so subsequent tool retries on the existing gateway token succeed immediately.

### Item 2A: Non-Destructive Temporary `GIT_INDEX_FILE` Copy Isolation

- **`IsolatedGitIndex` (`crates/goat2-host-worktree/src/worktree/isolated_index.rs`):**
  - Resolves `.git` directory or linked worktree `.git` `gitdir:` pointer safely (rejecting symlinked `.git`, control chars, oversized pointer files, and symlinked `.git/index` via `O_NOFOLLOW`).
  - Copies `.git/index` into a private `0600` file inside a private `0700` temp directory, preserving mtime from the open file descriptor (`fstat`, no stat-vs-copy TOCTOU), handling unborn repos cleanly without creating a 0-byte index, exposing `GIT_INDEX_FILE=<plain temp path>`, and removing temp index, `.lock`, and directory on `Drop`.
- **Wired Consumers:**
  - `crates/goat2-host-worktree/src/worktree/restore_core/verify.rs`: isolates both staged-index `write-tree` (run FIRST on the unmutated copy) and working-tree `add -A` + `write-tree`.
  - `crates/goat2-host-worktree/src/worktree/cleanup_core.rs` (`local_changes`) and `crates/goat2-host-worktree/src/worktree/removal.rs` (`prepare`): isolate read-only `git status` and `git ls-files` probes via `IsolatedGitIndex::for_repo_async` (fail-closed on isolation errors).

### Item 2B: Destructive Delete Path Safety Validator & Bounded Traversal Guard

- **`safe_delete` (`crates/goat2-host-kit/src/safe_delete.rs`):**
  - Implements `validate_safe_delete_path_with_home`, `validate_safe_delete_target`, and non-recursive iterative `safe_remove_dir_all` with `MAX_DELETE_TRAVERSAL_DEPTH = 200`.
  - Fail-closed rejects empty/relative/control-char/`..` paths; `/`, Windows drive roots (`C:\`, `\\?\C:\`, `\\.\C:\`, `\\.\GLOBALROOT\...`), UNC share roots, WSL `/mnt/<drive>`; `$HOME`/`USERPROFILE` and ancestors, `/root`, `/home/<u?>`, `/Users/<u?>`, `C:\Users\<u?>`, WSL `/mnt/<drive>/Users/<u?>`; system roots (`/etc`, `/usr`, `/System`, `/bin`, `/sbin`, `/lib*`, `/boot`, `/dev`, `/proc`, `/sys`, `/run`, `/var`, `/tmp`, `/private`, `/Library`, `/Applications`, `/Volumes`, `/Volumes/<disk>`, `/mnt`, `C:\Windows`, `C:\Program Files*`, `C:\ProgramData`, and WSL equivalents); top-level symlinks, intermediate symlink escapes under or pointing into `allowed_root`, targets equal to or outside `allowed_root`, depth `> 200` levels, and ancestor `(dev, ino)` / `ELOOP` loops.
  - Handles read-only files/directories (`0444`/`0555`) cleanly and unlinks internal symlinks without following them.
- **Wired Consumers:**
  - `crates/goat2-host-worktree/src/worktree/cleanup_fs.rs` (`expire_trash`), `crates/goat2-host-worktree/src/worktree/removal.rs` (`finish_in_trash` with `Some(&input.trash_root)`), and `crates/goat2-host-worktree/src/worktree/build_artifacts.rs`.

---

## Independent Audits (P → A → B → C → D)

- **A-Gate Pre-Build Review (`PASS_WITH_CONDITIONS`):**
  - Resolved P0 headless bug (switched from `cards_tx.receiver_count()` to `PresenceRegistry::has_live_client()`), P1 `EngineEvent::RequestClosed` signature stability, P1 RAII `AbortOnDrop` timer cleanup across all 4 pending removal sites, P1 HTTP 403 `insufficient_scope` + `get_all(WWW_AUTHENTICATE)` + multi-account/URL binding, P1 `restore_core/verify.rs` staged `write-tree` ordering + `spawn_blocking` + `fstat` mtime, and P1 macOS `/private/tmp` + explicit `trash_root` + read-only pack deletion.
- **C-Gate Post-Build Review Round 1 (`FAIL`: 0 P0, 2 P1, 3 P2) → Round 2 (`PASS`: 0 P0, 0 P1, 0 P2):**
  - Fixed P1 #1 (UTF-8 char-boundary advance in `parse_bearer_challenge` + multi-byte regression tests).
  - Fixed P1 #2 (fail-closed anchor resolution in `check_no_intermediate_symlinks` rejecting internal intermediate symlinks and external symlinks pointing into `allowed_root` + regression tests).
  - Fixed P2 #1 (`ui_request` `"form"` sanitization & option/field caps), P2 #2 (omitting `mcp_oauth_reauth` action on `write_auth_retry_required`), and P2 #3 (`\\.\` / `GLOBALROOT` and case-insensitive macOS roots).

---

## Verification Evidence

- `cargo test --locked -p goat2-engine-claude --lib ui_request` → **5 passed, 0 failed**
- `cargo test --locked -p goat2-engine-claude --lib confined_session_declines` → **1 passed, 0 failed**
- `cargo test --locked -p goat2-host-kit --lib safe_delete` → **3 passed, 0 failed**
- `cargo test --locked -p goat2-host-worktree --lib isolated_index` → **2 passed, 0 failed**
- `cargo test --locked -p goat2-host-worktree --lib worktree::tests::removes_worktrees_as_v1` → **1 passed, 0 failed**
- `cargo test --locked -p goat2-host-worktree --lib worktree::build_artifacts::tests` → **7 passed, 0 failed**
- `cargo test --locked -p goat2-host-mcp --lib oauth::tests::challenge` → **4 passed, 0 failed**
- `cargo test --locked -p goat2-host-mcp --lib oauth::tests::lifecycle` → **4 passed, 0 failed**
- `cargo test --locked -p goat2-host-mcp --lib oauth::discovery::tests` → **3 passed, 0 failed**
- `cargo test --locked -p goat2-host-core --lib host_interactive_ui_policy_enforces_owner_headless_and_external_boundaries` → **1 passed, 0 failed**
- `cargo clippy --locked -p goat2-engine-api -p goat2-engine-claude -p goat2-host-kit -p goat2-host-worktree -p goat2-host-engines -p goat2-host-mcp -p goat2-host-core --all-targets -- -D warnings` → **PASS (0 warnings)**
- `cargo fmt --check` → **PASS**
- `pnpm check:ratchets` → **PASS** (`host-core-src-lines`: `91490 / 91495`, `rust-file-lines-over-1000`: `133 / 134`, `goat2-host-src-lines`: `14326 / 14339` with `+0L` diff in `crates/goat2-host/`, `host-core-inner-fields`: `50 / 50`, `host-core-internal-deps`: `34 / 34`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` → **PASS (`discipline: 0 finding(s)`)**
- `NOT RUN:` Whole-workspace `cargo test --workspace` sweep (intentionally excluded per focused local testing rule; CI covers full matrix).
