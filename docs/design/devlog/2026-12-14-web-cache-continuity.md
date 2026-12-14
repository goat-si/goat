# Web and Desktop cache continuity

## Baseline and decisions

Audited on 973a4c685092eac47bb9da5b938c1e8a79f5ecac. Red checkpoint d72d386bdb. First implementation e33b8ec599. Phase C red 468b7000e7. Revisions e6615c26bc, 6d4e9ae8b4, defb0ce76f and ee7d94a5b9.
References below use that implementation unless stated. Web paths are relative to apps/web/src.
The packaged Desktop loads the Web renderer. main.tsx:49 and host/HostProvider.tsx:58 select
the initial owner before mounting. packages/goat2-client/src/hostClient/core.ts:21 hydrates once.
connection.ts:115-154 starts independent subscriptions on open. Server configuration is not a
prerequisite for the whole renderer. Cold means the first committed route, after its chunk loads.

|Area|Before|After and remaining boundaries|
|---|---|---|
|1. Projects and sidebar|One card key across direct Web, Desktop and no host. Project labels arrived later.|Account and endpoint bound encrypted shell plus project labels. Unknown owner uses memory. Confirmed owner reuses a pending dial. Live empty wins.|
|2. Bots|Local profiles in card snapshot. Pool could retain a withdrawn main or wait for its retry timer.|Preserve on reset, re-read on support, fence late replies, remove on withdrawal or empty.|
|3. Inbox|Private replay crossed a same-frame reconnect. Socket open could enable stale answers.|Card and badge counts stay separate. Fresh inbox or caught-up thread required. Recheck at dispatch.|
|4. Right panel and PRs|Forge reset cleared rows and unmounted PR tabs.|Keep scoped PR list/detail mounted and inert through reset, revalidate on support and discard denied detail. Files, diff and artifacts keep existing watches. No new disk bodies.|
|5. Fleet and usage|Peer history survived denial. Usage could revive old answers.|Purge denied fleet snapshots and withdrawn ledgers, preserve normal disconnect history, refresh on reconnect.|
|6. Thread, bot work and channels|Prewarm collided across clients. Unknown capability hid work.|Client-specific prewarm, retain work until withdrawal. Channels derive from cards. Card and thread subscriptions already parallel.|
|7. Appearance and composer|Theme boot already synchronous. Draft and path picks collided across owners or machines.|Isolate drafts, attachments, answers and file picks. Seal prompt history and queued sends. Validate current path result at selection. Existing theme and icon caches unchanged.|
|8. Query gates|Effect previous success survived denial. Desktop downloaded hosted controls.|Suppress revoked success and timestamp. Keep disabled queries empty. Load hosted controls with hosted views only.|

## What the caches may do

- host/hostIdentity.ts:16 and host/secureSnapshot.ts:8 bind the key to origin, endpoint, preload versus URL,
  supplied credential, confirmed account and an account-change generation. No plaintext credential in the key. Shell storage uses
  authenticated encryption. A new credential, including a rotating desktop endpoint, can mean a cold miss.
  Legacy unbound snapshots and queues are not adopted or deleted. A missing credential has no persistent shell.
  Hosted sessions and popouts keep no card cache. Losing the endpoint temporarily keeps the bound client.
- packages/client-runtime/src/goat2/shellLive.ts:163 stores up to 200 display projects alongside the existing
  bounded cards, bots, tails and replay rules. Scripts and secrets are excluded. threads/ThreadMode.tsx:344
  uses them only for the list and fold names. The main project feed still owns commands.
- inbox/InboxBridge.tsx:84 and requests/useDock.tsx:59 check distinct epochs. The early badge count is a
  display hint, not approval authority. BotHomeAccessRefusal previously required the literal decision prompt
  offline. The regression now requires its absence alongside the cached roster and non-question transcript.
- forge/forgePort.ts:280 revokes live support on reset while exposing a separate reconnect state to mounted
  list and detail screens. The scoped page remounts on workspace changes. Detailed file and artifact data
  remain in memory. packages/goat2-client/src/artifactsFeed.ts:171,283 invalidates listing epochs on close
  and ignores a transient status reset. Expensive or privileged calls still need their capability.
- usage/useScopedUsageLedger.ts:133 follows the client and the target. host/threadPrewarm.ts:43 keeps one
  speculative watch. bot-home/poolMainBot.ts:101 invalidates requests on reset and rereads on the first
  confirming status. bot-home/botActivity.ts splits channels from worker cards.
- appearanceHostSync.ts:683,840 guards the active port and local edits. public/theme-boot.js in apps/web paints
  before React. composer/composerDraftPersistence.ts:164 retains the existing IndexedDB spill and supersession
  rules. Composer search is scoped to client, machine, thread, cwd and query.
- GOAT 1 at 916b5ccc1b2, apps/web/src/state/query.ts:45 also exposes AsyncResult.value, including a failed
  read's previous success. Its components/goatBot/useGoatBotComputerReadable.ts:16-39,78-85 checks access at
  display and action time. state/query.ts:31 suppresses the revoked success object across subsequent failures.
  There is no global fallback for null atoms, which also mean permission or resource loss.

## Query inventory

TypeScript createSourceFile and forEachChild visited 2,574 TS/TSX files excluding test, spec, declaration
and __tests__ paths. 18 useEnvironmentQuery calls, 13 runner calls, 318 watch or query-hook candidates
and 1,796 broad read, atom or RPC candidates. These counts include wrappers and non-network reads.
The index below gives all direct queries and runners, capability hooks and host status watches, plus
all subscription candidates, client commands and broad read candidates with gate vocabulary in
their call or preceding 450 characters. Proximity is a search aid.
It cannot prove every indirect callback safe. Line numbers and call names support follow-up.

|Group|Gate and continuity rule|
|---|---|
|Branch toolbar, thread indicators, diff, turn and command output|Require the exact reference, revision, cwd or source. A removed target returns null. Keep same-atom data only for ordinary failures.|
|Metadata, palette browse, media, file and terminal runners|Permission, path or session required. No unscoped file fallback. Imperative reads use their own command result.|
|Install, authentication, ACP search and scheduled tasks|Target or explicit search drives the atom. No independent display cache added.|
|Forge, projects, bots, work and ledger|Only the scoped projections above bridge unknown status. Reads and writes still use the live flags.|
|Remote settings, devices, hooks, secrets, routing, stalls, MCP and onboarding|Capability-dependent controls remain live-only. Connector and ToolsCard implementations were inspected only.|
|Other subscriptions|Owner replacement remounts the provider subtree. Existing per-resource feeds control refresh. Static inspection cannot certify every host-side error or denied action.|

<details>
<summary>Call sites by source file</summary>

