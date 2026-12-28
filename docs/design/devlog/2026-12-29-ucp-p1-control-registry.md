# One control registry, typed plans and the five control paths (UCP PR-4)

## Goal

Agents change GOAT itself through one small set of tools, and one list decides what they may change and how risky it is. Before this, who may write a setting was kept by hand in three Rust arrays, two Rust text tables and one TypeScript object, and they had drifted.

## Baseline & Audit Evidence

Baseline `531bb3e7db` (2026-12-28).

- `AGENT_WRITABLE_KEYS`, `PERSON_ONLY_KEYS` and `ALL_KNOWN_KEYS` in `crates/goat2-host-ports/src/control/settings.rs`.
- `packages/contracts/src/agentSurface/settingsAccess.ts` said `agent` for `automaticServerUpdates` and `pullRequestWatchPolicy`. Rust said person only.
- `environment.settings_update` refuses a person's setting with an error, so an agent could not show the person what it wanted to change.

## Decisions

1. `crates/goat2-contracts/src/control_registry.rs` lists every `HostSettings` field and the main control actions (by `ClientFrame` type). The three arrays are deleted. The host's checks read the registry. The two text tables stay and a test compares them with it.
2. The JSON schema of `HostSettings` names every field, those left out at their defaults too, so a new field fails `every_host_setting_is_classified` until it is listed.
3. TypeScript is compared through `goat2SettingsAccess.json`, written from the registry by a Rust test and read by `settingsAccess.test.ts`. A setting owned by a dedicated path counts with the person's settings.
4. Risk is R0 routine, R1 person, R2 sensitive, R3 destructive, R4 trust. Settings agents already write are R0. `computerUseEnabled` is R2 when turned on (#4146). `finalConfirm` is the only person's setting with a routine direction: on is R0, off is R2.
5. A plan cannot be decoded with a wrong schema, 0 or more than 64 steps, more than 4 in parallel, an unknown field, or a value the setting does not take. R4 actions cannot be written in a plan at all.
6. `control.run` runs a plan only when every step is R0, behind the same `settings.write` approval as `environment.settings_update`, asked per machine. Any other plan is answered with `needs_human` before a key is reserved and none of its steps run. Where a call came from never lowers a risk, so an unknown origin counts as an agent.
7. The `needs_human` answer carries `controlPlan` with the plan, `planHash`, `highestRisk` and the difference of every step. It opens no approval card and says so. Signed approvals come with PR-5.
8. A person's value stays hidden from agents, in `control.find`, in differences, in receipts and in an undo. The undo of `finalConfirm` on is always off, and it needs a person.
9. `control.undo` builds the reverse plan and changes nothing. It leaves out settings that changed again since the run.
10. Receipts are in `control-runs.json` in the data folder (mode 0600, at most 128 runs), readable through the tools only by the thread that made them. A file that cannot be read stops a run before it changes anything.
11. The paths are found with `goat_describe` and add nothing to the resident prompt. No `ClientFrame` was added. `goat2-host-core/src` has the same number of lines as before.

## Known limits

- A person cannot approve a plan yet. They make R1 to R3 changes in GOAT's Settings until PR-5.
- The plan hash covers the plan and the machine ids, and no value that was read before it.
- Behind the Vault fence `control.run` is refused, as `environment.settings_update` is.
- Outside MCP clients cannot call the `control.*` paths.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/ucp-p1-control-registry-plan` | UCP PR-4 lane | everything above | code `abcefec7d7`; the commit after it changes only this file |

## Verification Proofs

On code commit `abcefec7d7` (base `531bb3e7db`), Linux, `CARGO_BUILD_JOBS` at most 2:

| Command | Result |
|---|---|
| `cargo test --locked -p goat2-contracts` | 1130 passed, 0 failed |
| `cargo test --locked -p goat2-host-mcp-dispatch` | 887 passed, 0 failed, 1 ignored |
| `cargo test --locked --lib -p goat2-host-mcp -p goat2-host-ports -p goat2-host-api -p goat2-host-mcp-catalog` | 1429 passed, 0 failed, 1 ignored |
| `cargo test --locked --lib -p goat2-host-core` | 831 passed, 0 failed, 3 ignored |
| `cargo test --locked --lib -p goat2-engine-claude` | 299 passed, 0 failed |
| `cargo test --locked --lib -p goat2-host-service` | 912 passed, 0 failed, 1 ignored |
| `cargo test --locked --lib -p goat2-engine-sdk`, after `cargo build -p goat2-engine-sdk --bins` | 302 passed, 0 failed |
| `cargo test --locked -p goat2-host --test control_cli --test mcp_control_extended --test remote_settings_mcp` (the last one pairs two hosts) | 27 passed, 0 failed |
| `cargo clippy --locked --all-targets -p goat2-contracts -p goat2-host-mcp-dispatch -- -D warnings` | exit 0 |
| the same for `goat2-host-mcp`, `goat2-host-ports`, `goat2-host-api`, `goat2-host-mcp-catalog`, `goat2-host-core`, `goat2-host-service`, `goat2-host`, `goat2-engine-claude`, `goat2-engine-acp` | exit 0 |
| `cargo fmt --all -- --check` | exit 0 |
| `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/web typecheck` | exit 0 |
| `vitest run src/agentSurface` in `packages/contracts` | 56 passed |
| `pnpm check:ratchets` | exit 0. Prompt 14733 of 15129 bytes, `goat2-host-core/src` 81168 of 81182 lines |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| `node scripts/mcp-catalog-codegen.ts --check` | in sync |
| `.dSYM` bundles in `target/` | 0 |

With the old `settingsAccess.ts` put back, the comparison test fails on `automaticServerUpdates` and `pullRequestWatchPolicy` only.

Review of `75ae6f2917` by Gemini 4 Neon found one P1 and two P2.

- P1, cleanup limits left out at their defaults read as null: not reproduced. `StorageCleanupSettings::shown()` already puts both limits in. `cleanup_limits_left_out_at_their_defaults_are_read_and_restored` covers both reported cases.
- P2, request ids were trimmed: fixed. A run now belongs to the id as written.
- P2, missing proofs here: fixed.

`scripts/disk-preflight.sh` exits 1 on this machine: 165 GB are free, but kache and the OpenSSL headers are not installed.

NOT RUN: `cargo test --workspace`, the other `goat2-host` integration tests, the packaged app, macOS and Windows. A second review of `abcefec7d7` is still open.
