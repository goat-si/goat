# Web and Desktop cache continuity

## Baseline and decisions

Audited on 973a4c685092eac47bb9da5b938c1e8a79f5ecac. Red checkpoint d72d386bdb. Implementation e33b8ec599.
References below use that implementation unless stated. Web paths are relative to apps/web/src.
The packaged Desktop loads the Web renderer. main.tsx:49 and host/HostProvider.tsx:58 select
the initial owner before mounting. packages/goat2-client/src/hostClient/core.ts:21 hydrates once.
connection.ts:115-154 starts independent subscriptions on open. Server configuration is not a
prerequisite for the whole renderer. Cold means the first committed route, after its chunk loads.

|Area|Before|After and remaining boundaries|
|---|---|---|
|1. Projects and sidebar|One card key across direct Web, Desktop and no host. Project labels arrived later.|Scoped authenticated snapshot and bounded display labels at construction. Live projects, including empty, replace labels. Unknown owner waits.|
|2. Bots|Local profiles in card snapshot. Pool could retain a withdrawn main or wait for its retry timer.|Preserve on reset, re-read on support, fence late replies, remove on withdrawal or empty.|
|3. Inbox|Private replay crossed a same-frame reconnect. Socket open could enable stale answers.|Card and badge counts stay separate. Fresh inbox or caught-up thread required. Recheck at dispatch.|
|4. Right panel and PRs|Forge reset cleared rows and unmounted PR tabs.|Keep scoped PR list/detail mounted and inert through reset, revalidate on support. Files, diff and artifacts keep existing watches. No new disk bodies.|
|5. Fleet and usage|Peer history survived denial. Usage could revive old answers.|Purge denied fleet snapshots and withdrawn ledgers, preserve normal disconnect history, refresh on reconnect.|
|6. Thread, bot work and channels|Prewarm collided across clients. Unknown capability hid work.|Client-specific prewarm, retain work until withdrawal. Channels derive from cards. Card and thread subscriptions already parallel.|
|7. Appearance and composer|Theme boot already synchronous. Draft and path picks collided across owners or machines.|Scope drafts, editor and search. Validate current path result at selection. Existing theme and icon caches unchanged.|
|8. Query gates|Effect previous success survived denial. Desktop downloaded hosted controls.|Suppress revoked success and timestamp. Keep disabled queries empty. Load hosted controls with hosted views only.|

## What the caches may do

- host/hostIdentity.ts:12 and host/secureSnapshot.ts:8 bind the key to origin, endpoint, preload versus URL,
  supplied credential and an account-change generation. No plaintext credential in the key. Shell storage uses
  authenticated encryption. A new credential, including a rotating desktop endpoint, can mean a cold miss.
  Legacy unbound snapshots and queues are not adopted or deleted. A missing credential has no persistent shell.
  Hosted sessions and popouts keep no card cache. Losing the endpoint temporarily keeps the bound client.
- packages/client-runtime/src/goat2/sessionHostClient.ts:10 stores up to 200 display projects alongside the existing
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
and __tests__ paths. 18 useEnvironmentQuery calls, 13 runner calls, 317 watch or query-hook candidates
and 1,795 broad read, atom or RPC candidates. These counts include wrappers and non-network reads.
The index below gives all direct queries and runners, capability hooks and host status watches, plus
candidates with gate vocabulary in their call or preceding 450 characters. Proximity is a search aid.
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

