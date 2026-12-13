# Part 9 (01): Sandbox Credential Masking, Secret & Egress Hardening

## Goal

Implement and vertically wire the Part 9 (`01-sandbox-secret-and-egress-hardening`) security controls across `goat2-sandbox`, `goat2-engine-api`, `goat2-host-secrets`, `goat2-host-projects`, `goat2-host-channels`, `goat2-host-mcp`, and `apps/desktop` while keeping `crates/goat2-host-core/src/` net production lines `<= 0` (0 lines touched):

1. **Sandbox Credential Masking**:
   - `NetworkPolicy::ProxyOnly` (loopback proxy port and/or Unix domain socket) with fail-closed validation and OS-specific enforcement plans across macOS Seatbelt, Linux Landlock+Seccomp+Bubblewrap, and Windows.
   - macOS `seatbelt_credential_files`: explicit SBPL `(deny file-read* ...)` and `(deny file-write* ...)` rules emitted after allow rules (last-match-wins) for home/system credential stores, expanded with firmlinks and escaped safely.
   - Linux Bubblewrap `/proc/self/fd` fd-passing planner and payload serializer (`bwrap` `--args <fd>`, `--seccomp <fd>`, `--ro-bind-data <fd> <dest>`, `--tmpfs <cred_dir>`, `--unshare-net`, strict `fd >= 3` validation and `/proc/self/fd/<N>` formatting).
   - Windows JobObject + environment/credential isolation (`WindowsEnvIsolationPlan`, Windows loader/profiler and credential env scrubbing, Windows credential path masks, race-free `CREATE_SUSPENDED` JobObject attachment, and native Windows runtime isolation tests).
2. **Egress, Exec, Safety, OAuth & Desktop Hardening**:
   - `outbound_upload_guard`: shared secret/private-key/live-secret/sensitive-path exfiltration blocker wired into `goat2-host-secrets`, `goat2-host-mcp` (`call_pipeline`), and `goat2-host-channels` (Slack `slack.upload`, Discord multipart uploads, Telegram `sendDocument`/`sendPhoto`).
   - POSIX exec hijacking block: reject relative/empty/`..`/world-writable `PATH` entries and relative/traversal program paths in `goat2-engine-api::path_env::executable_folders`, `goat2-sandbox::exec_guard`, `goat2-sandbox-exec`, and `goat2-host-projects::sandbox`.
   - Immutable safety gate (`ImmutableSafetyGate`): monotonic-only, non-overridable security floor enforced in `goat2-sandbox` and `goat2-host-mcp` (`call_pipeline` + `tool_approval_policy`).
   - `mcp-oauth.sealed` encrypted token store (`SealedMcpOAuthStore` in `goat2-host-secrets`, re-exported in `goat2-host-mcp::oauth`): magic-header AES-256-GCM + HKDF-SHA256 domain-separated sealing, atomic `0600` / owner-only ACL writes, plaintext/key zeroization on drop, tamper detection, and synchronized integration with `McpOAuthTokenStore`.
   - Electron `EnableCookieEncryption` fuse/config alignment in `apps/desktop`: non-overridable fuse policy alignment (`electron-fuses-config.ts`), packaged-build runtime check rejecting insecure cookie-store downgrade switches (`--password-store=basic`, `--use-mock-keychain`) without calling OS-keychain APIs (`OS-KEYCHAIN` compliant), and unit tests.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `f5ffafa725111d90cf33121ff4f067734c7c0f59` (2026-12-13).

