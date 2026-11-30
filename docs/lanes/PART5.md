# GOAT 2 Part 5 lanes (projects, worktrees, thread actions, search, their MCP)

Design source of truth (read first): https://goat2.lidgeai.com/prd/part5/ (private, Cloudflare Access).
Every machine has the private clone: `~/Developer/goat2-design/prd-src/part5/*.md` (`index`, `projects`,
`worktree`, `thread-actions`, `mcp`); run `git -C ~/Developer/goat2-design pull -q` first. Order and machines:
https://goat2.lidgeai.com/prd/roadmap#병렬-실행-순서 (`prd-src/roadmap.md`).

**Goal of Part 5 (owner, 2026-11-29): when Part 5 is done, GOAT 2 (Dev) on `juns-macbook-pro` replaces GOAT v1 there
for daily coding.** The acceptance list is https://goat2.lidgeai.com/prd/standalone (`prd-src/standalone.md`, rows
S1-S25, each mapped to a Part / lane and a Dev scenario).

**Every rule in `docs/lanes/PART1.md` and `docs/lanes/PART2.md` applies unchanged** (lift from v1 first + PROVENANCE,
`structure/` SSOT via the owner, PRD edits after OK, fixed decisions, kache, cxc-loop, parallel subagents allowed,
merge lock script, fresh independent review PASS on the exact head, P0/P1 only block, plain `git push origin goat2`,
lane G rebuilds Dev, never touch `dev`). Ask the owner: `aside session queue <ownerSessionId> "[goat2_<lane> thread
<id>] ..."` (owner id in `structure/50_lanes.md`).


> **Worktree paths (owner rule 2026-11-29):** the `~/Developer/goat2_<name>` paths below are the lanes' branch names only. New lanes get a **GOAT-managed worktree** created at launch (`workspaceStrategy worktree`, base `goat2`, GOAT's worktrees folder on that machine); work in the folder GOAT gives you. See AGENTS.md section 2.

## Part 5 additions
- **v1 pin `916b5ccc1b2`.** On `juns-macbook-pro`: `~/Developer/goat_v1_ref`. On `mac-studio` / `macbookpro2`:
  `~/Developer/goat` at that sha (`git -C ~/Developer/goat show 916b5ccc1b2:<path>`). Read with codemode, cite
  `file:line @ 916b5ccc1b2`. Every `file:line` in the Part 5 PRD pages is at this pin.
- **Behaviour and screens as in v1, storage the Part 1 way.** Projects live in one small file
  `~/.goat2/projects.json` (atomic write); a thread's workspace, pin, snooze and settle state are `ThreadCard` fields
  changed through `thread.changed` (changed fields only), never new log event kinds unless lane C agrees; search is
  one rebuildable index file. Start-up still reads only the card index + `projects.json`.
- Pin is on the card (`docs/DECISIONS.md` 2026-11-29; lane C step 3i adds `pinned` / `pinnedAt` / `parentThreadId`).
- Open questions on the PRD pages: go with the page's `제안` default (else v1 behaviour) and tell the owner.
  Defaults today: snooze inside the Threads fold with a clock mark (no new section); new-thread workspace default =
  v1 (`local`, `goatProjectFile.ts:146`); search = SQLite FTS5 trigram; project delete = v1.
- Branch-toolbar commit / push / PR, diff and file views are Part 3 (P3-G, P3-D, P3-F). Moving threads between
  machines is Part 4. Command palette UI is Part 6.
- People-facing screens lift v1 components directly (thread view rule); surfaces v1 does not have (snooze clock in
  the Threads fold, project-add window deltas) wait for the owner's Paper Part 5 boards.
- **Verification in GOAT 2 (Dev):** each lane's done list names its standalone rows. After lane G installs the Dev
  build on `juns-macbook-pro`, the lane (or lane D) runs the scenario in the Dev app there and reports
  `S<n> PASS @ <goat2 sha>` to the owner.

## Order (gates)
1. **C5** (lane C) first: after step 3i merges.
2. **P5-W** starts now on its host module (git commands, managed folder checks, setup scripts) and wires the card
   field after C5. P5-P and P5-T start at C5's merge.
