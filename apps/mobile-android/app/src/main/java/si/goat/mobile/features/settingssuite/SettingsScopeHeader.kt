package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Scope filter button and header hint for scoped Settings sub-pages.
 * RN truth:
 * - apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-224
 * - apps/mobile/src/features/settings/SettingsThreadsRouteScreen.tsx:45
 * - apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:97-115
 * - apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:72
 */
object SettingsScopeHeader {
    const val PROJECT_OVERVIEW_CHOOSE_HINT =
        "Choose a project with the filter above to manage its name, checkouts and removal."
    const val PROJECT_OVERVIEW_NO_CHECKOUT_HINT =
        "This project has no checkout on the selected connected environments. Change the filter above."

    val SCOPED_ROUTES: Set<SettingsRoute> = setOf(
        SettingsRoute.THREAD_BEHAVIOR,
        SettingsRoute.PROJECT_OVERVIEW,
        SettingsRoute.DECISION_INBOX,
    )

    fun isScopedRoute(route: SettingsRoute): Boolean = route in SCOPED_ROUTES

    fun isFilterActive(scope: SettingsScope): Boolean =
        scope.selectedEnvironmentIds != null || scope.selectedProjectKey != null

    /** RN SettingsProjectOverviewRouteScreen.tsx:106-115. */
    fun projectOverviewHint(scope: SettingsScope, snapshot: SettingsSuiteSnapshot): String? {
        val selectedProjectKey = scope.selectedProjectKey
        if (selectedProjectKey == null) {
            return if (snapshot.hubInputs.selectedProjectLabel == null) PROJECT_OVERVIEW_CHOOSE_HINT else null
        }
        val group = snapshot.projectGroups.firstOrNull { it.key == selectedProjectKey }
        val selectedConnected = SettingsDecisionsModel.selectedTargets(snapshot, scope)
        return if (group == null || selectedConnected.isEmpty()) PROJECT_OVERVIEW_NO_CHECKOUT_HINT else null
    }
}

@Composable
internal fun SettingsScopeHeaderButton(
    viewModel: SettingsSuiteViewModel,
    state: SettingsSuiteUiState,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val active = SettingsScopeHeader.isFilterActive(state.scope)
    Box(modifier) {
        IconButton(onClick = { expanded = true }) {
            Icon(
                Icons.Outlined.FilterList,
                contentDescription = SettingsScopeFilter.A11Y,
                tint = if (active) colors.foreground else colors.foregroundMuted,
            )
        }
        val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            Text(
                SettingsScopeFilter.MENU_TITLE,
                Modifier.padding(16.dp),
                style = MaterialTheme.typography.labelLarge,
            )
            if (snapshot != null) {
                val ids = snapshot.environments.map { it.id }.toSet()
                Text(
                    SettingsScopeFilter.environmentsActionTitle(state.scope.selectedEnvironmentIds?.size, ids.size),
                    Modifier.padding(horizontal = 16.dp),
                    style = MaterialTheme.typography.labelLarge,
                )
                DropdownMenuItem(
                    text = { Text("All connected environments") },
                    onClick = { viewModel.setScope(state.scope.copy(selectedEnvironmentIds = null)) },
                )
                snapshot.environments.forEach { env ->
                    val selected = state.scope.selectedEnvironmentIds ?: ids
                    DropdownMenuItem(
                        text = { Text((if (env.id in selected) "✓ " else "") + env.label) },
                        onClick = {
                            val next = if (env.id in selected) selected - env.id else selected + env.id
                            viewModel.setScope(SettingsScopeFilter.select(state.scope, next, ids))
                        },
                    )
                }
                Text(
                    SettingsScopeFilter.projectTitle(state.scope.selectedProjectKey, snapshot.projectGroups),
                    Modifier.padding(16.dp),
                    style = MaterialTheme.typography.labelLarge,
                )
                DropdownMenuItem(
                    text = { Text("All projects") },
                    onClick = {
                        viewModel.setScope(state.scope.copy(selectedProjectKey = null))
                        expanded = false
                    },
                )
                snapshot.projectGroups.forEach { project ->
                    DropdownMenuItem(
                        text = { Text(SettingsScopeFilter.projectTitle(project.key, snapshot.projectGroups)) },
                        onClick = {
                            viewModel.setScope(state.scope.copy(selectedProjectKey = project.key))
                            expanded = false
                        },
                    )
                }
            }
        }
    }
}

@Composable
internal fun SettingsScopeSubHeaderHint(route: SettingsRoute, state: SettingsSuiteUiState) {
    if (route != SettingsRoute.PROJECT_OVERVIEW) return
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val hint = SettingsScopeHeader.projectOverviewHint(state.scope, snapshot) ?: return
    Text(
        text = hint,
        style = MaterialTheme.typography.bodySmall,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
    )
}
