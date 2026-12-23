package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsBeta16Controller
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * `P1` Built-in & Global Skills viewer and toggle UI (iOS Build 17 `SettingsSkillsSection.swift`
 * & RN `BuiltInSkillsSettingsSection.tsx` parity).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsSkillsSection(
    environmentId: String,
    environmentLabel: String,
    controller: SettingsBeta16Controller,
) {
    val colors = GoatTheme.colors
    val state by controller.state.collectAsStateWithLifecycle()

    LaunchedEffect(environmentId, state.serverControlsLoading) {
        if (!state.serverControlsLoading && (state.skillsEnvironmentId != environmentId || !state.skillsLoaded)) {
            controller.loadSkills(environmentId)
        }
    }

    val filtered = controller.filteredSkills(state)
    val builtInCount = state.allSkills.count { it.isBuiltIn }
    val globalCount = state.allSkills.count { !it.isBuiltIn }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = localizedSettingsText("Built-in & global skills"),
                style = MaterialTheme.typography.labelLarge,
                color = colors.foregroundMuted,
            )
            TextButton(
                onClick = { controller.loadSkills(environmentId) },
                enabled = !state.skillsLoading,
            ) {
                Text(localizedSettingsText(if (state.skillsLoading) "Scanning\u2026" else "Rescan"), color = colors.foreground)
            }
        }

        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        SettingsSkillsScopeFilter.entries.forEach { filter ->
                            val count = when (filter) {
                                SettingsSkillsScopeFilter.ALL -> state.allSkills.size
                                SettingsSkillsScopeFilter.BUILT_IN -> builtInCount
                                SettingsSkillsScopeFilter.GLOBAL -> globalCount
                            }
                            FilterChip(
                                selected = state.skillsScopeFilter == filter,
                                onClick = { controller.setSkillsScopeFilter(filter) },
                                label = { Text("${localizedSettingsText(filter.label)} ($count)") },
                            )
                        }
                    }

                    OutlinedTextField(
                        value = state.skillsSearchQuery,
                        onValueChange = controller::setSkillsSearchQuery,
                        placeholder = { Text(localizedSettingsText("Filter skills on $environmentLabel")) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }

                if (state.globalSkillsDir.isNotBlank()) {
                    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    Text(
                        text = localizedSettingsText("Directory: ${state.globalSkillsDir}"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                }

                if (filtered.isEmpty()) {
                    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    Text(
                        text = localizedSettingsText(
                            if (state.skillsLoading) "Loading skills\u2026" else "No matching skills on $environmentLabel.",
                        ),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(16.dp),
                    )
                } else {
                    filtered.forEach { skill ->
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { controller.inspectSkill(skill) }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(skill.displayName, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                val scopeTag = localizedSettingsText(if (skill.isBuiltIn) "Built-in" else "Global")
                                val subtitle = if (skill.description.isNotBlank()) {
                                    "$scopeTag \u00b7 ${skill.description}"
                                } else {
                                    "$scopeTag \u00b7 \$${skill.name}"
                                }
                                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            }
                            SettingsSwitch(
                                checked = skill.enabled,
                                onCheckedChange = null,
                                enabled = false,
                            )
                        }
                    }
                }
            }
        }

        state.skillsError?.let { err ->
            Text(
                text = localizedSettingsText(err),
                color = colors.danger,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }

    state.inspectedSkill?.let { inspected ->
        AlertDialog(
            onDismissRequest = { controller.inspectSkill(null) },
            title = { Text(inspected.displayName) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = localizedSettingsText(
                            if (inspected.isBuiltIn) {
                                "Scope: Built-in (\u0024${inspected.name})"
                            } else {
                                "Scope: Global (\u0024${inspected.name})"
                            },
                        ),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                    if (inspected.description.isNotBlank()) {
                        Text(inspected.description, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                    }
                    inspected.path?.let { p ->
                        Text("${localizedSettingsText("Path")}: $p", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                    Text(
                        text = localizedSettingsText(if (inspected.enabled) "Status: Enabled" else "Status: Disabled"),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { controller.inspectSkill(null) }) { Text(localizedSettingsText("Close")) }
            },
            containerColor = colors.card,
        )
    }
}
