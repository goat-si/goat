// English bundled with the entry (P14-4b, devlog 2026-12-12-p14-4b-web-entry-bundle-diet): every domain file of
// translations/en except those of the lazy catalog groups (groups/*.ts), whose strings register when a module that names
// their keys imports them. A new domain file is core until a group lists it. catalogGroups.test.ts proves this list
// matches the groups and that every module naming a lazy key loads only after its group.
const domains = import.meta.glob<Readonly<Record<string, string>>>(
  [
    "./translations/en/*.json",
    // groups/appConnections.ts
    "!./translations/en/appConnections.json",
    // groups/workspaceTransfer.ts
    "!./translations/en/workspaceTransfer.json",
    // groups/alertBurst.ts
    "!./translations/en/alertBurst.json",
    // groups/botChatTools.ts
    "!./translations/en/botChatTools.json",
    // groups/board.ts
    "!./translations/en/board.json",
    // groups/boardSlash.ts
    "!./translations/en/boardSlash.json",
    // groups/boardTab.ts
    "!./translations/en/boardTab.json",
    // groups/settingsRoutines.ts
    "!./translations/en/settings.routines.json",
    // groups/themeStudio.ts
    "!./translations/en/themeStudio.json",
    // groups/marks.ts
    "!./translations/en/marks.json",
    // groups/contextUsage.ts
    "!./translations/en/contextUsage.json",
    // groups/hostPressureAgents.ts
    "!./translations/en/rail.hostPressureAgents.json",
    // groups/artifactShare.ts
    "!./translations/en/artifactShare.json",
    // groups/artifactAi.ts
    "!./translations/en/artifactAi.json",
    // groups/artifactOffline.ts
    "!./translations/en/artifactOffline.json",
    // groups/threadCleanup.ts
    "!./translations/en/threadCleanup.json",
    // groups/settings.ts
    "!./translations/en/settings.memory.json",
    "!./translations/en/settings.general.json",
    "!./translations/en/settings.channels.json",
    "!./translations/en/settings.machines.json",
    "!./translations/en/settings.account.json",
    "!./translations/en/settings.storage.json",
    "!./translations/en/settings.notifications.json",
    "!./translations/en/settings.secrets.json",
    "!./translations/en/settings.developer.json",
    "!./translations/en/settings.about.json",
    "!./translations/en/settings.json",
    "!./translations/en/settings.appearance.json",
    "!./translations/en/settings.control.json",
    "!./translations/en/settings.computerUse.json",
    "!./translations/en/settings.search.json",
    "!./translations/en/settings.sourceControl.json",
    "!./translations/en/passkeys.json",
    "!./translations/en/setupChecklist.json",
    "!./translations/en/settings.slack.json",
    "!./translations/en/settings.voice.json",
    "!./translations/en/settings.onePassword.json",
    "!./translations/en/settings.vaultFence.json",
    "!./translations/en/settings.devices.json",
    "!./translations/en/settings.permissions.json",
    "!./translations/en/routines.json",
    "!./translations/en/sourceControl.json",
    // groups/providers.ts
    "!./translations/en/providers.account.json",
    "!./translations/en/providers.addAccount.json",
    "!./translations/en/providers.policy.json",
    "!./translations/en/providers.health.json",
    "!./translations/en/providers.limit.json",
    "!./translations/en/providers.details.json",
    "!./translations/en/providers.auth.json",
    "!./translations/en/providers.grokDualAuth.json",
    "!./translations/en/providers.install.json",
    "!./translations/en/providers.firstRun.json",
    "!./translations/en/providers.sidebar.json",
    "!./translations/en/providers.models.json",
    "!./translations/en/providers.repair.json",
    // groups/botFace.ts
    "!./translations/en/botFace.json",
    // groups/automations.ts
    "!./translations/en/automations.json",
    // groups/devices.ts
    "!./translations/en/settings.deviceSettings.json",
    "!./translations/en/deviceAuth.json",
    "!./translations/en/deviceUi.json",
    // groups/bot.ts
    "!./translations/en/settings.bot.json",
    // groups/help.ts
    "!./translations/en/help.json",
    // groups/orchestration.ts
    "!./translations/en/orchestration.json",
    // groups/stage.ts
    "!./translations/en/stage.json",
    // groups/stageMode.ts
    "!./translations/en/stageMode.json",
    // groups/genui.ts
    "!./translations/en/genui.json",
    // groups/office.ts
    "!./translations/en/office.json",
    // groups/proofTimeline.ts
    "!./translations/en/proofTimeline.json",
    // groups/remoteVault.ts
    "!./translations/en/remoteVault.json",
    // groups/liveVoiceOrb.ts
    "!./translations/en/liveVoiceOrb.json",
    // groups/voiceModels.ts
    "!./translations/en/voiceModels.json",
    // groups/terminals.ts
    "!./translations/en/terminals.json",
    // groups/terminalPaste.ts
    "!./translations/en/terminalPaste.json",
    // groups/cloudAgents.ts
    "!./translations/en/cloudAgents.json",
    // groups/codexImport.ts
    "!./translations/en/codexImport.json",
    // groups/projectMove.ts
    "!./translations/en/projectMove.json",
    // groups/projectServers.ts
    "!./translations/en/projectServers.json",
    // groups/externalJobs.ts
    "!./translations/en/externalJobs.json",
    // groups/prWatch.ts
    "!./translations/en/prWatch.json",
    // groups/threadMenu.ts
    "!./translations/en/threadMenu.json",
    // groups/palette.ts
    "!./translations/en/palette.json",
    // groups/threadView.ts
    "!./translations/en/threadView.json",
    // groups/prDetail.ts
    "!./translations/en/prDetail.json",
    // groups/mediaView.ts
    "!./translations/en/mediaView.json",
    // groups/fileView.ts
    "!./translations/en/fileView.json",
    // groups/drawerView.ts
    "!./translations/en/drawerView.json",
    // groups/surfaceView.ts
    "!./translations/en/surfaceView.json",
    // groups/composerView.ts
    "!./translations/en/composerView.json",
    // groups/providerSetup.ts
    "!./translations/en/providerSetup.json",
    // groups/usageView.ts
    "!./translations/en/usageView.json",
    // groups/workflow.ts
    "!./translations/en/workflow.json",
    // groups/workLabels.ts
    "!./translations/en/workLabels.json",
    // groups/goatSteps.ts
    "!./translations/en/goatSteps.json",
    // groups/computerSteps.ts
    "!./translations/en/computerSteps.json",
    // groups/workerSteps.ts
    "!./translations/en/workerSteps.json",
    // groups/desktopSandbox.ts
    "!./translations/en/desktop.sandbox.json",
  ],
  { eager: true, import: "default" },
);

const coreCatalog: Readonly<Record<string, string>> = Object.assign({}, ...Object.values(domains));
export default coreCatalog;
