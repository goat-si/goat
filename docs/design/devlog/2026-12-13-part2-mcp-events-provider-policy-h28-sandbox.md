# PRD Part 2: `mcp.events` Push/Poll, `allowedModelProviders` Policy, and H-28 Workflow OS Sandbox

## Goal
Ship the remaining Part 2 governance and execution hardening seams end-to-end without touching the
sibling MCP schema sanitizer or skill pool lane, while keeping `crates/goat2-host-core/src/` net
production lines `<= 0` and `prompt-budget` unchanged:

1. **`allowedModelProviders` fail-closed policy enforcement + `SETTINGS_ACCESS` classification**:
   Add a person-only host setting (`HostSettings::allowed_model_providers`) classified as
   `person_only` (`readableByAgent: false`) in `@goat2/contracts` and Rust settings descriptors,
   enforced fail-closed across provider startup (`Providers::factory_for_start`), thread creation
   (`StartThread`, `ChangeThread`, `thread.start` / `task.create`, `thread.launch`), model switches
   (`thread.set_model` local & remote), bot creation/updates (`bot.create`, `bot.update`), and
   surfaced in `provider.list`.
2. **`mcp.events` Push/Poll delivery**:
   Deliver redacted, bounded external MCP server notifications and supervisor lifecycle transitions
   over both Poll/Long-Poll (`mcp.events` unlisted tool) and MCP 2026-07-28 Push
   (`subscriptions/listen` + `resources/read` + `resources/templates/list` on `goat://mcp/events`
   and `goat://mcp/events/{serverName}`), bridged from out-of-process `lazy-stdio` MCP bridges via
   a bounded, symlink-safe (`O_NOFOLLOW`, `0o600`, `flock`) NDJSON event spool.
3. **`H-28` dynamic workflow OS sandbox confinement + SHA-256 TOCTOU + 1 MiB caps**:
   Run dynamic workflow scripts (`workflow.run` unlisted MCP tool and `goat2-host-projects`
   `workflow_sandbox` API) strictly inside `goat2-sandbox-exec` (fail-closed if launcher missing),
   with `O_NOFOLLOW` single-open + constant-time SHA-256 verification + post-read inode/size TOCTOU
   drift check, immutable `0o500`/`0o400` staging outside workspace/scratch, scrubbed environment,
   hard 1 MiB input script/payload cap, and concurrent streaming 1 MiB combined `stdout+stderr` cap
   that terminates the process group immediately on overflow.

## Baseline & Audit Evidence
Baseline `origin/goat2` at `f5ffafa725` (2026-12-13).

- Baseline ratchets: `host-core-src-lines = 110,329 / 110,330` (1 line of headroom),
  `prompt-budget = 15,090 / 15,129` (39 B headroom), `production-pre-exec = 0 / 0`,
  `unlocked-spawns-and-pipes = 0 / 0`, `crate-layer-violations = 0 / 0`.
- Plan Audit (A-Gate R1 -> R2, `antigravity / gemini-4-neon`, `full-access`):
  - R1 surfaced 4 P0s and 4 P1s: `prepare_sandboxed_tokio_command` consumed `stdout` for
    `--status-fd 4`, `lazy_stdio.rs` runs out-of-process in Layer 0, `goat2-host-core/src/` needed
    explicit line reduction offset, `unreadable_defaults()` risked failing open on corrupt
    `settings.json`, `mcp.events` needed `wait_forbidden` in `goat_run` + `UNTRUSTED_OUTPUT_PATHS`
    framing + redaction + mixed URI handling, and `0o500` staging directories needed `chmod(0o700)`
    before `Drop` cleanup.
  - R2 returned `APPROVE` with spool hardening (`O_NOFOLLOW`, `0o600`, `flock`, 16 KiB line cap,
    1 MiB rotation, 250 ms active-waiter tailing) and unlisted `workflow.run` MCP tool seam.

## Decisions
- **`crates/goat2-host-core/src/` net lines <= 0**: Extracted `default_selection_update_frame`
  (`-54` lines) from `crates/goat2-host-core/src/control/provider.rs` into
  `crates/goat2-host-ports/src/control/settings.rs` (`text_generation_update_frame`) plus shared
  provider-policy error mappers (`check_provider_allowed_cmd`, `validate_provider_enabled_and_allowed_cmd`,
  `check_provider_allowed_surface`), yielding `-20` net production lines (`110,309 / 110,330`).
- **Dual C-Gate R1 hardening fixes**:
  - Added dedicated `"workflow.run"` approval gate scope (`workflow.run:<bound-target>`,
    `allow_session: false`, exact interpreter/script/write/network/payload digest binding) in
    `crates/goat2-host-ports/src/mcp/provider_lifecycle.rs`, `goat2-host-mcp`, and
    `goat2-host-mcp-dispatch` (`precheck_workflow_run`), disjoint from `settings.write`.
  - Moved `workflow.run` script opening strictly post-authorization using Unix
    `openat(..., O_DIRECTORY | O_NOFOLLOW)` component traversal + `fstatat` TOCTOU verification in
    `crates/goat2-host-projects/src/workflow_sandbox_stage.rs`, added RAII staging-dir cleanup guard,
    and rejected `/`, `$HOME`, and credential store dirs as `workspace_root`.
  - Bounded post-exit pipe draining to the remaining timeout deadline + `abort()` on timeout/overflow
    + `Notify::notify_one()` so detached grandchildren cannot hang `run_sandboxed_workflow`.
  - Wired `McpHost::redact_untrusted_value` (`redact_host_value`) into `resources/read("goat://mcp/events*")`,
    redacted JSON object keys in `events.rs`, added static secret redaction before disk write in
    `event_spool.rs`, and enforced `flock(LOCK_SH)` + bounded `.take()` line reads in `sync_spool_now`.
  - Closed warm-session `allowedModelProviders` reuse in `permit.rs`, `begin_run.rs`, and `steer.rs`,
    and added eager checks in WS `CreateBot`/`UpdateBot`.
  - Gated Unix-only E2E test imports for Windows `-D warnings` and added a `#[cfg(windows)]`
    fail-closed `ERR_WORKFLOW_SANDBOX_REQUIRED` test.