- `AppearanceSettingsScreen.tsx` — `querySelectorAll` 193, `command` 355, 375
- `GeneralSettingsScreen.tsx` — `watchKeepAwakeCapability` 103
- `NewThreadCanvas.tsx` — `watchSettings` 45
- `NewThreadMachinePicker.tsx` — `command` 151, 238
- `NotificationSettingsScreen.tsx` — `requestPermission` 159, 348, 410, 459
- `RailAccountMenu.tsx` — `watchFleet` 134
- `agents/AgentDetail.tsx` — `watchHostStatus` 171, `command` 201, 238, 257, 294, 350, 384
- `agents/MergeBackControl.tsx` — `command` 41
- `agents/loadNativeDetail.ts` — `command` 16
- `agents/stopAgents.ts` — `command` 19
- `app/AppRoot.tsx` — `watchProjectClones` 73, `watchHostStatus` 102, `watchStorageCleanup` 118, `watchSignInChanged` 130
- `app/BotChat.tsx` — `command` 96, 174, 274, 312, 456, 931, 939, `subscribeModelPickerToggle` 205, `requestAnimationFrame` 404
- `app/Workspace.tsx` — `subscribeBotPanelFileOpens` 256, `useForgeCapability` 362, `command` 669, 673
- `app/useTaskRowMenu.ts` — `command` 68
- `app/workspaceParts.tsx` — `subscribeDesktopHostEndpoint` 54
- `appearanceHostSync.ts` — `watchAppearance` 770, `readAppearance` 837, `watchHostStatus` 878
- `appearancePaletteTokens.ts` — `querySelector` 127
- `artifacts/ArtifactFrame.tsx` — `readBridgeMessage` 167
- `artifacts/ArtifactQuickActions.tsx` — `querySelector` 29, 75
- `artifacts/ArtifactViewer.tsx` — `querySelector` 195, 403, `querySelectorAll` 209
- `artifacts/api.ts` — `watchArtifacts` 156
- `artifacts/artifactMachines.ts` — `watchFleet` 70
- `artifacts/artifactPng.ts` — `querySelectorAll` 4, 5
- `auth/CloudAuthGate.tsx` — `querySelector` 336, `querySelectorAll` 345
- `auth/cloudAccountClient.ts` — `subscribeDesktopHostEndpoint` 855
- `auth/signInReconcile.ts` — `request` 85
- `auth/webSessionsStore.ts` — `subscribeTemporaryWebSessionAlert` 369, `subscribeBase` 373, `subscribeWithClient` 393
- `bot-home/BotChatTabs.tsx` — `command` 28, 38
- `bot-home/BotModelDock.tsx` — `command` 164
- `bot-home/BotStallDock.tsx` — `useHostCapability` 78, 79, `command` 104
- `bot-home/BotTimelineOverlay.tsx` — `querySelectorAll` 81, 82, 83, 87, 88, 113, 153, 212, 368, 369, 370, 374, 375, 379, 380, 381, `querySelector` 114, 116, 117, 132, 168, 170, 192, 196, 205, 214, 223, 224, 255, 278, 325
- `bot-home/GeneralWorkTimeline.tsx` — `command` 40
- `bot-home/NewBot.tsx` — `command` 89, `querySelector` 99
- `bot-home/SplitThreadDialog.tsx` — `querySelector` 18, `querySelectorAll` 29
- `bot-home/SplitThreadLayout.tsx` — `querySelectorAll` 70
- `bot-home/WorkerPanel.tsx` — `command` 297
- `bot-home/botChatText.ts` — `querySelectorAll` 292
- `bot-home/botHomeAppHarness.tsx` — `querySelector` 104
- `bot-home/poolBrain.ts` — `watchHostStatus` 38, `command` 130
- `bot-home/poolMainBot.ts` — `command` 76, `watchHostStatus` 129
- `bot-home/proactiveClient.ts` — `command` 24
- `bot-home/splitFocus.ts` — `querySelector` 3, 16, `querySelectorAll` 8
- `bot-home/useWelcomeBotModel.ts` — `command` 48, `readFreshIdentityObserved` 69, 102, 130, `watchWelcomeSettings` 97, `watchFreshIdentityObserved` 98, `readPendingChoice` 130, `subscribeFor` 155
- `browser/BrowserAgentCursorOverlay.tsx` — `subscribeHostAgentCursors` 109
- `browser/BrowserDownloadPill.tsx` — `subscribeForDownloadsBridge` 126
- `browser/BrowserFindBar.tsx` — `subscribeBrowserFindResult` 40
- `browser/BrowserPermissionDock.tsx` — `subscribeForPermissionsBridge` 147
- `browser/BrowserPromptDock.tsx` — `subscribeForPromptsBridge` 147
- `browser/BrowserSurfaceSlot.tsx` — `querySelectorAll` 142
- `browser/Goat2BrowserHost.tsx` — `watchEnvironmentDevices` 324, `subscribeHostAgentCursors` 365, `watchRemoteBrowserTabs` 369, `subscribeBrowserOwners` 371, `watchSettings` 380, `subscribeHostAgentCursorSettings` 412, `subscribeResolvedKeybindings` 451
- `browser/RemoteBrowserLiveView.tsx` — `readGoat2PreviewBridge` 130, `watchHostStatus` 165, `useHostConnectionEpoch` 210
- `browser/V1BrowserTab.tsx` — `subscribePreviewAction` 465, `command` 626
- `browser/agentCursorSettings.ts` — `watchSettings` 74
- `browser/agentCursorStore.ts` — `subscribeAgentCursor` 30, `subscribeAgentCursorReset` 33
- `browser/browserFindAdapter.ts` — `querySelector` 26
- `codexHooks/store.ts` — `command` 113, 186
- `codexHooks/useCodexHooksBanner.tsx` — `useHostCapability` 31
- `commandPaletteBus.ts` — `querySelector` 37
- `components/BranchToolbar.tsx` — `querySelector` 495, 584, `querySelectorAll` 598, 608, 623, 624
- `components/BranchToolbarBranchSelector.tsx` — `readThreadShell` 202, `useEnvironmentQuery` 274, 282, 380
- `components/ChatMarkdown.tsx` — `useAtomQueryRunner` 438, 442, 445, `readPreparedConnection` 485, 551, 696, `readEnvironmentMediaConnection` 487, `useAtomValue` 574, `readEnvironmentScope` 723, `querySelector` 1197
- `components/DiffPanel.tsx` — `useAtomValue` 203, `useEnvironmentQuery` 329, `request` 603, `querySelector` 1279
- `components/DiffWorkerPoolProvider.tsx` — `subscribeRenderedAppearance` 84, `subscribeClientSettings` 84
- `components/RightPanelEmptyState.tsx` — `querySelector` 132
- `components/RightPanelTabs.tsx` — `querySelectorAll` 393
- `components/Sidebar.logic.ts` — `querySelectorAll` 433
- `components/Sidebar.motion.ts` — `querySelectorAll` 73
- `components/ThreadStatusIndicators.tsx` — `useEnvironmentQuery` 99, 707
- `components/ThreadTerminalDrawer.tsx` — `querySelector` 257, 1660, `useAtomValue` 468, `subscribeTerminalSession` 713, `readEnvironmentScope` 1060
- `components/WorktreeCleanupNotice.tsx` — `useAtomValue` 41, 42
- `components/chat/AssistantCitationChip.tsx` — `querySelectorAll` 24
- `components/chat/ChatCanvas.tsx` — `querySelectorAll` 9, `querySelector` 97
- `components/chat/CommandOutputPanel.tsx` — `useEnvironmentQuery` 38
- `components/chat/ComposerBannerStack.tsx` — `querySelector` 73, `querySelectorAll` 280, 346
- `components/chat/ComposerVoiceButton.tsx` — `subscribeDesktopHostEndpoint` 228, `watchHostEndpoint` 238
- `components/chat/ComputerUseHistorySection.tsx` — `watchComputerUseAppsCapability` 157
- `components/chat/DraftHeroHeadline.tsx` — `querySelector` 381
- `components/chat/HandoffCard.tsx` — `command` 135
- `components/chat/MarkdownTable.tsx` — `querySelector` 47, 60
- `components/chat/MermaidDiagram.tsx` — `querySelector` 76, 78, 283
- `components/chat/MessagesTimeline.tsx` — `useMediaQuery` 441, `querySelector` 1058
- `components/chat/ModelPickerContent.tsx` — `querySelector` 887, 891, 893
- `components/chat/ModelPickerSidebar.tsx` — `querySelectorAll` 64
- `components/chat/ProviderModelPicker.tsx` — `useMediaQuery` 160
- `components/chat/ProviderStatusBanner.tsx` — `useAtomValue` 139
- `components/chat/SecretRequestCard.tsx` — `querySelectorAll` 194, 207, `command` 310
- `components/chat/ThreadAutomationsPanel.tsx` — `readString` 182, 182, 275, 275, 278, 281, 281
- `components/chat/ThreadDetailsCard.tsx` — `querySelectorAll` 111
- `components/chat/ThreadDetailsPrRows.tsx` — `useForgePort` 175
- `components/chat/TimelineAssistantRows.tsx` — `querySelectorAll` 421
- `components/chat/TimelineUserMessageRow.tsx` — `useEnvironmentQuery` 154, `querySelectorAll` 439
- `components/chat/TraitsPicker.tsx` — `readPromptUltrathink` 265
- `components/chat/composerEventScope.ts` — `useMediaQuery` 15
- `components/chat/composerFocusRedirect.ts` — `querySelector` 55, 81, 82
- `components/chat/composerReplyTarget.ts` — `querySelector` 33
- `components/chat/markdownFragments.ts` — `querySelectorAll` 31, 38
- `components/chat/markdownImageGallery.ts` — `querySelectorAll` 31
- `components/chat/restingComposerControlsMeasurement.ts` — `querySelector` 26, 72, 74, 76, 78, 88, `querySelectorAll` 47, 58, 84, 92
- `components/chat/threadFindHighlights.ts` — `querySelectorAll` 24, 153, `querySelector` 111
- `components/chat/threadFindPosition.ts` — `querySelectorAll` 11
- `components/chat/timelineEarlierHistory.ts` — `querySelectorAll` 58, `querySelector` 69
- `components/chat/timelineMinimapWheel.ts` — `requestAnimationFrame` 64
- `components/chat/timelineSelection.ts` — `querySelectorAll` 11
- `components/chat/timelineViewport.ts` — `querySelector` 119
- `components/chat/turnMemoryViewScheduler.ts` — `subscribeConnection` 245
- `components/chat/useDisclosureReveal.ts` — `querySelector` 33
- `components/chat/useThreadFindNavigation.ts` — `readInputs` 124, 174, 174, `requestAnimationFrame` 180, 182
- `components/chat/useThreadWorkspaceStatus.ts` — `useEnvironmentQuery` 14
- `components/chatMarkdownFileLinks.ts` — `queryWorkspaceFiles` 109
- `components/chatMarkdownServerConfig.ts` — `readDesktopAvailableEditorsSnapshot` 87, `watchForgeCapability` 113, `watchHost` 120
- `components/device/DeviceAndroidFoldControls.tsx` — `useAtomValue` 25
- `components/device/DeviceSetup.tsx` — `readEnvironmentScope` 165
- `components/device/DeviceWorkspace.tsx` — `request` 61
- `components/device/deviceHubAtoms.ts` — `subscribeDeviceForeground` 25, `subscribeDeviceEventLog` 34
- `components/device/mountDeviceViewer.ts` — `subscribeTrackpadEnd` 100
- `components/diffs/DiffFileTree.tsx` — `subscribeOncePerTask` 123
- `components/files/FileBreadcrumbs.tsx` — `useProjectEntriesQuery` 96
- `components/files/FilePreviewPanel.tsx` — `querySelector` 462, 1303, `requestAnimationFrame` 520, 522, 527, 872, `useAtomValue` 1099, `useAtomQueryRunner` 1102, `useProjectFileQuery` 1127, `useEnvironmentQuery` 1143, `querySelectorAll` 1300
- `components/files/FileViewMenu.tsx` — `querySelector` 54, 54, 180
- `components/files/ReadOnlySourcePreview.tsx` — `querySelectorAll` 18, `querySelector` 59, 130, 149
- `components/files/VirtualTablePreview.tsx` — `querySelectorAll` 46, 304, `querySelector` 349, 460, 479, 488, 520, 521
- `components/files/fileEditorDismissal.ts` — `querySelector` 18, 26
- `components/files/fileLinkReveal.ts` — `querySelectorAll` 5, `querySelector` 10, 13
- `components/files/fileTreeShortcuts.ts` — `querySelector` 36
- `components/files/pdf/PdfPage.tsx` — `querySelector` 132
- `components/files/projectFilesQueryState.ts` — `executeAtomQuery` 168, 229, `useAtomValue` 286, 344, 349
- `components/files/sourceEditorContent.ts` — `querySelectorAll` 7, `querySelector` 8
- `components/files/sourceSelection.ts` — `querySelectorAll` 98
- `components/files/useDirectoryEntries.ts` — `watchWorkspace` 335
- `components/files/useFileTreeActions.ts` — `useAtomQueryRunner` 22
- `components/files/useFileTreeKeyboard.ts` — `querySelector` 56
- `components/fleet/FleetGraph.tsx` — `useMediaQuery` 464
- `components/issue/IssueLinkPreview.tsx` — `useForgePort` 44
- `components/media/MediaActions.tsx` — `useEnvironmentQuery` 59, `useAtomQueryRunner` 70, `readPreparedConnection` 81, `readLocalApi` 122
- `components/preview/PreviewPanelShell.tsx` — `querySelector` 63
- `components/preview/browserClaimPaletteItem.tsx` — `readGoat2PreviewBridge` 17
- `components/projectScriptEditor.tsx` — `readEnvironmentScope` 273
- `components/pullRequest/LinkPullRequestDialog.tsx` — `useForgePort` 74, 112
- `components/pullRequest/PullRequestCodeTab.tsx` — `request` 157, 232, `querySelector` 225
- `components/pullRequest/PullRequestLinkPreview.tsx` — `useForgePort` 73, `getPullRequestTimeline` 84
- `components/settings/AcpRegistrySearchStep.tsx` — `useEnvironmentQuery` 82
- `components/settings/DiskUsageSettings.tsx` — `useAtomValue` 88
- `components/settings/FontFamilyPicker.tsx` — `queryInstalledFontFamilies` 56
- `components/settings/KeybindingsSettings.tsx` — `readEnvironmentScope` 1322, 1360
- `components/settings/ProviderAcpCustomModels.ts` — `readCustomModelEntries` 33, 36, 49, `readAcpCustomModels` 48
- `components/settings/ProviderAuthenticationSection.tsx` — `useEnvironmentQuery` 51, `command` 123
- `components/settings/ProviderInstallRow.tsx` — `useEnvironmentQuery` 28, `command` 75
- `components/settings/ProviderModelsSection.tsx` — `querySelector` 202
- `components/settings/ProviderWizardAuthenticationStep.tsx` — `useEnvironmentQuery` 44, `useAtomValue` 56
- `components/settings/SettingsScopeContext.tsx` — `useAtomValue` 63, 64, 65
- `components/settings/WorktreeCleanupPreviewPanel.tsx` — `useAtomValue` 27, 30, 35
- `components/settings/settingsLayout.tsx` — `querySelector` 80, `listProjectOverrides` 285
- `components/terminal/useTerminalLinkValidation.ts` — `executeAtomQuery` 71
- `components/terminalDrawerLayout.ts` — `querySelector` 42
- `components/ui/command.tsx` — `querySelector` 66
- `components/ui/dialog.tsx` — `querySelector` 51
- `components/ui/input-group.tsx` — `querySelector` 104, 107
- `components/ui/sidebar.tsx` — `querySelectorAll` 134, `useMediaQuery` 201, 305, `querySelector` 501, 511
- `components/usePanelTabLayout.ts` — `querySelector` 11, 61, 62, 165
- `components/useRightPanelNewShortcut.ts` — `querySelector` 34
- `composer/ComposerStashControls.tsx` — `querySelector` 78
- `composer/ComposerTriggerMenu.tsx` — `querySelector` 382, 402
- `composer/ComposerVoiceControl.tsx` — `readLiveVoicePreferences` 46, `subscribeDesktopHostEndpoint` 64, `readVoicePreferences` 261, `querySelector` 363
- `composer/LargePasteStrip.tsx` — `querySelector` 83
- `composer/V1ThreadComposer.tsx` — `querySelector` 287, 291, 303
- `composer/composerEditorPerf.ts` — `querySelector` 182
- `composer/pastedTextViewerModel.ts` — `querySelector` 371
- `composer/providerExecutionModes.ts` — `readObjectProperty` 84, 89
- `composer/useComposerPullRequestSource.ts` — `listPullRequests` 345, `getPullRequest` 346, `useForgePort` 380
- `composerAttachmentDrafts.ts` — `subscribeConnection` 78
- `composerDraftIdb.ts` — `subscribeAttachmentUploadReady` 221
- `composerDraftStore.ts` — `subscribeNewThreadDraft` 246
- `composerHandleContext.ts` — `querySelectorAll` 70, `queryActiveComposerInput` 78, 87
- `composerSkillCatalogFeed.ts` — `readConnection` 68, 117, 119, `watchComposerSkillsCapability` 91, `watchHostStatus` 292
- `computerUseTargetsFeed.ts` — `readConnection` 69, 124, 126, `watchComputerUseTargetsCapability` 97
- `connection/catalog.ts` — `readPhase` 13, 16
- `contextMenuFallback.ts` — `querySelectorAll` 149, 405, `querySelector` 477
- `desktop/OlderHostBanner.tsx` — `subscribeDesktopHostEndpoint` 13
- `desktop/trayMenuFeed.ts` — `command` 307, `watchThread` 391, `watchCards` 456, `subscribeAgentCursor` 461, `subscribeAgentCursorReset` 482, `subscribeFailoverDismissals` 497
- `desktop/useDesktopBridges.ts` — `watchSettings` 389
- `details/ComputerUseAppsSection.tsx` — `command` 68, 145, 145, `querySelector` 104, 760, `watchComputerUseAppsCapability` 314
- `details/V1ThreadDetailsPopover.tsx` — `command` 238
- `device/DeviceSettingsScreen.tsx` — `useHostCapability` 238, `command` 258, `readProjectAgentAccess` 382, `readBlockSensitiveApps` 462
- `device/RemoteDeviceView.tsx` — `useHostCapability` 106, `command` 153, 210, 257
- `device/agentOpenedDevices.ts` — `subscribeDeviceState` 69
- `device/hevcStreamClient.ts` — `request` 538
- `device/stream.ts` — `readWebRtc` 1382, 1813, `requestVideoFrameCallback` 1418
- `dock/requestDockRequests.ts` — `readComputerUsePermissions` 30, `command` 30, `request` 69
- `dock/useRequestDock.tsx` — `command` 510, 543, 578
- `feature-slots/hostHello.ts` — `watchHostStatus` 49, `subscribeTo` 74
- `features/orchestration/useThreadGroups.ts` — `watchThreadGroups` 29
- `features/phone/viewer/renderScheduler.ts` — `request` 12
- `features/stage/StageViewport.tsx` — `querySelector` 107
- `features/stage/stagePictureRect.ts` — `querySelector` 19, 19
- `fileContextMenu.ts` — `readLocalApi` 169
- `files/FilesRootSwitcher.tsx` — `readRecentBrowseRoots` 100, `command` 152
- `files/V1FilesSurface.tsx` — `querySelectorAll` 160, `watchWorkspace` 402
- `files/hostFiles.ts` — `command` 199
- `fleet/AddMachineDialog.tsx` — `querySelector` 424
- `fleet/FleetDevicesTab.tsx` — `watchProjects` 33
- `fleet/FleetGraphCard.tsx` — `querySelectorAll` 214, 240, 282, `querySelector` 248
- `fleet/FleetHostMenu.tsx` — `querySelector` 84, `querySelectorAll` 121
- `fleet/FleetMachineSshRecovery.tsx` — `command` 34, 36, 36
- `fleet/FleetMode.tsx` — `useMachineInterest` 67
- `fleet/MachineConnection.tsx` — `command` 125
- `fleet/RoutingMachineScope.tsx` — `useHostCapability` 48
- `fleet/dispatchToMachine.ts` — `querySelector` 91
- `fleet/fleetFeedStore.ts` — `watchFleet` 44
- `fleet/fleetRoutingMachineFetch.ts` — `command` 70
- `fleet/fleetSnapshot.ts` — `watchFleet` 25, `watchFleetSnapshot` 66, `readFleetSnapshot` 67
- `fleet/machineActions.tsx` — `command` 118, 121
- `fleet/remoteMcpClient.ts` — `readError` 157
- `forge/GitCommitTextFields.tsx` — `watchHostStatus` 12
- `forge/V1GitActionsControl.tsx` — `useForgePort` 153
- `forge/V1PullRequestCode.tsx` — `getPullRequestTimeline` 42
- `forge/V1PullRequestDetailSurface.tsx` — `useForgePort` 169, `getPullRequest` 236, `subscribePullRequest` 283, `getPullRequestWorkflowRuns` 652
- `forge/V1PullRequestsScreen.tsx` — `querySelectorAll` 80, `useForgePort` 120, `getPullRequest` 217, `querySelector` 624
- `forge/V1PullRequestsSurface.tsx` — `useForgePort` 173
- `forge/V1ThreadPrChip.tsx` — `useForgePort` 124, `subscribePullRequest` 259, `getPullRequest` 286
- `forge/forgePort.ts` — `watchHostStatus` 281, 298, `watchPullRequestRefreshRevision` 303, `watchForgeCapability` 309, `readFreshLru` 700, `subscribePullRequest` 845, `subscribeToResolvedPort` 936, 944
- `forge/issueWriteDispatch.ts` — `readError` 13
- `forge/pullRequestPushRows.ts` — `subscribePullRequestChanges` 39
- `forge/pullRequestRefreshRevision.ts` — `watchPullRequestRefreshes` 17
- `forge/useMachinePrTemplates.ts` — `command` 15
- `forge/useMachinePrWorktree.ts` — `command` 24
- `forge/useMachineRepositoryParent.ts` — `command` 15
- `forge/usePrPeople.ts` — `readLabels` 50, 55, 98, 130
- `forge/useViewedFiles.ts` — `getPullRequestViewedFiles` 18
- `forge/vcsLiveWatch.ts` — `watchWorkspace` 165, `subscribeVcsStatus` 188, `watchVcsLiveStatusCapability` 242, `subscribeWorkspaceMutation` 328, 339
- `forkOperation.ts` — `subscribePalettePort` 34, `command` 43
- `generalSettingsHost.ts` — `command` 104
- `generalSnoozePrefs.ts` — `watchSettings` 136, `command` 198
- `globalSkillsFeed.ts` — `readConnection` 85, 105, 107
- `help/ReportProblemDialog.tsx` — `querySelector` 315
- `hooks/useAppearancePrefs.ts` — `subscribeClientSettings` 238, `subscribeRenderedAppearance` 243
- `hooks/useForkPaletteItems.tsx` — `watchHostStatus` 98
- `hooks/useLiveRefresh.ts` — `watchInteraction` 130
- `hooks/useLocalStorage.ts` — `subscribeLocalStorageKey` 202
- `hooks/useMediaQuery.ts` — `useMediaQuery` 82
- `hooks/useProjectGroupUpdate.ts` — `readEnvironmentScope` 136
- `hooks/usePullRequestLinking.ts` — `readThreadShellPullRequests` 205
- `hooks/useTheme.ts` — `subscribeAppearancePalette` 170
- `hooks/useThreadActionMenu.ts` — `command` 110, 351, `requestThreadRename` 291
- `host/HostProvider.tsx` — `subscribeDesktopHostEndpoint` 77, `watchMachineOpenState` 249, `subscribeThread` 342, `watchThread` 465, `useMachineInterest` 472
- `host/botModelPolicyCapability.ts` — `watchBotModelPolicyCapability` 17
- `host/botToolsCapability.ts` — `watchBotToolsCapability` 16
- `host/computerUseApps.ts` — `readComputerUseAppsChecked` 20
- `host/computerUsePermissionRequest.ts` — `readPermissionPromptOutcome` 45, `request` 45, `requestHelperPermission` 65
- `host/computerUsePermissions.ts` — `readComputerUsePermissionsChecked` 29, `command` 41
- `host/devImport.ts` — `watchHostStatus` 32, `command` 68, 88
- `host/fake-host/dispatch.ts` — `command` 381, 391
- `host/fakeMemory.ts` — `commandError` 365, `commandOk` 921
- `host/fleetUpdateProbe.ts` — `subscribeConnection` 51, `request` 74, 92
- `host/hostCapabilityHook.ts` — `watchHostCapability` 18
- `host/memory.ts` — `watchMemoryStatusWith` 132
- `host/remoteMemoryClient.ts` — `command` 71, 71
- `host/remoteThreadCommands.ts` — `watchHostStatus` 11, 21, 31, 40, 50
- `host/remoteThreadContextCapability.ts` — `watchRemoteThreadContextCapability` 27
- `host/threadPrewarm.ts` — `watchThread` 79
- `host/transport.ts` — `subscribeEndpoint` 126
- `host/uncertainWrites.ts` — `command` 19, 24
- `host/useDesktopAgentCursor.ts` — `subscribeThreadAgentCursor` 34
- `host/useHostProjectClones.ts` — `watchProjectClones` 11
- `host/useHostProjects.ts` — `watchProjects` 48, 48
- `hostLoad.ts` — `subscribeConnection` 154, `watchFleet` 163
- `hosted/AllHostsOfflineScreen.tsx` — `querySelectorAll` 404
- `hosted/HostedConnectionPill.tsx` — `querySelectorAll` 155
- `hosted/hostedPenTransport.ts` — `subscribeHostedAuth` 155
- `hosted/hostedSessionClient.ts` — `subscribeHostedAuth` 109
- `i18n/runtime.ts` — `subscribeClientSettings` 71
- `identity/machineIdentity.ts` — `watchMachineIdentityCapability` 104
- `inbox/InboxBridge.tsx` — `useHostConnectionEpoch` 84, `watchThread` 124, `watchInbox` 134, `command` 192
- `inbox/InboxDecisionDetail.tsx` — `watchHostStatus` 52, `watchThread` 58
- `inbox/InboxRequestCards.tsx` — `command` 316, 463
- `inbox/inboxModel.ts` — `command` 417
- `keybindingsHostSync.ts` — `watchKeybindingsCapability` 70, `watchKeybindingsUpdated` 83
- `keybindingsStore.ts` — `readStoredCustomRules` 258, 268, 272, 279, `command` 263, 298, `querySelectorAll` 954, `querySelector` 960
- `lib/assistantTextSelection.ts` — `querySelectorAll` 28
- `lib/attachmentUpload.ts` — `executeAtomQuery` 17
- `lib/attachmentUploadQueue.ts` — `readEnvironmentScope` 301, 467, `readPreparedConnection` 329, `readAttachmentUpload` 542, 611
- `lib/openPullRequestLink.ts` — `useForgeCapability` 54
- `lib/previewFocus.ts` — `querySelector` 18
- `lib/syntaxHighlighting.ts` — `querySelector` 60
- `lib/workspaceFocus.ts` — `querySelectorAll` 150, 159, 166, 180, 216, 250, 254, 267, 302, `querySelector` 178, 230, 236, `request` 451
- `main.tsx` — `requestAnimationFrame` 67
- `markdown-clipboard.ts` — `querySelectorAll` 111, 247, 248, 273, 540, 795, 799, 802, 925, `querySelector` 135, 142, 205, 207, 892, 893
- `media-gen/MediaLightbox.tsx` — `querySelector` 26
- `media-gen/api.ts` — `requestJson` 128, 138, 148, 157, 169
- `motion/motionClock.ts` — `subscribeState` 117, 165
- `mux/MuxStage.tsx` — `querySelector` 115, 171, 226, 227
- `mux/useMuxTerminals.tsx` — `querySelector` 70
- `notifications/ThreadNotifications.tsx` — `watchNeedsYouCount` 173
- `notifications/badge.ts` — `querySelector` 41
- `notifications/clientPresence.ts` — `subscribeActiveInboxThread` 71, `subscribeVoiceActivity` 72, `subscribeConnection` 73
- `notifications/coordinator.ts` — `readHostNotifications` 386, `readSoundPresets` 394, `watchCards` 854, `watchAttention` 855, `watchNotificationDismissed` 865
- `notifications/needsYouBadge.ts` — `watchCards` 55
- `notifications/prefs.ts` — `watchSettings` 253, `command` 274, 287
- `notificationsHostHarness.ts` — `watchCards` 126, 136, `watchNeedsYouCount` 136
- `office/Spreadsheet.tsx` — `querySelectorAll` 68
- `office/officePagesController.ts` — `watchDpr` 138, 221, 239
- `office/slide-fonts.ts` — `request` 145
- `onboarding/AccountJoinDock.tsx` — `watchHostStatus` 38
- `onboarding/CodeJoinDock.tsx` — `watchHostStatus` 22
- `onboarding/WelcomePopup.tsx` — `readSavedWelcomeStep` 103, `querySelector` 147
- `onboarding/WelcomePreferences.tsx` — `watchMemoryStatus` 18
- `onboarding/WelcomeShell.tsx` — `querySelectorAll` 28, 57
- `onboarding/residencyStore.ts` — `readMenuBarResidencyEnabled` 101, `readFirstCloseNoticeDismissed` 102
- `onboarding/useWelcomeDefault.ts` — `watchWelcomeSettings` 15, `readWelcomeSettings` 16
- `onboarding/welcomeSettings.ts` — `request` 64, 65
- `orchestration/OrchestrationBoard.tsx` — `command` 56
- `palette/PaletteSearchStatusOverlay.tsx` — `querySelector` 15, 19, 40, 68, 114, 139, 146, `querySelectorAll` 42, 64
- `palette/V1CommandPalette.tsx` — `subscribePanelMenuAction` 90
- `palette/addProjectTarget.ts` — `readNewThreadDraft` 60, `readMachineProjects` 64, `command` 97
- `palette/branchDelete.tsx` — `querySelector` 169, 253
- `palette/command-palette/paletteProjectSubmit.tsx` — `readEnvironmentProxiedByHub` 235
- `palette/command-palette/usePaletteActionItems.tsx` — `requestSshThreadHandoff` 388
- `palette/command-palette/usePaletteAddProjectState.tsx` — `useEnvironmentQuery` 182
- `palette/command-palette/usePaletteBrowse.tsx` — `useEnvironmentQuery` 108
- `palette/command-palette/usePaletteSession.tsx` — `useAtomQueryRunner` 103, 106, `useAtomValue` 125, 149
- `palette/openPaletteProject.ts` — `command` 23
- `panelAnimations.ts` — `requestAnimationFrame` 19, 20, `useMediaQuery` 36
- `pierre-tree-theme.ts` — `querySelectorAll` 40
- `popout/SurfacePopoutViews.tsx` — `useMachineInterest` 98
- `popup/base-ui/portalRoot.ts` — `querySelector` 28
- `popup/popupRoot.ts` — `querySelector` 9
- `preview-sessions/AppPictureAgentCursor.tsx` — `subscribeHostAgentCursors` 69
- `preview-sessions/BrowserLiveMirrorCursor.tsx` — `subscribeHostAgentCursors` 128
- `preview-sessions/NativeBrowserPicture.tsx` — `querySelector` 95
- `preview-sessions/PreviewSessionPicture.tsx` — `useHostConnectionEpoch` 207
- `preview-sessions/PreviewSessionStackSurface.tsx` — `querySelector` 74, `querySelectorAll` 81, 89, 90
- `preview-sessions/RemoteViewerIndicator.tsx` — `subscribeLiveViewRemote` 23
- `preview-sessions/StageModeHost.tsx` — `subscribeHostAgentCursors` 64
- `preview-sessions/cuaYield.ts` — `commandFailureMessage` 35
- `preview-sessions/desktopHolds.ts` — `subscribeLiveViewControl` 47
- `preview-sessions/livePictureSource.ts` — `subscribePreviewFrames` 185, `subscribeLiveViewControl` 496, `subscribeDeviceFrame` 825
- `preview-sessions/previewCardControls.ts` — `command` 128, 176, 220
- `preview-sessions/surfaceStopControls.ts` — `command` 101, 145, 177
- `preview-sessions/useComputerUseSessions.ts` — `watchThread` 643, `subscribeAgentCursor` 648, `subscribeAgentCursorReset` 655
- `preview/SidebarThreadHoverPreview.tsx` — `querySelector` 200, 201
- `preview/spaceThumbnailCapture.ts` — `querySelector` 66
- `projectScriptActions.ts` — `command` 19
- `providers/CodexHooksSection.tsx` — `useHostCapability` 42
- `providers/ModelChip.tsx` — `command` 123, `querySelectorAll` 328, 785, `querySelector` 791
- `providers/ProviderOrderList.tsx` — `querySelectorAll` 49
- `providers/context.tsx` — `watchState` 41
- `providers/hostProviderPort.ts` — `watchMachineProviders` 174, `watchProviders` 175, `watchMachineProviderState` 241, `watchProviderState` 242
- `providers/machineProviders.ts` — `command` 32
- `providers/providerOrder.ts` — `watchMachineSettings` 88, `watchSettings` 91
- `pulls/PullsMode.tsx` — `querySelector` 215
- `requests/inboxCountFeed.ts` — `watchInbox` 33
- `requests/useDock.tsx` — `useHostConnectionEpoch` 59, `watchHostStatus` 66, `command` 100
- `rightPanel/V1ThreadRightPanel.tsx` — `useForgePort` 268
- `rightPanel/rightPanelControls.ts` — `useMediaQuery` 60
- `settings/AccountSettingsPage.tsx` — `watchFleet` 281, `watchPhones` 282, `readLocalOnlyPreference` 415
- `settings/ArchivedThreadsPage.tsx` — `command` 98, 164, 185, 215, 245, `subscribeDeleteReceiptsChanged` 126
- `settings/ChannelCommonParts.tsx` — `listScopes` 495
- `settings/ChannelsSettingsPage.tsx` — `listChannels` 217
- `settings/ComputerUseAllowedAppsCard.tsx` — `watchComputerUseAppsCapability` 95, `command` 99, 99
- `settings/ComputerUseSettingsPage.tsx` — `useHostCapability` 153, `watchPermissionsCapability` 170, `command` 198
- `settings/DevicesSection.tsx` — `watchPhones` 58, `command` 212, 245, 248, 348, 425, `readLanConnections` 297
- `settings/DevicesSettingsPage.tsx` — `watchProjects` 83
- `settings/DiscordSettingsPage.tsx` — `listConnections` 117
- `settings/GithubAppSignInCard.tsx` — `useHostConnectionEpoch` 69
- `settings/MachinesSettingsPage.tsx` — `useMachineInterest` 844
- `settings/MemorySettingsPage.tsx` — `watchMemoryStatus` 197
- `settings/PermissionsPage.tsx` — `watchPermissionsCapability` 159, `readComputerUsePermissions` 181, `command` 181, `watchVisiblePermissions` 202
- `settings/ProjectsSettingsPage.tsx` — `command` 64, 125
- `settings/SecuritySystemSettingsPage.tsx` — `useHostCapability` 28, 30
- `settings/SettingsListDetail.tsx` — `querySelector` 32, 33, 33
- `settings/SettingsNav.tsx` — `querySelector` 275
- `settings/SlackWorkspacesPanel.tsx` — `listConnections` 66
- `settings/SourceControlSettingsPage.tsx` — `useHostCapability` 97
- `settings/TelegramSettingsPage.tsx` — `listConnections` 105
- `settings/VoiceSettingsPage.tsx` — `subscribeDesktopHostEndpoint` 177, `watchHostEndpoint` 187
- `settings/bot/ProactiveBotCard.tsx` — `watchSettings` 84
- `settings/bot/RemoteBotsScope.tsx` — `useHostCapability` 35, `command` 49
- `settings/bot/ResetBotMemoryDialog.tsx` — `command` 50
- `settings/bot/ui.tsx` — `command` 81
- `settings/botChannelHostAdapter.ts` — `watchHostStatus` 156, `command` 200
- `settings/chromeBridgeStore.ts` — `subscribeDesktopHostEndpoint` 427
- `settings/computerUsePermissionPoller.ts` — `readComputerUsePermissions` 58, `watchVisiblePermissions` 88
- `settings/general/GeneralRelatedLinksSection.tsx` — `useForgeCapability` 22
- `settings/general/GlobalInstructionsCard.tsx` — `command` 53, `useHostCapability` 171
- `settings/machines/lanConnectionsStore.ts` — `watchLanConnections` 17, 110, `watchHostStatus` 61
- `settings/mcp/mcpOAuthClient.ts` — `requestSignInReconcile` 280
- `settings/memory/MemoryConfigureTab.tsx` — `querySelector` 301
- `settings/memory/MemoryScopedView.tsx` — `command` 82
- `settings/memory/RemoteMemoryScope.tsx` — `useHostCapability` 14
- `settings/memory/memoryPageHelpers.ts` — `querySelectorAll` 148
- `settings/memory/useMemoryDreamActions.ts` — `command` 130
- `settings/memory/useMemoryDreamReview.ts` — `watchMemoryStatus` 47
- `settings/onboarding/SetupChecklistSection.tsx` — `watchPhones` 67, `watchSettings` 115, `readComputerUsePermissions` 159, `command` 159, `useHostCapability` 347, `requestAnimationFrame` 430
- `settings/projects/AddProjectCard.tsx` — `command` 95, 151, 223, 329
- `settings/remoteLiveAccess.ts` — `watchSettings` 78
- `settings/routines/RoutineCreatePanel.tsx` — `querySelectorAll` 349
- `settings/routines/hostAdapter.ts` — `command` 255
- `settings/scopedHostSettings.ts` — `command` 81, `watchMachineSettings` 353, `watchSettings` 409
- `settings/secrets/SecretCreatePanel.tsx` — `querySelectorAll` 96, 99, 103
- `settings/secrets/SecretRowCard.tsx` — `querySelectorAll` 110, 113, 117
- `settings/secrets/hostAdapter.ts` — `command` 136
- `settings/settingsScope.tsx` — `watchRemoteSettingsCapability` 408, `watchFleet` 414, `listSettingsScopeMachines` 429, `querySelectorAll` 497
- `settings/settingsSearch.ts` — `queryMatchesSynonym` 887
- `settings/setup/PhoneUseSetupDialog.tsx` — `command` 60, `watchSettings` 87
- `settings/slackHostAdapter.ts` — `watchHostStatus` 52, `command` 116
- `sideChat/sideChatPort.ts` — `command` 187, 259, 316, 372
- `sidebar/RailMorePopover.tsx` — `querySelector` 132
- `sidebar/SidebarResizeHandle.tsx` — `querySelector` 33
- `sidebar/SidebarSearchResults.tsx` — `querySelectorAll` 63
- `sidebar/ThreadSidebarGroupedViews.tsx` — `command` 734
- `sidebar/ThreadSidebarVirtualList.tsx` — `querySelector` 381
- `sidebar/sidebarLiveHeads.ts` — `watchFleet` 80
- `sidebar/sidebarStatusCounts.ts` — `watchFleet` 52
- `sidebar/threadDeleteUndoToast.ts` — `command` 51
- `sidebar/threadMenu.ts` — `command` 578
- `skillsMcpHost.ts` — `useHostCapability` 123, 125, `requestSignInReconcile` 362
- `slot-features/bot-inspector/BotInspector.tsx` — `useHostCapability` 205, `command` 264, 564
- `slot-features/mcp-app/McpAppFrame.tsx` — `command` 567
- `state/checkpointRollback.ts` — `readDiffListRestoreSafety` 653
- `state/device.ts` — `subscribeDesktopHostEndpoint` 236
- `state/entities.ts` — `useForgePort` 197
- `state/environments.ts` — `useAtomValue` 66, `readNewThreadDraft` 99
- `state/filesystem.ts` — `subscribePalettePort` 38
- `state/projects.ts` — `command` 84
- `state/pullRequests.ts` — `watchPullRequestRefreshRevision` 72, 447, 658, `readOnlyPullRequestCapabilities` 259, `readOnlyPullRequestViewerPermissions` 260, `subscribePullRequest` 450, 639, `subscribeObservation` 501, 514, 574, `useForgePort` 532, `readObservedSummary` 544, `watchForgeCapability` 665
- `state/queries.ts` — `useEnvironmentQuery` 129
- `state/query.ts` — `queryUpdatedAt` 62, 94, 94, `queryIsNewerAtom` 105
- `state/review.ts` — `listKey` 210, 222
- `state/server.ts` — `subscribeResolvedKeybindings` 415, `subscribeKeybindingsConfigPath` 428, `command` 583, 588, 601, 606, 611, 616, 621, 631, 636, 641, 661, 666, 674, 679
- `state/sourceControl.ts` — `command` 39, 40, 41, 49
- `state/terminal.ts` — `watchTerminal` 209, `command` 348, 352
- `state/terminalSessions.ts` — `useAtomValue` 226
- `state/threadTerminals.ts` — `watchRemotePanelsCapability` 114, `request` 303
- `state/threads.ts` — `command` 92, 119
- `state/turnThreadCardPlace.ts` — `watchFleetSnapshot` 145, `useMachineInterest` 160
- `state/use-atom-query-runner.ts` — `executeAtomQuery` 27
- `state/vcs.ts` — `readGoat2GitStatus` 274, 308, 461, `subscribeWorkspaceMutation` 351, 493, `subscribeGoat2Refs` 359, 501, `watchForgeCapability` 362, 553, `subscribeVcsBranch` 511, `watchVcsLiveStatusCapability` 538
- `storageMeasurement.ts` — `watchStorageMeasureCapability` 54
- `storageSettingsHost.ts` — `watchMachineStorageCleanup` 171, `watchFleet` 175, `watchStorageCleanup` 182
- `terminal/drawerGrid.ts` — `querySelectorAll` 19, 22
- `terminal/ghostty/surface.ts` — `watchDevicePixelRatio` 494, 1347, `subscribeI18n` 549, `readScrollbarState` 2177, `requestRender` 2231
- `terminal/projectScripts.tsx` — `watchProjects` 38, 105, `subscribeProjectFeed` 76
- `terminal/terminalContextInsert.ts` — `queryActiveComposerInput` 22
- `terminal/terminalMove.tsx` — `querySelector` 121
- `terminal/tuiHandoff.tsx` — `requestAnimationFrame` 52, 52
- `test/exfilTrapCommands.ts` — `querySelectorAll` 274
- `threadNotifications.ts` — `querySelector` 68
- `threads/ContextUsageRing.tsx` — `querySelector` 145, 146, 159
- `threads/PressureHoldBanner.tsx` — `watchHostStatus` 18
- `threads/StatusBanners.tsx` — `watchHostStatus` 58, `querySelector` 289
- `threads/ThreadMode.tsx` — `querySelectorAll` 111, `command` 213, 424, 433, 466, 485, 494, 564, 569, 574, 575, 576, 577, 578, 579, `querySelector` 287, 368, `queryMainComposerInput` 320, `watchCards` 399
- `threads/WorktreeHandoff.tsx` — `command` 59, `querySelector` 73
- `threads/remoteReadSync.ts` — `command` 134
- `threads/testSelectModel.ts` — `querySelector` 5, 8, `querySelectorAll` 11
- `threads/thread-mode/ThreadColumn.tsx` — `command` 227, `requestAnimationFrame` 316, `subscribeModelPickerToggle` 609
- `threads/thread-mode/agentsPanel.tsx` — `watchThread` 48
- `threads/thread-mode/computerUse.ts` — `command` 32
- `threads/thread-mode/remotePending.tsx` — `useMachineInterest` 54
- `threads/thread-mode/useLocalCheckoutBranch.ts` — `listRefs` 26
- `threads/thread-mode/useThreadMux.tsx` — `watchFleet` 66, `querySelector` 83
- `threads/threadFindShortcut.ts` — `querySelector` 38
- `timeline/EditFromHereMenu.tsx` — `querySelector` 53, `querySelectorAll` 72
- `timeline/ThreadStatusLineBanner.tsx` — `command` 217, 247
- `timeline/TurnForkMenu.tsx` — `querySelector` 42, `querySelectorAll` 52
- `timeline/V1ThreadTimeline.tsx` — `querySelector` 261, `readOlder` 825
- `timeline/assetUrl.ts` — `command` 195, 237, 251
- `timeline/commandOutput.ts` — `subscribeThread` 155, `subscribeToolOutput` 156
- `timeline/hostItems.ts` — `command` 193
- `timeline/projectThread.ts` — `commandActionsForV1` 170
- `timeline/timelineHelpers.tsx` — `watchRemotePanelsCapability` 78
- `timeline/turnDiffFromHost.ts` — `readDiff` 129
- `timeline/useScrollToEndClearance.ts` — `querySelectorAll` 37, `querySelector` 44, 52, 68, 141, 149
- `timestampFormat.ts` — `readHostSystemLocale` 41
- `ui-state/escapeStack.ts` — `querySelectorAll` 66
- `ui-state/shortcuts.ts` — `querySelectorAll` 531, 558, `querySelector` 533, 564
- `ui-state/sidebarJump.ts` — `querySelectorAll` 36, 86, `querySelector` 79
- `ui-state/useNarrowViewport.ts` — `subscribeTo` 27, `querySelector` 81, `querySelectorAll` 163
- `ui-state/v1ShortcutsDispatch.ts` — `querySelector` 79, 80, 532, `querySelectorAll` 183, 184, 526, 534, 567, `command` 328, 367, 409, 423, 445
- `updates/UpdateEverythingDialog.tsx` — `request` 168
- `updates/fleetUpdateRequests.ts` — `request` 14, 33
- `usage/UsageMode.tsx` — `watchUsageLedger` 84, `useHostCapability` 167, `useHostConnectionEpoch` 177, `command` 189, 203
- `usage/UsageTokenHeatmap.tsx` — `querySelector` 183
- `usage/useFleetUsageFeed.ts` — `watchFleetUsage` 18
- `usage/useScopedUsageLedger.ts` — `queryScopedUsageLedger` 128, 150, 164
- `useComposerAttachmentUploads.ts` — `readComposerAttachmentDraft` 194
- `voice/LiveVoiceWorkspaceHost.tsx` — `command` 100
- `voice/liveVoiceCapabilities.ts` — `subscribeDesktopHostEndpoint` 117
- `voice/speechModels.ts` — `request` 101, 111
- `workspaceRestore.ts` — `subscribeOpen` 27

