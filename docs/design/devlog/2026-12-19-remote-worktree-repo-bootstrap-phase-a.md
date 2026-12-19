# 2026-12-19 — Zero-Registration Managed Bare Repo + Worktree Bootstrap for Remote `thread.launch` (Phase A)

- **Branch**: `feat/remote-worktree-repo-bootstrap`
- **Base**: `origin/goat2` (`4728dbba17e5e43490f79a3bf4faaa0a537e8ab9`, includes merged PR #6400 `fix/thread-launch-worktree-baseref`)
- **Reviewed & Approved Code SHA**: `8e58868f2898413f280795c382701bfc9f24ab63`
- **Work Class**: **C4** (public wire/MCP contracts, HTTPS/SSRF/DNS-rebinding/path-TOCTOU/Git-hook/submodule/process-group security boundaries, Pen 2 peer capability gating)
- **Independent C4 Review**: `codex / gpt-6.3-astra` (`reasoningEffort: "high"`, `serviceTier: "default"`), 9 rounds -> **`VERDICT: APPROVE` (0 P0, 0 P1)** on `4728dbba17e5e43490f79a3bf4faaa0a537e8ab9..8e58868f2898413f280795c382701bfc9f24ab63`

## Problem

When `thread.launch` targeted a fresh remote Pen 2 host (such as a newly provisioned cloud VM) with `workspaceStrategy: { type: "worktree" }`, both origin (`require_remote_launch_folder`) and peer (`default_folder_refusal`) refused with `remote_target_folder_required` / `folder_missing` because no local checkout or project was registered on that host — even for public HTTPS / GitHub repositories.

## Architecture (Phase A — Clean-Room, Security-Hardened)

### 4-Layer Vertical Wiring Table

| Layer | Components / Files | Responsibility | Verification |
|---|---|---|---|
| **1. Core / Worktree & Security Engine** | `crates/goat2-host-worktree/src/worktree/managed_repo.rs`, `managed_repo/{git_ops.rs,pin.rs,pin_spawn.rs,transport.rs,tests.rs}`, `git.rs`, `git/hardening.rs`, `preflight.rs`, `create.rs`, `create/branch.rs`, `attach.rs`, `prepare.rs`, `prepare/flow.rs`, `setup_script.rs`, `managed_record.rs`, `inventory_core.rs`, `cleanup_core.rs`, `remove_core.rs`, `removal.rs`, `snapshot.rs`, `admin.rs`, `crates/goat2-host-worktree-runtime/src/worktree/{cleanup_run/mod.rs,cleanup_run/plan.rs,remove_host.rs,restore/*}` | Deterministic `<data_dir>/repos/<host>/<owner>/<repo>--<hash12>.git` (`0700`) standard bare repository with explicit `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*` (never `--mirror`), detached `HEAD` synced to `refs/remotes/origin/HEAD`; loopback HTTPS CONNECT proxy (`HttpsConnectGuard`, RFC 9110 `407 Proxy-Authenticate: Basic`, DNS-rebinding & private/loopback/link-local IP blocking, bounded `JoinSet`); Unix descriptor-bound `posix_spawn` + `posix_spawn_file_actions_addfchdir_np` (`GIT_DIR=.`) with `waitid(P_PID, ..., WEXITED \| WNOWAIT)` + per-child waiter owning `hold_until_exit` (locks + staging cleanup) through `waitpid`; cross-platform host-runtime/secret env scrubbing; strict fail-closed local-only single-value identity verification (`git config --local --null --get-all` + strict config grammar); physical-first ancestor discovery & cross-checkout alias rejection; durable bare-repo ownership root for linked children; scoped explicit `GIT_DIR` across inventory, cleanup, snapshot capture/restore/expiry, and removal under `safe.bareRepository=explicit`; fail-closed suppression of hooks (`core.hooksPath=/dev/null`), `goat.json` setup scripts, submodules, and unguarded `ls-remote`/`fetch` fallbacks. | `cargo test --locked -p goat2-host-worktree` (314/314 passed, 0 failed), `cargo test --locked -p goat2-host-worktree-runtime scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree` (1/1 passed). |
| **2. Contracts / Wire / FFI** | `crates/goat2-contracts/src/workspace.rs`, `src/mcp_ops/launch_input.rs`, `packages/contracts-rs/{src/generated,schema}/*`, `crates/goat2-host-peer/src/peer.rs`, `src/peer_io.rs`, `src/rpc/body.rs` | `HttpsRepoUrl` (canonical HTTPS-only URL, rejecting `file://`, `ssh://`, `http://`, `git://`, `ext::`, local paths, embedded credentials, query/fragment, traversal, non-public SSRF hosts), `GithubRepoSlug` (`owner/repo` -> `https://github.com/owner/repo.git`, preserving repeated `.git` suffixes deterministically), mutually exclusive optional `repoUrl` / `githubRepo` on `WorkspaceStrategy::Worktree`, `MESH_CAP_REMOTE_REPO_BOOTSTRAP = "remote_dispatch.repo_bootstrap/1"` in `MESH_CAPABILITIES`, regenerated TS & JSON schemas enforcing `"not": { "required": ["repoUrl", "githubRepo"] }`. | `cargo test --locked -p goat2-contracts -p goat2-host-peer`, `cargo test --locked -p goat2-host-ws --test wire_budget` (6/6 passed). |
| **3. MCP / Remote Dispatch / UI & Adapters** | `crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json`, `crates/goat2-host-ports/src/mcp/remote_dispatch.rs`, `crates/goat2-host-core/src/mcp/remote_dispatch/{mod.rs,peer_handshake.rs,thread_launch.rs,remote_launch.rs,peer_launch.rs,ui_start.rs}`, `crates/goat2-host-core/src/core/commands/{routing.rs,execute_0_1.rs,execute_2_3.rs}`, `crates/goat2-host-core/src/core/actor/preparation.rs`, `crates/goat2-host-core/src/worktree/{wiring.rs,inventory.rs}` | Catalog schema exposes `repoUrl` / `githubRepo` within `prompt_budget` + `wire_budget`; `require_remote_launch_folder` accepts `repoUrl`/`githubRepo` while refusing combinations with `projectId`, `cwd`, or `scratch: true`; `remote_launch.rs` and `ui_start.rs` gate outbound launches on `MESH_CAP_REMOTE_REPO_BOOTSTRAP` (`remote_outdated` / `NotAvailable` pre-send refusal); `routing.rs` rejects `repoUrl`/`githubRepo` on `send_input` locally before `UiThreadControl` RPC; `peer_launch.rs`, `thread_launch.rs`, and `preparation.rs` route cleanly to deterministic `<data_dir>/repos/...` without project registration while keeping existing `projectId`/`cwd` behavior unchanged. | `cargo test --locked -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp-catalog`, `remote_dispatch_pen2` (2/2 passed), `remote_ui_thread_start` (1/1 passed). |
| **4. Defaults / Security / Cleanup** | `managed_repo/{pin.rs,pin_spawn.rs,transport.rs,git_ops.rs}`, `setup_script.rs`, `create.rs`, `snapshot.rs`, `removal.rs`, `cleanup_run/mod.rs` | Zero hook execution (`core.hooksPath=/dev/null` in bare config and `-c` override), zero auto-execution of untrusted `goat.json` scripts (`repository_actions_enabled = false`), zero submodule network fetches, zero unguarded `ls-remote`/fallback fetches, `0700` exact dir permissions, per-repo async mutex + cancellable OS file lock + staging cleanup held in the background waiter until `waitpid` confirms exit, full scheduled cleanup + snapshot capture/restore/expiry support. | Negative security tests covering SSRF/IP-block via real `git ls-remote` + `run_pinned_git`, `GIT_CONFIG_PARAMETERS` & global `insteadOf` isolation, malicious `goat.json`, genuine gitlink submodule, planted hook, symlink leaf, cross-checkout directory aliases, malformed/ambiguous config syntax, critical disk space, lock cancellation, and early-abort `hold_until_exit` drop lifetime. |

## Key Design Decisions

1. **Standard Bare Repo + Detached `HEAD` (Never `--mirror`)**:
   - `git clone --mirror` maps `refs/heads/*:refs/heads/*`, colliding with local branches created by `git worktree add -b`.
   - Instead, `managed_repo.rs` initializes a bare repo in a private `0700` staging directory, sets `core.hooksPath=/dev/null` before any network traffic, configures `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*`, fetches `--no-tags --prune` through `HttpsConnectGuard`, syncs `refs/remotes/origin/HEAD`, updates bare `HEAD` as a detached commit OID, and publishes atomically via `renameat` with post-publication `(dev, ino)` verification.
2. **Asynchronous Preparation (No Pen 2 RPC Timeout)**:
   - `peer_launch.rs` resolves the deterministic `<data_dir>/repos/<host>/<owner>/<repo>--<hash12>.git` path synchronously (zero network), stages `WorktreePreparation::Preparing`, and returns immediately. The thread `Actor` runs `ensure_managed_bare_repo` inside `prepare/flow.rs` with full cancellation and Retry support.
3. **Scoped Explicit `GIT_DIR` Preserving `safe.bareRepository=explicit`**:
   - `SERVER_GIT_CONFIG` keeps `safe.bareRepository=explicit` globally. `Git::for_bare_repo(bare_root)` sets `GIT_DIR` strictly when `cwd == bare_root` after strict positive verification (`is_verified_managed_bare_repo`), never on linked worktree checkouts or unrelated folders.

## Independent C4 Review Audit Trail (`codex / gpt-6.3-astra`, `high`, `default` tier)

- **Round 1** (`5828adfec3`): Found 4 P0 / 8 P1 (redirect/SSRF controls, recursive submodule bypass, arbitrary bare-cwd trust, post-pin mutable paths, UTF-8/Windows locks, case-collision hash, HEAD sync guessing, refresh disk check, ungated `ui_start`, inventory/restore `GIT_DIR`). All fixed.
- **Round 2** (`60c8cdaccb`): Found 4 P0 / 4 P1 (`407` missing `Proxy-Authenticate`, fallback fetch & `GIT_CONFIG_PARAMETERS`, linked checkout child provenance, descriptor-bound `posix_spawn` execution, original segment walk, lifecycle `GIT_DIR`, `ExistingWorktree` scoping, remote `send_input` early rejection). All fixed.
- **Round 3** (`cb8161a5bc`): Found 1 P0 / 6 P1 (nested checkout discovery, bounded drain + descendant reaping, UTF-8 boundary truncation in `emit_redacted_lines`, host runtime env scrubbing, scheduled cleanup snapshot publish/expire & `admin::lock_resolved`, durable bare-repo ownership root for linked children, strict identity verification). All fixed.
- **Round 4** (`d0e0bde812`): Found 1 P0 / 5 P1 (physical-first cwd discovery & cross-checkout alias rejection, exact origin match in sync verifier, blocking unguarded `ls-remote` on missing `origin/HEAD`, `waitid(WNOWAIT)` + coordinated PGID reaper, cross-platform host env scrub, current-branch preservation for source-free linked launches). All fixed.
- **Round 5** (`68ed354ab2`): Found 0 P0 / 2 P1 (local-only single-value config lookup immune to global `insteadOf`, explicit `waitid` error check + off-worker bounded reaping). All fixed.
- **Round 6** (`9e28773c00`): Found 0 P0 / 2 P1 (`git config --local --null --get-all` count-first raw parsing with truncation check, `hold_until_exit` preserving locks & staging through background `waitpid`). All fixed.
- **Round 7** (`9c5c7af539`): Found 0 P0 / 2 P1 (strict fail-closed config parser + exact raw canonical equality, moving `hold_until_exit` directly into already-running per-child blocking `waiter_task` with zero drop-time thread spawn). All fixed.
- **Round 8** (`6276595a7b`): Found 0 P0 / 1 P1 (rejecting legacy dotted `[section.sub]` headers such as `[remote.origin]` and applying the descriptor-bound strict config parser identically inside `verify_existing_repo_identity`). Fixed.
- **Round 9** (`8e58868f2898413f280795c382701bfc9f24ab63`): **`VERDICT: APPROVE` (0 P0, 0 P1)**. Remaining non-blocking P2 note: generated `packages/contracts-rs/src/generated/WorkspaceStrategy.ts` keeps optional `repoUrl?`/`githubRepo?` fields per `ts-rs` struct-variant generation while Rust `Deserialize`, JSON Schema, and the MCP catalog strictly enforce mutual exclusion.

## Follow-Up: Phase B (Pen 2 Git Smart-HTTP Relay)

Phase A covers public HTTPS repositories without local project registration. Private repositories whose credentials, SSH keys, or local unpushed commits live only on the origin machine will be handled in **Phase B: Pen 2 Git Smart-HTTP Relay**, allowing a remote peer to fetch objects over an authenticated Pen 2 relay stream without copying credentials or SSH keys to the remote host.

## Verification Receipts (Fresh on Approved Code SHA `8e58868f2898413f280795c382701bfc9f24ab63`)

All commands ran on Linux (`CARGO_BUILD_JOBS=4`, `TMPDIR=/tmp`):

- `cargo test --locked -p goat2-contracts -p goat2-host-core -p goat2-host-mcp-catalog -p goat2-host-peer`:
  - `goat2-contracts`: 181 unit + all integration tests passed, 0 failed
  - `goat2-host-core`: 651 passed, 0 failed (1 ignored)
  - `goat2-host-mcp-catalog`: 36 passed, 0 failed
  - `goat2-host-peer`: 82 passed, 0 failed
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-ports -p goat2-host-worktree`:
  - `goat2-host-ports`: 394 unit + 1 `untrusted_json` passed, 0 failed
  - `goat2-host-worktree`: 314 unit + 1 filtered + 0 doc-test failures (`314 passed; 0 failed`)
- `cargo test --locked -p goat2-host-worktree-runtime scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree`: `1 passed; 0 failed`
- `cargo test --locked -p goat2-host-ws --test wire_budget`: `6 passed; 0 failed`
- `cargo test --locked -p goat2-host --test remote_dispatch_pen2 remote_launch_with_github_repo_bootstraps_bare_repo_without_project_registration`: `1 passed; 0 failed`
- `cargo test --locked -p goat2-host --test remote_dispatch_pen2 mixed_version_peer_without_lineage_capability_receives_strict_v1_launch_frame`: `1 passed; 0 failed`
- `cargo test --locked -p goat2-host --test remote_ui_thread_start ui_start_and_send_message_enforce_repo_source_placement_and_capability_gate`: `1 passed; 0 failed`
- `cargo clippy --locked -p goat2-contracts -p goat2-host-worktree -p goat2-host-worktree-runtime -p goat2-host-ports -p goat2-host-peer -p goat2-host-core --all-targets -- -D warnings`: exit 0 (0 warnings)
- `cargo fmt --all --check`: exit 0
- `python3 scripts/check-layers.py --manifests` & `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`: `ok, 74 crates, 0 without a layer, 0 layer violations`
- `pnpm check:ratchets`: exit 0 (0 regressions across all ratchets, unwired seams, perf guards, and MCP catalog codegen)
- `node scripts/check-discipline.ts 4728dbba17e5e43490f79a3bf4faaa0a537e8ab9 HEAD`: `discipline: 0 finding(s)`
- `git diff --check 4728dbba17e5e43490f79a3bf4faaa0a537e8ab9..HEAD`: exit 0

### Unrun Checks

- `NOT RUN:` Live network clone against public GitHub HTTPS endpoints (all unit and Pen 2 integration tests use isolated local bare fixtures and loopback `HttpsConnectGuard` without external network access).
- `NOT RUN:` Native macOS and Windows host builds/test suites (verified on Linux x86_64 only; cross-platform host-env scrub predicates are covered by unconditional portable unit tests).
- `NOT RUN:` 50-run loaded flake proof for fake-child deadline tests (test uses deterministic `READY` / `ABORT_READY` synchronization per `AGENTS.md`).
