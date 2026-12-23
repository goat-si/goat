package si.goat.mobile.features.settings.bot

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.mainBotDraftImpl
import si.goat.mobile.features.settings.saveMainBotImpl
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.pages.choice
import si.goat.mobile.features.settings.pages.selected

/**
 * Interactive GOAT Bot settings screen (RN SettingsGoatBotRouteScreen.tsx:112-813 &
 * MobileBackupModelsSection.tsx:1-205). Borderless 28dp inset sections, Recessed Precision tokens.
 */
@Composable
internal fun SettingsGoatBotScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    val prefs = snapshot.goatBot
    val supported = SettingsGoatBotLogic.isHomeSupported(snapshot)
    val homeClaimed = SettingsGoatBotLogic.isHomeClaimed(snapshot)
    val homeConnected = SettingsGoatBotLogic.isHomeConnected(snapshot)
    val activeBots = SettingsGoatBotLogic.activeBots(prefs)
    val singleBot = activeBots.size == 1
    val activeMembers = prefs.members.filter { !it.archived }
    val archivedMembers = prefs.members.filter { it.archived }
    val candidates = SettingsGoatBotLogic.homeCandidates(snapshot)
    val allowedBackups = prefs.backupModels.filter { it.allowed }
    val pendingBackups = prefs.backupModels.filter { !it.allowed }
    val fromProvider = SettingsGoatBotLogic.currentProviderLabel(prefs)
    val botName = prefs.mainBotName.ifBlank { "GOAT Bot" }

    val home = SettingsGoatBotLogic.currentHomeEnvironment(snapshot)
    val homeId = home?.id
    val live = AttachedLiveSettings.service

    var editingProfile by rememberSaveable { mutableStateOf(false) }
    // Above the list, so scrolling the section away neither drops its state nor cancels a save.
    val proactive = rememberProactiveBotController(live, homeId, homeConnected)
    var archivedExpanded by remember { mutableStateOf(false) }
    var modelPickerOpen by remember { mutableStateOf(false) }
    var backupPickerOpen by remember { mutableStateOf(false) }

    val cacheBot = rememberCacheWarmthBot(live, homeId)
    val knowsBackups = live == null || homeId == null || rememberKnowsBackupModels(live, homeId)
    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (!supported) {
            item {
                Text(
                    text = localizedSettingsText(
                        if (snapshot.environments.isEmpty()) {
                            "Pair a machine to choose where GOAT Bot runs."
                        } else {
                            "Update GOAT on your computer to choose where GOAT Bot runs."
                        },
                    ),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        } else {
            if (homeClaimed) {
                item {
                    AutomationInsetSection(title = stringResource(R.string.settings_suite_profile)) {
                        AutomationValueRow(
                            label = botName,
                            labelIsName = true,
                            value = when {
                                !homeConnected -> stringResource(R.string.settings_suite_offline)
                                !prefs.canEditProfile -> "Permission required"
                                else -> stringResource(R.string.settings_suite_edit)
                            },
                            enabled = homeConnected && prefs.canEditProfile && !state.isMutating,
                            onClick = { editingProfile = true },
                        )
                        if (prefs.mainBotPurpose.isNotBlank()) {
                            HorizontalDivider(color = colors.divider)
                            Text(
                                text = prefs.mainBotPurpose,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                            )
                        }
                        if (prefs.mainBotInstructions.isNotBlank()) {
                            HorizontalDivider(color = colors.divider)
                            Text(
                                text = prefs.mainBotInstructions,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                            )
                        }
                    }
                }
                item {
                    val memoryFooter = when {
                        !homeConnected -> "Changing memory needs the computer connected."
                        !prefs.canEditProfile -> "This device doesn't have permission to change bot memory."
                        else -> null
                    }
                    AutomationInsetSection(title = stringResource(R.string.settings_suite_route_memory), footer = memoryFooter) {
                        activeBots.forEachIndexed { index, bot ->
                            if (index > 0) HorizontalDivider(color = colors.divider)
                            AutomationToggleRow(
                                label = "Keep ${bot.name}'s memory separate",
                                subtitle = "It won't read USER.md or the shared MEMORY.md. Takes effect with its next message.",
                                checked = bot.excludeSharedMemory,
                                enabled = homeConnected && prefs.canEditProfile && !state.isMutating,
                                onCheckedChange = { checked ->
                                    viewModel.apply(
                                        SettingsMutation.Toggle(
                                            SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + bot.id,
                                            checked,
                                        ),
                                    )
                                },
                            )
                        }
                    }
                }
                item {
                    val offlineLabel = stringResource(R.string.settings_suite_offline)
                    AutomationInsetSection(title = stringResource(R.string.settings_suite_session_and_memory)) {
                        activeBots.forEachIndexed { index, bot ->
                            if (index > 0) HorizontalDivider(color = colors.divider)
                            AutomationValueRow(
                                label = SettingsGoatBotLogic.resetSessionLabel(bot.name, singleBot),
                                value = if (!homeConnected) offlineLabel else null,
                                enabled = homeConnected && !state.isMutating,
                                onClick = {
                                    viewModel.apply(
                                        SettingsMutation.Act(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX + bot.id),
                                    )
                                },
                            )
                        }
                        activeBots.forEach { bot ->
                            HorizontalDivider(color = colors.divider)
                            AutomationValueRow(
                                label = SettingsGoatBotLogic.resetMemoryLabel(bot.name, singleBot),
                                value = if (!homeConnected) offlineLabel else null,
                                destructive = true,
                                enabled = homeConnected && !state.isMutating,
                                onClick = {
                                    viewModel.request(SettingsConfirmation.ResetBotMemory(bot.id, bot.name))
                                },
                            )
                        }
                    }
                }
                if (activeMembers.isNotEmpty()) {
                    item {
                        AutomationInsetSection(title = stringResource(R.string.settings_suite_member_bots)) {
                            activeMembers.forEachIndexed { index, member ->
                                if (index > 0) HorizontalDivider(color = colors.divider)
                                val enabled = homeConnected && prefs.canManageMembers && member.canManage && !state.isMutating
                                AutomationValueRow(
                                    label = member.name,
                                    labelIsName = true,
                                    value = when {
                                        !homeConnected -> stringResource(R.string.settings_suite_offline)
                                        !prefs.canManageMembers || !member.canManage -> "Permission required"
                                        else -> stringResource(R.string.settings_suite_archive)
                                    },
                                    destructive = homeConnected && prefs.canManageMembers && member.canManage,
                                    enabled = enabled,
                                    onClick = { viewModel.request(SettingsConfirmation.ArchiveBot(member.id, member.name)) },
                                )
                            }
                        }
                    }
                }
                if (archivedMembers.isNotEmpty()) {
                    item {
                        val archivedFooter = if (archivedExpanded) {
                            "Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer."
                        } else {
                            null
                        }
                        AutomationInsetSection(title = stringResource(R.string.settings_suite_archived_bots), footer = archivedFooter) {
                            AutomationValueRow(
                                label = "Archived (${archivedMembers.size})",
                                value = stringResource(if (archivedExpanded) R.string.settings_suite_hide else R.string.settings_suite_show),
                                enabled = true,
                                onClick = { archivedExpanded = !archivedExpanded },
                            )
                            if (archivedExpanded) {
                                archivedMembers.forEach { member ->
                                    HorizontalDivider(color = colors.divider)
                                    AutomationValueRow(
                                        label = member.name,
                                        labelIsName = true,
                                        value = stringResource(if (!homeConnected) R.string.settings_suite_offline else R.string.settings_suite_restore),
                                        enabled = homeConnected && prefs.canManageMembers && member.canManage && !state.isMutating,
                                        onClick = {
                                            viewModel.apply(
                                                SettingsMutation.Act(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX + member.id),
                                            )
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            item {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = localizedSettingsText("The computer where GOAT Bot answers and receives work."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    val status = SettingsGoatBotLogic.homeStatusLabel(snapshot, state.isMutating)
                    Text(
                        // A computer's own name is shown as it is.
                        text = if (status == home?.label || status == prefs.homeComputer) status else localizedSettingsText(status),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                    )
                }
            }

            item {
                AutomationInsetSection(title = stringResource(R.string.settings_suite_computers)) {
                    candidates.forEachIndexed { index, env ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        val writable = SettingsGoatBotLogic.isWritable(snapshot, env.id)
                        AutomationValueRow(
                            label = env.label,
                            labelIsName = true,
                            value = SettingsGoatBotLogic.computerRowValue(snapshot, env),
                            enabled = env.connected && writable && !state.isMutating,
                            onClick = { viewModel.apply(SettingsMutation.Act(SettingsControlIds.GOAT_BOT_HOME_PREFIX + env.id)) },
                        )
                    }
                }
            }

            if (homeClaimed) {
                item {
                    AutomationInsetSection(title = stringResource(R.string.settings_suite_messages)) {
                        AutomationToggleRow(
                            label = "Fast replies",
                            subtitle = if (prefs.fastReplies == null) FAST_REPLIES_UNKNOWN else FAST_REPLIES_DETAIL,
                            checked = prefs.fastReplies == true,
                            enabled = homeConnected && prefs.canEditModel && prefs.fastReplies != null && !state.isMutating,
                            onCheckedChange = {
                                viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_FAST_REPLIES, it))
                            },
                        )
                    }
                }
                if (live != null && homeId != null && cacheBot != null) {
                    item(key = "cache-warmth") {
                        BotCacheWarmthSection(live, homeId, cacheBot, homeConnected && prefs.canEditModel && !state.isMutating)
                    }
                }
                item {
                    val alertsEnabled = SettingsGoatBotLogic.canChangeAlerts(snapshot) && !state.isMutating
                    AutomationInsetSection(title = "Bot alerts", footer = BOT_ALERTS_FOOTER) {
                        Column(Modifier.selectableGroup()) {
                            SettingsBotAlerts.entries.forEachIndexed { index, choice ->
                                if (index > 0) HorizontalDivider(color = colors.divider)
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .selectable(prefs.alerts == choice, enabled = alertsEnabled, role = Role.RadioButton) {
                                            viewModel.apply(SettingsMutation.Choose(SettingsControlIds.GOAT_BOT_ALERTS, index))
                                        }
                                        .padding(horizontal = 16.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    RadioButton(selected = prefs.alerts == choice, onClick = null, enabled = alertsEnabled)
                                    Text(
                                        localizedSettingsText(choice.label),
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = colors.foreground,
                                        modifier = Modifier.padding(start = 12.dp),
                                    )
                                }
                            }
                        }
                    }
                }
                item {
                    AutomationInsetSection(
                        title = stringResource(R.string.settings_suite_workers),
                        footer = stringResource(R.string.b22_host_only_note),
                    ) {
                        AutomationToggleRow(
                            label = "Automatically choose a worker computer",
                            subtitle = "Use connected SSH computers with the same repository and model, based on quota and active work. Instructions, notes and named skills go to the selected computer.",
                            checked = prefs.autoWorker,
                            enabled = false,
                            onCheckedChange = {},
                        )
                    }
                }
                item {
                    val modelAllowed = homeConnected && prefs.canEditModel && !state.isMutating
                    AutomationInsetSection(
                        title = stringResource(R.string.settings_suite_model),
                        footer = "The model GOAT Bot uses when it looks into something itself.",
                    ) {
                        AutomationValueRow(
                            label = "GOAT Bot model",
                            value = if (state.isMutating) "Saving\u2026" else SettingsGoatBotLogic.displayModelLabel(prefs),
                            enabled = modelAllowed && prefs.modelChoices.isNotEmpty(),
                            onClick = { modelPickerOpen = !modelPickerOpen },
                        )
                        if (modelPickerOpen && modelAllowed) {
                            prefs.modelChoices.forEach { choice ->
                                HorizontalDivider(color = colors.divider)
                                val isSelected = choice.canonicalModelId == prefs.model ||
                                    choice.label == prefs.model ||
                                    choice.id == prefs.model
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .clickable {
                                            modelPickerOpen = false
                                            viewModel.apply(SettingsGoatBotLogic.selectBotModelMutation(choice))
                                        }
                                        .padding(horizontal = 16.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    RadioButton(selected = isSelected, onClick = null)
                                    Column(Modifier.padding(start = 12.dp).weight(1f)) {
                                        Text(choice.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                        Text(choice.provider, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                    }
                                }
                            }
                        }
                    }
                }
                item {
                    val backupAllowed = homeConnected && prefs.canEditModel && prefs.backupModelsSupported && !state.isMutating && knowsBackups
                    val full = allowedBackups.size >= BOT_BACKUP_MODELS_MAX
                    val openChoices = SettingsGoatBotLogic.availableBackupChoices(prefs)
                    val backupFooter = if (prefs.backupModelsSupported) {
                        "Models $botName may use, in this order, when its own model can't run. Each reply says which model answered."
                    } else {
                        "This host can't keep backup models. Update GOAT on it to choose models $botName may use instead."
                    }
                    AutomationInsetSection(title = "Backup models", footer = backupFooter) {
                        if (allowedBackups.isEmpty()) {
                            AutomationValueRow(
                                label = "Ask before switching",
                                subtitle = "$botName never changes its model on its own",
                                value = null,
                                enabled = false,
                                onClick = {},
                            )
                        } else {
                            allowedBackups.forEachIndexed { index, backup ->
                                if (index > 0) HorizontalDivider(color = colors.divider)
                                val cross = backup.provider != fromProvider
                                AutomationValueRow(
                                    label = "${index + 1}. ${SettingsGoatBotLogic.displayBackupModelLabel(prefs, backup)}",
                                    subtitle = if (cross) "${backup.provider} \u00b7 another provider \u00b7 Remove" else "${backup.provider} \u00b7 Remove",
                                    value = null,
                                    enabled = backupAllowed,
                                    onClick = { viewModel.apply(SettingsMutation.RemoveBackupModel(backup.id)) },
                                )
                            }
                        }
                        if (prefs.backupModelsSupported) {
                            val hasAddable = pendingBackups.isNotEmpty() || openChoices.isNotEmpty()
                            HorizontalDivider(color = colors.divider)
                            AutomationValueRow(
                                label = "Add a backup model",
                                value = when {
                                    full -> stringResource(R.string.b23_bot_backup_limit, BOT_BACKUP_MODELS_MAX.toString())
                                    backupPickerOpen -> "Hide"
                                    else -> null
                                },
                                enabled = backupAllowed && !full && hasAddable,
                                onClick = { backupPickerOpen = !backupPickerOpen },
                            )
                            if (backupPickerOpen && !full) {
                                pendingBackups.forEach { backup ->
                                    HorizontalDivider(color = colors.divider)
                                    val backupLabel = SettingsGoatBotLogic.displayBackupModelLabel(prefs, backup)
                                    AutomationValueRow(
                                        label = backupLabel,
                                        subtitle = "${backup.provider} (another provider)",
                                        value = "Allow",
                                        enabled = backupAllowed,
                                        onClick = {
                                            backupPickerOpen = false
                                            viewModel.request(
                                                SettingsConfirmation.AllowBackupModel(
                                                    bot = botName,
                                                    model = backup.model,
                                                    provider = backup.provider,
                                                    fromProvider = fromProvider,
                                                    modelLabel = backupLabel,
                                                ),
                                            )
                                        },
                                    )
                                }
                                openChoices
                                    .filter { c -> pendingBackups.none { it.id == c.id || it.model == c.canonicalModelId || it.model == c.label } }
                                    .forEach { choice ->
                                        HorizontalDivider(color = colors.divider)
                                        val cross = choice.provider != fromProvider
                                        AutomationValueRow(
                                            label = choice.label,
                                            labelIsName = true,
                                            subtitle = if (cross) "${choice.provider} (another provider)" else choice.provider,
                                            value = null,
                                            enabled = backupAllowed,
                                            onClick = {
                                                backupPickerOpen = false
                                                if (cross) {
                                                    viewModel.request(
                                                        SettingsGoatBotLogic.allowBackupModelConfirmation(
                                                            botName = botName,
                                                            choice = choice,
                                                            fromProvider = fromProvider,
                                                        ),
                                                    )
                                                } else {
                                                    viewModel.apply(
                                                        SettingsGoatBotLogic.addBackupModelMutation(choice),
                                                    )
                                                }
                                            },
                                        )
                                    }
                            }
                        }
                    }
                }
            }
        }

        if (homeClaimed) {
            item(key = "proactive-bot") {
                ProactiveBotSettingsSection(
                    controller = proactive,
                    computer = home?.label ?: botName,
                    canWrite = homeId != null && SettingsGoatBotLogic.isWritable(snapshot, homeId),
                )
            }
        }

        item {
            AutomationInsetSection(title = "Visibility") {
                AutomationToggleRow(
                    label = "Show GOAT Bot threads",
                    subtitle = "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.",
                    checked = prefs.showGoatBotThreads,
                    enabled = !state.isMutating,
                    onCheckedChange = {
                        viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_SHOW_THREADS, it))
                    },
                )
            }
        }
    }

    if (editingProfile) {
        val saved = rememberProfileBaseline {
            if (live != null && homeId != null) live.mainBotDraftImpl(homeId, prefs)
            else BotProfileDraft(botName, prefs.mainBotPurpose, prefs.mainBotInstructions)
        }
        BotProfileEditorSheet(
            saved = saved,
            environmentId = homeId,
            roster = AttachedLiveSettings.roster,
            onDismiss = { editingProfile = false },
            workMachines = if (live != null && homeId != null) live.mainBotWorkMachines(homeId) else null,
            onSave = { patch ->
                if (live != null && homeId != null) {
                    live.saveMainBotImpl(homeId, patch).also {
                        if (it is M4CResult.Success) viewModel.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_REFRESH))
                    }
                } else M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("update_bot"))
            },
        )
    }
}
