package si.goat.mobile.features.settings.bot

import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskControlIds
import si.goat.mobile.features.settings.pages.SettingsActionEffect
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsConnectorStatus
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.pages.SettingsPageSection
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.pages.choice
import si.goat.mobile.features.settings.pages.info
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.pages.toggle

// Automation pages: GOAT Bot, channels, connectors, scheduled tasks.
// RN sources: SettingsGoatBotRouteScreen.tsx:112-813, MobileBackupModelsSection.tsx:1-205,
// SettingsChannelsRouteScreen.tsx:80-167, mobileBotChannels.ts:16-302,
// SettingsConnectorsRouteScreen.tsx:116-713, SettingsScheduledTasksRouteScreen.tsx:243-317.

internal fun goatBot(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val prefs = snapshot.goatBot
    val sections = buildList {
        if (!SettingsGoatBotLogic.isHomeSupported(snapshot)) {
            val copy = if (snapshot.environments.isEmpty()) {
                "Pair a machine to choose where GOAT Bot runs."
            } else {
                "Update GOAT on your computer to choose where GOAT Bot runs."
            }
            add(section(info("goatBot.unsupported", "GOAT Bot", copy)))
        } else {
            val homeClaimed = SettingsGoatBotLogic.isHomeClaimed(snapshot)
            val homeConnected = SettingsGoatBotLogic.isHomeConnected(snapshot)
            val activeBots = SettingsGoatBotLogic.activeBots(prefs)
            val singleBot = activeBots.size == 1
            if (homeClaimed) {
                add(
                    section(
                        SettingsControl.Action(
                            id = "goatBot.profile.edit",
                            label = prefs.mainBotName.ifBlank { "GOAT Bot" },
                            subtitle = when {
                                !homeConnected -> "Offline"
                                !prefs.canEditProfile -> "Permission required"
                                prefs.mainBotPurpose.isNotBlank() -> "${prefs.mainBotPurpose} \u00b7 Edit"
                                else -> "Edit"
                            },
                            enabled = homeConnected && prefs.canEditProfile,
                        ),
                        title = "Profile",
                    ),
                )
                add(
                    section(
                        *activeBots.map { bot ->
                            SettingsControl.Toggle(
                                id = SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + bot.id,
                                label = "Keep ${bot.name}'s memory separate",
                                subtitle = "It won't read USER.md or the shared MEMORY.md. Takes effect with its next message.",
                                checked = bot.excludeSharedMemory,
                                enabled = homeConnected && prefs.canEditProfile,
                            )
                        }.toTypedArray(),
                        title = "Memory",
                        footer = when {
                            !homeConnected -> "Changing memory needs the computer connected."
                            !prefs.canEditProfile -> "This device doesn't have permission to change bot memory."
                            else -> null
                        },
                    ),
                )
                add(
                    section(
                        *(activeBots.map { bot ->
                            SettingsControl.Action(
                                id = SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX + bot.id,
                                label = SettingsGoatBotLogic.resetSessionLabel(bot.name, singleBot),
                                subtitle = if (!homeConnected) "Offline" else null,
                                enabled = homeConnected,
                            )
                        } + activeBots.map { bot ->
                            SettingsControl.Action(
                                id = "goatBot.resetMemory.${bot.id}",
                                label = SettingsGoatBotLogic.resetMemoryLabel(bot.name, singleBot),
                                subtitle = if (!homeConnected) "Offline" else null,
                                destructive = true,
                                enabled = homeConnected,
                                effect = SettingsActionEffect.Confirm(
                                    SettingsConfirmation.ResetBotMemory(bot.id, bot.name),
                                ),
                            )
                        }).toTypedArray(),
                        title = "Session and memory",
                    ),
                )
                val activeMembers = prefs.members.filter { !it.archived }
                if (activeMembers.isNotEmpty()) {
                    add(
                        section(
                            *activeMembers.map { member ->
                                SettingsControl.Action(
                                    id = "goatBot.archive.${member.id}",
                                    label = member.name,
                                    subtitle = when {
                                        !homeConnected -> "Offline"
                                        !prefs.canManageMembers || !member.canManage -> "Permission required"
                                        else -> "Archive"
                                    },
                                    destructive = true,
                                    enabled = homeConnected && prefs.canManageMembers && member.canManage,
                                    effect = SettingsActionEffect.Confirm(
                                        SettingsConfirmation.ArchiveBot(member.id, member.name),
                                    ),
                                )
                            }.toTypedArray(),
                            title = "Member bots",
                        ),
                    )
                }
                val archivedMembers = prefs.members.filter { it.archived }
                if (archivedMembers.isNotEmpty()) {
                    add(
                        section(
                            *archivedMembers.map { member ->
                                SettingsControl.Action(
                                    id = SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX + member.id,
                                    label = member.name,
                                    subtitle = if (!homeConnected) "Offline" else "Restore",
                                    enabled = homeConnected && prefs.canManageMembers && member.canManage,
                                )
                            }.toTypedArray(),
                            title = "Archived bots",
                            footer = "Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer.",
                        ),
                    )
                }
            }

            val candidates = SettingsGoatBotLogic.homeCandidates(snapshot)
            add(
                section(
                    *candidates.map { env ->
                        val writable = SettingsGoatBotLogic.isWritable(snapshot, env.id)
                        SettingsControl.Action(
                            id = SettingsControlIds.GOAT_BOT_HOME_PREFIX + env.id,
                            label = env.label,
                            subtitle = SettingsGoatBotLogic.computerRowValue(snapshot, env),
                            enabled = env.connected && writable,
                        )
                    }.toTypedArray(),
                    title = "Computers",
                    footer = "The computer where GOAT Bot answers and receives work.",
                ),
            )

            if (homeClaimed) {
                add(
                    section(
                        SettingsControl.Toggle(
                            id = SettingsControlIds.GOAT_BOT_FAST_REPLIES,
                            label = "Fast replies",
                            subtitle = if (prefs.fastReplies == null) FAST_REPLIES_UNKNOWN else FAST_REPLIES_DETAIL,
                            checked = prefs.fastReplies == true,
                            enabled = homeConnected && prefs.canEditModel && prefs.fastReplies != null,
                        ),
                        title = "Messages",
                    ),
                )
                add(
                    section(
                        SettingsControl.Choice(
                            id = SettingsControlIds.GOAT_BOT_ALERTS,
                            label = "Bot alerts",
                            options = SettingsBotAlerts.entries.map { it.label },
                            selectedIndex = SettingsBotAlerts.entries.indexOf(prefs.alerts),
                            enabled = SettingsGoatBotLogic.canChangeAlerts(snapshot),
                        ),
                        title = "Bot alerts",
                        footer = BOT_ALERTS_FOOTER,
                    ),
                )
                add(
                    section(
                        SettingsControl.Toggle(
                            id = SettingsControlIds.GOAT_BOT_AUTO_WORKER,
                            label = "Automatically choose a worker computer",
                            subtitle = "Use connected SSH computers with the same repository and model, based on quota and active work. Instructions, notes and named skills go to the selected computer.",
                            checked = prefs.autoWorker,
                            enabled = false,
                        ),
                        title = "Workers",
                    ),
                )
                val modelControl = if (prefs.modelChoices.isNotEmpty()) {
                    val idx = prefs.modelChoices.indexOfFirst {
                        it.canonicalModelId == prefs.model || it.label == prefs.model || it.id == prefs.model
                    }
                    SettingsControl.Choice(
                        id = SettingsControlIds.GOAT_BOT_MODEL_PICKER,
                        label = "GOAT Bot model",
                        options = prefs.modelChoices.map { "${it.label} (${it.provider})" },
                        selectedIndex = if (idx >= 0) idx else 0,
                        subtitle = SettingsGoatBotLogic.displayModelLabel(prefs),
                    )
                } else {
                    info("goatBot.model", "GOAT Bot model", prefs.model.ifBlank { "Not chosen yet" })
                }
                add(
                    section(
                        modelControl,
                        title = "Model",
                        footer = "The model GOAT Bot uses when it looks into something itself.",
                    ),
                )
                add(buildBackupModelsSection(prefs, homeConnected))
            }
        }

        add(
            section(
                toggle(
                    SettingsControlIds.GOAT_BOT_SHOW_THREADS,
                    "Show GOAT Bot threads",
                    prefs.showGoatBotThreads,
                    "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.",
                ),
                title = "Visibility",
            ),
        )
    }
    return page(SettingsRoute.GOAT_BOT, sections)
}

