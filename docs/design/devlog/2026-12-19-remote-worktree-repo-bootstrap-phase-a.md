# 2026-12-19 — Zero-Registration Managed Bare Repo + Worktree Bootstrap for Remote `thread.launch` (Phase A)

- **Branch**: `feat/remote-worktree-repo-bootstrap`
- **Base**: `origin/fix/thread-launch-worktree-baseref` (`09cbaa11a5`, PR #6400)
- **Work Class**: **C4** (public wire/MCP contracts, URL/SSRF/path-TOCTOU/Git-hook security boundaries, Pen 2 peer capability gating)

## Problem

When `thread.launch` targeted a fresh remote Pen 2 host (such as `cc-01..10` or a brand-new cloud VM) with `workspaceStrategy: { type: "worktree" }`, both origin (`require_remote_launch_folder`) and peer (`default_folder_refusal`) refused with `remote_target_folder_required` / `folder_missing` because no local checkout or project was registered on that host — even for public HTTPS / GitHub repositories.

## Architecture (Phase A — Clean-Room, Security-Hardened)

### 4-Layer Vertical Wiring Table

| Layer | Components / Files | Responsibility | Verification |
|---|---|---|---|
| **1. Core / Pure Logic** | `crates/goat2-host-worktree/src/worktree/managed_repo.rs`, `managed_repo/pin.rs`, `git.rs`, `git/hardening.rs`, `preflight.rs`, `create.rs`, `create/branch.rs`, `attach.rs`, `prepare.rs`, `prepare/flow.rs`, `setup_script.rs` | Deterministic `<data_dir>/repos/<host>/<owner>/<repo>.git` (`0700`) standard bare repository with explicit `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*` (never `--mirror`), detached `HEAD` synced to `refs/remotes/origin/HEAD`, pinned-root TOCTOU guards (`openat(O_NOFOLLOW \| O_DIRECTORY)` + `mkdirat(0o700)` + `fstat` root walk + `renameat`), per-repo async mutex + OS advisory lock (`flock`), bounded non-interactive fetch with disk-space precheck, `core.hooksPath=/dev/null`, fail-closed `repository_actions_enabled = false`, and explicit `GIT_DIR` bare-repo probing (`--is-bare-repository --git-common-dir`) under `safe.bareRepository=explicit`. | `cargo test --locked -p goat2-host-worktree` (local bare fixture, zero network). |
| **2. Contracts / Wire / FFI** | `crates/goat2-contracts/src/workspace.rs`, `src/mcp_ops/launch_input.rs`, `packages/contracts-rs/{src/generated,schema}/*`, `crates/goat2-host-peer/src/peer.rs`, `src/peer_io.rs`, `src/rpc/body.rs` | `HttpsRepoUrl` (HTTPS-only canonical URL, rejecting `file://`, `ssh://`, `http://`, `git://`, `ext::`, local paths, credentials, query/fragment, traversal, loopback/private/link-local SSRF), `GithubRepoSlug` (`owner/repo` -> `https://github.com/owner/repo.git`), mutually exclusive optional `repoUrl` / `githubRepo` on `WorkspaceStrategy::Worktree`, `MESH_CAP_REMOTE_REPO_BOOTSTRAP = "remote_dispatch.repo_bootstrap/1"` in `MESH_CAPABILITIES`, regenerated TS & JSON schemas. | `cargo test --locked -p goat2-contracts -p goat2-host-peer`, `cargo test --locked -p goat2-host-ws --test wire_budget`. |
| **3. MCP / Remote Dispatch / Adapters** | `crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json`, `crates/goat2-host-ports/src/mcp/remote_dispatch.rs`, `crates/goat2-host-core/src/mcp/remote_dispatch/{mod.rs,peer_handshake.rs,thread_launch.rs,remote_launch.rs,peer_launch.rs}`, `crates/goat2-host-core/src/worktree/wiring.rs` | Catalog schema exposes `repoUrl` / `githubRepo` within `prompt_budget` + `wire_budget`; `require_remote_launch_folder` accepts `repoUrl`/`githubRepo` (and refuses combining with `projectId`, `cwd`, or `scratch: true`); `remote_launch.rs` gates outbound launches on `MESH_CAP_REMOTE_REPO_BOOTSTRAP` (`remote_outdated` pre-send refusal); `peer_launch.rs` & `thread_launch.rs` route to deterministic `<data_dir>/repos/...` root without project registration while keeping existing `projectId`/`cwd` paths untouched. | `cargo test --locked -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp-catalog`, Pen 2 remote dispatch tests. |
| **4. Defaults / Security / Cleanup** | `managed_repo.rs` (`StagingDirGuard`, `0700`, `core.hooksPath=/dev/null`, `protocol.file.allow=never` in prod), `setup_script.rs` (`is_managed_bare_repo_root` -> `RepositoryActionRefusal::Disabled`), `create.rs` (`-c core.hooksPath=/dev/null` on `worktree add`) | Zero hook execution (`core.hooksPath=/dev/null` in bare repo config and `-c` override), zero auto-execution of untrusted `goat.json` scripts (`repository_actions_enabled = false`), private staging dir cleanup on error/cancel, zero orphan temp directories. | Negative security tests (malicious `goat.json`, planted executable `post-checkout` hook, symlink leaf, critical disk space, failed fetch staging cleanup). |

## Key Design Decisions

1. **Standard Bare Repo + Detached `HEAD` (Never `--mirror`)**:
   - `git clone --mirror` maps `refs/heads/*:refs/heads/*`, colliding with local branches created by `git worktree add -b`.
   - Instead, `managed_repo.rs` initializes a bare repo, sets `core.hooksPath=/dev/null` before any network traffic, sets `remote.origin.fetch = +refs/heads/*:refs/remotes/origin/*`, fetches `--no-tags --prune`, syncs `refs/remotes/origin/HEAD`, and updates bare `HEAD` as a detached commit OID (`git update-ref --no-deref HEAD <sha>`). This keeps `refs/heads/*` clean (even `branch: "main"` works without stale collisions) while keeping `git worktree add ... HEAD` functional.
2. **Asynchronous Preparation (No Pen 2 RPC Timeout)**:
   - `peer_launch.rs` resolves the deterministic `<data_dir>/repos/<host>/<owner>/<repo>.git` path synchronously (zero network), stages `WorktreePreparation::Preparing`, and returns immediately. The thread's `Actor` executes `ensure_managed_bare_repo` inside `prepare/flow.rs` with full cancellation and Retry support.
3. **Scoped Explicit `GIT_DIR` Preserving `safe.bareRepository=explicit`**:
   - `SERVER_GIT_CONFIG` keeps `safe.bareRepository=explicit` globally. `Git::for_bare_repo(bare_root)` sets `GIT_DIR` strictly when `cwd == bare_root`, never when running commands inside linked worktree checkouts or unrelated folders.

## Follow-Up: Phase B (Pen 2 Git Smart-HTTP Relay)

Phase A covers public HTTPS and host-credentialed HTTPS repositories without local project registration. Private repositories whose credentials or local commits live only on the origin machine will be handled in **Phase B: Pen 2 Git Smart-HTTP Relay**, allowing a remote peer to fetch objects over the authenticated Pen 2 stream without copying credentials or SSH keys to the remote machine.

## Verification Receipts

*(Updated upon completion of verification gates and independent `gpt-6.3-astra` review.)*
