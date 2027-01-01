# Web success feedback

## Scope and audit

On `goat2_success-toasts` the inventory at `fdf5020d277546f37dc11bd88f3a2c9fbf56e843` contained 45 success calls. The branch advanced by fast-forward to #8143 at `94f8ae5522f75391e75aeee3e8649c9b4ee1fe3c`. That parent owns remote start and compact toast placement. Update completion belongs to a separate change.

Source inspection under `apps/web/src` at the parent found two persistent copy buttons among 15 calls. File viewer commands come from menus and keyboard shortcuts (`components/files/FileViewMenu.tsx:163-169,233-250`). Its separate button at lines 265-271 already checks locally. The right panel callback is a tab context menu action (`components/RightPanelTabs.tsx:342-347`), outside the edits in #8134.

Of 16 other completion calls, only the inspector pause deadline and attached annotation have matching visible results. Preserve the briefing row, hidden results, stale status, missing thumbnail, recovery details, download dispatch and the media loading transition. All five undo paths and seven follow-up paths keep their actions. The PR records all 45 decisions.

GOAT 1 at `916b5ccc1b2` keeps reference copy feedback for shortcuts in `apps/web/src/components/pullRequest/PullRequestDetailPanel.tsx:395-413` and reports snapshot errors from `apps/web/src/components/chat/SnapShotAttachmentDetails.tsx:75-108`. No new lift.

## Verification

Observed on the parent with the initial filters, 45 unit and 16 browser tests passed. The extended assertions failed on absent dialog status and unchanged PR copy feedback. The independent plan audit requested proof of committed visibility, late clipboard resolution, and actual chip rendering.

The candidate passed the focused clipboard, picker and pause run (25 tests), changed-file oxlint and staged discipline. The full-file `cxc lint --files` check found nine existing size, complexity and empty-catch findings, down from ten on the parent. The exact reviewed head, final tests, captures and CI runs are recorded on the Stage 1 PR.

NOT RUN: packaged desktop, a live host, native mobile, release and deployment. The UI probes use web components with isolated data and a test clipboard for image success. Accessibility checks inspect live regions without a physical screen reader.

At `69b27c700ed53a927a9d4718f622ab371ba46506`, the expanded unit and browser runs passed 57 and 17 tests. The nine catalogs and repository ratchets passed. Light and Dark captures showed the local check, deadline or chip with spoken feedback. The hidden, different-thread and failed-thumbnail probes kept their toasts. Inspection of the live region exposed a Korean particle placeholder for both PR reference kinds. The final copy uses the correct particle for link and number and the same polite ending for image success. Failure strings remain unchanged.

## Call inventory

Paths are relative to `apps/web/src` at `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`. Numbers identify the original call order.

