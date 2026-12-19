package si.goat.mobile.features.settingssuite

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.GoatCoreClient

/**
 * The environment and project scope chosen in the Settings header (RN SettingsEnvironmentFilterHeader), shared
 * with the Settings pages lane 12G draws (Project overview, Decision inbox) so every page shows the same
 * machines and project (pass-8 N9-305). The scope lives in the activity-scoped Settings view model.
 */
class SettingsScopeController internal constructor(private val viewModel: SettingsSuiteViewModel) {
    /** The scope now, after dropping a project or machine that no longer exists. */
    val current: SettingsScope get() = viewModel.uiState.value.effectiveScope

    /** Every change of the scope, starting with the current one. */
    val scope: Flow<SettingsScope> = viewModel.uiState.map { it.effectiveScope }.distinctUntilChanged()

    /** The selected project key, or null for all projects. */
    val selectedProjectKey: String? get() = current.selectedProjectKey

    /** The selected machines, or null for all connected machines. */
    val selectedEnvironmentIds: Set<String>? get() = current.selectedEnvironmentIds

    fun setScope(scope: SettingsScope) = viewModel.setScope(scope)

    /** Clears the project choice, for example after the selected project is removed. */
    fun clearProject() = viewModel.setScope(viewModel.uiState.value.scope.copy(selectedProjectKey = null))
}

/** The Settings scope of the running core client, for screens outside this package. */
@Composable
fun rememberSettingsScopeController(coreClient: GoatCoreClient): SettingsScopeController {
    val viewModel = rememberSettingsSuiteViewModel(coreClient)
    return remember(viewModel) { SettingsScopeController(viewModel) }
}

/** The controller of a Settings view model (tests and in-package screens). */
fun SettingsSuiteViewModel.scopeController(): SettingsScopeController = SettingsScopeController(this)
