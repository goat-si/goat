package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material.icons.rounded.RadioButtonChecked
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.target
import si.goat.mobile.features.settings.account.SettingsAccountScreen
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.machines.SettingsHubNodesScreen
import si.goat.mobile.features.settings.machines.SettingsMachinesScreen
import si.goat.mobile.features.settings.notifications.SettingsNotificationsPlatform
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.localizedSettingsFacts
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.snapshotFor

@Composable
internal fun SettingsPageContent(page: SettingsPage, viewModel: SettingsSuiteViewModel, actions: SettingsActions, onLocalAlerts: LocalNotifications? = null, routeEnvironmentId: String? = null) {
    if (page.route == SettingsRoute.ACCOUNT) {
        SettingsAccountScreen(viewModel = viewModel, actions = actions)
        return
    }
    if (page.route == SettingsRoute.PAIRED_HOSTS) {
        SettingsMachinesScreen(viewModel = viewModel, actions = actions)
        return
    }
    if (page.route == SettingsRoute.HUB_DEVICES) {
        SettingsHubNodesScreen(viewModel = viewModel, actions = actions)
        return
    }
    if (page.route == SettingsRoute.APPEARANCE) {
        SettingsAppearanceScreen(viewModel = viewModel)
        return
    }
    val uiState by viewModel.uiState.collectAsStateWithLifecycle()
    val loadedSnapshot = uiState.snapshotFor(page.route)
    if (page.route == SettingsRoute.MICROPHONE && loadedSnapshot != null) {
        SettingsMicrophoneScreen(page = page, snapshot = loadedSnapshot, viewModel = viewModel, actions = actions)
        return
    }
    if (page.route in setOf(
            SettingsRoute.NEW_THREADS,
            SettingsRoute.SOURCE_CONTROL,
            SettingsRoute.AGENT_BEHAVIOR,
            SettingsRoute.MAINTENANCE,
        ) && loadedSnapshot != null
    ) {
        SettingsServerControlsScreen(
            route = page.route,
            snapshot = loadedSnapshot,
            viewModel = viewModel,
            routeEnvironmentId = routeEnvironmentId,
        )
        return
    }
    val colors = GoatTheme.colors
    LazyColumn(contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp), verticalArrangement = Arrangement.spacedBy(20.dp)) {
        if (shouldShowEmptyState(page)) item {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                page.emptyTitle?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.titleMedium, color = colors.foreground) }
                page.emptyDetail?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
            }
        }
        renderedSections(page, actions).forEachIndexed { sectionIndex, (section, controls) ->
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    section.title?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 8.dp)) }
                    section.error?.let {
                        Text(
                            localizedSettingsText(it),
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                        )
                    }
                    if (controls.isNotEmpty()) {
                        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
                            Column { controls.forEachIndexed { index, control ->
                                if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                                SettingsControlRow(control, section.title, viewModel, actions, onLocalAlerts)
                            } }
                        }
                    }
                    section.footer?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
                }
            }
            // Mount host-synced Favorite models section right after "New threads" (PR #6344, matching iOS SettingsThreadBehaviorPage).
            if (page.route == SettingsRoute.THREAD_BEHAVIOR && sectionIndex == 0) {
                item(key = "settings-model-favorites") {
                    SettingsModelFavoritesSection(
                        controller = viewModel.modelFavorites,
                        scope = uiState.effectiveScope,
                    )
                }
            }
        }
    }
}

/**
 * Renders [SettingsPage.emptyTitle] / [SettingsPage.emptyDetail] whenever the page supplies them and carries
 * no data rows, even when filter toggles or standalone action sections are present (N3-03; RN
 * SettingsEnvironmentsRouteScreen.tsx:145-156, SettingsDecisionInboxRouteScreen.tsx:170,
 * SettingsHubNodesRouteScreen.tsx:439-445).
 */
internal fun shouldShowEmptyState(page: SettingsPage): Boolean {
    if (page.emptyTitle == null && page.emptyDetail == null) return false
    val hasDataRows = page.sections.any { section ->
        section.controls.any { control ->
            control is SettingsControl.Info ||
                control is SettingsControl.Navigate ||
                control is SettingsControl.Choice ||
                control is SettingsControl.Stepper
        }
    }
    return !hasDataRows
}