</details>

## Phase C corrections

Observed five additional failures in the independent audit of eddf1d252f. A cold renderer must wait for the
account status on the matching endpoint. An anonymous or unverified renderer remains volatile. The first
verified account can take the pending socket before it opens. A different credential retires the previous
client even if local storage is blocked. The old generation never hands a live connection to a new account.
The browser upload test reproduced cross-owner New Chat files. Composer persistence now scopes the
IndexedDB key and cross-window notifications, rejects late hydration, and avoids persistence on volatile
clients. The request dock includes the renderer session in its kept-answer key. A denied detail read clears
the selected PR data and invalidates its cached read. The non-shim runtime countdown stays at its previous
limit by keeping the session logic alongside the existing shell persistence in goat2/shellLive.ts.

Observed on the repair working tree with synthetic Chromium data, one pending ticket after confirmation
(previously two), seven bot rows before the socket opened, none for another account on the same endpoint,
no private question dock, and no rows or persisted snapshot after a ticket refusal. The 19 composer
upload browser cases passed. No production account or real peer was used.

The other reviewer identified a shared sent-prompt ring and a plaintext queue. Both failed in
2a6540b2f2. In 6d4e9ae8b4 the per-client history, including New Chat, and queued sends use the
verified storage port. The record name is authenticated along with the payload. A second client on
the same verified identity restores both. An owner switch restores neither. Volatile history is
in memory. The first account answer is required even on a previously visited endpoint, so a renderer
may initially show a loading state. No silent migration of unbound legacy data was attempted.

