# Unified Cross-Machine / Multi-Path / Bare-Worktree Repository Grouping

- **Date:** 2026-12-21
- **Base:** `origin/goat2` (`8ea71918201`)
- **Mode:** Scoped `$cxc-loop` (PABCD HOTL) across 3 staged PRs (Phase 1 -> Phase 2 -> Phase 3)

## 1. Problem Summary

Checkouts of the same Git repository across local clones (`goat`, `goat2`, `goat2_review`), remote machines, deleted worktrees, and managed bare-repository caches (`<repo>--<hash12>.git`) currently fragment into 10+ separate rows in the sidebar because:

1. Managed bare repositories fail `resolve_main_checkout` and `resolve_repository_identity_probed` under `safe.bareRepository=explicit` (`--git-dir=.` and `goat2.managedCanonicalUrl` are not yet read), leaving `repositoryKey = None` and exposing raw cache names (`goat--<hash12>.git`).
2. `remoteCardMatch` gives up (`null`) when multiple local groups share the same `repositoryKey` and the remote folder name differs (e.g. `goat2_review` or bare cache).
3. `folderBucketsOf` includes machine `scope` inside `repo\0${scope}\0${repositoryKey}`, forcing identical repositories on different machines into separate rows.
4. `ThreadCard` does not persist `repositoryKey` or `checkout` metadata, so once a worktree is cleaned up on disk, live probes return `Workspace::Missing` and split historic threads into ghost folder buckets.
5. Local-only or fork/alias checkouts lack `ssh -G` host alias canonicalization and a safe 2nd-tier Root Commit SHA identity fallback.
6. Grouped cross-machine projects need unified `+` New Thread default target selection (remembering last-used machine/checkout -> local main checkout -> most recent remote checkout), a 1-click switcher, reversible manual group/ungroup overrides, and cross-surface mobile parity.

## 2. 4-Layer Wiring Table (Phases 1–3)

| Layer | Phase 1 (Immediate Unification) | Phase 2 (Persistence + 2nd-Tier ID) | Phase 3 (Unified UX + Parity) |
|---|---|---|---|
| **1. Core / Logic** | `goat2-host-projects` bare `--git-dir=.` & `managedCanonicalUrl` identity + `folderPlacement.ts` bare suffix strip | `repository_identity` `ssh -G` alias canonicalization + shallow-safe Root Commit SHA (`--max-parents=0 --first-parent`) | `groupTargetMemory.ts` last-used target + local main checkout preference + reversible override helpers |
| **2. Contracts / Store** | Shared `packages/contracts-rs/src/folderPlacement.ts` bare-cache label helper (no wire break) | `goat2-contracts` `ThreadCard` persisted `repository_key` / `root_commit_sha` / `checkout` + `goat2-thread-store` fold/persist | `sidebarProjectGroupingOverrides` per-checkout & folder-bucket override support |
| **3. Host / Client / UI** | `remoteProject.ts` deterministic multi-match + `projectFolderBuckets.ts` cross-machine `repo:` merge + local key match | `repository_keys.rs` & `card_overlay.rs` live-first + persisted fallback on missing worktrees; web guarded root-SHA merge | `ThreadSidebarProjectsView.tsx` reversible ungroup/group menu + `NewThreadMachinePicker.tsx` / `newThreadDraft.ts` 1-click switcher |
| **4. Defaults / Mobile / Proof** | Rust unit tests + Vitest + Web Playwright screenshot + `check:ratchets` + `check-discipline` | Store persistence & restart tests + shallow/fork negative tests + `ci:rust-test`/`ci:web` | `apps/mobile` grouping overrides + Native iOS `ThreadProjectLabel.swift` & Android Kotlin bare-label parity + simulator/headless proofs |

## 3. Research & Clean-Room Invariants

- **Shallow clone guard:** Never compute Root Commit SHA on shallow repositories (`git rev-parse --is-shallow-repository == true`), where Git reports grafted boundary commits as roots.
- **Multiple root commits:** Use `--first-parent --max-parents=0 HEAD` so subtree merges do not alter the primary branch's root identity.
- **False-merge guard:** Two checkouts with two distinct confirmed remote `repositoryKey`s NEVER auto-merge on Root Commit SHA alone (prevents unrelated repos cloned from a shared template from collapsing).
- **Logical vs physical key separation:** Logical group keys govern display grouping; physical `(machine, path)` keys govern execution routing, overrides, and collapse state. Never route execution by path alone.
- **Credentials & hardening:** Never surface `url.*.insteadOf` rewrites or URL credentials; keep `safe.bareRepository=explicit` with explicit `--git-dir=.` only when `HEAD` exists directly at `cwd`.

## 4. Progress & Verification Ledger