Observed in code at baseline:
- `crates/goat2-sandbox/src/policy.rs`: `NetworkPolicy` has only `Deny`, `LoopbackOnly`, `Allowlist`; no `ProxyOnly`, no `mask_credentials` / `masked_paths` / `block_exec_hijacking`, no `ImmutableSafetyGate`.
- `crates/goat2-sandbox/src/macos.rs`: `compile_seatbelt_profile` emits allow rules for `read_paths`/`write_paths`, with no explicit `(deny file-read* ...)` / `(deny file-write* ...)` credential-masking rules (`seatbelt_credential_files`).
- `crates/goat2-sandbox/src/linux.rs`: Landlock + Seccomp planner only; no Bubblewrap (`bwrap`) credential-masking planner or `/proc/self/fd` fd-passing helper.
- `crates/goat2-sandbox/src/windows.rs` & `crates/goat2-host-projects/src/sandbox.rs`: `build_windows_plan` lacks Windows environment/credential isolation; `prepare_sandboxed_std_command` on Windows does not call `cmd.env_clear()` or scrub host secrets; `TrackedScriptProcess` does not retain `WindowsJobGuard` on Windows.
- `crates/goat2-engine-api/src/path_env.rs`: `executable_folders` filters relative/empty `PATH` entries only on Windows (`#[cfg(windows)]`), leaving POSIX (`#[cfg(not(windows))]`) returning raw `split_paths` including `""`, `.`, and relative entries.
- `crates/goat2-host-channels/src/slack/tools_exec.rs`, `discord/rest.rs`, `telegram/bot_api.rs`, and `crates/goat2-host-mcp/src/mcp/call_pipeline.rs`: no shared `outbound_upload_guard` inspecting outbound file uploads for private keys, live secrets, or credential files before transmission.
- `crates/goat2-host-secrets/src/mcp_oauth_store.rs`: seals per-server `.bin` records and `mcp-oauth-index.bin` using raw key bytes without `zeroize` on plaintext/key buffers and without an encrypted `mcp-oauth.sealed` bundle store.
- `apps/desktop/scripts/electron-fuses-config.ts`: `EnableCookieEncryption` is already enabled (`true`), and `scripts/verify-electron-fuses.ts` / `scripts/release/audit-electron-fuses.ts` audit all 7 fuses, but `apps/desktop/src/` has no runtime alignment check rejecting `--password-store=basic` / `--use-mock-keychain` downgrade flags in packaged builds, and `standalone-node-security.test.ts` does not pin `EnableCookieEncryption` alignment.

## Plan

1. **Crate: `crates/goat2-sandbox` (Layer 0)**
   - Add `credentials.rs`: cross-platform credential masking targets (home-relative dirs & files across Unix/macOS/Windows) and `is_sensitive_credential_env_key`.
   - Add `exec_guard.rs`: POSIX exec hijacking guard (`validate_posix_exec_target`, `sanitize_posix_path_env`, rejecting empty/`.`/relative/`..` `PATH` segments, world-writable `PATH` directories on Unix, and relative/traversal program targets).
   - Add `safety_gate.rs`: `ImmutableSafetyGate` (sealed monotonic security floor, tamper-resistant `enforce_sandbox_policy`, `enforce_env_clean`, `check_bypass_attempt`, `ERR_IMMUTABLE_SAFETY_GATE_DENIED`).
   - Update `policy.rs`: add `NetworkPolicy::ProxyOnly { proxy_port, proxy_socket }`, `mask_credentials` (default `true`), `masked_paths`, `block_exec_hijacking` (default `true`); integrate `ImmutableSafetyGate` and credential/PATH scrubbing into `validate` and `scrub_environment`.
   - Update `macos.rs`: add `seatbelt_credential_files`, `compile_seatbelt_profile_for_homes`, emit `(deny file-read* ...)` / `(deny file-write* ...)` after allow rules, support `NetworkPolicy::ProxyOnly` (exact loopback port and/or UDS literal).
   - Update `linux.rs` + add `linux/bwrap.rs`: support `NetworkPolicy::ProxyOnly` (seccomp AF_UNIX-only for UDS proxy, or SOCK_STREAM + Landlock ABI v4 `CONNECT_TCP` for proxy port), add `BubblewrapPlan`, `proc_self_fd_path`, `encode_bwrap_args_fd`, `build_bwrap_plan_for_homes`, and Linux `memfd`/fd-passing materialization.
   - Update `windows.rs`: add `WindowsEnvIsolationPlan`, `scrub_windows_environment`, `is_dangerous_windows_env_key`, `windows_credential_paths`, `NetworkPolicy::ProxyOnly` support, `query_windows_job_limits`, and `spawn_isolated_windows_process` (`CREATE_SUSPENDED | CREATE_NO_WINDOW` -> `AssignProcessToJobObject` -> `ResumeThread`).
   - Update `src/bin/goat2-sandbox-exec.rs`: run `ImmutableSafetyGate` + `validate_posix_exec_target` before `exec`, support `--use-bwrap` on Linux.
   - Add cross-OS unit tests + native Windows integration test `crates/goat2-sandbox/tests/windows_isolation.rs`.
2. **Crate: `crates/goat2-engine-api`**
   - Update `path_env.rs`: add `posix_safe_executable_folders` filtering empty/relative/`..` `PATH` entries and wire it into `#[cfg(not(windows))] executable_folders`.
