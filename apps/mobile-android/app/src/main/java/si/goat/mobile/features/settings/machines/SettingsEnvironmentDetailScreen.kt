package si.goat.mobile.features.settings.machines

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Book
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Dns
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.LaptopMac
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.dependentFleetLabelsForHub
import si.goat.mobile.features.settings.workspaceHostSignal
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.worktrees.LiveWorktreeInventoryCalls
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryScreen
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryStrings
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryViewModel
import si.goat.mobile.features.settings.machines.cloudagents.CloudAgentsScreen
import si.goat.mobile.features.settings.machines.cloudagents.rememberCloudAgents
import si.goat.mobile.features.settings.machines.cloudagents.rememberCloudAgentsStrings
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsHub
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.routeFor
import si.goat.mobile.features.settings.pages.SettingsSwitch
import si.goat.mobile.features.settings.secretproviders.offersSecretProviders
import si.goat.mobile.features.settings.secretproviders.rememberSecretProvidersText

/**
 * Environment detail route screen (RN features/settings/SettingsEnvironmentDetailRouteScreen.tsx:55-598).
 * Registered on GoatRouteName.SettingsEnvironmentDetail with typed GoatRoute.SettingsEnvironmentDetail(environmentId).
 */
@Composable
fun SettingsEnvironmentDetailScreen(
    environmentId: String,
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    // The navigation entry's own ViewModelStore: the model is cleared (and its work cancelled) when the page pops.
    val service = coreClient.settingsSuite
    val viewModel: SettingsEnvironmentDetailViewModel = viewModel(
        key = "settings-environment-detail-$environmentId",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only SettingsEnvironmentDetailViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsEnvironmentDetailViewModel(environmentId, service) as T
        },
    )
    val worktrees = rememberWorktreeInventory(environmentId, coreClient)
    val computerUse = rememberComputerUseReadiness(environmentId, coreClient)
    var worktreesOpen by rememberSaveable(environmentId) { mutableStateOf(false) }
    val cloudAgents = rememberCloudAgents(environmentId, coreClient, directHostRpc(environmentId, coreClient))
    var cloudAgentsOpen by rememberSaveable(environmentId) { mutableStateOf(false) }
    if (cloudAgents != null && cloudAgentsOpen) {
        CloudAgentsScreen(viewModel = cloudAgents, onNavigateBack = { cloudAgentsOpen = false }, modifier = modifier)
    } else if (worktrees != null && worktreesOpen) {
        BackHandler { worktreesOpen = false }
        WorktreeInventoryScreen(viewModel = worktrees, onNavigateBack = { worktreesOpen = false }, modifier = modifier)
    } else {
        SettingsEnvironmentDetailContent(
            viewModel = viewModel,
            actions = actions,
            modifier = modifier,
            computerUse = computerUse,
            offersSecretProviders = { offersSecretProviders(coreClient, environmentId) },
            onOpenWorktrees = worktrees?.let { inventory ->
                {
                    if (inventory.uiState.value.inventory != null) inventory.load()
                    worktreesOpen = true
                }
            },
            onOpenCloudAgents = cloudAgents?.let { { cloudAgentsOpen = true } },
        )
    }
}

/**
 * Null when this phone cannot ask the machine itself. The host refuses `list_worktrees` and `computer_use_permissions`
 * for another machine on a phone connection, so a relayed one never answers.
 */
@Composable
private fun directHostRpc(environmentId: String, coreClient: GoatCoreClient): LiveViewHostRpc? {
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val relayed = catalog.environments.any { it.environmentId == environmentId && it.fleet != null }
    return (coreClient as? LiveViewHostRpc)?.takeUnless { relayed }
}

@Composable
private fun rememberComputerUseReadiness(environmentId: String, coreClient: GoatCoreClient): ComputerUseReadinessViewModel? {
    val hostRpc = directHostRpc(environmentId, coreClient) ?: return null
    return viewModel(
        key = "computer-use-readiness-$environmentId",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only ComputerUseReadinessViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T = ComputerUseReadinessViewModel(hostRpc, environmentId) as T
        },
    )
}

@Composable
private fun rememberWorktreeInventory(environmentId: String, coreClient: GoatCoreClient): WorktreeInventoryViewModel? {
    val hostRpc = directHostRpc(environmentId, coreClient) ?: return null
    return viewModel(
        key = "worktree-inventory-$environmentId",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only WorktreeInventoryViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                WorktreeInventoryViewModel(LiveWorktreeInventoryCalls(hostRpc), environmentId) as T
        },
    )
}

