package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.RadioButtonChecked
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsBeta16Controller
import si.goat.mobile.features.settings.SettingsDefaultPermissions
import si.goat.mobile.features.settings.SettingsDefaultWorkspace
import si.goat.mobile.features.settings.SettingsResponseStreaming
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsServerControls
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel

/**
 * Writable Server Controls, Computer Use, strictly read-only Strict Input Guards, and Built-in /
 * Global Skills screen (`S5-04` PR #6859/#6753 + `P1` Skills parity; RN
 * `SettingsServerControlsRouteScreen.tsx`).
 */
@Composable
internal fun SettingsServerControlsScreen(
    route: SettingsRoute,
    snapshot: SettingsSuiteSnapshot,
    viewModel: SettingsSuiteViewModel,
    routeEnvironmentId: String? = null,
) {
    val colors = GoatTheme.colors
    val controller = viewModel.beta16
    val betaState by controller.state.collectAsStateWithLifecycle()
    val uiState by viewModel.uiState.collectAsStateWithLifecycle()

    val selectedIds = uiState.effectiveScope.selectedEnvironmentIds
    val connectedEnv = snapshot.environments.firstOrNull { env ->
        env.connected && (routeEnvironmentId?.let { env.id == it } ?: (selectedIds == null || env.id in selectedIds))
    } ?: snapshot.environments.firstOrNull { it.connected }

    if (connectedEnv == null) {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("No connected computer", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text("Connect a paired computer to manage its server controls.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        return
    }

    LaunchedEffect(connectedEnv.id) {
        if (betaState.serverControlsEnvironmentId != connectedEnv.id || betaState.serverControls == null) {
            controller.loadServerControls(connectedEnv.id)
        }
    }

    val controls = betaState.serverControls ?: snapshot.server
    val busy = betaState.serverControlsSaving

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        betaState.serverControlsError?.let { err ->
            item(key = "server-controls-error") {
                Text(
                    text = err,
                    color = colors.danger,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }

        when (route) {
            SettingsRoute.NEW_THREADS -> {
                item(key = "default-workspace") {
                    ServerChoiceSection(
                        title = "Default workspace",
                        options = SettingsDefaultWorkspace.entries.map { it.label to null },
                        selectedIndex = SettingsDefaultWorkspace.entries.indexOf(controls.defaultWorkspace).coerceAtLeast(0),
                        enabled = !busy,
                    ) { idx ->
                        SettingsDefaultWorkspace.entries.getOrNull(idx)?.let { choice ->
                            controller.updateServerControls(connectedEnv.id, ServerControlsPatch(defaultWorkspace = choice))
                        }
                    }
                }
                item(key = "worktree-submodules") {
                    ServerChoiceSection(
                        title = "Worktree submodules",
                        options = ServerWorktreeSubmodules.entries.map { it.label to it.description },
                        selectedIndex = ServerWorktreeSubmodules.entries.indexOf(controls.worktreeSubmodules).coerceAtLeast(0),
                        enabled = !busy,
                    ) { idx ->
                        ServerWorktreeSubmodules.entries.getOrNull(idx)?.let { choice ->
                            controller.updateServerControls(connectedEnv.id, ServerControlsPatch(worktreeSubmodules = choice))
                        }
                    }
                }
                item(key = "default-permissions") {
                    ServerChoiceSection(
                        title = "Default permissions",
                        options = SettingsDefaultPermissions.entries.map { it.label to null },
                        selectedIndex = SettingsDefaultPermissions.entries.indexOf(controls.defaultPermissions).coerceAtLeast(0),
                        enabled = !busy,
                    ) { idx ->
                        SettingsDefaultPermissions.entries.getOrNull(idx)?.let { choice ->
                            controller.updateServerControls(connectedEnv.id, ServerControlsPatch(defaultPermissions = choice))
                        }
                    }
                }
            }

            SettingsRoute.SOURCE_CONTROL -> {
                item(key = "source-control") {
                    ServerCardSection("Source control") {
                        ServerToggleRow(
                            label = "Remove agent credits when merging",
                            subtitle = "Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors.",
                            checked = controls.removeAgentCredits,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(removeAgentCredits = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Automatically pull",
                            subtitle = "Keep the default branch current when there are no local changes.",
                            checked = controls.automaticallyPull,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(automaticallyPull = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Start worktrees from remote",
                            subtitle = "Uses the latest commit of the base branch's tracked remote branch when creating worktrees.",
                            checked = controls.newWorktreesStartFromOrigin,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(newWorktreesStartFromOrigin = it)) }
                    }
                }
            }

            SettingsRoute.AGENT_BEHAVIOR -> {
                item(key = "skills-section") {
                    SettingsSkillsSection(
                        environmentId = connectedEnv.id,
                        environmentLabel = connectedEnv.label,
                        controller = controller,
                    )
                }
                item(key = "final-confirm-and-browser") {
                    ServerCardSection("Agent controls") {
                        ServerToggleRow(
                            label = "Final confirm before external actions",
                            subtitle = "Ask for confirmation before agents send messages or perform irreversible external actions.",
                            checked = controls.finalConfirm,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(finalConfirm = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Agent browser access",
                            subtitle = "Allow agents to use the in-app preview browser.",
                            checked = controls.enableAgentBrowserAccess,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(enableAgentBrowserAccess = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        BlockedBrowserHostsEditor(
                            hosts = controls.blockedBrowserHosts,
                            enabled = !busy,
                            onChange = { nextHosts ->
                                controller.updateServerControls(connectedEnv.id, ServerControlsPatch(blockedBrowserHosts = nextHosts))
                            },
                        )
                    }
                }
                item(key = "response-streaming") {
                    ServerChoiceSection(
                        title = "Response streaming",
                        options = SettingsResponseStreaming.entries.map { it.label to null },
                        selectedIndex = SettingsResponseStreaming.entries.indexOf(controls.responseStreaming).coerceAtLeast(0),
                        enabled = !busy,
                    ) { idx ->
                        SettingsResponseStreaming.entries.getOrNull(idx)?.let { choice ->
                            controller.updateServerControls(connectedEnv.id, ServerControlsPatch(responseStreaming = choice))
                        }
                    }
                }
                item(key = "computer-use") {
                    ComputerUseSection(
                        environmentId = connectedEnv.id,
                        controls = controls,
                        readiness = betaState.computerUseReadiness,
                        busy = busy,
                        controller = controller,
                    )
                }
                item(key = "agent-tool-listing") {
                    ServerChoiceSection(
                        title = "GOAT tools agents see",
                        options = ServerAgentToolListing.entries.map { it.label to it.description },
                        selectedIndex = ServerAgentToolListing.entries.indexOf(controls.agentToolListing).coerceAtLeast(0),
                        enabled = !busy,
                    ) { idx ->
                        ServerAgentToolListing.entries.getOrNull(idx)?.let { choice ->
                            controller.updateServerControls(connectedEnv.id, ServerControlsPatch(agentToolListing = choice))
                        }
                    }
                }
            }

            SettingsRoute.MAINTENANCE -> {
                item(key = "maintenance") {
                    ServerCardSection("Maintenance") {
                        ServerToggleRow(
                            label = "Keep awake while agents work",
                            subtitle = "Prevent idle sleep during active runs on the selected server.",
                            checked = controls.keepAwake,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(keepAwake = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Automatic server updates",
                            subtitle = "Install new releases from this server's channel while no threads are running.",
                            checked = controls.automaticServerUpdates,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(automaticServerUpdates = it)) }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Share usage data",
                            subtitle = "Send provider, model, duration, and token counts. Never prompts, responses, code, or credentials.",
                            checked = controls.shareUsageData,
                            enabled = !busy,
                        ) { controller.updateServerControls(connectedEnv.id, ServerControlsPatch(shareUsageData = it)) }
                    }
                }
            }

            else -> Unit
        }
    }
}

@Composable
private fun ComputerUseSection(
    environmentId: String,
    controls: SettingsServerControls,
    readiness: ServerControlsComputerUseReadiness?,
    busy: Boolean,
    controller: SettingsBeta16Controller,
) {
    val colors = GoatTheme.colors
    var advancedExpanded by remember { mutableStateOf(false) }

    ServerCardSection("Computer use") {
        ServerToggleRow(
            label = "Computer use",
            subtitle = "Allow agents to see and use apps on this computer. A Mac also needs Accessibility and Screen Recording granted on that Mac.",
            checked = controls.enableCua,
            enabled = !busy,
        ) { enabled ->
            controller.updateServerControls(environmentId, ServerControlsPatch(enableCua = enabled))
        }

        // STRICTLY READ-ONLY Strict Input Guards row (PR #6859/#6753; RN SettingsServerControlsRouteScreen.tsx:660).
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(ServerControlsWireCodec.STRICT_INPUT_GUARDS_LABEL, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(ServerControlsWireCodec.STRICT_INPUT_GUARDS_DESCRIPTION, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            Text(
                text = ServerControlsWireCodec.strictInputGuardsDisplayValue(controls.cuaStrictInputGuards),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }

        readiness?.let { info ->
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(info.summary, style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                info.steps.forEach { step ->
                    Text("\u2022 $step", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (info.emergencyStopped) {
                        OutlinedButton(onClick = { controller.resumeComputerUse(environmentId) }, enabled = !busy) {
                            Text("Resume computer use")
                        }
                    } else {
                        OutlinedButton(onClick = { controller.stopComputerUse(environmentId) }, enabled = !busy) {
                            Text("Emergency stop")
                        }
                    }
                    TextButton(onClick = { controller.loadServerControls(environmentId) }, enabled = !busy) {
                        Text("Check permissions", color = colors.foreground)
                    }
                }
            }
        }

        if (controls.cuaAllowedApps.isNotEmpty()) {
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Allowed apps", style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                Text(controls.cuaAllowedApps.joinToString(", "), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                Text("Manage always-allowed apps on GOAT desktop.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
        }

        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable { advancedExpanded = !advancedExpanded }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Advanced", style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(if (advancedExpanded) "Hide" else "Show", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }

        if (advancedExpanded) {
            ServerControlsWireCodec.COMPUTER_USE_BUILT_IN_SKILLS.forEach { (skillName, label) ->
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                val isEnabled = skillName !in controls.disabledBuiltInSkills
                ServerToggleRow(
                    label = label,
                    subtitle = if (skillName == "computer-use") {
                        "Built in. Teaches agents to work one window at a time and hand private steps to you."
                    } else {
                        "Built in. Teaches agents to run bounded screen cells on attached targets."
                    },
                    checked = isEnabled,
                    enabled = !busy,
                ) { next ->
                    val updated = controls.disabledBuiltInSkills.toMutableSet().apply {
                        if (next) remove(skillName) else add(skillName)
                    }.sorted()
                    controller.updateServerControls(environmentId, ServerControlsPatch(disabledBuiltInSkills = updated))
                }
            }
        }
    }
}

@Composable
private fun BlockedBrowserHostsEditor(
    hosts: List<String>,
    enabled: Boolean,
    onChange: (List<String>) -> Unit,
) {
    val colors = GoatTheme.colors
    var draftHost by remember { mutableStateOf("") }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Blocked browser hosts", style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
        if (hosts.isEmpty()) {
            Text("No blocked hosts configured.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        } else {
            hosts.forEach { host ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(host, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, modifier = Modifier.weight(1f))
                    TextButton(onClick = { onChange(hosts.filterNot { it == host }) }, enabled = enabled) {
                        Text("Remove", color = colors.danger)
                    }
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = draftHost,
                onValueChange = { draftHost = it },
                placeholder = { Text("example.com") },
                singleLine = true,
                enabled = enabled,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(
                onClick = {
                    val trimmed = draftHost.trim()
                    if (trimmed.isNotEmpty() && trimmed !in hosts) {
                        onChange(hosts + trimmed)
                        draftHost = ""
                    }
                },
                enabled = enabled && draftHost.trim().isNotEmpty(),
            ) { Text("Add") }
        }
    }
}

@Composable
private fun ServerCardSection(title: String, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 8.dp))
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
    }
}

@Composable
private fun ServerToggleRow(
    label: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        Switch(checked = checked, onCheckedChange = onCheckedChange, enabled = enabled)
    }
}

@Composable
private fun ServerChoiceSection(
    title: String,
    options: List<Pair<String, String?>>,
    selectedIndex: Int,
    enabled: Boolean,
    onSelect: (Int) -> Unit,
) {
    val colors = GoatTheme.colors
    ServerCardSection(title) {
        Column(Modifier.selectableGroup()) {
            options.forEachIndexed { index, (label, description) ->
                if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                val isSelected = index == selectedIndex
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .selectable(selected = isSelected, enabled = enabled, role = Role.RadioButton) { onSelect(index) }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                        description?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
                    }
                    Icon(
                        imageVector = if (isSelected) Icons.Rounded.RadioButtonChecked else Icons.Rounded.RadioButtonUnchecked,
                        contentDescription = null,
                        tint = if (isSelected) colors.primary else colors.foregroundTertiary,
                    )
                }
            }
        }
    }
}