- `AppearanceSettingsScreen.tsx` — `command` 375
- `GeneralSettingsScreen.tsx` — `watchKeepAwakeCapability` 103
- `NotificationSettingsScreen.tsx` — `requestPermission` 159, 348, 410, 459
- `agents/AgentDetail.tsx` — `watchHostStatus` 171, `command` 294
- `app/AppRoot.tsx` — `watchHostStatus` 102, `watchStorageCleanup` 118
- `app/BotChat.tsx` — `requestAnimationFrame` 404, `command` 456
- `app/Workspace.tsx` — `useForgeCapability` 362
- `appearanceHostSync.ts` — `readAppearance` 837, `watchHostStatus` 878
- `artifacts/ArtifactFrame.tsx` — `readBridgeMessage` 167
- `bot-home/BotStallDock.tsx` — `useHostCapability` 78, 79, `command` 104
- `bot-home/NewBot.tsx` — `command` 89
- `bot-home/poolBrain.ts` — `watchHostStatus` 38
- `bot-home/poolMainBot.ts` — `watchHostStatus` 129
- `bot-home/splitFocus.ts` — `querySelectorAll` 8
- `bot-home/useWelcomeBotModel.ts` — `readFreshIdentityObserved` 69, 102, 130, `watchWelcomeSettings` 97, `watchFreshIdentityObserved` 98, `readPendingChoice` 130, `subscribeFor` 155
- `browser/BrowserPermissionDock.tsx` — `subscribeForPermissionsBridge` 147
- `browser/RemoteBrowserLiveView.tsx` — `readGoat2PreviewBridge` 130, `watchHostStatus` 165, `useHostConnectionEpoch` 210
- `browser/agentCursorStore.ts` — `subscribeAgentCursor` 30, `subscribeAgentCursorReset` 33
- `codexHooks/useCodexHooksBanner.tsx` — `useHostCapability` 31
- `components/BranchToolbarBranchSelector.tsx` — `readThreadShell` 202, `useEnvironmentQuery` 274, 282, 380
- `components/ChatMarkdown.tsx` — `useAtomQueryRunner` 438, 442, 445, `readPreparedConnection` 485, 551, 696, `readEnvironmentMediaConnection` 487, `useAtomValue` 574, `readEnvironmentScope` 723
- `components/DiffPanel.tsx` — `useAtomValue` 203, `useEnvironmentQuery` 329
- `components/ThreadStatusIndicators.tsx` — `useEnvironmentQuery` 99, 707
- `components/ThreadTerminalDrawer.tsx` — `useAtomValue` 468, `readEnvironmentScope` 1060
- `components/WorktreeCleanupNotice.tsx` — `useAtomValue` 41, 42
- `components/chat/CommandOutputPanel.tsx` — `useEnvironmentQuery` 38
- `components/chat/ComposerVoiceButton.tsx` — `subscribeDesktopHostEndpoint` 228, `watchHostEndpoint` 238
- `components/chat/ComputerUseHistorySection.tsx` — `watchComputerUseAppsCapability` 157
- `components/chat/ProviderStatusBanner.tsx` — `useAtomValue` 139
- `components/chat/ThreadAutomationsPanel.tsx` — `readString` 182, 182, 275, 275, 278, 281, 281
- `components/chat/ThreadDetailsPrRows.tsx` — `useForgePort` 175
- `components/chat/TimelineUserMessageRow.tsx` — `useEnvironmentQuery` 154
- `components/chat/TraitsPicker.tsx` — `readPromptUltrathink` 265
- `components/chat/timelineMinimapWheel.ts` — `requestAnimationFrame` 64
- `components/chat/turnMemoryViewScheduler.ts` — `subscribeConnection` 245
- `components/chat/useThreadFindNavigation.ts` — `readInputs` 124, 174, 174, `requestAnimationFrame` 180, 182
- `components/chat/useThreadWorkspaceStatus.ts` — `useEnvironmentQuery` 14
- `components/chatMarkdownServerConfig.ts` — `readDesktopAvailableEditorsSnapshot` 87, `watchForgeCapability` 113, `watchHost` 120
- `components/device/DeviceAndroidFoldControls.tsx` — `useAtomValue` 25
- `components/device/DeviceSetup.tsx` — `readEnvironmentScope` 165
- `components/files/FilePreviewPanel.tsx` — `requestAnimationFrame` 520, 522, 527, 872, `useAtomValue` 1099, `useAtomQueryRunner` 1102, `useProjectFileQuery` 1127, `useEnvironmentQuery` 1143
- `components/files/projectFilesQueryState.ts` — `executeAtomQuery` 168, 229, `useAtomValue` 286, 344, 349
- `components/files/useFileTreeActions.ts` — `useAtomQueryRunner` 22
- `components/issue/IssueLinkPreview.tsx` — `useForgePort` 44
- `components/media/MediaActions.tsx` — `useEnvironmentQuery` 59, `useAtomQueryRunner` 70, `readPreparedConnection` 81, `readLocalApi` 122
- `components/preview/PreviewPanelShell.tsx` — `querySelector` 63
- `components/preview/browserClaimPaletteItem.tsx` — `readGoat2PreviewBridge` 17
- `components/projectScriptEditor.tsx` — `readEnvironmentScope` 273
- `components/pullRequest/LinkPullRequestDialog.tsx` — `useForgePort` 74, 112
- `components/pullRequest/PullRequestLinkPreview.tsx` — `useForgePort` 73, `getPullRequestTimeline` 84
- `components/settings/AcpRegistrySearchStep.tsx` — `useEnvironmentQuery` 82
- `components/settings/DiskUsageSettings.tsx` — `useAtomValue` 88
- `components/settings/FontFamilyPicker.tsx` — `queryInstalledFontFamilies` 56
- `components/settings/KeybindingsSettings.tsx` — `readEnvironmentScope` 1322, 1360
- `components/settings/ProviderAcpCustomModels.ts` — `readCustomModelEntries` 33, 36, 49, `readAcpCustomModels` 48
- `components/settings/ProviderAuthenticationSection.tsx` — `useEnvironmentQuery` 51
- `components/settings/ProviderInstallRow.tsx` — `useEnvironmentQuery` 28
- `components/settings/ProviderWizardAuthenticationStep.tsx` — `useEnvironmentQuery` 44, `useAtomValue` 56
- `components/settings/SettingsScopeContext.tsx` — `useAtomValue` 63, 64, 65
- `components/settings/WorktreeCleanupPreviewPanel.tsx` — `useAtomValue` 27, 30, 35
- `components/settings/settingsLayout.tsx` — `listProjectOverrides` 285
- `components/terminal/useTerminalLinkValidation.ts` — `executeAtomQuery` 71
- `composer/ComposerVoiceControl.tsx` — `readLiveVoicePreferences` 46, `readVoicePreferences` 261, `querySelector` 363
- `composer/LargePasteStrip.tsx` — `querySelector` 83
- `composer/providerExecutionModes.ts` — `readObjectProperty` 84, 89
- `composer/useComposerPullRequestSource.ts` — `listPullRequests` 345, `getPullRequest` 346, `useForgePort` 380
- `composerSkillCatalogFeed.ts` — `readConnection` 68, 117, 119, `watchComposerSkillsCapability` 91, `watchHostStatus` 292
- `computerUseTargetsFeed.ts` — `readConnection` 69, 124, 126, `watchComputerUseTargetsCapability` 97
- `connection/catalog.ts` — `readPhase` 13, 16
- `desktop/useDesktopBridges.ts` — `watchSettings` 389
- `details/ComputerUseAppsSection.tsx` — `watchComputerUseAppsCapability` 314
- `device/DeviceSettingsScreen.tsx` — `useHostCapability` 238, `readProjectAgentAccess` 382, `readBlockSensitiveApps` 462
- `device/RemoteDeviceView.tsx` — `useHostCapability` 106
- `device/stream.ts` — `readWebRtc` 1382, 1813, `requestVideoFrameCallback` 1418
- `dock/requestDockRequests.ts` — `readComputerUsePermissions` 30, `command` 30, `request` 69
- `feature-slots/hostHello.ts` — `watchHostStatus` 49, `subscribeTo` 74
- `fileContextMenu.ts` — `readLocalApi` 169
- `files/FilesRootSwitcher.tsx` — `readRecentBrowseRoots` 100
- `files/V1FilesSurface.tsx` — `querySelectorAll` 160
- `files/hostFiles.ts` — `command` 199
- `fleet/FleetHostMenu.tsx` — `querySelector` 84, `querySelectorAll` 121
- `fleet/FleetMode.tsx` — `useMachineInterest` 67
- `fleet/MachineConnection.tsx` — `command` 125
- `fleet/RoutingMachineScope.tsx` — `useHostCapability` 48
- `fleet/fleetSnapshot.ts` — `watchFleetSnapshot` 66, `readFleetSnapshot` 67
- `fleet/remoteMcpClient.ts` — `readError` 157
- `forge/GitCommitTextFields.tsx` — `watchHostStatus` 12
- `forge/V1GitActionsControl.tsx` — `useForgePort` 153
- `forge/V1PullRequestCode.tsx` — `getPullRequestTimeline` 42
- `forge/V1PullRequestDetailSurface.tsx` — `useForgePort` 169, `getPullRequest` 235, `subscribePullRequest` 278, `getPullRequestWorkflowRuns` 647
- `forge/V1PullRequestsScreen.tsx` — `useForgePort` 120, `getPullRequest` 217
- `forge/V1PullRequestsSurface.tsx` — `useForgePort` 173
- `forge/V1ThreadPrChip.tsx` — `useForgePort` 124, `subscribePullRequest` 259, `getPullRequest` 286
- `forge/forgePort.ts` — `watchHostStatus` 281, 298, `watchPullRequestRefreshRevision` 303, `watchForgeCapability` 309, `readFreshLru` 700, `subscribePullRequest` 845
- `forge/issueWriteDispatch.ts` — `readError` 13
- `forge/useMachinePrTemplates.ts` — `command` 15
- `forge/useMachinePrWorktree.ts` — `command` 24
- `forge/useMachineRepositoryParent.ts` — `command` 15
- `forge/usePrPeople.ts` — `readLabels` 50, 55, 98, 130
- `forge/useViewedFiles.ts` — `getPullRequestViewedFiles` 18
- `forge/vcsLiveWatch.ts` — `watchVcsLiveStatusCapability` 242
- `globalSkillsFeed.ts` — `readConnection` 85, 105, 107
- `hooks/useForkPaletteItems.tsx` — `watchHostStatus` 98
- `hooks/useProjectGroupUpdate.ts` — `readEnvironmentScope` 136
- `hooks/usePullRequestLinking.ts` — `readThreadShellPullRequests` 205
- `hooks/useThreadActionMenu.ts` — `command` 110, 351, `requestThreadRename` 291
- `host/botModelPolicyCapability.ts` — `watchBotModelPolicyCapability` 17
- `host/botToolsCapability.ts` — `watchBotToolsCapability` 16
- `host/computerUseApps.ts` — `readComputerUseAppsChecked` 20
- `host/computerUsePermissionRequest.ts` — `readPermissionPromptOutcome` 45, `request` 45, `requestHelperPermission` 65
- `host/computerUsePermissions.ts` — `readComputerUsePermissionsChecked` 29
- `host/devImport.ts` — `watchHostStatus` 32
- `host/fakeMemory.ts` — `commandError` 365, `commandOk` 921
- `host/fleetUpdateProbe.ts` — `subscribeConnection` 51, `request` 74, 92
- `host/hostCapabilityHook.ts` — `watchHostCapability` 18
- `host/remoteThreadCommands.ts` — `watchHostStatus` 11, 21, 31, 40, 50
- `host/remoteThreadContextCapability.ts` — `watchRemoteThreadContextCapability` 27
- `hostLoad.ts` — `subscribeConnection` 154, `watchFleet` 163
- `i18n/runtime.ts` — `subscribeClientSettings` 71
- `identity/machineIdentity.ts` — `watchMachineIdentityCapability` 104
- `inbox/InboxBridge.tsx` — `useHostConnectionEpoch` 84, `command` 192
- `inbox/InboxDecisionDetail.tsx` — `watchHostStatus` 52
- `keybindingsHostSync.ts` — `watchKeybindingsCapability` 70, `watchKeybindingsUpdated` 83
- `keybindingsStore.ts` — `readStoredCustomRules` 258, 268, 272, 279, `command` 263, 298
- `lib/attachmentUpload.ts` — `executeAtomQuery` 17
- `lib/attachmentUploadQueue.ts` — `readEnvironmentScope` 301, 467, `readPreparedConnection` 329, `readAttachmentUpload` 542, 597
- `lib/openPullRequestLink.ts` — `useForgeCapability` 54
- `lib/previewFocus.ts` — `querySelector` 18
- `lib/workspaceFocus.ts` — `querySelectorAll` 166
- `media-gen/api.ts` — `requestJson` 128, 138, 148, 157, 169
- `notifications/ThreadNotifications.tsx` — `watchNeedsYouCount` 173
- `notifications/clientPresence.ts` — `subscribeConnection` 73
- `notifications/coordinator.ts` — `readHostNotifications` 386, `readSoundPresets` 394
- `onboarding/AccountJoinDock.tsx` — `watchHostStatus` 38
- `onboarding/CodeJoinDock.tsx` — `watchHostStatus` 22
- `onboarding/WelcomePopup.tsx` — `readSavedWelcomeStep` 103
- `onboarding/residencyStore.ts` — `readMenuBarResidencyEnabled` 101, `readFirstCloseNoticeDismissed` 102
- `onboarding/useWelcomeDefault.ts` — `watchWelcomeSettings` 15, `readWelcomeSettings` 16
- `onboarding/welcomeSettings.ts` — `request` 64
- `palette/addProjectTarget.ts` — `readNewThreadDraft` 60, `readMachineProjects` 64, `command` 97
- `palette/command-palette/paletteProjectSubmit.tsx` — `readEnvironmentProxiedByHub` 235
- `palette/command-palette/usePaletteActionItems.tsx` — `requestSshThreadHandoff` 388
- `palette/command-palette/usePaletteAddProjectState.tsx` — `useEnvironmentQuery` 182
- `palette/command-palette/usePaletteBrowse.tsx` — `useEnvironmentQuery` 108
- `palette/command-palette/usePaletteSession.tsx` — `useAtomQueryRunner` 103, 106, `useAtomValue` 125, 149
- `panelAnimations.ts` — `requestAnimationFrame` 19, 20
- `popout/SurfacePopoutViews.tsx` — `useMachineInterest` 98
- `popup/base-ui/portalRoot.ts` — `querySelector` 28
- `popup/popupRoot.ts` — `querySelector` 9
- `preview-sessions/PreviewSessionPicture.tsx` — `useHostConnectionEpoch` 207
- `preview-sessions/RemoteViewerIndicator.tsx` — `subscribeLiveViewRemote` 23
- `preview-sessions/cuaYield.ts` — `commandFailureMessage` 35
- `preview-sessions/livePictureSource.ts` — `subscribePreviewFrames` 185
- `providers/CodexHooksSection.tsx` — `useHostCapability` 42
- `providers/machineProviders.ts` — `command` 32
- `providers/providerOrder.ts` — `watchMachineSettings` 88
- `requests/useDock.tsx` — `useHostConnectionEpoch` 59, `watchHostStatus` 66
- `rightPanel/V1ThreadRightPanel.tsx` — `useForgePort` 268
- `settings/AccountSettingsPage.tsx` — `watchFleet` 281, `watchPhones` 282, `readLocalOnlyPreference` 415
- `settings/ChannelCommonParts.tsx` — `listScopes` 495
- `settings/ChannelsSettingsPage.tsx` — `listChannels` 217
- `settings/ComputerUseAllowedAppsCard.tsx` — `watchComputerUseAppsCapability` 95, `command` 99, 99
- `settings/ComputerUseSettingsPage.tsx` — `useHostCapability` 153, `watchPermissionsCapability` 170, `command` 198
- `settings/DevicesSection.tsx` — `command` 245, 248, `readLanConnections` 297
- `settings/DevicesSettingsPage.tsx` — `watchProjects` 83
- `settings/DiscordSettingsPage.tsx` — `listConnections` 117
- `settings/GithubAppSignInCard.tsx` — `useHostConnectionEpoch` 69
- `settings/MachinesSettingsPage.tsx` — `useMachineInterest` 844
- `settings/PermissionsPage.tsx` — `watchPermissionsCapability` 159, `readComputerUsePermissions` 181, `command` 181, `watchVisiblePermissions` 202
- `settings/SecuritySystemSettingsPage.tsx` — `useHostCapability` 28, 30
- `settings/SlackWorkspacesPanel.tsx` — `listConnections` 66
- `settings/SourceControlSettingsPage.tsx` — `useHostCapability` 97
- `settings/TelegramSettingsPage.tsx` — `listConnections` 105
- `settings/VoiceSettingsPage.tsx` — `subscribeDesktopHostEndpoint` 177
- `settings/bot/RemoteBotsScope.tsx` — `useHostCapability` 35
- `settings/botChannelHostAdapter.ts` — `watchHostStatus` 156, `command` 200
- `settings/computerUsePermissionPoller.ts` — `readComputerUsePermissions` 58, `watchVisiblePermissions` 88
- `settings/general/GeneralRelatedLinksSection.tsx` — `useForgeCapability` 22
- `settings/general/GlobalInstructionsCard.tsx` — `useHostCapability` 171
- `settings/machines/lanConnectionsStore.ts` — `watchLanConnections` 17, 110, `watchHostStatus` 61
- `settings/mcp/mcpOAuthClient.ts` — `requestSignInReconcile` 280
- `settings/memory/RemoteMemoryScope.tsx` — `useHostCapability` 14
- `settings/memory/useMemoryDreamActions.ts` — `command` 130
- `settings/onboarding/SetupChecklistSection.tsx` — `watchSettings` 115, `readComputerUsePermissions` 159, `command` 159, `useHostCapability` 347, `requestAnimationFrame` 430
- `settings/routines/hostAdapter.ts` — `command` 255
- `settings/scopedHostSettings.ts` — `watchMachineSettings` 353, `watchSettings` 409
- `settings/settingsScope.tsx` — `watchRemoteSettingsCapability` 408, `watchFleet` 414, `listSettingsScopeMachines` 429
- `settings/slackHostAdapter.ts` — `watchHostStatus` 52, `command` 116
- `sidebar/threadMenu.ts` — `command` 578
- `skillsMcpHost.ts` — `useHostCapability` 123, 125, `requestSignInReconcile` 362
- `slot-features/bot-inspector/BotInspector.tsx` — `useHostCapability` 205
- `slot-features/mcp-app/McpAppFrame.tsx` — `command` 567
- `state/checkpointRollback.ts` — `readDiffListRestoreSafety` 653
- `state/entities.ts` — `useForgePort` 197
- `state/environments.ts` — `useAtomValue` 66, `readNewThreadDraft` 99
- `state/pullRequests.ts` — `watchPullRequestRefreshRevision` 72, 447, 658, `readOnlyPullRequestCapabilities` 259, `readOnlyPullRequestViewerPermissions` 260, `subscribePullRequest` 450, `subscribeObservation` 501, `useForgePort` 532, `readObservedSummary` 544, `watchForgeCapability` 665
- `state/queries.ts` — `useEnvironmentQuery` 129
- `state/review.ts` — `listKey` 210, 222
- `state/terminal.ts` — `watchTerminal` 209, `command` 348
- `state/terminalSessions.ts` — `useAtomValue` 226
- `state/threadTerminals.ts` — `watchRemotePanelsCapability` 114, `request` 303
- `state/threads.ts` — `command` 92
- `state/turnThreadCardPlace.ts` — `useMachineInterest` 160
- `state/use-atom-query-runner.ts` — `executeAtomQuery` 27
- `state/vcs.ts` — `readGoat2GitStatus` 274, 308, 461, `subscribeWorkspaceMutation` 351, 493, `subscribeGoat2Refs` 359, 501, `watchForgeCapability` 362, 553, `subscribeVcsBranch` 511, `watchVcsLiveStatusCapability` 538
- `storageMeasurement.ts` — `watchStorageMeasureCapability` 54
- `terminal/ghostty/surface.ts` — `readScrollbarState` 2177, `requestRender` 2231
- `terminal/tuiHandoff.tsx` — `requestAnimationFrame` 52, 52
- `threads/PressureHoldBanner.tsx` — `watchHostStatus` 18
- `threads/StatusBanners.tsx` — `watchHostStatus` 58
- `threads/ThreadMode.tsx` — `command` 579
- `threads/thread-mode/ThreadColumn.tsx` — `requestAnimationFrame` 316
- `threads/thread-mode/useLocalCheckoutBranch.ts` — `listRefs` 26
- `timeline/EditFromHereMenu.tsx` — `querySelector` 53, `querySelectorAll` 72
- `timeline/V1ThreadTimeline.tsx` — `readOlder` 825
- `timeline/assetUrl.ts` — `command` 195, 251
- `timeline/projectThread.ts` — `commandActionsForV1` 170
- `timeline/timelineHelpers.tsx` — `watchRemotePanelsCapability` 78
- `timeline/turnDiffFromHost.ts` — `readDiff` 129
- `timestampFormat.ts` — `readHostSystemLocale` 41
- `usage/UsageMode.tsx` — `useHostCapability` 167, `useHostConnectionEpoch` 177, `command` 189
- `usage/useFleetUsageFeed.ts` — `watchFleetUsage` 18
- `usage/useScopedUsageLedger.ts` — `queryScopedUsageLedger` 150
- `useComposerAttachmentUploads.ts` — `readComposerAttachmentDraft` 194
- `voice/liveVoiceCapabilities.ts` — `subscribeDesktopHostEndpoint` 117

</details>

## Verification

Observed before the first fix, 9 failures in 8 files covering unscoped hydration, scope collisions,
withdrawals, denial, Inbox and PR reset. Additional failing cases covered private dock text, late replay,
same-endpoint account rotation, project labels, stale file selection and fleet denial. Focused reruns
passed on the working tree. Chromium ran the Inbox, Pulls and hosted connection tests (11 passed).
The intermediate shared runtime run passed 4,809 tests. The entry budget passed after splitting hosted
chrome from Desktop. Final SHA results and evidence belong in the PR or coordinator handoff.

NOT RUN: live user data, packaged Electron launch, real multi-machine revocation and exhaustive interactive
exercise of each listed call site. Browser checks use synthetic data. No mobile or connector implementation changes.