/**
 * The sections a page draws, each with its visible controls. A section whose controls are all hidden (an action
 * whose screen is not registered, or no rows at all) and that has no footer is dropped with its title, so no
 * blank card or orphan heading is left under the empty state (N5-308; RN renders nothing for those sections,
 * SettingsHubNodesRouteScreen.tsx:443, SettingsScheduledTasksRouteScreen.tsx:312).
 */
internal fun renderedSections(
    page: SettingsPage,
    actions: SettingsActions,
): List<Pair<SettingsPageSection, List<SettingsControl>>> = page.sections.mapNotNull { section ->
    val controls = visibleControls(section, actions)
    if (controls.isEmpty() && section.footer == null) null else section to controls
}

internal fun resolveExternalTarget(effect: SettingsActionEffect.External): SettingsTarget? = when {
    effect.key.startsWith(ENVIRONMENT_DETAIL_EXTERNAL_PREFIX) -> {
        val id = effect.key.removePrefix(ENVIRONMENT_DETAIL_EXTERNAL_PREFIX)
        if (id.isBlank()) null else SettingsTarget.EnvironmentDetail(id)
    }
    else -> effect.target()
}

internal fun visibleControls(section: SettingsPageSection, actions: SettingsActions): List<SettingsControl> =
    section.controls.filter { control ->
        when (control) {
            is SettingsControl.Action -> {
                val target = when (val effect = control.effect) {
                    is SettingsActionEffect.Navigate -> SettingsTarget.Page(effect.route)
                    is SettingsActionEffect.External -> resolveExternalTarget(effect)
                    else -> null
                }
                val leaves = control.effect is SettingsActionEffect.Navigate || control.effect is SettingsActionEffect.External
                if (!leaves) true else target != null && actions.canOpen(target)
            }
            is SettingsControl.Navigate -> actions.canOpen(SettingsTarget.Page(control.route))
            else -> true
        }
    }

internal const val ENVIRONMENT_DETAIL_EXTERNAL_PREFIX = "environment:"

@Composable
internal fun SettingsControlRowBridge(control: SettingsControl, sectionTitle: String?, vm: SettingsSuiteViewModel, actions: SettingsActions) =
    SettingsControlRow(control, sectionTitle, vm, actions, null)