private fun buildBackupModelsSection(
    prefs: SettingsGoatBotPrefs,
    homeConnected: Boolean,
): SettingsPageSection {
    val botName = prefs.mainBotName.ifBlank { "GOAT Bot" }
    val fromProvider = SettingsGoatBotLogic.currentProviderLabel(prefs)
    val allowed = prefs.backupModels.filter { it.allowed }
    val pending = prefs.backupModels.filter { !it.allowed }
    val controls = buildList {
        if (allowed.isEmpty()) {
            add(info("goatBot.backup.none", "Ask before switching", "$botName never changes its model on its own"))
        } else {
            allowed.forEachIndexed { index, backup ->
                val cross = backup.provider != fromProvider
                add(
                    SettingsControl.Action(
                        id = SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX + backup.id,
                        label = "${index + 1}. ${backup.model}",
                        subtitle = if (cross) "${backup.provider} \u00b7 another provider \u00b7 Remove" else "${backup.provider} \u00b7 Remove",
                        enabled = homeConnected && prefs.canEditModel && prefs.backupModelsSupported,
                    ),
                )
            }
        }
        if (prefs.backupModelsSupported && allowed.size < BOT_BACKUP_MODELS_MAX) {
            pending.forEach { backup ->
                add(
                    SettingsControl.Action(
                        id = SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX + backup.id,
                        label = "Add ${backup.model}",
                        subtitle = "${backup.provider} (another provider)",
                        enabled = homeConnected && prefs.canEditModel,
                        effect = SettingsActionEffect.Confirm(
                            SettingsConfirmation.AllowBackupModel(
                                bot = botName,
                                model = backup.model,
                                provider = backup.provider,
                                fromProvider = fromProvider,
                            ),
                        ),
                    ),
                )
            }
            SettingsGoatBotLogic.availableBackupChoices(prefs)
                .filter { choice -> pending.none { it.id == choice.id || it.model == choice.canonicalModelId || it.model == choice.label } }
                .forEach { choice ->
                    val cross = choice.provider != fromProvider
                    add(
                        SettingsControl.Action(
                            id = SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX + choice.id,
                            label = "Add ${choice.label}",
                            subtitle = if (cross) "${choice.provider} (another provider)" else choice.provider,
                            enabled = homeConnected && prefs.canEditModel,
                            effect = if (cross) {
                                SettingsActionEffect.Confirm(
                                    SettingsGoatBotLogic.allowBackupModelConfirmation(
                                        botName = botName,
                                        choice = choice,
                                        fromProvider = fromProvider,
                                    ),
                                )
                            } else {
                                SettingsActionEffect.Mutate
                            },
                        ),
                    )
                }
        }
    }
    val footer = if (prefs.backupModelsSupported) {
        "Models $botName may use, in this order, when its own model can't run. Each reply says which model answered."
    } else {
        "This host can't keep backup models. Update GOAT on it to choose models $botName may use instead."
    }
    return section(*controls.toTypedArray(), title = "Backup models", footer = footer)
}

