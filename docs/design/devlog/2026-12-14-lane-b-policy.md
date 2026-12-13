# Sandbox command environments and local failure diagnostics

## Scope and decisions

Lane B started at `9c0b9e1923ac` on `goat/e3ef017d`. Implementation `d2f1240d0e` keeps existing dependencies, persistence formats, runtime defaults and host-core code unchanged.

- **Command environments.** In `crates/goat2-sandbox/src/policy.rs:360-376,409-412`, explicit overrides cannot replace PATH. A trusted inherited PATH remains subject to the allowlist and existing executable lookup checks. The shared policy also covers GIT_SSH_COMMAND and the full LD_ and DYLD_ families. The captured builder restores only trusted baseline keys after clearing its environment (`crates/goat2-host-projects/src/sandbox_capture.rs:85-92`). Direct builders omit rejected overrides. Workflow admission returns an input error (`crates/goat2-host-projects/src/workflow_sandbox.rs:338-344`). Windows keeps case-insensitive last-wins behavior. This governs structured environments. The external engine owns its shell prefix approvals.
- **Seatbelt.** `crates/goat2-sandbox/src/macos.rs:445-472` identifies the calling process and return code on initialization failure. The launcher releases the native buffer without forwarding its text. This also removes free-form profile compiler details. GOAT does not collect unified-log denial records here, so there is no post-exec attribution claim.
- **Unix secret reads.** `crates/goat2-host-secrets/src/store.rs:155-190` verifies and reads one regular-file descriptor. Only an absent file yields no value. An empty file remains distinguishable and eligible for repair. This deliberately tightens GOAT 1 `apps/server/src/auth/ServerSecretStore.ts:228-241` at `bd37d35b333b`, which used an ordinary file read. Parent directories remain trusted. Non-Unix reads are unchanged.

## Follow-up boundaries verified in source at 9c0b9e1923ac

- **H-29 Linux Secret Service.** The lockfile has no zbus or secret-service dependency. Review a pure Rust backend separately, including availability, locked collections, migration and rollback for existing managed values (`crates/goat2-host-secrets/src/vault.rs:1-10`) and the distinct MCP sealing key (`crates/goat2-host-secrets/src/mcp_oauth_store.rs:331-338`). No secret helper process was added.
- **H-29 unattended goals.** `crates/goat2-contracts/src/goal.rs:11-38` exposes token budget and elapsed seconds. `crates/goat2-engine-codex/src/engine/actor_timers.rs:170-180` handles the next-turn grace period. A separate `--unattended-limit-ms` needs CLI parsing, an explicit start/reset rule and a timer that uses the existing pause path in `actor_control.rs:273`.
- **H-31 wake.** The desktop resume handler in `apps/desktop/src/mainSubsystemInstall.ts:521-523,543` checks the watchdog. MCP checks expiry on use and coordinates per-server refresh in `crates/goat2-host-mcp/src/oauth/flow.rs:476-514`. A resume-triggered refresh would need lifecycle wiring and tests for concurrent use and sign-out.
- **H-31 instructions.** The workspace loader checks canonical containment in `crates/goat2-host-skills/src/skills/instructions.rs:72-111`. The Git context reader checks it independently in `crates/goat2-host-forge/src/forge/git_actions/text_context.rs:750-787`. Neither test suite covers an external engine's instruction discovery.

## Verification

- Linux regression run with `cargo test --locked -p goat2-sandbox -p goat2-host-secrets -p goat2-host-projects --no-fail-fast --lib -- policy::env_tests seatbelt_failure_reports secret_reads_ captured_command_keeps` produced seven failures and one passing control before the fixes. All eight passed afterward. The Seatbelt test used the extracted original failure branch with a synthetic buffer.
- On `d2f1240d0e`, `cargo test --locked -p goat2-sandbox -p goat2-host-secrets -p goat2-host-projects --no-fail-fast` passed 416 tests with zero failures and one existing ignored child-only helper. `cargo clippy --locked -p goat2-sandbox -p goat2-host-secrets -p goat2-host-projects --all-targets -- -D warnings` passed on the same code.
- `cargo fmt --check`, `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`, `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts origin/goat2 HEAD` and `git diff --check origin/goat2 HEAD` passed. All six changed Rust files are under 1,000 lines. Zero dSYM directories.
- Baseline `cargo test --locked -p goat2-host-skills --lib instructions::tests` passed six tests and `cargo test --locked -p goat2-host-forge --lib agents_` passed five.
- Windows env-path preflight at `b12beba` highlighted key casing, platform delimiters and stale sessions. The policy compares ASCII keys without splitting values.
- NOT RUN: Native macOS Seatbelt and Windows kernel execution on this Linux host. The portable diagnostic and Windows planner tests ran here.
- NOT RUN: D-Bus migration, unattended-limit, proactive wake and provider-internal approval changes. These are outside the approved zero-dependency slice.
- `pnpm check:ratchets` passed on the implementation. The Windows policy file moved below 1,000 lines.
- Astra 6.3 high and Grok 4.7 passed the amended plan after the lane owner clarified the capture hook and CI scope. The owner requested a Ready PR with Fast CI only, zero opt-in labels and no merge.