- **Fail-closed on corrupt `settings.json`**: `ModelProviderPolicy::from_settings_store` treats any
  whole-file `SettingsStore` read issue (`read_issue.kind != McpServers`) as fail-closed, refusing
  all model provider launches rather than inheriting an empty unrestricted default.
- **`pre_exec`-free captured sandbox transport**: Added `prepare_sandboxed_captured_tokio_command`
  in `crates/goat2-host-projects/src/sandbox.rs` using `/bin/sh -c 'exec "$0" "$@" 3<&0 0</dev/null'`
  with `spawn_guard`-locked policy pipe on fd 3, leaving `stdout` and `stderr` piped for concurrent
  bounded draining. `sandbox_temp_base()` validates the temp root against
  `goat2_sandbox::validate_os_sandbox_plan` and falls back to `/tmp` on Unix when `TMPDIR` points
  inside a protected GOAT data directory.
- **Linux `RLIMIT_NPROC` safety**: `WorkflowResourceLimits::default().max_processes` defaults to
  `None` (opt-in) because Unix `RLIMIT_NPROC` is per-UID host-wide; wall-clock timeout and
  process-group `SIGKILL` bound execution.
- **Zero `prompt-budget` growth**: Both `mcp.events` and `workflow.run` are unlisted catalog tools
  (no `"listing"` field), keeping `prompt-budget` at `15,090 / 15,129` (+0 B).

## Verification
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts`: passed (lib + integration + doctests).
- `pnpm --filter @goat2/contracts test src/allowedModelProviders.test.ts src/agentSurface/settingsAccess.test.ts`: 12/12 passed.
- `pnpm --filter @goat2/client test src/settings.test.ts`: 9/9 passed.
- `cargo test -p goat2-host-engines --lib providers::policy`: 4/4 passed.
- `cargo test -p goat2-host-projects --lib workflow_sandbox`: 3/3 passed.
- `cargo test -p goat2-acp-mcp-bridge --lib event_spool`: 2/2 passed.
- `cargo test -p goat2-host-gateway --lib mcp_servers::lazy`: 3/3 passed.
- `cargo test -p goat2-host-mcp --lib`: 299/299 passed (including `mcp::events`, `registry_contract`, and `code_run_refuses_mcp_events_long_poll_wait_forbidden_and_allows_immediate_poll`).
- `cargo test -p goat2-host --test part2_mcp_events_policy_sandbox`: 4/4 passed (real `goat2-sandbox-exec` Landlock FS confinement, seccomp `NetworkPolicy::Deny` TCP block, env scrubbing, SHA-256 & symlink & >1 MiB payload/output cap refusals; real `subscriptions/listen` SSE push & `mcp.events` poll/long-poll/spool/redaction; full `allowedModelProviders` enforcement across settings/host/MCP/bots).
- `cargo test -p goat2-host --test mcp_control_extended`: 10/10 passed.
- `cargo test -p goat2-host-ws --lib ws::phone`: passed (including `allowedModelProviders` phone refusal).
- `cargo test -p goat2-host-cli --lib cli::tests`: passed.
- `cargo test -p goat2-host-mcp-dispatch --lib control::tests`: 27/27 passed.
- `pnpm -r --workspace-concurrency 4 typecheck`: passed.
- `pnpm run lint:oxlint` on touched TS files: 0 warnings, 0 errors.
- `python3 scripts/check-frontend-layers.py`: 0 violations.
- `pnpm run check:parity`: 0 findings.
- `pnpm check:ratchets`: passed (`host-core-src-lines = 110,309 / 110,330`, `prompt-budget = 15,090 / 15,129`, `rust-file-lines-over-1000 = 133 / 134`, `production-pre-exec = 0 / 0`, `unlocked-spawns-and-pipes = 0 / 0`, `crate-layer-violations = 0 / 0`).
- `cargo fmt --all --check` and `cargo clippy --all-targets --no-deps -- -D warnings` on all 12 touched crates: verified on exact head SHA.
- `NOT RUN:`: macOS native Seatbelt sandbox execution (this machine is Linux).
- `NOT RUN:`: Windows native Job Object / AppContainer sandbox execution (this machine is Linux; Windows `prepare_sandboxed_captured_tokio_command` fails closed with `PlatformUnsupported`).
- `NOT RUN:`: Full workspace `lane=full` CI suite (merge freeze active; PR uses Fast CI with 0 `ci:*` labels).