internal fun channels(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val computer = SettingsChannelsLogic.computerName(snapshot)
    if (computer == null) {
        return page(
            SettingsRoute.CHANNELS,
            emptyList(),
            emptyTitle = "Pair a computer to connect Slack, Discord, or Telegram. Channels run on the computer GOAT Bot works from.",
        )
    }
    if (!SettingsChannelsLogic.isComputerOnline(snapshot)) {
        return page(
            SettingsRoute.CHANNELS,
            emptyList(),
            emptyTitle = "$computer is offline. Channel settings show here when it's back.",
        )
    }
    val sections = buildList {
        add(
            section(
                info("channel.computer", computer, SettingsChannelsLogic.summaryStatusLabel(snapshot.channels)),
                SettingsControl.Action(id = SettingsControlIds.CHANNEL_REFRESH, label = "Refresh"),
            ),
        )
        SettingsChannelsLogic.visiblePlatforms(ui.channelPlatformFilter).forEach { platform ->
            val connected = SettingsChannelsLogic.connectionsFor(snapshot.channels, platform)
            val controls = buildList<SettingsControl> {
                add(
                    SettingsControl.Action(
                        id = SettingsControlIds.CHANNEL_CONNECT_PREFIX + platform.name,
                        label = SettingsChannelsLogic.connectCtaLabel(platform, connected.size),
                        subtitle = SettingsChannelsLogic.platformSubtitle(platform),
                    ),
                )
                connected.forEach { ch ->
                    add(
                        SettingsControl.Action(
                            id = SettingsControlIds.CHANNEL_DISCONNECT_PREFIX + ch.connectionId,
                            label = "Disconnect ${ch.workspaceLabel.ifBlank { SettingsChannelsLogic.platformLabel(platform) }}",
                            subtitle = "${ch.modeLabel} \u00b7 ${ch.status.label}",
                            destructive = true,
                        ),
                    )
                }
            }
            add(
                section(
                    *controls.toTypedArray(),
                    title = SettingsChannelsLogic.platformLabel(platform),
                    footer = "Channels run on the computer GOAT Bot works from.",
                ),
            )
        }
    }
    return page(SettingsRoute.CHANNELS, sections)
}