3. **Crate: `crates/goat2-host-projects` (Layer 3)**
   - Update `src/sandbox.rs` & `src/projects/scripts/mod.rs`: add `SandboxExecutionMode::EnforceProxyOnly { proxy_port }`, wire `validate_posix_exec_target` on Unix, wire `scrub_windows_environment` + `cmd.env_clear()` + `WindowsJobGuard` retention on Windows (keeping `build_workspace_policy` honest: fail-closed when full FS/network isolation is unavailable unless Job+Env isolation mode is explicitly configured, or supporting Windows Job+Env isolation cleanly — to be finalized with Dual A-Gate!).
4. **Crates: `crates/goat2-host-secrets` (Layer 2), `crates/goat2-host-channels` (Layer 2), `crates/goat2-host-mcp` (Layer 5)**
   - Add `crates/goat2-host-secrets/src/outbound_upload_guard.rs` (`check_outbound_upload_path`, `check_outbound_upload_bytes`, `check_outbound_upload_file`, `ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED`) using `goat2-secret-redaction` + private-key/PEM detectors + live-secret redaction + sensitive-path rules.
   - Add `crates/goat2-host-secrets/src/mcp_oauth_sealed.rs` (`SealedMcpOAuthStore`, `MCP_OAUTH_SEALED_FILENAME = "mcp-oauth.sealed"`, HKDF-SHA256 + AES-256-GCM + AAD + zeroization + atomic owner-only persistence) and integrate with `McpOAuthTokenStore` (updating `mcp-oauth.sealed` alongside saves/removals and zeroizing plaintext/key buffers in `mcp_oauth_store.rs`).
   - Wire `outbound_upload_guard` into `goat2-host-channels` (`slack/tools_exec.rs::upload`, `discord/rest.rs`, `telegram/bot_api.rs`) and `goat2-host-mcp` (`src/mcp/outbound_upload_guard.rs`, `src/mcp/call_pipeline.rs`).
   - Wire `ImmutableSafetyGate` into `goat2-host-mcp` (`src/mcp/safety_gate.rs`, `src/mcp/tool_approval_policy.rs`, `src/mcp/call_pipeline.rs`).
   - Re-export `mcp_oauth_sealed` from `goat2-host-mcp::oauth`.
5. **App: `apps/desktop`**
   - Add `apps/desktop/src/electron/cookieEncryptionPolicy.ts` + tests (`cookieEncryptionPolicy.test.ts`): align runtime config with `EnableCookieEncryption` fuse (`electron-fuses-config.ts`), reject `--password-store=basic` and `--use-mock-keychain` in packaged builds, wire into `apps/desktop/src/main.ts` before `whenReady`, and add alignment assertions in `apps/desktop/scripts/standalone-node-security.test.ts`.
   - Update `apps/desktop/scripts/electron-fuses-config.ts`: fail closed in `parseElectronFuseEnv` if any cookie-encryption disable env var is passed.

## Decisions

