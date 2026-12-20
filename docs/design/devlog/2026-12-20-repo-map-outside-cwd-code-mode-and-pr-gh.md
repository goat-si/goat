# `repo.map` Outside `cwd` / Remote Targets, Proactive Code Mode Guidance & `gh` CLI PR Policy

## Goal
1. Allow `repo.map` to map repositories outside the calling thread's `cwd` (explicit local absolute `path`, registered `projectId`, and remote `host` + `projectId` / `host` + absolute `path`) under fail-closed permission, trust-partition, and secret/system/broad-root denylist boundaries.
2. Proactively steer agents to default to Code Mode (`goat_run` / `code.run`) whenever chaining >=2 GOAT calls, fanning out parallel reads (`goat.parallel`), or filtering/summarizing large tool outputs, without regressing the resident `prompt-budget` ratchet.
3. Update `## GOAT pull requests` (and `pull_request.json` guides) per owner directive (2026-12-20) to prefer host forge when available and use `gh` CLI directly when `forge_unavailable`, slow, or lacking an operation, preserving verified head-SHA and token-hygiene invariants.

## Baseline & Audit Evidence
- Baseline commit: `02801d5aed` (2026-12-20, `origin/goat2`).
- Observed baseline ratchets (`pnpm check:ratchets`): `host-core-src-lines` 91,459 / 91,495; `rust-file-lines-over-1000` 134 / 134; `prompt-budget` 15,119 / 15,129; `crate-layer-violations` 0 / 0.
- Independent Neon A-Gate audit (pre-build) flagged 3 P0 blockers and 5 P1 hazards, all resolved before/during build:
  - Exact raw-tmp root match instead of `is_raw_tmp_path` (which rejects all `/tmp/*` subfolders).
  - Gate trusted personal callers strictly on `board_partition == Personal && effective_thread_capabilities.context_awareness` or `owner_interactive_remote_launch_cross_thread` (never raw `remote_launch_personal_capabilities`, preserving `MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS` isolation).
  - Pre-canonicalization UNC/device/verbatim handling, broad OS root list, `<home>/.goat*` protection, Layer 0 root sensitive-name + `deny(&root, true)` enforcement, post-handshake TOCTOU recheck on remote `repo.map`, and `assert_backticked_paths_listed` compliance in `instructions_catalog.rs`.
- Independent Neon C-Gate audit Round 1 flagged 2 P1 blockers, both fixed and verified in Round 2 (**VERDICT: APPROVED**):
  - Exempt `<home>/.goat/<desktop|desktop-*>/worktrees/<project>/<worktree>[/...]` alongside `<home>/.goat*/worktrees/<project>/<worktree>[/...]` in `is_goat_home_data_path`.
  - Reject UNC/device prefixes and check lexical containment before any `std::fs::canonicalize` in `abs_path_inside_own_cwd` and `goat2-repo-map::resolve_target`, and mask all non-`Ok` `canonicalize` errors outside `allowed_project_roots` as `OutsideAllowedRoot` in `resolve_outside_root`.