internal fun connectors(snapshot: SettingsSuiteSnapshot): SettingsPage {
    val sections = buildList {
        if (snapshot.connectorApprovals.isNotEmpty()) {
            val approvalControls = snapshot.connectorApprovals.flatMap { approval ->
                buildList {
                    if (approval.canApprove) add(
                        SettingsControl.Action(
                            id = "connector.approve.${approval.id}",
                            label = SettingsConnectorsLogic.approveButtonLabel(approval),
                            subtitle = SettingsConnectorsLogic.approvalSubtitle(approval),
                        ),
                    )
                    SettingsConnectorsLogic.standingChoices(approval).forEach { (scope, label) ->
                        val prefix = if (scope == SettingsApprovalScope.ALWAYS_FOR_BOT) {
                            SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX
                        } else {
                            SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX
                        }
                        add(SettingsControl.Action(id = prefix + approval.id, label = label, subtitle = approval.name))
                    }
                    add(
                        SettingsControl.Action(
                            id = "connector.deny.${approval.id}",
                            label = "Deny",
                            subtitle = SettingsConnectorsLogic.approvalTitle(approval),
                            destructive = true,
                        ),
                    )
                }
            }
            add(section(*approvalControls.toTypedArray(), title = "Pending owner approvals"))
        }
        val connectorControls = buildList<SettingsControl> {
            add(SettingsControl.Action(id = SettingsControlIds.CONNECTOR_REFRESH, label = "Refresh"))
            snapshot.connectors.forEach { connector ->
                add(info("connector.status.${connector.id}", connector.name, connector.status.label))
                if (connector.status == SettingsConnectorStatus.NEEDS_RECONSENT && !connector.isGoogleShut) {
                    add(
                        SettingsControl.Action(
                            id = SettingsControlIds.CONNECTOR_RECONSENT_PREFIX + connector.id,
                            label = "Approve",
                            subtitle = connector.name,
                        ),
                    )
                }
                add(
                    SettingsControl.Action(
                        id = SettingsControlIds.CONNECTOR_TOGGLE_PREFIX + connector.id,
                        label = if (connector.enabled) "Disable" else "Enable",
                        subtitle = connector.name,
                        enabled = connector.status != SettingsConnectorStatus.PENDING_APPROVAL && (connector.enabled || !connector.isGoogleShut),
                    ),
                )
                add(
                    SettingsControl.Choice(
                        id = SettingsControlIds.CONNECTOR_ACCESS_PREFIX + connector.id,
                        label = "${connector.name} access",
                        options = SettingsConnectorAccess.entries.map { it.label },
                        selectedIndex = if (connector.accessKnown) SettingsConnectorAccess.entries.indexOf(connector.access) else -1,
                    ),
                )
            }
        }
        add(
            section(
                *connectorControls.toTypedArray(),
                title = "Installed connectors",
                footer = if (snapshot.connectors.isEmpty()) {
                    "No connectors installed on this computer yet. Add official MCP connectors from GOAT Desktop."
                } else {
                    null
                },
            ),
        )
    }
    return page(SettingsRoute.CONNECTORS, sections)
}

