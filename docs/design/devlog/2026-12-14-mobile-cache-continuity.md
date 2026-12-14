# Mobile cold launch and reconnect continuity

## Goal

Repair missing reads and false empty states without deriving permission from old data. Base `385c147beca4e205ea30b9072452d591817016fb` on goat2. Implementation on `goat/dea653d9` at `21078c95e0e58ad530f2ae36d4c05a1fb1f98112`.

## Baseline and decisions

| Area | Before | After |
|---|---|---|
| 1 Home and projects | L1 cards were synchronous. Machine-only snapshots could imply no projects, and forgotten cards could return. | Require usable cards, stop borrowing after catalog removal. Projects still use L2. Viewed machine has priority over serial background decodes. |
| 2 Inbox and asks | A missing decision feed looked empty. The ask strip vanished before config. | Show pending coverage and a scoped, expiring count. Keep question text and approval actions live-only. Roster hydration belongs to the sibling lane. |
| 3 Library | Connected refresh blanked lists and version text. Local copies lacked pairing proof. | Revalidate encrypted, scoped copies in place. Keep selected version, evict on delete or denial. Reauthorize Memory before reopening a file. |
| 4 PRs | Config blocked list reads. Persisted list and detail lacked owner proof. | Read the sealed list without RPC while config is unknown. Retain explicit capability and action gates. Refill legacy copies from live data. |
| 5 Fleet | Paired labels were immediate. Pen peers disappeared with the socket. | Restore verified offline peer labels, reconcile empty and hidden peers. Live counts remain authoritative. |
| 6 Threads and Bots | Offline misses opened drafts. Null queries dropped current work. Dormant scoped clear erased other machines. | Keep thread route, scoped chat, work and children through negotiation. Clear denied history and exact machine caches. Keep channels through refresh. Routines and private notes require live data. |
| 7 Appearance and chips | Late theme writes changed focus. File picks crossed workspaces. | Keep focused theme and isolate path ranking. Avatar, favicon and icon reads retain existing access checks. |
| 8 Query sweep | 127 calls in 85 files, 83 with conditional arguments. Failed queries could expose prior successes. | Suppress denied data centrally. Keep permission, live status and action reads gated. See devlog for every call and sibling boundary. |

Source inspection at the base, paths under `apps/mobile/src` unless qualified.

- `state/threads.ts:305`, `state/shell.ts:916` and `state/workspace.ts:48` already borrow compact cards and machine labels. `state/projects.ts:25` needs a real shell for project metadata. `state/cachedShellLoad.ts:19` and `connection/shell-cache-rows.ts:162` keep non-viewed decodes serialized to limit JS stalls. Do not parallelize every machine. The registry, catalog, stored hub and thread-list selectors mediate selection and action capabilities.
- `features/workspace/InboxTabScreen.tsx:649`, `features/goat-bot/useMobileOpenAsks.ts:46` and `packages/client-runtime/src/state/decisionRpc.ts:53` need different states for pending, denied and answered. The roster lane owns the offline roster and persistence. A cold count depends on that lane supplying a valid pairing scope. Never store full asks or create actionable decisions from counts.
- `features/artifacts/ArtifactsBrowser.tsx:251` discarded data before every RPC. `features/artifacts/ArtifactViewerScreen.tsx:41` accepted navigation records. Resolve by ID. Existing v1 artifact and PR payloads lack ownership proof and are not imported. New copies use authenticated encryption with a device-only key and a seven-day upper limit. Pen identity is checked against the stored machine record, including refusal and re-pairing. Other transports use the paired credential resolver. Cache misses remain live reads.
- `features/pull-requests/PullRequestsScreen.tsx:143` dropped targets before `packages/client-runtime/src/state/runtime.ts:701` could hydrate. Reuse the same PR codec and key in cache-only mode. Keep mutations, reviewer search and live checks gated. Files viewed belongs to the sibling lane.
- `features/fleet/useFleetMachines.ts:417` consumes a socket-lifetime snapshot. Never apply cached live status, host counters or machine interest. `features/threads/ThreadListLiveHeads.tsx:29` shows only current work signals. The hub ID is already mirrored synchronously in `state/storedHubId.ts:14`.
- `features/goat-bot/MobileBotWork.tsx:195` and `features/goat-bot/useMobileGoatBotSession.ts:555` now distinguish missing config from a negative capability. Keep work in memory only. Routines, private notes, bot files and management reads deliberately require a live connection. `features/threads/thread-route-hydration.ts:56` preserves an identified route on offline miss. `connection/conversation-cache.ts:353` must enumerate dormant scopes to clear only one computer. Keep the existing feed offset and cached reveal guards.
- `persistence/host-appearance-cache.ts:261` must not change the focused host on an asynchronous write. `features/threads/use-composer-command-menu.ts:852` needs workspace-local ranking. `lib/composerChipPresentation.ts` holds the bounded accents tested by `lib/composerChipCache.test.ts`. The native icon cache deduplicates downloads. The favicon database and authenticated Pen media routes still require valid resources and target identity. No new media credentials or avatar bytes are persisted.

