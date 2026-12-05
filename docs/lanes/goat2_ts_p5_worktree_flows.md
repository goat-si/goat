# goat2_ts_p5_worktree_flows (lane Q12)

Coordinator: thr_bade90721cd44c92b8bf56bc75375404 (mbp-hub). Lane thread: thr_71e5247fe5bd4150af0bff75572972bb (cursor).
Goal: Part 5 done conditions #1-#3 on web/desktop, TS first (PRD part5 index.md "완료 조건" 1-3).

Scope change (coordinator, 2026-12-05 wind-down): land this audit and gap table, plus the one TS slice already under
way (S3a). Every other row below that says "open" is a queue item for a later wave.

GOAT 1 reference: \`~/Developer/goat\` at \`916b5ccc1b2\`. GOAT 2: goat2 at \`d4967462b5\`.

## Done conditions as written (PRD part5 index.md)

1. Drag a repository folder from Finder onto the sidebar: a project is created, and the repository's goat.json scripts
   show in the ≡ menu "Add project script" list. It survives an app restart.
2. Under the composer pick "New worktree" and base branch \`main\`, send: a new branch and folder appear in the managed
   folder, \`runOnWorktreeCreate\` runs, then the agent starts. Three threads on one project at once do not touch each
   other's files.
3. Network off, send with "Start from origin": the preparation failure row and "Retry" show. Network back, Retry
   continues the same run with no new message. Nothing is resent automatically.

## Decisions recorded (GOAT 1 behaviour wins, no owner decision taken)

- **"Retry the same execution" = preparation Retry and provider-wait Retry only.** GOAT 1 has no general Retry for a
  failed or stopped turn: its timeline error row is informational (\`apps/web/src/components/chat/ThreadErrorBanner.tsx\`,
  \`TimelineWorkEntryRow.tsx:276-345\` offers Retry only for \`workspace_preparation_failed\`), a stopped turn is resent by
  sending again (\`packages/contracts/src/agentSurface/entries/thread.ts:245\` "If the user stops the turn first, the send
  fails; send again"), and the PRD keeps that (\`prd-src/part5/worktree.md:84\` "다른 이유로 실패한 실행은 Retry 불가, 새
  메시지를 보내라"). GOAT 1's other Retries are Cloud runs (\`CloudRunCard.tsx:185\`; cloud execution is a later GOAT 2
  design, PART1 fixed decisions) and usage-limit recovery (row 3.5).
- **goat.json scripts are not ≡ menu entries in GOAT 1 at the pin.** The ≡ menu (\`ProjectScriptsControl\` in
  \`ThreadDetailsPanel.tsx:203-214\`) lists \`resolveProjectScripts(settings, project)\` (\`ChatView.tsx:1063\`), which reads
  stored scripts, overrides and defaults only (\`packages/shared/src/projectScripts.ts:12-40\`). goat.json is read as the
  worktree setup fallback (\`resolveProjectSetupScriptConfiguration\`, same file :43-66) and shown read-only in Settings ›
  Project actions (\`components/settings/ProjectFileActions.tsx\`, \`ProjectActionsSettings.tsx\`). GOAT 2 follows GOAT 1:
  goat.json belongs in Settings (row 1.3), the ≡ menu keeps the project's own scripts (already lifted, P3-T).

## Gap table

Status: **parity** (nothing to do), **landed** (this lane), **open TS** (TS only, host has what it needs), **open Rust**
(needs a host/contracts piece first; send to Desk B as its own READY).

### Item 1: project add + goat.json

| # | GOAT 1 @ 916b5ccc1b2 | GOAT 2 today | Status |
|---|---|---|---|
| 1.1 | Sidebar folder drop: Finder folders dropped on the sidebar open as projects one at a time (\`components/sidebar/SidebarFolderDrop.tsx:60-149\`, mounted \`AppSidebarLayout.tsx:537-543\`); overlay "Drop folders to add projects" / "Dropping folders needs the desktop app"; files-only drop toasts "Only folders can be added as projects · Drop files on a thread to attach them."; unreadable path toasts \`Could not add "<name>"\` with the host's message; browser / server-starting / other-machine toasts say what to do (:24-53) | Missing. No drop zone on the sidebar. Pieces exist: desktop \`getPathForFile\` (\`apps/desktop/src/preload.cts:724\`), lifted \`splitTransferredFiles\` (\`v1/components/chat/workspaceFileDrop.ts:33\`), \`setFileDragActive\` (\`v1/components/Sidebar.logic.ts:181\`), host \`open_project_folder\` and the GOAT 1 "existing project opens its latest open thread, a new one opens a new thread" rule (\`v1/seam/goat2/addProject.ts:24-68\`, palette port \`currentPalettePort()\`) | open TS: new seam \`v1/seam/goat2/sidebar/SidebarFolderDrop.tsx\` around the sidebar list in \`threads/ThreadMode.tsx\` (coordinate with goat2_worktree_projects, heads-up sent 2026-12-05); "local-off" has no GOAT 2 equivalent (one host per machine) |
| 1.2 | Add project from the command palette: browse/type a path, new folder, clone (\`CommandPalette.tsx:1870-1975\`, \`CommandPaletteAddProject.tsx\`) | Lifted palette runs on the host port (\`v1/seam/state/projects.ts:152-196\`, \`palette/openPaletteProject.ts\`); Settings › Projects \`AddProjectCard.tsx\` adds by path with \`browse_directory\` suggestions and clones over HTTPS/SSH with progress/cancel (\`AddProjectCard.tsx:87-106, 197-251, 502-668\`) | parity |
| 1.3 | Settings › Project actions shows goat.json "Repository actions": loading, "No goat.json or t3.json found in this checkout.", "<file> is invalid · Repository actions are ignored. Check the JSON syntax and icon values.", "No worktree setup action in <file>.", or the read-only setup script list "from goat.json" with command, runOnWorktreeCreate, async, check, on settle (\`ProjectFileActions.tsx:22-89\`, read by \`hooks/useGoatProjectFileScripts.ts\`) | Missing in \`settings/projects/ProjectScriptsCard.tsx\` / \`ProjectsSettingsPage.tsx\`. Host applies the goat.json setup fallback at preparation (\`crates/goat2-host-core/src/worktree/restore.rs:1591\`, approval card \`v1/seam/goat2/worktree/SetupScriptApprovalCard.tsx\`) and serves the file through \`workspace_read_file {cwd: project root, relativePath: "goat.json", allowMissing: true}\` (\`host/client.ts:2361\`); the lifted parser is \`packages/v1/shared/src/goatProjectFile.ts\` | open TS for the read-only list and the four states; GOAT 1's "Disable repository actions for this project" (an empty per-project override) needs a host project field: open Rust |
| 1.4 | goat.json \`defaultThreadEnvMode\` picks a new thread's workspace mode (\`hooks/useHandleNewThread.ts:274,342\` via \`lib/goatProjectFileDefaults.ts\`) | Seam is a no-op (\`v1/seam/lib/goatProjectFileDefaults.ts:4\` "GOAT 2 has no project file reader yet") | open TS (read with \`workspace_read_file\` as 1.3) |
| 1.5 | Add a project on another machine: Add project in that environment, or "Add to <machine>" clone dialog with target folder and ignored-file copy (\`AddProjectToMachineDialog.tsx:196-424\`, \`hooks/useAddProjectTargets.ts\`) | Stubbed: \`v1/seam/components/AddProjectToMachineDialog.tsx:10\` no-op, \`v1/seam/hooks/useAddProjectTargets.ts\` returns none. \`open_project_folder\`, \`browse_directory\`, \`clone_project\` carry no \`machine\` and are not forwarded (\`ClientFrame.ts\`; \`goat2-host-peer/src/thread_commands.rs\` list) | open Rust: forward \`browse_directory\` / \`open_project_folder\` / \`clone_project\` with \`machine\` to the peer (new peer capability, like \`ui_thread_control.commands/1\`), then TS: machine choice in Add project |
| 1.6 | Projects persist across restart (server DB) | Host \`~/.goat2/projects.json\` (P5-P) | parity |

### Item 2: parallel worktrees

| # | GOAT 1 @ 916b5ccc1b2 | GOAT 2 today | Status |
|---|---|---|---|
| 2.1 | New thread: Local / New worktree selector and base branch picker (\`BranchToolbarEnvModeSelector.tsx:73\`, \`WorktreeBaseBranchPicker.tsx:35\`, \`BranchToolbar.tsx\`) | Lifted \`BranchToolbar\` mounted by \`v1/seam/goat2/NewThreadToolbar.tsx:39,50\`; draft -> \`start_thread.workspaceStrategy\` (\`v1/seam/goat2/newThreadDraft.ts:316\`) | parity |
| 2.2 | Saved SSH destinations in the env selector (\`BranchToolbarEnvModeSelector.tsx:27,58\`) | Not offered (\`v1/seam/lib/sshWorktree.ts\`); GOAT 2 picks linked machines instead (\`NewThreadMachinePicker.tsx\`) | deliberate difference (Part 4 machines replace SSH environments) |
| 2.3 | Sidebar row worktree indicator and branch (\`SidebarThreadRow.tsx:1254-1255\` \`ThreadWorktreeIndicator\`) | Lifted row; \`cardShell.ts:342-395\` maps \`workspace.worktreePath\` / \`branch\` | parity |
| 2.4 | Thread details: workspace and branch toolbar (\`ThreadDetailsPanel.tsx:176,227\`) | \`v1/seam/goat2/details/V1ThreadDetailsPopover.tsx:179-232\`, remote run context row \`details/RemoteRunContextRow.tsx\` | parity |
| 2.5 | Open a worktree in editor / Finder / terminal (\`OpenInPicker\`, \`ThreadDetailsPanel.tsx:192-200\`) | Lifted; folder actions refused while preparing/failed (\`host/threadCwd.ts:35-52\`) | parity |
| 2.6 | Delete the only thread of a worktree with automatic cleanup off: "This thread is the only one linked to this worktree: <path> · Delete the worktree too?" then \`removeWorktree(force)\` with "Failed to delete worktree" toast (\`hooks/useThreadActions.ts:525-545, 616-670\`) | \`threads/ThreadMode.tsx:640-670\` deletes without asking. Host removes it itself when \`worktreeOnDelete\` is on (default true, \`crates/goat2-contracts/src/storage_cleanup.rs:110\`); \`remove_worktree {path, force}\` exists (\`host/client.ts:2821\`) | open TS (ask only when the effective \`worktreeOnDelete\` is false, as GOAT 1) |
| 2.7 | Storage › worktree inventory, cleanup preview, rules (\`settings/StorageSettings.tsx:568-701\`, \`WorktreeCleanupPreviewPanel.tsx\`) | \`settings/StorageSettingsPage.tsx:36-42\`, \`v1/seam/goat2/WorktreeTableSection.tsx:29-83\`, project checkouts \`settings/projects/ProjectCheckoutsCard.tsx\` | parity |
| 2.8 | Move a thread into a worktree / switch worktree | \`change_thread_workspace\` (\`v1/seam/state/threads.ts:108-123\`); right-panel worktree move landed (goat2_rp_worktree_move) | parity |

### Item 3: retry

| # | GOAT 1 @ 916b5ccc1b2 | GOAT 2 today | Status |
|---|---|---|---|
| 3.1 | Failed preparation: failure row (message, Show log) + Retry; one retry per run in flight; same run, no new message (\`TimelineWorkEntryRow.tsx:276-345\`, \`useWorktreeSetup.ts:141-148\`, \`entries/thread.ts:398\`) | Same row lifted; \`ThreadMode.tsx:1200-1207\` sends one \`retry_thread\` per run; host re-prepares without a new message and runs held inputs (\`goat2-host-core/src/core/actor.rs:4723\`) | parity, now proven by \`v1/seam/goat2/timeline/preparationRetry.browser.test.tsx\` (double click sends one \`retry_thread\`, no \`send_input\`) |
| 3.2 | Retry is offered on every connected environment (each GOAT 1 environment is its own server) | Hidden for any thread on another machine (\`card.machine ? undefined : retryPreparation\`), although the host forwards \`retry_thread\` with \`skipSetup\` / \`expectedRunId\` (\`goat2-host-peer/src/thread_commands.rs:40\`, \`rpc.rs:361-368\`) | **landed S3a**: Retry, Skip setup and provider-wait Retry / Change model follow \`remoteLocked\` (shown when the host has \`remoteThreadCommands\`) |
| 3.3 | Setup script refusal: Skip setup for that run (\`SetupRefusalPrompt\`) | \`threads/setupRetry.ts\`, \`SetupRefusalCard.tsx\`; remote now as 3.2 | parity (+ S3a) |
| 3.4 | Provider wait the host gave up on: Retry resends the run's messages, Change model (GOAT 2 P0; GOAT 1 had no exhausted wait) | \`ThreadComposerBannerStack.tsx:132,148\`; remote as 3.2 | parity (+ S3a) |
| 3.5 | Usage limit: "Resume at reset / Resume now / Cancel auto-resume", "Snooze until reset / Wake now" (\`UsageLimitRecoveryBanner.tsx:122-176\`, card \`limitRecovery\`) | Host has the \`auto_resume_limited_threads\` / \`snooze_limited_threads\` settings but no per-thread \`limitRecovery\` card field or update command; the web rate-limit status banner draws a Retry button no caller wires (\`threads/StatusBanners.tsx:177,339\`) | open Rust (card \`limitRecovery\` + update command), then TS lift of the banner; until then drop or wire the dead Retry (open TS) |
| 3.6 | Failed or stopped turn: no Retry; send again | Same; an \`unknown\` run after restart asks Resend / Drop (GOAT 2 \`resend:<runId>\`, \`useRequestDock.tsx\`) | parity (GOAT 2 adds Resend for unknown runs) |

## Landed

- S3a (this lane): \`threads/ThreadMode.tsx\` Retry / Skip setup / provider-wait Retry for threads on another machine
  when \`remoteThreadCommands\` is on; red-first browser test
  \`apps/web/src/v1/seam/goat2/timeline/preparationRetry.browser.test.tsx\` (remote Retry and remote provider-wait Retry
  red on the unchanged component; local Retry and the locked-remote case green before and after). No new text.
  Light check gpt-6.1-terra xhigh APPROVE @ 92c4972; its P2 (remote Skip setup must carry the thread's machine so a
  local thread with the same id never takes it) fixed forward in the same squash.

## Queue for a later wave (in order)

1. 1.1 sidebar folder drop (TS, new text in 9 locales: wait for the locale JSON hold to lift).
2. 1.3 + 1.4 goat.json in Settings › Projects and the new-thread default mode (TS, new text).
3. 2.6 "Delete the worktree too?" (TS, new text).
4. 3.5 TS: wire or remove the rate-limit banner's dead Retry.
5. Rust READYs for Desk B: 1.5 project commands with \`machine\`; 1.3 per-project "disable repository actions"; 3.5
   \`limitRecovery\`.