/**
 * Scheduled tasks page model (RN SettingsScheduledTasksRouteScreen.tsx:243-317, 1138-1140).
 * Emits empty sections whenever no tasks render so [SettingsPageContent] displays [SettingsPage.emptyTitle].
 */
internal fun scheduled(snapshot: SettingsSuiteSnapshot, ui: SettingsPageUi = SettingsPageUi()): SettingsPage {
    val availableTargets = snapshot.environments.filter { it.connected }
    val visibleEnvironments = scheduledTaskTargets(snapshot, ui.scope)
    if (availableTargets.isEmpty()) {
        return page(
            SettingsRoute.SCHEDULED_TASKS,
            emptyList(),
            emptyTitle = "Connect an environment to view and create scheduled tasks.",
        )
    }
    if (visibleEnvironments.isEmpty()) {
        return page(
            SettingsRoute.SCHEDULED_TASKS,
            emptyList(),
            emptyTitle = "No environments match these filters. Change the filter above.",
        )
    }
    // A task row opens its editor (RN onEdit, SettingsScheduledTasksRouteScreen.tsx:290-301).
    val rows = snapshot.scheduledTasks.map { task ->
        val status = if (task.enabled) task.scheduleLabel else "${task.scheduleLabel} \u00b7 Paused"
        SettingsControl.Action(
            id = "task." + task.id,
            label = task.title,
            subtitle = status,
            effect = SettingsActionEffect.External(ScheduledTaskControlIds.editTaskKey(task.id)),
            labelIsName = true,
        )
    }
    if (rows.isEmpty()) {
        val emptyCopy = if (ui.scope.selectedProjectKey != null) {
            "No tasks in this project."
        } else {
            "No scheduled tasks yet."
        }
        return page(
            SettingsRoute.SCHEDULED_TASKS,
            emptyList(),
            emptyTitle = emptyCopy,
        )
    }
    return page(SettingsRoute.SCHEDULED_TASKS, listOf(section(*rows.toTypedArray())))
}

/**
 * The connected environments the Scheduled tasks page lists and New task can target, after the scope filter
 * (RN visibleEnvironments, SettingsScheduledTasksRouteScreen.tsx:248-259).
 */
internal fun scheduledTaskTargets(snapshot: SettingsSuiteSnapshot, scope: SettingsScope): List<SettingsEnvironment> {
    val selectedIds = scope.selectedEnvironmentIds
    return snapshot.environments.filter { it.connected && (selectedIds == null || it.id in selectedIds) }
}
