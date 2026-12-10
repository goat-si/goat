# Named folder workspaces

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`.

In **Threads → New chat → Workspace**, select **New workspace**. Add absolute paths or pick multiple folders in the desktop file chooser. The first folder is the primary checkout. Use **Make primary** to change it. Give the workspace a name or keep its folder-derived name, then save. The picker lists saved workspaces and an edit action beside each one. Removing an entry only removes its saved configuration. **Use project folder** returns to the ordinary project selector.

## Decision log

[Decision Log]

- Purpose and intent: reuse a named selection of several local working directories across chats. Antigravity's new-conversation selector offers saved folder groups, a creation action and settings per group.
- Existing implementation and constraints: GOAT projects own one checkout, Git/worktree defaults, scripts and thread grouping. New user threads already accept a primary cwd and optional additional workspace roots. V1's project picker and scratch project have the same single-primary contract.
- Alternatives considered: changing the project schema and registering every selected directory, adding another filesystem catalog on the host, or saving folder selections in the local UI profile.
- Selected approach: **extend existing components**. The new-chat toolbar uses the existing browser/desktop path picker bridge and the thread start protocol. The workspace record stores its name and ordered folders in the profile. A matching registered primary supplies its existing project ID and model. An unregistered primary supplies its own cwd without creating a project.
- Rationale: selecting or editing a name should not create repositories, move files, pick a new worktree, or alter a running session. No new dependency or server migration is needed.
- Benefits, tradeoffs and effects: workspaces survive process restarts and are local to the profile on this machine. A hosted web connection and a draft targeting another machine keep their existing project selection. Additional folders use the same local Codex/Claude and host capability checks as one-off multi-folder chats. Named selections use their chosen checkout; choosing a standalone project restores its Git environment controls.

## Storage and lifetime

`folderWorkspaces.ts` stores each definition under a separate versioned key to avoid overwriting other workspaces when two windows save. An edit checks the record it was opened from. The new-thread draft snapshots the selection in its existing workspace storage; restart restores it only if the definition still exists with the same ordered paths. Picking a different project or machine drops the active group. Starting a chat keeps the named selection for the next one. The host resolves and persists that chat's explicit paths in its thread card, so later edits and removal only affect future selections.

`FolderWorkspacePicker.tsx` renders the chooser and editor. `newThreadDraft.ts` resolves the primary folder, project association and additional roots. `NewThreadHero.tsx` hands this snapshot to the existing `start_thread` path in `ThreadColumn.tsx`. The host remains authoritative for validating the directories when starting a multi-folder session. An unsaved editor advertises the existing update-restart draft blocker.

## Verification

- Unit regression cases in `newThreadDraft.test.ts` cover unregistered cwd, matching projects, explicit worktree defaults, POSIX paths ending in whitespace, duplicate directories, local/remote switches, stale edits and restoring a named selection after reload.
- Four focused Vitest suites passed (22 tests). The complete web TypeScript check passed, and the four affected rendering components compiled without React Compiler bailouts.
- Four Chromium cases in `apps/web/e2e/workspace-groups.spec.ts` exercised named workspace creation and reuse, edit/removal while prior thread cards kept their original directories, legacy unsaved selections, and native-picker cancellation and multi-selection through a stubbed desktop bridge. The host frames were captured from the fake host. Existing host directory validation is exercised separately by the multi-folder thread tests.
- The web locale checker reported zero missing keys in nine locales. Its separate hard-coded copy check still reports the independently edited bot face gallery. The seam audit and `git diff --check` passed.
- Additional isolated macOS Electron and Rust-host smoke used three temporary folders and a stub for the native dialog response. After a renderer reload, two direct host start requests produced separate card files with the expected primary and both extra directories. Chromium covered sending through the actual composer; the native smoke used the fake model engine. Original files were retained.