## Decisions
1. **Path policy home (`crates/goat2-host-ports/src/mcp/repo_map_policy.rs`)**: Placed outside-`cwd` path validation and `host_repo_map_deny` in Layer 4 (`goat2-host-ports`) to reuse `goat2-host-assets::files::policy::is_sensitive_path`, `goat2-engine-api::home::protected_homes`, and `PrivateData` with zero new Cargo dependencies and without growing `crates/goat2-host-core/src`.
2. **Wire compatibility (`MESH_CAP_REMOTE_REPO_MAP_EXTERNAL`)**: Added `"remote_dispatch.repo_map_external/1"` in `crates/goat2-host-peer/src/peer.rs` for remote `host` + `projectId` / `host` + external absolute `path` while keeping `host` + `threadId` on `"remote_dispatch.repo_map/1"`, so older peers receive nothing and return `remote_outdated`.
3. **Single source of truth for local & remote caller authorization**: Added `McpHost::authorize_remote_repo_map` and `McpHost::peer_repo_map` (`crates/goat2-host-ports/src/api.rs`, implemented in `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/repo_map.rs`) and rechecked authorization both before handshake and after handshake in `crates/goat2-host-core/src/mcp/remote_dispatch/remote_queue.rs`. Owning side requires a bound full peer holding both `PeerCapability::RemoteThreads` and `PeerCapability::ControlThreads`.
4. **Prompt-budget-neutral guidance upgrades**: Trimmed redundant inline example boilerplate from `code.run`'s listed `description` in `crates/goat2-host-mcp-catalog/src/registry.json` (-90 B / -107 B total), reinvesting into `CODE_MODE_SKILL_CORE`, `instructions_catalog.rs`, and `pull_requests()` in `crates/goat2-host-ports/src/core/instructions.rs`, while enriching the non-resident `CODE_MODE_SKILL_MD`, `registry.json` `code.run` guide/examples, `repo.json`, and `pull_request.json`. Final `prompt-budget` improved from 15,119 B to 15,115 B (ceiling 15,129 B).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/repo-map-outside-cwd-and-code-mode-guidance` | Neon x Neon lane | Outside-`cwd` & remote `repo.map`, proactive Code Mode guidance, `gh` CLI PR policy | Committed on top of `02801d5aed` (2026-12-20) |

## Verification Proofs
All commands observed fresh on final code prior to commit:
- `cargo fmt --check` -> exit 0.
- `cargo clippy --locked -p goat2-repo-map -p goat2-host-peer -p goat2-host-search -p goat2-host-skills -p goat2-host-mcp-catalog -p goat2-host-ports -p goat2-host-mcp -p goat2-host-core -p goat2-host-mcp-dispatch --all-targets -- -D warnings` -> exit 0 (0 warnings).
- `cargo test --locked -p goat2-repo-map` -> 19 unit + 18 integration passed, 0 failed.
- `cargo test --locked -p goat2-host-peer -p goat2-host-search -p goat2-host-skills -p goat2-host-mcp-catalog` -> all passed (incl. 96 `goat2-host-skills` tests), 0 failed.
- `cargo test --locked -p goat2-host-ports --lib repo_map` -> 7 passed, 0 failed.
- `cargo test --locked -p goat2-host-ports --lib remote_symmetry` -> 3 passed, 0 failed.
- `cargo test --locked -p goat2-contracts --test generated` -> 7 passed, 0 failed.
- `cargo test --locked -p goat2-host-core --lib instructions` -> 34 passed, 0 failed (incl. `prompt_budget_snapshot_matches_rendered_prompts` and bot `rules_fingerprint`).
- `cargo test --locked -p goat2-host-mcp --lib` -> 342 passed, 0 failed.
- `cargo test --locked -p goat2-host-mcp-dispatch --lib repo_map` -> 6 passed, 0 failed.
- `pnpm check:ratchets` -> exit 0 (`host-core-src-lines`: 91,489 / 91,495; `rust-file-lines-over-1000`: 134 / 134; `prompt-budget`: 15,115 / 15,129; `crate-layer-violations`: 0 / 0; `mcp-catalog-codegen`: in sync).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> run on committed HEAD (0 findings).
- Independent Neon C-Gate review: Round 2 **APPROVED** (0 P0/P1 blockers).

`NOT RUN: cargo test --workspace (ran targeted affected crate suites instead); Windows host runtime tests (tested on macOS only; Windows UNC/verbatim/drive-path logic covered by cross-platform unit tests).`

## Open Gaps
- P2 follow-ups noted by C-Gate reviewer (non-blocking): optionally hold `send_fence_read()` across post-handshake `check_remote_repo_map` -> `send_peer_rpc_releasing` in `crates/goat2-host-core/src/mcp/remote_dispatch/remote_queue.rs`, and optionally add broad-root/allowed-project checks into the outside-`cwd` `DenyFn` for local-attacker root-swap defense-in-depth.