## Popout and socket-first ordering

At cd6f36fddb the socket-first test mounted an editable composer under a temporary identity.
The popout had issued zero account reads. In defb0ce76f the local provider subscribes to the same
account store on both routes. auth/cloudAccountClient.ts:937 and host/HostProvider.tsx:168 delay
the temporary editor until the first status settles. The popout test then closes the renderer
and checks the main client adopts its encrypted pending send. The additional Playwright
thread-popout spec first exposed a missing window listing on an unbound host. Window discovery
now runs independently of permission to adopt queues. All three Playwright cases passed.

At 4d2c1a04a6 a pending preload still mounted the editor, overlapping status requests
dropped the second endpoint, and a delayed browser observation found a cached question in a
timeline notice even though the dock was absent. The tests now cover those states. In ee7d94a5b9
the first endpoint is part of the wait and concurrent account checks coalesce only under the
same configuration. host/HostProvider.tsx filters request lines and checkpoint asks on the
display path until the subscription is caught up. The stored replay cursor remains intact.
The Chromium probe was repeated after the editor and fonts settled. Seven rows remained, the
notice and dock were absent, and a ticket refusal removed the stored snapshot.

## Verification

Observed before the first fix, 9 failures in 8 files covering unscoped hydration, scope collisions,
withdrawals, denial, Inbox and PR reset. Additional failing cases covered private dock text, late replay,
same-endpoint account rotation, project labels, stale file selection and fleet denial. Focused reruns
passed on the working tree. Chromium ran the Inbox, Pulls and hosted connection tests (11 passed).
The intermediate shared runtime run passed 4,809 tests. The entry budget passed after splitting hosted
chrome from Desktop. Final SHA results and evidence belong in the PR or coordinator handoff.

NOT RUN: live user data, packaged Electron launch, real multi-machine revocation and exhaustive interactive
exercise of each listed call site. Browser checks use synthetic data. No mobile or connector implementation changes.
