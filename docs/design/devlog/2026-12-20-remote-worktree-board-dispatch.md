# Remote Worktree Auto-Dispatch, Board Auto-Enrollment & MCP Dispatch Ergonomics

## Goal
Eliminate multi-machine orchestration friction across Pen 2 peer dispatch by vertically wiring five fixes plus resident prompt/catalog corrections:
1. Auto-infer sanitized caller Git `origin` URL and origin-tracked `baseRef` for remote `thread.launch` and `task.create` worktrees (plus optional `workspaceStrategy` on `task.create`), and fix resident system prompt + MCP catalog guides/examples that previously implied remote hosts require a pre-registered project/`cwd`.
2. Auto-create the owner's board on a valid Pen-proved remote child `board.join` (refused joins create nothing), auto-enroll launched remote children when the owner's board already exists, return `boardId` from remote launches, and include the deterministic origin `boardId` in the child's initial reporting context.
3. Auto-resolve omitted `host` on `thread.send`, `thread.status`, `thread.read`, `thread.interrupt`, `thread.wait`, and `thread.stop` from the caller's own dispatched remote launch bindings (fail-closed on multi-peer ambiguity; local threads win).
4. Expose unique routable `hostLabel` and configured peer `alias` alongside `machine.name` in `host.status` (surviving Summary/Minimal byte-budget compaction).
5. Add optional workspace-/scratch-bounded `cwd` on `pull_request.create` with canonicalization, `.git`/`PrivateData`/symlink traversal blocking, and TOCTOU re-verification under the PR creation lock.

## Baseline & Audit Evidence
- Baseline commit: `02801d5ae` (`origin/goat2`, 2026-12-20).
- Observed baseline ratchets (`pnpm check:ratchets`): `host-core-src-lines` `91459 / 91495`, `prompt-budget` `15119 / 15129`, `rust-file-lines-over-1000` `134 / 134`, `rust-production-unwrap-expect` `1907 / 1943`.
- A-Gate pre-build security/ratchet audit (independent read-only review) identified 10 P0 constraints incorporated prior to coding: isolated Git config (`isolate_git_config: true`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=<null>`), `SentLaunch` pinning of inferred `workspaceStrategy` to prevent retry `409 idempotency_mismatch`, pre-validation before creating missing boards on remote `board.join`, Hub bot write admission on launch auto-enroll, auth-gate ordering for auto-resolved `host`, and separate workspace vs thread-scratch containment for `pull_request.create` `cwd`.

## Decisions
- **Keep `goat2-host-core/src` thin (ratchet discipline)**: Placed all new pure inference, auto-host lookup, `pr_cwd` boundary checks, and persisted dispatch state types in `crates/goat2-host-ports/src/mcp/` (`remote_dispatch/{auto_host,repo_infer,state_types}.rs`, `pr_cwd.rs`) and `crates/goat2-host-mcp-dispatch/src/mcp/host_status_labels.rs`, lowering `host-core-src-lines` from `91459` to `91445`.
- **Prompt budget discipline**: Rewrote `RULE_REMOTE_AGENTS` in `crates/goat2-host-ports/src/core/instructions.rs` to state that remote worktrees require no remote `cwd` (auto-infer / `githubRepo`), reducing `prompt-budget` from `15119` to `15110` B, and updated `crates/goat2-host-core/src/core/prompt_budget.json`.
- **C-Gate Round 1 -> Round 2 adjustments**: Fixed pending-retry `workspaceStrategy` pinning (`SentLaunch::pinned_workspace_strategy`), added `isolation: "worktree"` vs `workspaceStrategy: { type: "root" }` conflict rejection + `ExistingWorktree` in `wants_worktree`, added `McpHost::thread_wait_uses_remote_host` so omitted-`host` remote `thread.wait` gets full remote timeout headroom, seeded `hostLabel` collision detection with the local machine name, and added post-lock `resolve_pr_cwd` re-verification before `observe()`. Round 2 C-Gate verdict: **PASS** (0 P0, 0 P1).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/auto-remote-worktree-and-board-dispatch` | remote dispatch worktree lane | Fixes #1–#5 + 4th-layer prompts/catalog | commit recorded in branch tip (2026-12-20) |

## Verification Proofs
All checks run fresh on the final working tree before committing:
- `cargo fmt --check` -> **PASS** (exit 0)
- `GOAT2_CONTRACTS_BLESS=1 cargo test --locked -p goat2-contracts --test generated --test roundtrip` -> **PASS** (7 + 49 passed, 0 failed)
- `cargo test --locked -p goat2-board --lib` -> **PASS** (22 passed, 0 failed)
- `cargo test --locked -p goat2-host-mcp-catalog` -> **PASS** (36 + 2 passed, 0 failed)
- `cargo test --locked -p goat2-host-ports --lib -- pr_cwd auto_host repo_infer host_status_budget enrol_remote_child prepare_remote_join remote_dispatch` -> **PASS** (24 passed, 0 failed)
- `cargo test --locked -p goat2-host-mcp --lib -- registry_schema registry_examples pr_create thread_wait_guard` -> **PASS** (9 passed, 0 failed)
- `cargo test --locked -p goat2-host-core --lib -- prompt_budget instructions` -> **PASS** (34 passed, 0 failed)
- `cargo test --locked -p goat2-host-mcp-dispatch --lib -- host_status pr_create` -> **PASS** (24 passed, 0 failed)
- `cargo test --locked -p goat2-host --test board_mesh_hub -- remote_board_join_auto_creates_missing_owner_board_and_launch_returns_board_id membership_boundary_remote_worker_replay_after_rejoin remote_board_mcp_post_and_read` -> **PASS** (3 passed, 0 failed)
- `cargo test --locked -p goat2-host --test remote_dispatch_pen2 -- auto_inferred_remote_worktree_launch_task_create_and_auto_host_routing remote_launch_with_github_repo_bootstraps_bare_repo_without_project_registration remote_launch_files_by_cwd_and_refuses_a_worktree_without_a_repository a_remote_launch_without_a_folder_is_refused_and_never_lands_in_the_peers_home` -> **PASS** (4 passed, 0 failed)
- `cargo test --locked -p goat2-host --test pen_links_two_hosts -- host_status` -> **PASS** (5 passed, 0 failed)
- `cargo clippy --locked -p goat2-contracts -p goat2-board -p goat2-host-api -p goat2-host-mesh -p goat2-host-ports -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host-mcp-dispatch --lib --tests -- -D warnings` -> **PASS** (0 warnings, 0 errors)
- `pnpm check:ratchets` -> **PASS** (`host-core-src-lines` `91445 / 91495`, `prompt-budget` `15110 / 15129`, `rust-file-lines-over-1000` `134 / 134`, `mcp-catalog-codegen: in sync`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> verified post-commit (0 findings)
- `NOT RUN:` Full-workspace `cargo test --workspace`, full `pnpm typecheck`, macOS/Windows cross-platform CI suites (deferred to GitHub PR CI per focused local test directive).

## Open Gaps
None blocking merge. Broader workspace and cross-platform CI validation will run on the PR created from the delivered git bundle.