## Verification

Observed before changes with `pnpm --filter @goat/mobile test --maxWorkers=6` and the affected test paths. First regression set had 13 failures in 11 files. Later red cases covered a missing PR target, previous data on denial, PR plaintext, Pen identity, work history, selected versions, hidden peers, focus, account changes, memory navigation and workspace ranking. Test cases for newly introduced interfaces initially failed at the missing method or module. The first expanded run had 5,210 passes and one opt-in performance measurement skipped. After further changes the 11-file shell and artwork subset passed 92 tests, the five-file reconnect subset passed 103 and mobile typecheck exited zero. `node scripts/check-discipline.ts 385c147bec 21078c95e0` found zero issues. Final-head commands and independent verdicts are reported with the PR.

NOT RUN: Release Hermes simulator and populated screenshot on this Linux lane. The coordinator owns pre-merge simulator verification. Native Keychain and AES behavior require that pass. No CI labels, waiver or merge by this lane.

## Query inventory

TypeScript call expressions at `385c147bec`, relative to `apps/mobile/src`. The literal grep found 84 files. The AST also included the generic call in NativeChildWorkSheet. A dash means no top-level conditional. A gate can be inverted when the true branch supplies null. A live-only read can still show a loading or unavailable state while gated.

| Caller | Query | Gate | Treatment |
|---|---|---|---|
| `features/devices/DevicePreviewRouteScreen.tsx:115` | `deviceEnvironment.state` | — | Live or input-dependent |
| `features/files/ThreadFilesRouteScreen.tsx:364` | `environmentSession.sessionStateAtom` | environmentId !== null | Live authorization |
| `features/files/ThreadFilesRouteScreen.tsx:539` | `environmentSession.sessionStateAtom` | environmentId !== null | Live authorization |
| `features/files/ThreadFilesRouteScreen.tsx:553` | `projectEnvironment.fileMetadata` | canReadFiles && !isRemoteThread && environmentId !== null && targetPath !== null | Live authorization |
| `features/files/ThreadFilesRouteScreen.tsx:599` | `projectEnvironment.readFile` | canReadFiles && environmentId !== null && cwd !== null && relativePath !== null && needsFileContents | Live authorization |
| `features/files/thread-file-navigator-pane.tsx:78` | `environmentSession.sessionStateAtom` | — | Live authorization |
| `features/files/useFileTreeEntries.ts:134` | `projectEnvironment.listEntries` | cwd !== null && environmentId !== null | Live or input-dependent |
| `features/files/useFileTreeEntries.ts:143` | `projectEnvironment.searchEntries` | searching && debouncedQuery.length > 0 && cwd !== null && environmentId !== null | Live or input-dependent |
| `features/goat-bot/GoatBotReplyFiles.tsx:123` | `channelEnvironment.listBotArtifacts` | readable | Live bot data |
| `features/goat-bot/MobileBotComputer.tsx:45` | `channelEnvironment.listTasks` | readable | Live bot data |
| `features/goat-bot/MobileBotLibrary.tsx:53` | `channelEnvironment.listBotArtifacts` | readable | Live bot data |
| `features/goat-bot/MobileBotMemory.tsx:84` | `channelEnvironment.listBotNotes` | readable | Live bot data |
| `features/goat-bot/MobileBotStatusCard.tsx:108` | `channelEnvironment.slackSettings` | slackSupported | Live bot data |
| `features/goat-bot/MobileBotWork.tsx:185` | `channelEnvironment.listBotThreads` | environmentId && enabled && (member === null &#124;&#124; capabilities?.goatBotMembers === true) | Kept by scope |
| `features/goat-bot/MobileBotWork.tsx:230` | `channelEnvironment.listChildWork` | environmentId && enabled && capabilities?.goatBotChildWork === true && childTaskId | Kept by scope |
| `features/goat-bot/MobileBotWork.tsx:235` | `serverEnvironment.scheduledTasksLive` | environmentId && selected?.connected && open && !props.taskId | Live schedule |
| `features/goat-bot/MobileBotWork.tsx:360` | `channelEnvironment.listChildWork` | environmentId && open && enabled && capabilities?.goatBotChildWork === true && expanded.length > 0 | Kept by scope |
| `features/goat-bot/MobileGoatBotAlertTask.tsx:30` | `channelEnvironment.getTask` | allowed | Live bot data |
| `features/goat-bot/MobileGoatBotAlertTask.tsx:103` | `serverEnvironment.decisionItem` | — | Live bot data |
| `features/goat-bot/MobileRoutineRunStrip.tsx:107` | `channelEnvironment.getInput` | readable && inputId !== undefined | Live bot data |
| `features/goat-bot/useGoatBotEventTargets.ts:36` | `channelEnvironment.listBotThreads` | environmentId && enabled && (member === null &#124;&#124; capabilities?.goatBotMembers === true) | Live bot data |
| `features/goat-bot/useGoatBotEventTargets.ts:44` | `serverEnvironment.scheduledTasksLive` | environmentId && selected?.connected | Live schedule |
| `features/goat-bot/useMobileBotPreview.ts:32` | `channelEnvironment.listBots` | botRef !== null && connected && capabilities?.goatBotProfiles === true | Thread projection, guarded |
| `features/goat-bot/useMobileBotRoster.ts:29` | `channelEnvironment.listBots` | environmentId !== null && connected && supportsProfiles | Sibling lane |
| `features/goat-bot/useMobileBotRoster.ts:44` | `channelEnvironment.slackSettings` | environmentId !== null && connected && capabilities?.slackChannel === true | Sibling lane |
| `features/goat-bot/useMobileBotRoster.ts:93` | `channelEnvironment.listBots` | environmentId !== null && connected && (readsMember &#124;&#124; readsMain) | Sibling lane |
| `features/goat-bot/useMobileBotWorkHistory.ts:128` | `channelEnvironment.checkBotSnoozes` | checkEnabled | Scoped snooze state |
| `features/goat-bot/useMobileGoatBotSession.ts:544` | `channelEnvironment.listBotThreads` | environmentId !== null && environment?.connected && supportsTaskThreads | Kept by scope |
| `features/goat-bot/useMobileMemberStatus.ts:37` | `channelEnvironment.botStatus` | supported | Live bot data |
| `features/goat-bot/useMobileOpenAsks.ts:42` | `openAsks` | supported && connected | Redacted count |
| `features/notes/NoteStartWorkRouteScreen.tsx:58` | `notesQueries.workTargets` | — | Live or input-dependent |
| `features/notes/NoteStartWorkRouteScreen.tsx:59` | `notesQueries.workTargetProjects` | host === null | Live or input-dependent |
| `features/projects/AddProjectScreen.tsx:289` | `sourceControlEnvironment.discovery` | selectedEnvironment === null &#124;&#124; !isConnected | Live or input-dependent |
| `features/projects/AddProjectScreen.tsx:561` | `environmentSession.sessionStateAtom` | — | Live authorization |
| `features/projects/AddProjectScreen.tsx:572` | `filesystemEnvironment.browse` | !canReadFiles &#124;&#124; browseInput === null | Live authorization |
| `features/projects/AddProjectScreen.tsx:701` | `sourceControlEnvironment.discovery` | environment === null | Live or input-dependent |
| `features/pull-requests/PullRequestDiscussionScreen.tsx:59` | `composerPullRequests.activity` | — | PR query or live action |
| `features/pull-requests/PullRequestDiscussionScreen.tsx:63` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestEditScreen.tsx:35` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestFiles.tsx:69` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestFiles.tsx:331` | `composerPullRequests.changeBreakdown` | — | PR query or live action |
| `features/pull-requests/PullRequestInlineCommentScreen.tsx:40` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestLabelsScreen.tsx:57` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestLabelsScreen.tsx:78` | `composerPullRequests.labelCandidates` | — | PR query or live action |
| `features/pull-requests/PullRequestReactions.tsx:127` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestReactions.tsx:128` | `composerPullRequests.activity` | — | PR query or live action |
| `features/pull-requests/PullRequestReviewSheet.tsx:71` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestReviewersScreen.tsx:131` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestReviewersScreen.tsx:146` | `composerPullRequests.reviewerCandidates` | pr?.capabilities.reviewers.listCandidates | PR query or live action |
| `features/pull-requests/PullRequestReviewersScreen.tsx:164` | `composerPullRequests.reviewerSearch` | hostQuery !== null | PR query or live action |
| `features/pull-requests/PullRequestRouteScreen.tsx:241` | `detailAtom` | — | PR query or live action |
| `features/pull-requests/PullRequestRouteScreen.tsx:806` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/PullRequestRouteScreen.tsx:845` | `composerPullRequests.activity` | — | PR query or live action |
| `features/pull-requests/PullRequestStatusRows.tsx:264` | `composerPullRequests.activity` | — | PR query or live action |
| `features/pull-requests/guide/PullRequestGuideScreen.tsx:116` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/guide/useReviewGuide.ts:24` | `composerPullRequests.reviewGuide` | enabled | PR query or live action |
| `features/pull-requests/usePullRequestActivityRows.tsx:17` | `composerPullRequests.activity` | — | PR query or live action |
| `features/pull-requests/usePullRequestActivityRows.tsx:18` | `composerPullRequests.detail` | — | PR query or live action |
| `features/pull-requests/usePullRequestDiff.ts:123` | `firstPageAtom` | — | PR query or live action |
| `features/pull-requests/usePullRequestDiff.ts:141` | `pageAtom` | — | PR query or live action |
| `features/pull-requests/usePullRequestFilesViewed.ts:21` | `composerPullRequests.filesViewed` | supported | Sibling lane |
| `features/pull-requests/usePullRequestLiveChecks.ts:26` | `composerPullRequests.checks` | supported && detail !== null | PR query or live action |
| `features/pull-requests/usePullRequestMentions.ts:52` | `composerPullRequests.filterOptions` | trigger === null | PR query or live action |
| `features/pull-requests/usePullRequestStack.ts:37` | `pullRequestStackAtom` | supported | PR query or live action |
| `features/pull-requests/usePullRequestThreads.ts:64` | `composerPullRequests.linkedThreads` | pr && supported && focused | PR query or live action |
| `features/review/useReviewHeaderPresentation.tsx:33` | `vcsEnvironment.status` | selectedThread !== null && props.selectedThreadCwd !== null | Live or input-dependent |
| `features/review/useReviewSections.ts:43` | `environmentSession.sessionStateAtom` | environmentId === undefined | Live authorization |
| `features/review/useReviewSections.ts:56` | `reviewEnvironment.diffPreview` | canReadFiles && enabled && environmentId !== undefined && selectedThreadCwd !== null | Live authorization |
| `features/routines/OperationalRoutinesSection.tsx:48` | `serverEnvironment.scheduledTasksLive` | — | Live schedule |
| `features/settings/AddClaudeAccount.tsx:25` | `serverEnvironment.configProjection` | — | Live management |
| `features/settings/AgentTerminalClientBindingsSection.tsx:42` | `authEnvironment.accessChanges` | connected && canRead | Live management |
| `features/settings/ClaudeAccountControls.tsx:39` | `configAtom` | — | Live management |
| `features/settings/CodexHomeRouteStatus.tsx:166` | `configAtom` | — | Live management |
| `features/settings/ProjectActionsSettings.tsx:55` | `readFile` | read | Live management |
| `features/settings/ProjectActionsSettings.tsx:62` | `readFile` | read && relativePath !== GOAT_PROJECT_FILE_NAME | Live management |
| `features/settings/SettingsDecisionInboxRouteScreen.tsx:131` | `serverEnvironment.decisionItems` | — | Live management |
| `features/settings/SettingsGoatBotRouteScreen.tsx:295` | `channelEnvironment.listBots` | supported && connected | Live permission, roster guard |
| `features/settings/SettingsGoatBotRouteScreen.tsx:704` | `channelEnvironment.listBots` | connected && capabilities?.goatBotProfiles === true && (startingOver &#124;&#124; capabilities.goatBotMemberModelEdit === true) | Live permission, roster guard |
| `features/settings/SettingsHubNodesRouteScreen.tsx:192` | `serverEnvironment.hubNodesLive` | — | Live management |
| `features/settings/SettingsHubNodesRouteScreen.tsx:193` | `serverEnvironment.hostStatus` | — | Live management |
| `features/settings/SettingsHubNodesRouteScreen.tsx:194` | `serverEnvironment.hubMachinesList` | — | Live management |
| `features/settings/SettingsProviderAccountsRouteScreen.tsx:236` | `serverEnvironment.providerAuthState` | — | Live management |
| `features/settings/SettingsScheduledTasksRouteScreen.tsx:524` | `serverEnvironment.scheduledTasksLive` | — | Live management |
| `features/settings/SettingsScheduledTasksRouteScreen.tsx:1069` | `serverEnvironment.scheduledTasksLive` | — | Live management |
| `features/settings/computerUse/ComputerUseReadiness.tsx:151` | `serverEnvironment.computerUse` | — | Live management |
| `features/settings/onboarding/MobileSetupChecklistSection.tsx:115` | `serverEnvironment.computerUse` | checksComputerUse | Live management |
| `features/terminal/ThreadTerminalRouteScreen.tsx:129` | `environmentSession.sessionStateAtom` | environmentId === null | Live authorization |
| `features/threads/DraftThreadHeader.tsx:29` | `vcsEnvironment.status` | props.cwd | Live or input-dependent |
| `features/threads/McpAppFullscreenScreen.tsx:140` | `orchestrationEnvironment.turnItem` | — | Live or input-dependent |
| `features/threads/McpAppWebView.tsx:325` | `mcpAppEnvironment.toolInfoQuery` | — | Live or input-dependent |
| `features/threads/NativeChildWorkSheet.tsx:29` | `orchestrationEnvironment.nativeChildWork` | — | Live or input-dependent |
| `features/threads/ThreadQueueControl.tsx:84` | `serverEnvironment.scheduledTasksLive` | presentation.scheduledTaskId | Live schedule |
| `features/threads/ThreadRouteScreen.tsx:612` | `vcsEnvironment.status` | auxiliaryQueriesEnabled && panelsAvailable && selectedThread !== null && selectedThreadCwd !== null | Live or input-dependent |
| `features/threads/git/GitBranchesSheet.tsx:40` | `vcsEnvironment.branch` | selectedThread !== null && selectedThreadCwd !== null | Live or input-dependent |
| `features/threads/git/GitCommitSheet.tsx:48` | `vcsEnvironment.status` | selectedThread !== null && selectedThreadCwd !== null | Live or input-dependent |
| `features/threads/git/GitConfirmSheet.tsx:51` | `vcsEnvironment.status` | selectedThread !== null && selectedThreadCwd !== null | Live or input-dependent |
| `features/threads/git/GitOverviewSheet.tsx:132` | `vcsEnvironment.status` | selectedThread !== null && selectedThreadCwd !== null | Live or input-dependent |
| `features/threads/new-task-flow-provider.tsx:305` | `vcsEnvironment.status` | props.active !== false && pairedProject !== null && pairedProject.workspaceRoot !== "" | Live or input-dependent |
| `features/threads/thread-command-output.tsx:27` | `orchestrationEnvironment.v2.commandOutput` | — | Live or input-dependent |
| `features/threads/thread-feed/ThreadAutomationMessageRow.tsx:42` | `serverEnvironment.scheduledTasksLive` | props.scheduledTaskId | Live schedule |
| `features/threads/thread-settings-session.tsx:126` | `environmentCatalog.stateAtom` | props.environmentId | Live or input-dependent |
| `features/threads/use-composer-command-menu.ts:585` | `serverEnvironment.computerUseApps` | shouldFetchApps && environmentId !== null | Live or input-dependent |
| `features/threads/use-new-task-project-defaults.ts:37` | `environmentSession.sessionStateAtom` | localProject !== null && localProject.workspaceRoot !== "" | Live authorization |
| `features/threads/use-new-task-project-defaults.ts:52` | `projectEnvironment.readFile` | canReadFiles && localProject !== null && localProject.workspaceRoot !== "" | Live authorization |
| `features/threads/use-new-task-project-defaults.ts:69` | `projectEnvironment.readFile` | canReadFiles && localProject !== null && localProject.workspaceRoot !== "" && projectFilePath !== GOAT_PROJECT_FILE_NAME | Live authorization |
| `features/threads/use-worktree-setup.ts:18` | `vcsEnvironment.worktreeSetup` | input.environmentId && input.threadId && (live?.phase === "running" &#124;&#124; (!live && input.preparing)) | Live or input-dependent |
| `features/threads/useComposerCapabilityContext.ts:23` | `serverEnvironment.computerUse` | input.active && input.environmentId !== null | Live or input-dependent |
| `lib/useThreadContextHosts.ts:18` | `serverEnvironment.hubNodesLive` | environmentId === null | Live or input-dependent |
| `native/useMarkdownImageSource.ts:36` | `environmentSession.sessionStateAtom` | environmentId === null | Live authorization |
| `state/assets.ts:376` | `environmentSession.sessionStateAtom` | environmentId === null | Live authorization |
| `state/device.ts:53` | `deviceHubAccessAtom(environmentId)` | — | Live or input-dependent |
| `state/environments.ts:56` | `environmentCatalog.stateAtom` | — | Live or input-dependent |
| `state/mediaActions.ts:52` | `environmentSession.sessionStateAtom` | hostEnvironmentId === null | Live authorization |
| `state/preview.ts:263` | `previewStreamAccessAtom` | isGoat2 | Live or input-dependent |
| `state/queries.ts:135` | `composerPullRequests.list` | ready | PR query or live action |
| `state/queries.ts:160` | `composerPullRequests.detail` | ready && number !== null && Number.isSafeInteger(number) && number > 0 && !hasExact | PR query or live action |
| `state/queries.ts:322` | `vcsEnvironment.listRefs` | input.environmentId !== null && input.cwd !== null | Live or input-dependent |
| `state/queries.ts:472` | `environmentSession.sessionStateAtom` | debouncedTarget.environmentId === null | Live authorization |
| `state/queries.ts:499` | `projectEnvironment.searchEntries` | canReadFiles && searchTarget !== null | Live authorization |
| `state/queries.ts:526` | `orchestrationEnvironment.fullThreadDiff` | targets.fullThread === null | Live or input-dependent |
| `state/queries.ts:531` | `orchestrationEnvironment.turnDiff` | targets.turn === null | Live or input-dependent |
| `state/queries.ts:543` | `orchestrationEnvironment.turnItem` | target === null | Live or input-dependent |
| `state/use-selected-thread-git-state.ts:25` | `sourceControlEnvironment.discovery` | !enabled &#124;&#124; selectedThread === null &#124;&#124; selectedThread.id?.startsWith("goat2-remote:") | Live or input-dependent |
| `state/use-terminal-session.ts:35` | `canOperate
        ? terminalEnvironment.attach({
            environmentId: input.environmentId,
            input: input.terminal,
          })
        : canRead
          ? terminalEnvironment.observe({
              environmentId: input.environmentId,
              input: { threadId: input.terminal.threadId, terminalId: input.terminal.terminalId },
            })
          : null` | input.environmentId !== null && input.terminal !== null | Live or input-dependent |
| `state/use-terminal-session.ts:50` | `terminalEnvironment.metadata` | input.environmentId === null &#124;&#124; !canRead | Live authorization |
| `state/use-terminal-session.ts:89` | `terminalEnvironment.metadata` | input.environmentId === null &#124;&#124; !canRead | Live authorization |
| `state/use-thread-pr.ts:97` | `pullRequestSummaryAtom` | pullRequestRef === null | Live or input-dependent |

## Review and follow-up

Static review of `2199071d4c` identified five blocking cases. Screen fixtures were updated in `dae4a5303b`. The full mobile run during review passed 10,310 tests with one skipped. This was intermediate evidence.

- Nested forge permission failures exposed the previous PR response. The owner generation now participates in persisted query identity, page membership and detail mounting. An authorization failure advances a durable PR fence. The generation is local only and does not enter the RPC input.
- A pairing replacement also needs to retire native conversations and SQLite rows. Block reads while the old cache is clearing and reject earlier asynchronous completions. Keep this separate from transient transport changes.
- Library and its viewer need one shared metadata index. A definitive missing result evicts the open copy. A network failure keeps the copy.
- Observed red on all six focused cases covering the above failures and the late native answer. The corrected subset passed 57 tests. The native and SQLite clear subset passed 48. An additional same-ID work case went from visible after retirement to hidden, with 55 bot tests passing. Both package typechecks passed.

Follow-up at `a84fac8138` found additional permission transitions. Forge authentication failures can be wrapped, a second denial after successful reauthorization needs another invalidation, and locally retained diff pages and action replies need the same ownership boundary. A native read can resolve before asynchronous deletion even begins. A retired hot shell must not republish earlier previews. A denial limited to artifacts must preserve the rest of the machine. These cases went red in six mobile files, then passed (74 tests). A separate stale action test failed before the guard and passed in the 98-test runtime subset. The artifact and cursor isolation run passed 64 tests after two further red regressions. Reinstalling the display store over the same backing data verifies a cold artifact read.

Review of `5b6fffb1f1` extended the invalidation check to the original producer of each write. In the shell stream regression, closing the old stream wrote cursors 1 and 2 after retirement when it should have written only 1. The default shell and thread stores now drop their own entries and invalidate those writers. Native and SQLite retirement drain admitted writes before deletion. A cold artifact deep link clears prior copies on refusal. An optimistic PR title from a previous owner must neither overlay the new reader nor settle into it, and an old queued update must not dispatch under the new pairing. Observed failing cases first, then passing mobile subsets (54 tests), pending-write suite (9 tests) and closing-stream regression. The earlier full mobile run on `5b6fffb1f1` passed 10,321 tests with two skips. The optional fleet measurement passed separately.

## Integration

`820ead30c6` passed both independent reviews with zero P0/P1, 10,325 mobile tests (one macOS-only skip), 2,411 focused checks including compiler and i18n, 299 runtime tests, both typechecks, oxlint, ratchets and discipline. The integration line advanced to `973a4c6850` and conflicted in the dormant native cache clear. Merged the base without rebasing. Retained #6015's native selection, the exact environment clear and the global clear test. #6017 supplies a pairing-aware redacted ask summary and Keychain-backed Pen scopes. Reuse those checks, including on same-ID key replacement. A transient provider detach hides prior readers while preserving encrypted copies for the same owner. A confirmed sign-out or account change clears them. Observed two red integration cases first, then 45 passes in the account and summary subset. The query table above remains pinned to the original pre-change base.