- **Dual A-Gate Review (antigravity / gemini-4-neon, high, full-access)**:
  - **Reviewer A1** (`thr_a40d78629d5493535d76658f4796b822`): 4 P0 + 4 P1 — all adopted:
    - **P0-1**: Bare Linux Landlock+Seccomp fails closed (`stage: "linux_network"`) for `ProxyOnly { proxy_port: Some(_), .. }`; supports `ProxyOnly { proxy_port: None, proxy_socket: Some(_) }` with seccomp `AF_UNIX` + `(args[1] & 0xf) == SOCK_STREAM`, denied `bind`/`listen`/`accept`/`accept4`/`sendto`/`sendmsg`/`sendmmsg`, and Landlock ABI >= 6 (`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`) or `bwrap --unshare-net`. Added `sendmmsg` (`307` x86_64, `269` aarch64) to `syscalls::network_syscalls`.
    - **P0-2**: `build_windows_plan` fails closed (`stage: "windows_network"`) for `ProxyOnly` (matching `LoopbackOnly` and `Allowlist`); `build_workspace_policy`/`validate_platform_plan` stay `PlatformUnsupported` on Windows for `Enforce`/`EnforceLoopback`/`EnforceProxyOnly`; Windows JobObject + env isolation exposed explicitly as `SandboxExecutionMode::WindowsJobEnv` (`job_env`) plus `prepare_sandboxed_std_command` env clearing and `WindowsJobGuard` retention.
    - **P0-3**: Credential masking masks sensitive subpaths of `.goat2*` (`secrets`, `host.json`, `auth`, `tokens`, `state`, `providers`, `keys`, `mcp-oauth*`) and `.cargo/credentials{,.toml}` without blocking `.goat2*/worktrees/**` or Cargo toolchains. `BubblewrapPlan` never mounts `--ro-bind / /` and places credential masks after parent binds and before nested worktree binds.
    - **P0-4**: `goat2-sandbox-exec` captures `candidate_home_dirs_with_policy(&policy)` BEFORE `clear_process_environment()` and passes them to `apply_seatbelt_for_homes`; Linux `--use-bwrap` skips pre-exec `apply_linux`, creates sealed rewound non-`CLOEXEC` memfds after `close_extra_fds`, resolves `bwrap` from trusted absolute paths only, and enforces `--clearenv --new-session --die-with-parent`.
    - **P1-1..P1-4**: Preserve `policy.rs` `scrub_all = false` test & stderr substrings (`"invalid path"` + `"write_paths"`), keep `--use-bwrap` opt-in, implement `Send + Sync` on `WindowsJobGuard`, terminate suspended child on failure + pass sorted non-null UTF-16LE env block with `CREATE_UNICODE_ENVIRONMENT`, reject interior NUL / fd < 3 in `bwrap` helpers, use `--tmpfs` only for dirs and `--ro-bind-data` for files, strict `NetworkPolicy::deserialize` across all 4 variants, macOS Seatbelt `(remote tcp "localhost:<port>")` & `(remote unix-socket (path-literal "..."))`, `/System/Volumes/Data` variants, ignore non-Unix-absolute `$HOME` on Windows.
  - **Reviewer A2** (`thr_a40978629d50aa7c5d6c658f478e639d`): 2 P0 + 4 P1 — all adopted:
    - **P0-1**: Enforce `outbound_upload_guard` in BOTH `slack/tools_exec.rs::upload` AND `slack_native/tools.rs::upload` immediately after `read_bounded(&path)` on the exact `(&path, &bytes)` buffer (plus `title`/`comment`) BEFORE `files.getUploadURLExternal`, eliminating TOCTOU and direct-dispatch bypass.
    - **P0-2**: Keep `.bin` fail-closed on `McpOAuthTokenStore::load()` (never fall back to `mcp-oauth.sealed` when `.bin` is corrupt); encrypt entire `mcp-oauth.sealed` bundle (including server names) with `ring::hkdf::HKDF_SHA256` per-write 32-byte salt + AES-256-GCM + `Aad` binding magic/version/salt; write atomically via `write_exclusive` + `replace_file`; sweep `*.sealed.*.tmp` in `remove_stale_temporaries`; add `zeroize.workspace = true` to `goat2-host-secrets` and wrap key/plaintext buffers in `Zeroizing`.
    - **P1-1**: Scan full bytes in overlapping chunks (UTF-8-lossy + raw byte needle scan), canonicalize + lexical path checks, never use `redact_diagnostic`, prevent false positives on benign numeric JSON metadata (`{"tokenCount":42}`), guard BOTH Discord `send_message_with_file` & `send_interaction_followup_with_file` and Telegram `send_media`, and in `call_pipeline.rs` check sensitive paths + scan disk only when file exists.
    - **P1-2**: Add `goat2-sandbox.workspace = true` to `goat2-host-mcp/Cargo.toml` (L5->L0), make `ImmutableSafetyGate` opaque/monotonic, enforce unconditionally in `tool_approval_policy.rs::evaluate_safety_ceiling` and `call_pipeline.rs`.
    - **P1-3**: Aligned with A1 P0-2 (`SandboxExecutionMode::WindowsJobEnv`).
    - **P1-4**: Keep `cookieEncryptionPolicy.ts` zero-dep, pure ASCII, free of `OS-KEYCHAIN` tokens; check split-token argv, case variants, `--use-mock-keychain*`, and `app.commandLine` before `whenReady` when `app.isPackaged` (`app.exit(1)`); fail closed in `parseElectronFuseEnv` on cookie-encryption disable env vars.
