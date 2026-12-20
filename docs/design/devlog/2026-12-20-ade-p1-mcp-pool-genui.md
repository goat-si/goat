# P1 Shared MCP Stdio Subprocess Pool & GenUI Prompt Wiring

## Goal and baseline

On `origin/goat2` at `a468adbc3d59c2c8c3e689b3cc3305157636627c`, two P1 efficiency and discoverability gaps were addressed in one clean checkout (`feat/ade-mcp-stdio-pool-and-genui-prompt-wiring`):

1. **Shared MCP stdio server subprocess pool (`crates/goat2-host-mcp`)**: external stdio MCP servers previously had no ref-counted shared subprocess pool, causing concurrent threads targeting the same read/shared server to spawn duplicate subprocesses.
2. **GenUI prompt-wiring and built-in skill (`crates/goat2-host-ports`, `crates/goat2-host-skills`, `crates/goat2-host-mcp-dispatch`, `crates/goat2-host-core`)**: `goat2_contracts::validate_genui_card` and web/mobile GenUI renderers existed, while built-in system instructions and built-in skills contained zero `genui` card authoring references.

## Decisions and review

An independent Phase A design and security audit (`gemini-4-neon`, high reasoning) identified concrete concurrency, lifecycle, and control-plane requirements that were incorporated before implementation:

- **Shared MCP stdio subprocess pool (`crates/goat2-host-mcp/src/mcp/stdio_pool.rs`, `stdio_pool/spec.rs`, `stdio_pool/transport.rs`)**:
  - Canonical secret-free isolation key (`StdioPoolKey`) covers `command`, `args`, canonicalized existing `cwd`, explicit non-empty `TrustPartition { principal_id, workspace_scope, sandbox_profile }`, minimal-env policy, and a per-pool random-keyed HMAC-SHA256 digest of sorted `(env_key, env_value)` pairs. Plaintext env secrets never enter keys, `Debug`, logs, errors, or `PoolStatsSnapshot`.
  - Subprocesses spawn via `cmd.no_console_window()`, `cmd.env_clear()` (passing only an explicit minimal secret-free OS env allowlist plus configured `spec.env`), `Stdio::null()` stderr, `kill_on_drop(true)`, `probe_local_python_executable`, and `goat2_engine_api::spawn_guard::spawn_locked`.
  - Ref-counted `PooledStdioLease` manages `active_leases`, `in_flight`, `idle_epoch`, lifecycle transitions, and slot map ownership atomically under one short-held mutex. Dropping a lease never calls `tokio::spawn` (safe outside Tokio); a single per-slot `Notify`-driven idle reaper tears down idle subprocesses after `idle_ttl` and cancels teardown cleanly if re-acquired before expiry.
  - JSON-RPC calls use globally monotonic server-side wire IDs routed through a dedicated bounded stdin writer task and a bounded `fill_buf`/`consume` stdout reader task, restoring caller IDs on reply and ignoring unsolicited notifications. Abrupt child exit fails in-flight requests closed with `StdioPoolError::ProcessCrashed`, evicts the slot, reaps the child, and transparently rebinds surviving leases onto one shared respawned subprocess on the next call.
- **Independent C-Gate hardening**: closed four concurrency/lifecycle edges found in independent post-build audit: (1) `InFlightGuard::drop` always removes `wire_id` from `slot.pending.requests` so timed-out calls never leak entries, (2) `PendingState` tracks `dead_reason` under the same mutex as `requests` so a crash between `begin_in_flight` and registration fails immediately with `ProcessCrashed`, (3) stdin writer errors capture and reap the child process cleanly, and (4) `spawn_idle_reaper` pins and enables `idle_notify.notified()` before locking pool state with `notify_one()` on eviction/shutdown (zero lost wakeups), plus guarding `rebind_lease_slot` eviction with `created_new && swapped_out.is_some()`.
- **GenUI authoring guidance & built-in skill**:
  - Added compact built-in `genui` skill (`GENUI_SKILL_MD`, YAML frontmatter `name: genui`, zero `$` characters) documenting `GenUiCardSpec` (`version: 1`), all 22 node types, 5 state bindings, 8 typed intents, closed tokens, zero-egress/CSP/relative-path rules, and two complete fenced `genui` JSON examples verified directly by `goat2_contracts::validate_genui_card`.
  - Registered `genui` in `EXTRA_NAMED_BUILT_IN_SKILLS`, `canonical_built_in_skill_name`, `is_registered_built_in_skill_name`, `list_unified`, `skill.list`, `skill.set_enabled`, and both unrestricted and restricted (`personal_skills = false`) turn resolution while preserving `BuiltInSkillName` wire compatibility.
  - Wired concise `fenced \`genui\` card (\`$genui\`)` guidance into `RULE_VISUALS` (`crates/goat2-host-ports/src/core/instructions.rs`) and tightened `pull_requests()` phrasing while preserving every rule and tool path, reducing `prompt-budget` from `15,119` to `15,110 / 15,129` (zero ratchet ceiling raises) and shrinking every non-minimal `prompt_budget.json` profile by 9 bytes.

## Verification

Observed on Linux on `feat/ade-mcp-stdio-pool-and-genui-prompt-wiring`:

- Fail-first RED -> GREEN:
  - `cargo test --locked -p goat2-host-mcp --lib stdio_pool`: RED (0 passed, 6 failed) -> GREEN (10 passed, 0 failed).
  - `cargo test --locked -p goat2-host-skills --lib genui`: RED (1 passed, 2 failed) -> GREEN (3 passed, 0 failed).
- Targeted crate tests:
  - `cargo test --locked -p goat2-host-mcp --lib stdio_pool`: 10 passed, 0 failed.
  - `cargo test --locked -p goat2-host-skills --lib`: 99 passed, 0 failed.
  - `cargo test --locked -p goat2-host-ports --lib control_extended`: 2 passed, 0 failed.
  - `cargo test --locked -p goat2-host-core --lib instructions`: 34 passed, 0 failed (including `prompt_budget_snapshot_matches_rendered_prompts`).
  - `cargo test --locked -p goat2-host-mcp-dispatch --lib control_extended`: 5 passed, 0 failed.
- Static & ratchet gates:
  - `cargo fmt --check`: exit 0.
  - `cargo clippy --locked -p goat2-host-mcp -p goat2-host-mcp-dispatch -p goat2-host-skills -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`: exit 0.
  - `pnpm check:ratchets`: exit 0 (`prompt-budget` `15,110 / 15,129`, `goat2-host-src-lines` unchanged `+0L`, `unlocked-spawns-and-pipes` `0 / 0`, `windows-visible-child` `0 / 0`, `rust-file-lines-over-1000` `133 / 134`, `builtin-skill-core-wiring` `0 / 0`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0 (0 findings).

NOT RUN: full-workspace 10k-test sweeps (per owner focused-test directive), Windows/macOS live subprocess runs (Linux host only; `no_console_window`, `spawn_locked`, and `probe_local_python_executable` verified statically via ratchets and unit tests), and live UI/mobile rendering passes.
