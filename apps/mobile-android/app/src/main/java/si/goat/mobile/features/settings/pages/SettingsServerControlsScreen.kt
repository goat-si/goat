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
import androidx.compose.material3.Surface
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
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
import si.goat.mobile.features.settings.localizedSettingsText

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
            Text(localizedSettingsText("No connected computer"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(localizedSettingsText("Connect a paired computer to manage its server controls."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        return
    }

    LaunchedEffect(connectedEnv.id, route) {
        if (betaState.serverControlsEnvironmentId != connectedEnv.id || betaState.serverControls == null) {
            controller.loadServerControls(connectedEnv.id, includeSkills = route == SettingsRoute.AGENT_BEHAVIOR)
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
                    text = localizedSettingsText(err),
                    color = colors.danger,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }

        // update_settings refuses every one of these fields from a phone (crates/goat2-host-ws/src/ws/phone_policy.rs:656-710).
        item(key = "host-only-note") {
            Text(
                text = stringResource(R.string.b22_host_only_note),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 8.dp),
            )
        }

        when (route) {
            SettingsRoute.NEW_THREADS -> {
                item(key = "new-threads-desktop-managed") {
                    ServerCardSection("New threads") {
                        ServerReadOnlyRow(
                            label = "Default workspace",
                            value = controls.defaultWorkspace.label,
                            subtitle = "Changed on GOAT desktop or web.",
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Worktree submodules",
                            value = controls.worktreeSubmodules.label,
                            subtitle = "Changed on GOAT desktop or web.",
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Default permissions",
                            value = controls.defaultPermissions.label,
                            subtitle = "Changed on GOAT desktop or web.",
                        )
                    }
                }
            }

            SettingsRoute.SOURCE_CONTROL -> {
                item(key = "source-control") {
                    ServerCardSection("Source control") {
                        ServerToggleRow(
                            label = "Start worktrees from remote",
                            subtitle = "Uses the latest commit of the base branch's tracked remote branch when creating worktrees.",
                            checked = controls.newWorktreesStartFromOrigin,
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Remove agent credits when merging",
                            value = if (controls.removeAgentCredits) "On" else "Off",
                            subtitle = "Managed on GOAT desktop or web.",
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Automatically pull",
                            value = if (controls.automaticallyPull) "On" else "Off",
                            subtitle = "Managed on GOAT desktop or web.",
                        )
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
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerToggleRow(
                            label = "Agent browser access",
                            subtitle = "Allow agents to use the in-app preview browser.",
                            checked = controls.enableAgentBrowserAccess,
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        BlockedBrowserHostsList(controls.blockedBrowserHosts)
                        captureRedactionLabel(controls.browserCaptureRedaction)?.let { mode ->
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            ServerReadOnlyRow(
                                label = "Hide passwords and secrets in captures",
                                value = "",
                                subtitle = mode,
                            )
                        }
                    }
                }
                item(key = "response-streaming") {
                    ServerCardSection("Response streaming") {
                        ServerReadOnlyRow(
                            label = "Response streaming",
                            value = controls.responseStreaming.label,
                            subtitle = "Managed on GOAT desktop or web.",
                        )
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
                    )
                }
            }

            SettingsRoute.MAINTENANCE -> {
                item(key = "maintenance") {
                    ServerCardSection("Maintenance") {
                        ServerReadOnlyRow(
                            label = "Keep awake while agents work",
                            value = if (controls.keepAwake) "On" else "Off",
                            subtitle = "Managed on GOAT desktop.",
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Automatic server updates",
                            value = if (controls.automaticServerUpdates) "On" else "Off",
                            subtitle = "Managed on GOAT desktop.",
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        ServerReadOnlyRow(
                            label = "Share usage data",
                            value = if (controls.shareUsageData) "On" else "Off",
                            subtitle = "Managed on GOAT desktop or web.",
                        )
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
        )

        // STRICTLY READ-ONLY Strict Input Guards row (PR #6859/#6753; RN SettingsServerControlsRouteScreen.tsx:660).
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(localizedSettingsText(ServerControlsWireCodec.STRICT_INPUT_GUARDS_LABEL), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(localizedSettingsText(ServerControlsWireCodec.STRICT_INPUT_GUARDS_DESCRIPTION), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            Text(
                text = localizedSettingsText(ServerControlsWireCodec.strictInputGuardsDisplayValue(controls.cuaStrictInputGuards)),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }

        readiness?.let { info ->
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(localizedSettingsText(info.summary), style = MaterialTheme.typography.bodySmall, color = colors.foreground)
                info.steps.forEach { step ->
                    Text("\u2022 ${localizedSettingsText(step)}", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (info.emergencyStopped) {
                        Text(
                            localizedSettingsText("Emergency stop is active. Resume Computer Use on GOAT desktop."),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        OutlinedButton(onClick = { controller.stopComputerUse(environmentId) }, enabled = !busy) {
                            Text(localizedSettingsText("Emergency stop"))
                        }
                    }
                    TextButton(onClick = { controller.loadServerControls(environmentId, includeSkills = true) }, enabled = !busy) {
                        Text(localizedSettingsText("Check permissions"), color = colors.foreground)
                    }
                }
            }
        }

        if (controls.cuaAllowedApps.isNotEmpty()) {
            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
            Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(localizedSettingsText("Allowed apps"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                Text(controls.cuaAllowedApps.joinToString(", "), style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                Text(localizedSettingsText("Manage always-allowed apps on GOAT desktop."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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
            Text(localizedSettingsText("Advanced"), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(localizedSettingsText(if (advancedExpanded) "Hide" else "Show"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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
                )
            }
        }
    }
}

/** The host's browser capture setting in words; null (no row) when the host has not reported one this app knows. */
internal fun captureRedactionLabel(mode: String?): String? = when (mode) {
    "all" -> "On every site"
    "skip-localhost" -> "On every site except localhost"
    "off" -> "Off"
    else -> null
}

@Composable
private fun BlockedBrowserHostsList(hosts: List<String>) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(localizedSettingsText("Blocked browser hosts"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
        if (hosts.isEmpty()) {
            Text(localizedSettingsText("No blocked hosts configured."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        } else {
            hosts.forEach { host -> Text(host, style = MaterialTheme.typography.bodyMedium, color = colors.foreground) }
        }
    }
}

@Composable
private fun ServerCardSection(title: String, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(localizedSettingsText(title), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 8.dp))
        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
    }
}

@Composable
private fun ServerReadOnlyRow(
    label: String,
    value: String,
    subtitle: String,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(localizedSettingsText(subtitle), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        Text(localizedSettingsText(value), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
    }
}

@Composable
private fun ServerToggleRow(
    label: String,
    subtitle: String,
    checked: Boolean,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(localizedSettingsText(subtitle), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        SettingsSwitch(checked = checked, onCheckedChange = null, enabled = false)
    }
}

@Composable
private fun ServerChoiceSection(
    title: String,
    options: List<Pair<String, String?>>,
    selectedIndex: Int,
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
                        .selectable(selected = isSelected, enabled = false, role = Role.RadioButton) {}
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                        description?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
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