@Composable
internal fun SettingsEnvironmentDetailContent(
    viewModel: SettingsEnvironmentDetailViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    computerUse: ComputerUseReadinessViewModel? = null,
    onOpenWorktrees: (() -> Unit)? = null,
    onOpenCloudAgents: (() -> Unit)? = null,
    offersSecretProviders: suspend () -> Boolean = { false },
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(viewModel) { if (!state.loaded && !state.loading) viewModel.load() }
    LaunchedEffect(viewModel) {
        val wsFlow = AttachedLiveSettings.service?.runtime?.workspaceFlow ?: return@LaunchedEffect
        wsFlow.map(::workspaceHostSignal).distinctUntilChanged().drop(1).collectLatest {
            delay(150L)
            if (viewModel.uiState.value.loaded && !viewModel.uiState.value.loading) viewModel.load()
        }
    }
    LaunchedEffect(state.removed) { if (state.removed) actions.machineRemoved() }
    // Asked on opening and again on every reconnect: a restarted machine may have changed its answer.
    val canAskReadiness = state.isConnected && state.detail?.canRead == true
    LaunchedEffect(computerUse, canAskReadiness) { if (canAskReadiness) computerUse?.load() }
    var showsSecretProviders by remember(viewModel) { mutableStateOf(false) }
    LaunchedEffect(viewModel, canAskReadiness) { if (canAskReadiness) showsSecretProviders = offersSecretProviders() }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(end = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"), tint = colors.foreground)
            }
            // A saved label is the person's own text; only the fallback title is translated.
            val title = if (state.detail?.label.isNullOrBlank()) localizedSettingsText(state.title) else state.title
            Text(title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(24.dp),
        ) {
            when {
                state.loading && !state.loaded -> item {
                    Row(
                        Modifier.padding(vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator()
                        Text(localizedSettingsText("Loading environment\u2026"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                }
                state.loadError != null && state.detail == null -> item {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(localizedSettingsText(state.loadError!!), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                        TextButton(onClick = viewModel::load) { Text(localizedSettingsText("Retry")) }
                    }
                }
                state.isMissing -> item {
                    Text(
                        localizedSettingsText("This environment is no longer saved on this device."),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundMuted,
                    )
                }
                state.detail != null -> {
                    val detail = state.detail!!
                    item { EnvironmentConnectionSection(detail, state, viewModel) }
                    val hubCandidate = state.hubCandidate
                    if (hubCandidate != null) {
                        item { EnvironmentHubRoleSection(hubCandidate, state, viewModel) }
                    }
                    item { EnvironmentDirectConnectionSection(detail, state, viewModel) }
                    item { EnvironmentDirectModeSection(detail) }
                    item { EnvironmentDirectAddressesSection(detail, viewModel) }
                    if (computerUse != null && canAskReadiness) {
                        item(key = "computer-use") { EnvironmentComputerUseSection(computerUse) }
                    }
                    if (actions.canOpen(SettingsTarget.PairMachine(routeFor = detail.environmentId))) {
                        item {
                            EnvironmentRoutesCard(detail = detail, actions = actions)
                        }
                    }
                    EnvironmentStatusCopy(state, detail)?.let { statusCopy ->
                        item {
                            Text(
                                localizedSettingsText(statusCopy),
                                modifier = Modifier.padding(horizontal = 8.dp),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    state.error?.let { err ->
                        item {
                            GoatSelectionContainer {
                                Text(localizedSettingsText(err), modifier = Modifier.padding(horizontal = 8.dp), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                            }
                        }
                    }
                    state.notice?.let { note ->
                        item {
                            Text(localizedSettingsText(note), modifier = Modifier.padding(horizontal = 8.dp), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                        }
                    }
                    if (detail.hasConfig && !detail.outdated) {
                        val memoryTarget = SettingsTarget.Page(SettingsRoute.MEMORY, detail.environmentId)
                        if (detail.memoryReachable && actions.canOpen(memoryTarget)) {
                            item {
                                DetailSectionCard(localizedSettingsText("Memory")) {
                                    Row(
                                        Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = 56.dp)
                                            .clickable(role = Role.Button) { actions.open(memoryTarget) }
                                            .padding(horizontal = 16.dp, vertical = 12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                                    ) {
                                        Icon(
                                            imageVector = Icons.Outlined.Book,
                                            contentDescription = null,
                                            tint = colors.foreground,
                                            modifier = Modifier.size(20.dp),
                                        )
                                        Text(
                                            localizedSettingsText(SettingsHub.memoryLabel(detail.label)),
                                            Modifier.weight(1f),
                                            style = MaterialTheme.typography.bodyLarge,
                                            color = colors.foreground,
                                        )
                                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                                    }
                                }
                            }
                        }
                        val accountsTarget = SettingsTarget.SecretProviders(detail.environmentId)
                        if (showsSecretProviders && actions.canOpen(accountsTarget)) {
                            item(key = "secret-providers") {
                                DetailSectionCard(rememberSecretProvidersText().title) {
                                    DetailActionRow(rememberSecretProvidersText().manage, leadingIcon = Icons.Outlined.Key) { actions.open(accountsTarget) }
                                }
                            }
                        }
                        if (onOpenWorktrees != null && detail.connected && detail.canRead) {
                            item { EnvironmentWorktreesSection(onOpenWorktrees) }
                        }
                        if (onOpenCloudAgents != null && detail.connected && detail.canRead) {
                            item(key = "cloud-agents") { EnvironmentCloudAgentsSection(onOpenCloudAgents) }
                        }
                        if (detail.capabilities.storageCleanup) {
                            item { WorktreeCleanupSectionContent(detail, viewModel) }
                        }
                        val hostControlRoutes = listOf(
                            SettingsRoute.NEW_THREADS to "New threads",
                            SettingsRoute.SOURCE_CONTROL to "Source control",
                            SettingsRoute.AGENT_BEHAVIOR to "Agent behavior & skills",
                            SettingsRoute.MAINTENANCE to "Maintenance",
                        ).filter { (route, _) -> actions.canOpen(SettingsTarget.Page(route, detail.environmentId)) }
                        if (hostControlRoutes.isNotEmpty()) {
                            item {
                                DetailSectionCard(localizedSettingsText("Host controls")) {
                                    hostControlRoutes.forEachIndexed { idx, (route, label) ->
                                        if (idx > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                                        Row(
                                            Modifier
                                                .fillMaxWidth()
                                                .heightIn(min = 52.dp)
                                                .clickable(role = Role.Button) { actions.open(SettingsTarget.Page(route, detail.environmentId)) }
                                                .padding(horizontal = 16.dp, vertical = 12.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                                        ) {
                                            Text(localizedSettingsText(label), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
                                        }
                                    }
                                }
                            }
                        }
                        item { EnvironmentGoatSection(state, detail, viewModel) }
                        item { EnvironmentProvidersSection(state, detail, viewModel, actions) }
                    }
                }
            }
        }
    }

    state.pendingHubConfirm?.let { confirm ->
        AlertDialog(
            onDismissRequest = viewModel::dismissHubConfirm,
            title = { Text(localizedSettingsText(confirm.title)) },
            text = {
                // The message is a routing sentence, plus the laptop warning as a second paragraph.
                val unnamedHub = localizedSettingsText("your current main computer")
                val paragraphs = confirm.message.split("\n\n").map { localizedSettingsText(it).replace("your current main computer", unnamedHub) }
                Text(paragraphs.joinToString("\n\n"))
            },
            confirmButton = { TextButton(onClick = viewModel::confirmSetAsHub) { Text(localizedSettingsText(confirm.confirmLabel)) } },
            dismissButton = { TextButton(onClick = viewModel::dismissHubConfirm) { Text(localizedSettingsText(confirm.cancelLabel)) } },
            containerColor = colors.card,
        )
    }

    state.pendingServerUpdateConfirm?.let { confirm ->
        AlertDialog(
            onDismissRequest = viewModel::dismissServerUpdateConfirm,
            title = { Text(localizedSettingsText(confirm.title)) },
            text = { Text(localizedSettingsText(confirm.message)) },
            confirmButton = { TextButton(onClick = viewModel::confirmServerUpdate) { Text(localizedSettingsText(confirm.confirmLabel)) } },
            dismissButton = { TextButton(onClick = viewModel::dismissServerUpdateConfirm) { Text(localizedSettingsText(confirm.cancelLabel)) } },
            containerColor = colors.card,
        )
    }

    if (state.pendingRemoveConfirm) {
        val copy = appCopy()
        val dependentLabels = remember(state.detail?.environmentId, state.pendingRemoveConfirm) {
            val envId = state.detail?.environmentId ?: return@remember emptyList()
            AttachedLiveSettings.service?.dependentFleetLabelsForHub(envId).orEmpty()
        }
        val baseRemoveBody = localizedSettingsText("This removes the saved connection from this device. Files on that machine are not affected.")
        val removeBody = if (dependentLabels.isEmpty()) baseRemoveBody else {
            val joined = if (dependentLabels.size <= 1) dependentLabels.first() else "${dependentLabels.dropLast(1).joinToString(", ")} and ${dependentLabels.last()}"
            val one = dependentLabels.size == 1
            val depNotice = copy("$joined ${if (one) "is" else "are"} reached only through ${state.title}, so ${if (one) "it goes" else "they go"} too, with ${if (one) "its" else "their"} drafts and unsent messages.")
            "$baseRemoveBody\n\n$depNotice"
        }
        AlertDialog(
            onDismissRequest = viewModel::dismissRemoveConfirm,
            title = { Text(localizedSettingsText("Remove ${state.title}?")) },
            text = { Text(removeBody) },
            confirmButton = {
                TextButton(onClick = viewModel::confirmRemove) { Text(localizedSettingsText("Remove"), color = colors.danger) }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissRemoveConfirm) { Text(localizedSettingsText("Cancel")) } },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun EnvironmentConnectionSection(
    detail: EnvironmentDetailData,
    state: SettingsEnvironmentDetailUiState,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    val showHubBadge = detail.localEnvironmentCount >= 2 && state.hubCandidate?.isCurrentHub == true
    val statusText = when {
        !detail.enabled -> "Off"
        detail.connected -> "Connected"
        else -> "Offline"
    }
    val dotColor = when {
        !detail.enabled -> colors.foregroundTertiary
        detail.connected -> colors.statusOnline
        else -> colors.foregroundTertiary
    }
    val machineIcon = when (classifyMachineFormFactor(detail.label, detail.machineKind)) {
        MachineFormFactor.LAPTOP -> Icons.Outlined.LaptopMac
        MachineFormFactor.SERVER -> Icons.Outlined.Dns
        else -> Icons.Outlined.Computer
    }
    var draftLabel by remember(detail.environmentId, detail.label) { mutableStateOf(detail.label) }
    var draftUrl by remember(detail.environmentId, detail.displayUrl) { mutableStateOf(detail.displayUrl.orEmpty()) }

    DetailSectionCard(localizedSettingsText("Connection")) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 60.dp)
                .clickable(role = Role.Button, onClick = viewModel::toggleConnectionExpanded)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(Modifier.size(8.dp).clip(CircleShape).background(dotColor))
                    Icon(
                        imageVector = machineIcon,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        detail.label,
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    if (showHubBadge) HubPillBadge()
                }
                Text(
                    text = localizedSettingsText(statusText),
                    style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp),
                    color = colors.foregroundMuted,
                )
                detail.displayUrl?.takeIf { it.isNotBlank() }?.let { url ->
                    Text(
                        text = url,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundTertiary,
                    )
                }
            }
            SettingsSwitch(
                checked = detail.enabled,
                enabled = state.pendingAction != "enable",
                onCheckedChange = { viewModel.setEnabled(it) },
            )
            Icon(
                if (state.connectionExpanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                contentDescription = localizedSettingsText(if (state.connectionExpanded) "Collapse connection actions" else "Expand connection actions"),
                tint = colors.foregroundMuted,
            )
        }
        if (state.connectionExpanded) {
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(
                modifier = Modifier.fillMaxWidth().padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                OutlinedTextField(
                    value = draftLabel,
                    onValueChange = { draftLabel = it },
                    label = { Text(localizedSettingsText("Label")) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (!detail.isRelayManaged) {
                    OutlinedTextField(
                        value = draftUrl,
                        onValueChange = { draftUrl = it },
                        label = { Text("URL") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                } else {
                    Text(
                        text = localizedSettingsText("Managed over GOAT relay."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    AutomationPillButton(
                        label = stringResource(R.string.settings_suite_save),
                        primary = true,
                        enabled = state.pendingAction == null && draftLabel.trim().isNotEmpty(),
                        onClick = { viewModel.updateConnectionDetails(draftLabel, if (detail.isRelayManaged) detail.displayUrl else draftUrl) },
                        modifier = Modifier.weight(1f),
                    )
                    AutomationPillButton(
                        label = stringResource(R.string.settings_suite_reconnect),
                        enabled = state.pendingAction == null,
                        onClick = viewModel::reconnect,
                    )
                    AutomationPillButton(
                        label = stringResource(R.string.settings_suite_remove),
                        destructive = true,
                        enabled = state.pendingAction == null,
                        onClick = viewModel::requestRemove,
                    )
                }
            }
        }
    }
}

@Composable
private fun EnvironmentWorktreesSection(onOpen: () -> Unit) {
    val colors = GoatTheme.colors
    DetailSectionCard(localizedSettingsText("Storage")) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .clickable(role = Role.Button, onClick = onOpen)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(WorktreeInventoryStrings.title(), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
        }
    }
}

@Composable
private fun EnvironmentCloudAgentsSection(onOpen: () -> Unit) {
    val colors = GoatTheme.colors
    val title = rememberCloudAgentsStrings().title
    DetailSectionCard(title) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .clickable(role = Role.Button, onClick = onOpen)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(Icons.Outlined.Cloud, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(20.dp))
            Text(rememberCloudAgentsStrings().sessions, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary)
        }
    }
}

@Composable
private fun EnvironmentRoutesCard(
    detail: EnvironmentDetailData,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    var permissionsOpen by remember(detail.environmentId) { mutableStateOf(false) }
    DetailSectionCard(localizedSettingsText("Routes")) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .clickable(role = Role.Button) { permissionsOpen = !permissionsOpen }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = localizedSettingsText("Your permissions"),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Icon(
                imageVector = if (permissionsOpen) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                contentDescription = null,
                tint = colors.foregroundMuted,
            )
        }
        if (permissionsOpen) {
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                PhonePermission.entries.forEach { permission ->
                    PermissionScopeRow(permission.label, detail.permissions?.contains(permission))
                }
            }
        }
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .clickable(role = Role.Button) {
                    actions.open(SettingsTarget.PairMachine(routeFor = detail.environmentId))
                }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Add,
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
            Text(
                text = localizedSettingsText("Add route"),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
            )
        }
    }
}

@Composable
private fun PermissionScopeRow(label: String, granted: Boolean?) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(localizedSettingsText(label), style = MaterialTheme.typography.bodySmall, color = colors.foreground)
        Text(
            text = localizedSettingsText(
                when (granted) {
                    true -> "Allowed"
                    false -> "Not granted"
                    null -> "Unknown"
                },
            ),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}

@Composable
private fun EnvironmentHubRoleSection(
    candidate: MobileHubCandidateEvaluation,
    state: SettingsEnvironmentDetailUiState,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    DetailSectionCard(stringResource(R.string.settings_suite_hub_role)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    if (candidate.isCurrentHub) stringResource(R.string.settings_suite_current_hub) else localizedSettingsText("Secondary machine"),
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                if (candidate.isCurrentHub) HubPillBadge()
            }
            Text(
                localizedSettingsText("Always-on primary machine that coordinates your fleet, mobile sync, and bots."),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            if (!candidate.isCurrentHub) {
                if (candidate.sleepProne && candidate.canSetAsHub) {
                    Text(localizedSettingsText(HUB_LAPTOP_WARNING), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (!candidate.canSetAsHub && candidate.disabledReason != null) {
                    Text(
                        localizedSettingsText(hubDisabledReasonCopy(candidate.disabledReason)),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Button(
                    onClick = viewModel::requestSetAsHub,
                    enabled = candidate.canSetAsHub && state.pendingAction == null,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    shape = RoundedCornerShape(999.dp),
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    if (state.pendingAction == "hub") {
                        CircularProgressIndicator(
                            modifier = Modifier.size(16.dp),
                            strokeWidth = 2.dp,
                            color = colors.onPrimary,
                        )
                        Spacer(Modifier.width(8.dp))
                    }
                    Text(stringResource(R.string.settings_suite_set_as_hub))
                }
            }
        }
    }
}

@Composable
private fun HubPillBadge() {
    val colors = GoatTheme.colors
    Surface(color = colors.primary, shape = RoundedCornerShape(999.dp)) {
        Text(
            stringResource(R.string.fleet_hub),
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 3.dp),
            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
            color = colors.onPrimary,
        )
    }
}

/** RN SettingsEnvironmentDetailRouteScreen.tsx:371-393. */
private fun EnvironmentStatusCopy(
    state: SettingsEnvironmentDetailUiState,
    detail: EnvironmentDetailData,
): String? = when {
    detail.outdated -> "Update GOAT on this machine."
    !state.isConnected -> "Connect this environment to manage it."
    !state.isAllowed -> if (detail.sessionFailed || !detail.sessionAuthenticated) {
        sessionPermissionsUnavailableMessage(
            connected = state.isConnected,
            failed = detail.sessionFailed,
            rejected = !detail.sessionFailed && !detail.sessionAuthenticated,
        )
    } else {
        "This connection does not have permission to manage the environment."
    }
    else -> null
}