- **Dual C-Gate Review (antigravity / gemini-4-neon, high, full-access)**:
  - **Round 1**: Reviewer C1 (`thr_bf7aaee493874dbaa96d2dd34ac2c453`) reported 0 P0, 4 P1, 4 P2 (`bwrap` `status_fd` collision, symlink canonicalization & explicit `masked_paths` ordering, `ImmutableSafetyGate` JSON depth/float/case checks, Windows `CREATE_SUSPENDED` TOCTOU); Reviewer C2 (`thr_c2eb32f323464bfcb6ddef8e5ce81f1c`) reported 0 P0, 2 P1, 3 P2 (`attachment.prepare_upload` nested `upload.name` path, unconditional `ImmutableSafetyGate` call in `evaluate_safety_ceiling`).
  - **Round 2**: All 6 P1 findings and 7 P2 notes fixed with RED->GREEN tests; both Reviewer C1 (`PASS`, 0 P0, 0 P1) and Reviewer C2 (`PASS`, 0 P0, 0 P1) passed independently.

## Active Branches/SHAs

| Branch | Scope | Baseline SHA | Tip SHA |
|---|---|---|---|
| `goat/72799730` | Part 9 (01): Sandbox credential masking, outbound upload guard, POSIX exec hijack block, immutable safety gate, `mcp-oauth.sealed`, Electron cookie encryption alignment | `f5ffafa725111d90cf33121ff4f067734c7c0f59` | See PR head commit |

## Verification Proofs

- `crates/goat2-host-core/src/` net lines: **0** (`git diff --stat origin/goat2 -- crates/goat2-host-core/src/` empty).
- `cargo fmt -p goat2-sandbox -p goat2-engine-api -p goat2-host-secrets -p goat2-host-projects -p goat2-host-channels -p goat2-host-mcp -- --check`: passed.
- `cargo clippy --locked -p goat2-sandbox -p goat2-engine-api -p goat2-host-secrets -p goat2-host-projects -p goat2-host-channels -p goat2-host-mcp --all-targets -- -D warnings`: passed (0 warnings).
- `cargo test --locked -p goat2-sandbox`: 44 passed, 0 failed (38 lib cross-OS Seatbelt/Landlock/Seccomp/Bubblewrap/Windows/exec-guard/safety-gate + 2 bin + 4 native Windows JobObject & `CREATE_SUSPENDED` isolation tests).
- `cargo test --locked -p goat2-engine-api`: 108 passed, 0 failed (including `posix_safe_executable_folders`).
- `cargo test --locked -p goat2-host-secrets`: 165 passed, 0 failed (164 lib incl. `outbound_upload_guard`, `mcp_oauth_sealed`, `mcp_oauth_store`, `store` stale `*.sealed.*.tmp` sweep + 1 `value_cache_zeroize`).
- `cargo test --locked -p goat2-host-projects`: 111 passed, 0 failed.
- `cargo test --locked -p goat2-host-channels --test outbound_upload_guard`: 3 passed, 0 failed (Slack native, Discord REST + interaction followup, Telegram BYOB).
- `cargo test --locked -p goat2-host-mcp -- slack_tiers outbound_upload_guard safety_gate tool_approval_policy oauth`: 68 passed, 0 failed.
- Desktop tests & lint:
  - `node --test apps/desktop/src/electron/cookieEncryptionPolicy.test.ts apps/desktop/scripts/standalone-node-security.test.ts`: 9 passed, 0 failed.
  - `pnpm --filter @goat2/desktop typecheck`: passed.
  - `oxlint` on all touched desktop TS files: 0 warnings, 0 errors.
  - `scripts/check-layers.py --manifests`: 63 crates, 0 violations.
  - `scripts/check-frontend-layers.py`: 6242 files, 0 new violations.
  - `scripts/check-ratchets.ts`: exit 0 (11,126 source files scanned, 0 regressions).
- `NOT RUN:` Live macOS Seatbelt `sandbox-exec` kernel enforcement tests (`crates/goat2-sandbox/tests/sandbox_exec.rs` Unix cases) — development host is Windows 11; cross-platform SBPL compiler & firmlink/credential-mask unit tests ran and passed.
- `NOT RUN:` Live Linux Landlock/Seccomp/Bubblewrap kernel enforcement tests (`crates/goat2-sandbox/tests/linux_escape.rs` and `exec_bwrap_sandbox` live `bwrap`) — development host is Windows 11; cross-platform Landlock/Seccomp BPF emulator and Bubblewrap plan/fd-passing unit tests ran and passed.
- `NOT RUN:` `pnpm run check:i18n` — zero UI strings or locale files were added or modified.

## Open Gaps

- None for this PR scope; live macOS/Linux kernel sandbox tests execute on macOS/Linux CI runners.