3. P5-S after P5-T's first merge; P5-K after P5-W; P5-N after P5-T's first merge.
4. P5-U after lane F's thread-view merges + P5-T's first merge.
5. P5-M after P5-P, P5-W, P5-T merges (adds P5-S / P5-K entries as they merge).
6. P5-D (lane D) records each scenario against v1 throughout.
Host sub-modules are lane E's skeleton: `projects` (P5-P), `worktree` (P5-W), `thread_actions` (P5-T), `search`
(P5-S), `fork` (P5-K). MCP registration in `goat_describe` is lane E's surface; P5-M adds the entries.

## Lanes

### C5 contracts (Part 5) = lane C continues
- Branch `goat2_contracts_p5`, worktree `~/Developer/goat2_contracts_p5`, machine **juns-macbook-pro** (lane C's thread).
- Scope: `ThreadCard` fields `workspace` (local / worktree {path, branch, base} / existing), `pinOrderKey`,
  `snoozedUntil`, `settledAt`, `forkedFrom`, `titleSource`; `Project` + `ProjectScript` types as v1; worktree
  preparation status; search request / result types; MCP argument types for `project.*`, `worktree.*`, `thread.*`
  organize. Forward-tolerant enums, additive only.
- PRD: https://goat2.lidgeai.com/prd/part5/thread-actions (`prd-src/part5/thread-actions.md` §2),
  `part5/worktree.md` §2, `part5/projects.md` §2.
- v1: `packages/contracts/src/project.ts:35-50,158-175`, `goatProjectFile.ts`, `orchestrationProject.ts`,
  `orchestrationV2Launch.ts:14-30`, `orchestrationV2.ts:2920-3010`.
- Done: types + TS + JSON Schema regenerated, drift test, fixtures; announce to P5 lanes before merging.

### P5-P projects
- Branch `goat2_projects`, worktree `~/Developer/goat2_projects`, machine **mac-studio**.
- Scope: host `projects` module: `projects.json` atomic writes, `goat.json` read (v1 schema as is), add by folder /
  drag-drop / new folder / clone, settings (name, icon, default model, default workspace mode, scripts), pin /
  archive / delete, same repo on several machines shown as one (data only; remote is Part 4).
- PRD: https://goat2.lidgeai.com/prd/part5/projects (`prd-src/part5/projects.md`).
- v1: `apps/server/src/project/ProjectService.ts`, `orchestration-v2/ProjectStore.ts`, `ProjectSetupScriptRunner.ts`,
  `packages/contracts/src/goatProjectFile.ts`, `apps/web/src/projectScripts.ts`, `sidebarProjectGrouping.ts`.
  (Lane F lifted `apps/web/src/sidebarProjectGrouping.ts`, `logicalProject.ts` and client-runtime `state/projectGrouping.ts`
  verbatim for the thread sidebar's project filter, 2026-11-29; the web reads `subscribe_projects` via HostClient.watchProjects.)
- Done: Part 5 done criterion 1 in host tests; Dev S2 (with P5-U).
- Gate: C5.

### P5-W worktrees
- Branch `goat2_worktree`, worktree `~/Developer/goat2_worktree`, machine **mac-studio**.
- Scope: host `worktree` module: `git worktree add/remove/list`, managed folder (v1 `worktreesDirectory`) checks,
  available path, setup script (`runOnWorktreeCreate`), preparation log, preparation failure + Retry (same run, no
  new message, never auto-resent), move a running thread into a worktree, inventory + cleanup preview (keeps
  folders with unpushed commits or unsaved changes, holder guard).
- PRD: https://goat2.lidgeai.com/prd/part5/worktree (`prd-src/part5/worktree.md`).
- v1: `vcs/worktreeCheckout.ts`, `vcs/availableWorktreePath.ts`, `orchestration-v2/WorktreePreflight.ts`,
  `orchestration-v2/preparationLog.ts`, `WorktreeInventoryService.ts`, `WorktreeSweepRounds.ts`,
  `git/WorktreeHolderGuard.ts`, `worktreeSnapshots/openHandles.ts`, `apps/web/src/worktreeCleanup.ts`.
- Done: Part 5 done criteria 2, 3, 7 in host tests with a real temp repo; Dev S7.
- Gate: starts now (module); card wiring after C5.

### P5-T thread actions
- Branch `goat2_thread_actions`, worktree `~/Developer/goat2_thread_actions`, machine **macbookpro2**.
- Scope: `thread.organize` (pin + order, snooze, settle / unsettle, archive, unread), auto-settle timer, snooze
  wake (an approval request brings a snoozed thread back to Priority early), title auto / regenerate / rename (cheap
  provider model via Part 2 providers), delete, detach a child into a normal thread, change model.
- PRD: https://goat2.lidgeai.com/prd/part5/thread-actions (`prd-src/part5/thread-actions.md` §1-4, §6).
- v1: `orchestrationV2.ts`, `entries/thread.ts`, `entries/lifecycle.ts`, `components/Sidebar.snooze.ts`,
  `ThreadSettlementService.ts`, `client-runtime/src/state/threadSettled.ts`, `ThreadTitleRegenerationService.ts`,
  `textGeneration/TextGeneration.ts`, `goat/ProviderTitleEffect.ts`.
- Done: Part 5 done criterion 4 in host tests (incl. restart); Dev S8.
- Gate: C5.

### P5-S search
- Branch `goat2_search`, worktree `~/Developer/goat2_search`, machine **macbookpro2**.
- Scope: `~/.goat2/search.sqlite` (FTS5 trigram), index each finished message and title as it is appended (never a
  read-all-bodies pass at start), rebuild from thread folders on demand, Korean 2-character queries, recency order,
  snippets.
- PRD: https://goat2.lidgeai.com/prd/part5/thread-actions (`prd-src/part5/thread-actions.md` §5).
- v1: `ThreadSearch.ts`, `persistence/Migrations/069_ThreadMessageSearch.ts`, `ThreadSearchMatch.tsx`,
  `CommandPaletteThreadItems.tsx` (matching rules only).
- Done: Part 5 done criterion 5 (10k threads under 0.3 s, proposal number; report the measured value); Dev S10.
- Gate: P5-T first merge.

### P5-K fork + merge back
- Branch `goat2_fork`, worktree `~/Developer/goat2_fork`, machine **mac-studio**.
- Scope: fork from a finished run (engine-native fork first, else summary hand-over), new worktree with the files
  being edited (`includeUncommitted`), merge back (result summary becomes a new input on the origin thread). Each
  driver lane exposes its native fork behind the engine trait; P5-K owns the host side.
- PRD: https://goat2.lidgeai.com/prd/part5/thread-actions (`prd-src/part5/thread-actions.md` 포크, 합치기).
- v1: `provider/CodexFork.ts`, `ForkHistoryReader.ts`, `ForkHistoryPage.ts`, `thread.merge_back` in `entries/thread.ts`.
- Done: Part 5 done criterion 6; Dev S9.
- Gate: P5-W.

### P5-M MCP for coding
- Branch `goat2_mcp_coding`, worktree `~/Developer/goat2_mcp_coding`, machine **juns-macbook-pro**.
- Scope: v1 `project.*` (6), `worktree.*` (8), `thread.*` (32), `workspace.*` (4, served by P3-F's host `files`
  module), `queue.*` (8) + `queued_run.*` (2), each lifted / changed / dropped exactly as the PRD MCP table says;
  entries registered in `goat_describe` with v1's description budget, capability and idempotency tests.
- PRD: https://goat2.lidgeai.com/prd/part5/mcp (`prd-src/part5/mcp.md`).
- v1: `packages/contracts/src/agentSurface/entries/{project,worktree,thread,lifecycle,workspace,queue,repository,operation}.ts`,
  `descriptionBudget.test.ts`, `capabilities.test.ts`, `idempotency.test.ts`.
- Done: Part 5 done criterion 8; Dev S21 (a Codex thread inside Dev starts a worktree child through `goat_call` and waits).
- Gate: P5-P, P5-W, P5-T merges.

### P5-U coding UI
- Branch `goat2_coding_ui`, worktree `~/Developer/goat2_coding_ui`, machine **mac-studio** (Playwright).
- Scope: sidebar row menu, pin drag, snooze menu + custom snooze dialog, Priority header sort / more menu, workspace
  mode + base branch picker under the composer, project add window + folder drop, settings > Projects / Storage
  (worktree cleanup preview), thread-mode search field, composer attachments (drop / paste / image view), long thread
  list virtualization. On top of lane F's thread view; lane F reviews touches to its files.
- PRD: https://goat2.lidgeai.com/prd/part5/ (`prd-src/part5/index.md`) + the three detail pages (screen sections).
- v1: `SidebarThreadRow.tsx`, `CustomSnoozeDialog.tsx`, `sidebar/SidebarFolderDrop.tsx`, `AddProjectToMachineDialog.tsx`,
  `ProjectScriptsControl.tsx`, `BranchToolbarEnvironmentSelector.tsx`, `BranchToolbarEnvModeSelector.tsx`,
  `WorktreeBaseBranchPicker.tsx`, `settings/WorktreeCleanupPreviewPanel.tsx`, `routes/_chat.settings.projects.tsx`,
  `ProjectFavicon.tsx`, `ProjectMonogram.tsx`, `projectIconOptions.ts`, v1 Priority header and composer attachment components.
- Done: Dev S2, S7, S8, S10, S24, S25 (screens), Playwright side by side with v1 renders.
- Gate: lane F thread-view merges + P5-T first merge; new surfaces after the owner's Paper boards.

### P5-N notifications (pulled forward from Part 6, proposal)
- Branch `goat2_notifications`, worktree `~/Developer/goat2_notifications`, machine **mac-studio**.
- Scope: thread notifications only: finished / needs-you, 4 modes (off, banner, sound, both), click opens the
  thread, settings page section; bot alerts follow `structure/71_inbox.md` (default: only what needs you). Disk,
  update and tray notifications stay in Part 6.
- PRD: https://goat2.lidgeai.com/prd/part6/health (`prd-src/part6/health.md` 알림).
- v1: `apps/web/src/threadNotifications.ts:9-14`, `components/ThreadNotificationCoordinator.tsx`,
  `BackgroundThreadAnnouncer.tsx`, `components/settings/NotificationSettings.tsx:84`, `GoatBotAlertSettings.tsx`.
- Done: Dev S19.
- Gate: P5-T first merge.

### P5-D parity (lane D continues, `goat2_parity`, juns-macbook-pro)
- v1 recorded scenarios: start in a worktree, preparation failure Retry, cleanup preview, fork, search; same MCP
  call → same result shape. Deliberate differences in `docs/parity/`.

### C5-1 thread contract provenance (partial)

`workspace` combines `ThreadEnvMode` (`packages/contracts/src/environment.ts:65 @ 916b5ccc1b2`) with `branch` / `worktreePath` (`packages/contracts/src/orchestrationV2.ts:428-429 @ 916b5ccc1b2`) and the Part 5 worktree PRD section 2. The host maintains `engine.cwd = worktreePath ?? root`; expected path/branch checks are later commands (`orchestrationV2.ts:3038-3041 @ 916b5ccc1b2`). `forkedFrom`, settlement and snooze fields retain the v1 names (`orchestrationV2.ts:447,461,464,467-469 @ 916b5ccc1b2`); `titleSource` maps `titleRenamed` to `person` (`orchestrationV2.ts:493,2895 @ 916b5ccc1b2`). The Part 5 thread-actions PRD section 2 and owner decision retain `autoSettleDisabledAt` as a timestamp.

C5-1 remains incomplete until project types, project codegen roots and the requested canonical and negative fixtures are added.

- **UI without a Paper board (owner 2026-11-30):** do not wait for Paper. Build from Paper tokens/colours/window frame + docs/DESIGN.md + GOAT 1 UI code (file:line provenance). See docs/DECISIONS.md.