@Composable
private fun SettingsControlRow(control: SettingsControl, sectionTitle: String?, vm: SettingsSuiteViewModel, actions: SettingsActions, onLocalAlerts: LocalNotifications?) {
    val colors = GoatTheme.colors
    val row = Modifier.fillMaxWidth().heightIn(min = 54.dp)
    when (control) {
        is SettingsControl.Toggle -> Row(row.toggleable(control.checked, enabled = control.enabled, role = Role.Switch) { if (control.id == SettingsControlIds.NOTIFICATIONS_BOT_ALERTS && onLocalAlerts != null) onLocalAlerts.toggle(it) else vm.apply(SettingsMutation.Toggle(control.id, it)) }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, control.subtitle, Modifier.weight(1f)); SettingsSwitch(checked = control.checked, onCheckedChange = null, enabled = control.enabled)
        }
        is SettingsControl.Choice -> Column(Modifier.selectableGroup()) {
            val suppressDuplicateHeader = control.label == sectionTitle || control.id == SettingsControlIds.NOTIFICATIONS_QUIET_PRESET
            if (control.label.isNotBlank() && !suppressDuplicateHeader) {
                ControlLabel(control.label, control.subtitle, Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
            }
            control.options.forEachIndexed { index, option ->
                if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                val description = control.optionDescriptions.getOrNull(index)
                val isSelected = index == control.selectedIndex
                Row(
                    modifier = row.alpha(if (control.enabled) 1f else 0.45f)
                        .background(if (isSelected) colors.secondarySurface.copy(alpha = 0.55f) else Color.Transparent)
                        .selectable(isSelected, enabled = control.enabled, role = Role.RadioButton) { vm.apply(SettingsMutation.Choose(control.id, index)) }
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(localizedSettingsText(option), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                        description?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
                    }
                    Icon(
                        imageVector = if (isSelected) Icons.Rounded.RadioButtonChecked else Icons.Rounded.RadioButtonUnchecked,
                        contentDescription = null,
                        tint = if (isSelected) colors.primary else colors.foregroundTertiary,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
        is SettingsControl.Action -> {
            val context = LocalContext.current
            val target = when (val effect = control.effect) {
                is SettingsActionEffect.Navigate -> SettingsTarget.Page(effect.route)
                is SettingsActionEffect.External -> resolveExternalTarget(effect)
                else -> null
            }
            // A control that leads to an unregistered screen is not shown (rule c); an unknown external key neither.
            val leaves = control.effect is SettingsActionEffect.Navigate || control.effect is SettingsActionEffect.External
            if (!leaves || (target != null && actions.canOpen(target))) {
                Row(row.alpha(if (control.enabled) 1f else 0.45f).clickable(enabled = control.enabled) {
                    when (val effect = control.effect) {
                        SettingsActionEffect.Mutate -> if (control.id == SettingsControlIds.NOTIFICATIONS_SEND_TEST && onLocalAlerts != null) {
                            onLocalAlerts.sendTest()
                        } else vm.apply(SettingsMutation.Act(control.id))
                        is SettingsActionEffect.Confirm -> vm.request(effect.confirmation)
                        is SettingsActionEffect.Navigate, is SettingsActionEffect.External -> target?.let(actions.open)
                        SettingsActionEffect.OpenSystemNotificationSettings ->
                            SettingsNotificationsPlatform.openSystemNotificationSettings(context)
                    }
                }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) { ControlLabel(control.label, control.subtitle, Modifier.weight(1f), control.destructive, control.labelIsName) }
            }
        }
        is SettingsControl.Info -> Row(row.padding(16.dp), verticalAlignment = Alignment.CenterVertically) { ControlLabel(control.label, control.subtitle, Modifier.weight(1f), isName = control.labelIsName, quoted = control.quoted); Text(localizedSettingsFacts(control.value), color = colors.foregroundMuted) }
        is SettingsControl.Navigate -> if (actions.canOpen(SettingsTarget.Page(control.route))) Row(row.clickable { actions.open(SettingsTarget.Page(control.route)) }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, control.value, Modifier.weight(1f)); Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
        }
        is SettingsControl.Stepper -> Row(row.padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, null, Modifier.weight(1f))
            IconButton(onClick = { vm.apply(SettingsMutation.Step(control.id, control.value - 1)) }, enabled = control.enabled && control.value > control.range.first) { Icon(Icons.Rounded.Remove, contentDescription = localizedSettingsText("Decrease ${localizedSettingsText(control.label)}")) }
            Text(control.value.toString(), color = colors.foreground)
            IconButton(onClick = { vm.apply(SettingsMutation.Step(control.id, control.value + 1)) }, enabled = control.enabled && control.value < control.range.last) { Icon(Icons.Rounded.Add, contentDescription = localizedSettingsText("Increase ${localizedSettingsText(control.label)}")) }
        }
        is SettingsControl.TextInput -> {
            var draft by remember(control.id, control.value) { mutableStateOf(control.value) }
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text(localizedSettingsText(control.placeholder)) },
                    singleLine = true,
                    enabled = control.enabled,
                    modifier = Modifier.fillMaxWidth(),
                )
                TextButton(
                    onClick = { vm.apply(SettingsMutation.SubmitText(control.id, draft.trim())) },
                    enabled = control.enabled && draft.trim().isNotEmpty(),
                ) {
                    Text(localizedSettingsText(control.actionLabel), color = colors.foreground)
                }
            }
        }
    }
}

@Composable
private fun ControlLabel(label: String, subtitle: String?, modifier: Modifier = Modifier, destructive: Boolean = false, isName: Boolean = false, quoted: String? = null) {
    val colors = GoatTheme.colors
    Column(modifier.padding(vertical = 10.dp)) {
        Text(if (isName) label else localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = if (destructive) colors.danger else colors.foreground)
        subtitle?.let { Text(quoted.orEmpty() + localizedSettingsFacts(it.removePrefix(quoted.orEmpty())), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    }
}