- **Phase 1 (`feat/unified-repo-grouping-p1`):**
  - **A-Gate (`thr_e4ec8a826751a05cfaef117f9411660b`, Codex `gpt-6.1-terra` high):** Resolved all 4 P1 findings before build:
    1. Per-card scope admission (`admittedLocalThreadKeysOf` -> `admittedThreadKeys` in `projectScope.ts`, `Sidebar.logic.ts`, `routeReveal.ts`, `sidebarPartitionCache.ts`, `ThreadSidebarList.tsx`) so local project-less repo matches survive project-scope filtering without colliding on shared synthetic folder IDs.
    2. Grouping policy & override awareness (`groupingMode` + `isRepoGroupedSnapshot` in `remoteProject.ts`, `sidebarProjects.ts`, `projectFolderBuckets.ts`) so `separate` mode and explicit per-checkout `separate` overrides are respected.
    3. Bounded detached probe (`Workspace::GitOrPlain { has_head_marker }` + `canonicalize_bounded` in `repository_identity/mod.rs`) so bare `HEAD` checks and canonicalization never run directly on Tokio workers.
    4. Two-pass conflict-safe union-find in `projectFolderBuckets.ts` preventing transitive merges across distinct `repositoryKey`s even when cards share a physical path or unkeyed bridge.
  - **C-Gate R1 (`thr_e4ec8a826751a05cfaef117f9411660b`, Codex `gpt-6.1-terra` xhigh):** Resolved all 6 P1 blockers:
    1. Filter `byKey` / `byKeyAndFolder` through `isEligibleKeyCandidate` BEFORE `only(byKey)` so a single local project with a per-checkout `separate` override never absorbs unmatched same-repo cards, and global `separate` disables cross-checkout repo merges.
    2. Enforce `repository_path` repo-relative path equality in both `sidebarProjects.ts` (`cardRepoPathKeyOf`) and `projectFolderBuckets.ts` (`repoRelativePathOf` requiring exact `checkout.mainRoot`).
    3. Pass full `ProjectGroupingSettings` (`sidebarProjectGroupingMode` + `sidebarProjectGroupingOverrides`) into `ThreadSidebarProjectsView` and `folderBucketsOf` so per-checkout `separate` overrides constrain fallback buckets.
    4. Resolve local containment against ALL `projectGroups` (never filtered by `scopedKeys`) before checking scope membership in both `admittedLocalThreadKeysOf` and `ThreadSidebarProjectsView`.
    5. Restrict `goat2.managedCanonicalUrl` reading strictly to bare repositories (`is_bare == true`) using isolated `--local --null --get-all` (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`).
    6. Parse all NUL-delimited `goat2.managedCanonicalUrl` entries before validating values so empty + valid duplicates fail closed.
  - **C-Gate R2 (`thr_e4ec8a826751a05cfaef117f9411660b`, Codex `gpt-6.1-terra` xhigh):** Resolved both remaining P1 blockers:
    1. Pass full `ProjectGroupingSettings` (mode + overrides) into `remoteCardGroupOf`, `localCardGroupOf`, `remoteScopedProjectKeysOf`, `admittedLocalThreadKeysOf`, `ThreadSidebarProjectsView`, and `ThreadSidebarList`, evaluating the source card's own physical checkout override before matching or admitting into registered groups (cache keyed by mode + serialized overrides).
    2. Key per-checkout override lookup in both matching and `folderBucketsOf` on physical checkout paths (`cardPhysicalPathsOf`: non-local `worktreePath`, then `cardFolderOf`) rather than `placement.root` (`checkout.mainRoot`), keeping an explicitly separated linked worktree in its own physical folder bucket while preserving `mainRoot` for repo-relative path math.
  - **Checks:** `cargo fmt --check`, `cargo clippy -p goat2-host-projects --all-targets -- -D warnings`, `cargo test -p goat2-host-projects repository_identity` (15/15), `vitest run` on sidebar tests (72/72), `vp test run src/goat2/shellProjection.test.ts` (19/19), `pnpm --filter @goat2/web typecheck`, `pnpm check:i18n`, `check-web-flat.mjs`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `goat-browser-e2e.ts --scene demo-fleet-rows` (4/4 Light/Dark Desktop/Mobile).
  - **Merged:** PR #6936 (`https://github.com/goat-si/goat/pull/6936`) squash-merged into `origin/goat2` at `30d374a1feb` (40/40 CI checks green).
- **Phase 2 (`feat/unified-repo-grouping-p2`, based on `30d374a1feb`):**
  - **A-Gate (`thr_47364b7deee94d799df5cbdd82116bf0`, Codex `gpt-6.1-terra` high):** Resolved all 4 P1 hazards before build:
    1. Recovery / replay / checkpoint / equal-seq persistence: `crates/goat2-thread-store/src/store/recovery.rs` preserves `(repository_key, root_commit_sha, checkout)` as one atomic generation across full log replay, checkpoint replacement, and equal-seq `card.json` vs SQLite index reconciliation; `update_repository_metadata` in `store/read.rs` restores `native_loaded` before writing `card.json` and updates SQLite without mutating `goat.jsonl`, `applied_seq`, or `updated_at`.
    2. Atomic generation updates (`FolderProbe::Missing | FolderProbe::Resolved`): `Missing` preserves persisted/seeded identity (surviving deleted worktrees across restarts); `Resolved` replaces `(repository_key, root_commit_sha, checkout)` as one unit so folders reused as non-Git plain directories or different/shallow repos clear stale identity without cross-generation mixing.
    3. Permutation-invariant connected-component Root Commit SHA grouping (`projectFolderBuckets.ts` Pass 1b): only cards whose effective per-card mode is `repository` (excluding global and per-card `separate` and `repository_path` overrides) participate; connected components with >1 distinct confirmed `repositoryKey` never merge across remote repos and only group unkeyed nodes with each other.
    4. Safe pure-Rust SSH alias canonicalization (`crates/goat2-host-projects/src/projects/repository_identity/ssh_config.rs`): parses `~/.ssh/config` `Host` / `HostName` / bounded `Include` directly while strictly ignoring `Match` blocks (zero subprocess execution, zero `Match exec` risk), keeping unconfigured dotless `insteadOf` shorthands rejected and stripping all credentials.
  - **Companion folding (`f73eba0e19`):** Folded `strip_managed_bare_repo_suffix` / `project_title_for_root` in `goat2-host-worktree` and `seed_from_workspace_strategy` in `goat2-host-ports` + `goat2-host-core/src/core/commands/create.rs`.
  - **C-Gate R1 (`thr_47364b7deee94d799df5cbdd82116bf0`, Codex `gpt-6.1-terra` xhigh):** Resolved all 4 P1 blockers:
    1. Enforce `ensure_ready`, `write_gate`, and `sync_log` in `update_repository_metadata` whenever a write is needed (while keeping an immediate zero-I/O fast-path when unchanged or deleted).
    2. Use `reconcile_repository_identity` in `recovery.rs` so equal-or-newer cached non-log generations (including confirmed non-Git `{ main_root: None }`) are never overwritten by older checkpoints or replays.
    3. Suppress shared `folder:root:<sha>` collapse aliases on conflicted SHA connected components (`conflictedShas`) in `projectFolderBuckets.ts` so collapsing one bucket never collapses sibling conflicted buckets.
    4. Track per-card persistence failures in `persist_and_republish` and schedule a zero-polling bounded retry timer (`retry_folders` + `tokio::select!`) in `repository_keys::sync`.
  - **C-Gate R2 (`thr_47364b7deee94d799df5cbdd82116bf0`, Codex `gpt-6.1-terra` xhigh):** Resolved both remaining edge cases:
    1. Track `identity_checkpoint_seq` on `Replayed` in `goat2-thread-store` (`store.rs` + `recovery.rs`) so `reconcile_repository_identity` compares against the checkpoint's own seq rather than the post-tail `applied_seq`, preventing an older checkpoint from overwriting newer non-log identity when trailing non-checkpoint events replay.
    2. Retain the confirmed `FolderIdentity` inside `retry_folders` in `repository_keys::sync` and retry `persist_and_republish` directly on timer wakeup so worktree deletion or transient probe errors before retry never lose the confirmed identity.
  - **Checks:** `goat2-contracts` (`generated`, `frozen_v1`, `repository_key`), `goat2-host-projects repository_identity` (18/18), `goat2-host-worktree strip_managed_bare_repo_suffix`, `goat2-thread-store` `update_repository_metadata`, `goat2-host-core repository_keys` (2/2), `cargo clippy -D warnings` on all 7 touched Rust crates, `vitest` sidebar suite (49/49), `pnpm --filter @goat2/web typecheck`, `check-discipline`.
  - **PR #6948 (`feat/unified-repo-grouping-p2`):** Opened at `595b4611020`, `host-core-src-lines` (`91484 / 91495`), `Fast Rust check`, `Fast Windows Rust check`, `PR Rust clippy`, `host-it-1..3`, `unit-3-of-3`, `UI screenshot`, `Repo Hygiene` all green; holding merge for active `GOAT2_MERGE_FREEZE` + trunk fix `#6955`.
- **Phase 3A (`feat/unified-repo-grouping-p3a`, stacked on Phase 2):**
  - Implemented per-group last-used target memory & smart `+` target resolution (`apps/web/src/sidebar/groupTargetMemory.ts`: remembered `(machine, checkout)` -> local main non-auxiliary checkout -> most recent active remote machine).
  - Enhanced `matchCarriedProject` (`apps/web/src/newThreadDraft.ts`) to pick clean main checkouts deterministically on multi-clone target machines, and added a 1-click grouped local checkout switcher inside `NewThreadMachinePicker.tsx` (single control grammar per surface, zero extra toolbar buttons).
  - Added reversible overflow menu actions (`Keep separate`, `Group by repository`, `Reset grouping to default`) + quiet monochrome separated-override indicator (`data-project-grouping-override="separate"`) on both registered project groups and repository folder buckets (`ThreadSidebarProjectsView.tsx`, `projectFolderBuckets.ts`, all 9 web i18n locales).
  - **Checks:** `pnpm check:i18n` (9 languages, 0 missing keys), `vitest` (53/53), `pnpm --filter @goat2/web typecheck`.
- **Phase 3B (All-Surface Mobile & Native iOS/Android Parity):** Next.