| ID | Baseline call | Decision |
|---|---|---|
| 12 | WorkspaceRestoreBanner.tsx:112 | Keep. The recovery source, omitted files, already-present result and setup start cannot be inferred from a disappearing banner. |
| 22 | bot-home/BotManagementMenu.tsx:195 | Keep the archive undo and recovery note. |
| 24 | bot-home/proactiveClient.ts:280 | Split. Announce only for a visible inspector showing the saved deadline. Keep the time toast for a stale or hidden result and on the briefing row. |
| 25 | bot-home/proactiveClient.ts:296 | Keep turn-off undo and its independent failure handling. |
| 30 | browser/V1BrowserTab.tsx:307 | Keep. Cookies have no visible cleared state. |
| 32 | browser/V1BrowserTab.tsx:322 | Keep. Cache contents are invisible. |
| 35 | browser/V1BrowserTab.tsx:385 | Split. Announce when the captured chip is visible in the composer. Keep missing-thumbnail detail and confirmation with a hidden or absent chip. |
| 40 | browser/previewCapture.ts:85 | Keep the recording reveal and path-copy actions on update. |
| 41 | browser/previewCapture.ts:103 | Keep the initial recording actions. |
| 45 | browser/previewCapture.ts:235 | Keep the screenshot reveal and copy actions. |
| 56 | changes/HunkActionsMenu.tsx:169 | Keep hunk undo. |
| 60 | components/BranchToolbar.tsx:147 | Keep. Workspace path context menu closes. |
| 63 | components/BranchToolbarBranchSelector.tsx:432 | Keep. Branch context menu closes. |
| 83 | components/ProjectCloneToastCoordinator.tsx:145 | Keep Open project. |
| 91 | components/chat/ExpandedImageDialog.tsx:285 | Replace duplicate success with the image button’s own timed check and accessible status. Keep confirmation if the dialog closed. |
| 93 | components/chat/ExpandedImageDialog.tsx:302 | Keep. Download dispatch has no persistent in-app result. |
| 103 | components/chat/ProposedPlanCard.tsx:147 | Keep. Closing the plan dialog hides the actual saved path. |
| 108 | components/chat/SaveAsArtifactButton.tsx:90 | Keep Open artifact. |
| 121 | components/files/FileBrowserPanel.tsx:395 | Keep. The file tree mention menu closes. |
| 132 | components/files/fileContentsCopy.ts:48 | Keep. Tree and viewer menus or shortcuts. The separate viewer popover button already checks locally. |
| 134 | components/files/fileContentsCopy.ts:67 | Keep. Tree and viewer name menus or shortcuts, including multiple names. |
| 139 | components/media/MediaActions.tsx:187 | Keep. Media context menu closes on copying URL or path. |
| 141 | components/media/MediaActions.tsx:206 | Keep. The media menu closes and download or copy has no visible result. Success replaces loading by ID, as does failure. |
| 169 | filePathCopy.ts:61 | Keep. Tree, viewer, file and markdown menus or keyboard shortcuts have no persistent pressed action. |
| 175 | forge/V1GitActionsControl.tsx:498 | Keep. The panel already reports inline. The toolbar lacks that result and its operation detail. |
| 177 | forge/V1PullRequestDetailHeader.tsx:303 | Keep. PR detail link and number menu closes. |
| 179 | forge/V1PullRequestsRow.tsx:186 | Replace. The PR list action remains on hover or focus, so use a timed check and an announcement. Retain confirmation if the row disappeared. |
| 185 | forge/runGitPull.ts:15 | Keep. Refresh cannot distinguish a pulled ref from already current. |
| 193 | forkOperation.ts:64 | Keep Open fork after a selection change. |
| 201 | hostPressureActions.ts:121 | Keep. A move that did not open the destination needs the agent and host names. |
| 204 | lib/copyThreadReference.ts:28 | Keep. Palette ID command closes. |
| 206 | lib/copyThreadReference.ts:44 | Keep. Palette and active-thread shortcuts have no pressed control. |
| 222 | palette/branchDelete.tsx:59 | Keep branch deletion undo. |
| 223 | palette/branchDelete.tsx:77 | Keep. Return ref and commit are not reliably visible after undo. |
| 247 | palette/command-palette/usePaletteActionItems.tsx:478 | Keep. Restart is deferred to the next message and history is retained. |
| 270 | rightPanel/V1ThreadRightPanel.tsx:718 | Keep. RightPanelTabs opens a context menu. Leave #8134 untouched. |
| 294 | sidebar/ThreadCleanupDialog.tsx:169 | Keep. The closed dialog no longer shows the deletion count or recovery window. |
| 295 | sidebar/threadDeleteUndoToast.ts:36 | Keep deletion undo and the recovery instructions. |
| 298 | sidebar/threadMenu.ts:562 | Keep. Sidebar thread and project workspace menus close. |
| 315 | state/checkpointPlanRestore.ts:143 | Keep. The redo state does not show the restored workspace files. |
| 320 | state/checkpointRollback.ts:476 | Keep. Cleared rollback markers do not confirm the file result. |
| 338 | threads/thread-mode/ThreadColumn.tsx:580 | D owns remote start. Removed in parent. |
| 344 | threads/useThreadActionMenu.ts:437 | Keep. Thread action menu closes. |
| 355 | timeline/saveFile.ts:15 | Keep Show in folder. |
| 358 | updates/RestartCoordinators.tsx:32 | E owns update completion. |
