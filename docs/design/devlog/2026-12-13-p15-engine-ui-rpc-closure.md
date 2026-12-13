# P15 Engine-to-UI/RPC Closure (`antigravity_recovery`, `P15-6`, `P15-PR5`, `P15-PR6`)

- **Date:** 2026-12-13
- **Base:** `origin/goat2` (`3981a027f9f`)
- **Scope:** Close four P15 engine-only gaps across ACP recovery, ThreadGroup pagination & remote force-stop, Task Folder & Secrets checks, and Pen 2 worktree pack handoff.

## Architecture & Changes

1. **`P15-PR4` (`crates/goat2-engine-acp/src/agents/antigravity_recovery.rs`):**
   - Added mid-turn failure classifier (`TransientTransportDrop`, `QuotaExhausted` with `quotaResetTimeStamp` extraction from JSON `data` or message text, and `CorruptedThinkingSignature`).
   - Wired `classify_prompt_error` and `classify_stderr_line` into `Antigravity` (`AcpFlavor`), `flavor.rs` (`format_prompt_error_override`), and `shared_prompt.rs`.
   - Restart policy: restarts wedged/poisoned processes on `TransientTransportDrop` and `CorruptedThinkingSignature`; avoids restart thrashing on `QuotaExhausted`.

2. **`P15-6` (ThreadGroup Pagination, Remote Hard-Kill RPC, Mobile UI):**
   - Added optional `cursor`/`limit` to `ThreadGroupListInput`, optional `nextCursor`/`hasMore` to `ThreadGroupListResult` and `HostFrame::ThreadGroups`, and implemented `ThreadGroupStore::list_page` + chunked 64-group snapshot pagination in `crates/goat2-host-ws/src/ws/thread_groups.rs` and `packages/goat2-client/src/threadGroups.ts`.
   - Added optional `host` to `ThreadForceStopInput`, added `PeerRpcBody::ForceStopThread` (`goat2-host-peer`, `goat2-host-core`, `goat2-host-ws`), and routed remote `thread.force_stop` calls over Pen 2 in `crates/goat2-host-mcp-dispatch/src/mcp/thread_groups.rs`.
   - Added `MobileThreadGroupsSection` (`apps/mobile/src/features/home/MobileThreadGroupsSection.tsx`) with collapsible ThreadGroup sections and inline Orchestration Board Force Stop controls.

3. **`P15-PR5` (`project.secrets_check` & Task Folder/Secrets Settings UI):**
   - Wired `project.secrets_check` in `crates/goat2-host-mcp-dispatch/src/mcp/project_secrets.rs` over `goat2_host_projects::projects::task_folder::check_secrets` and `HostReferenceReader::from_data_dir` (returns only key/source/status/redacted reason, never secret values).
   - Added `ProjectTaskFolderSecretsCard` (`apps/web/src/settings/projects/ProjectTaskFolderSecretsCard.tsx`, mounted in `ProjectsSettingsPage.tsx`) and `MobileProjectTaskFolderSecretsCard` (`apps/mobile/src/features/settings/MobileProjectTaskFolderSecretsCard.tsx`), with all 9 Web locales updated.

4. **`P15-PR6` (Pen 2 Pack Handoff RPC & `"Continue on another machine"` UI):**
   - Added `PeerRpcBody::PackHandoff` and `crates/goat2-host-worktree/src/worktree/carry/pack_handoff/rpc.rs` (`offer` -> `stage_chunk` -> `restore` over `capture_pack`, `PackOffer::chunk`, `HandoffStaging`, `restore_pack`).
   - Added `ContinueOnMachineDialog` (`apps/web/src/orchestration/ContinueOnMachineDialog.tsx`, inside the lazy orchestration module) with all 9 Web locales updated.

## Verification

- `cargo test -p goat2-engine-acp antigravity_recovery`
- `cargo test -p goat2-host-store thread_groups`
- `cargo test -p goat2-host-worktree pack_handoff`
- `cargo fmt --check` & `cargo clippy` on touched crates
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `pnpm check:parity`, `node apps/web/scripts/check-entry-bundle.mjs`, `node scripts/check-discipline.ts origin/goat2 HEAD`
- `NOT RUN:` Release Hermes iOS Simulator proof (`thr_9e715430`) for `apps/mobile` production changes.
