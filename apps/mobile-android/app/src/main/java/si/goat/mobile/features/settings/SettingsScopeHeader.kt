package si.goat.mobile.features.settings

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.pages.SettingsDecisionsModel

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
    SettingsScopeMenuButton(
        viewModel = viewModel,
        state = state,
        modifier = modifier,
    )
}

@Composable
internal fun SettingsScopeSubHeaderHint(route: SettingsRoute, state: SettingsSuiteUiState) {
    if (route != SettingsRoute.PROJECT_OVERVIEW) return
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    val hint = SettingsScopeHeader.projectOverviewHint(state.effectiveScope, snapshot) ?: return
    Text(
        text = hint,
        style = MaterialTheme.typography.bodySmall,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
    )
}
