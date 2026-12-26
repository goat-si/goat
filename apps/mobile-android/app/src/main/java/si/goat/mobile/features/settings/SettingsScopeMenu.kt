package si.goat.mobile.features.settings

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.features.pairing.pairing.EnvironmentMachineKind
import si.goat.mobile.features.pairing.flow.machineKindIcon
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.machines.MachineFormFactor
import si.goat.mobile.features.settings.machines.classifyMachineFormFactor
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource

/**
 * Pure presentation model and shared Material 3 menu for Settings scope filtering (environments and projects)
 * plus the hub's expandable app-bar search toggle state.
 *
 * RN truth:
 * - apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:140-191
 * - apps/mobile/src/components/ui/AppBar.android.tsx:33-44, 198-267
 * - apps/mobile/src/features/settings/SettingsRouteScreen.tsx:103-118
 */
enum class SettingsScopeMenuPanel { ROOT, ENVIRONMENTS, PROJECTS }

data class SettingsScopeEnvironmentEntry(
    val id: String,
    val label: String,
    val subtitle: String?,
    val machineKind: EnvironmentMachineKind,
    val checked: Boolean,
)

data class SettingsScopeProjectEntry(
    val key: String,
    val label: String,
    val checked: Boolean,
)

data class SettingsScopeMenuModel(
    val title: String,
    val active: Boolean,
    val environmentsSubmenuTitle: String,
    val allEnvironmentsLabel: String,
    val allEnvironmentsChecked: Boolean,
    val environments: List<SettingsScopeEnvironmentEntry>,
    val projectsSubmenuTitle: String,
    val allProjectsLabel: String,
    val allProjectsChecked: Boolean,
    val projects: List<SettingsScopeProjectEntry>,
)

object SettingsScopeMenu {
    const val ALL_ENVIRONMENTS_LABEL = "All connected environments"
    const val ALL_PROJECTS_LABEL = "All projects"

    fun openSubmenu(panel: SettingsScopeMenuPanel): SettingsScopeMenuPanel = panel

    fun navigateBack(panel: SettingsScopeMenuPanel): SettingsScopeMenuPanel = SettingsScopeMenuPanel.ROOT
}

data class SettingsHubSearchBarState(
    val expanded: Boolean = false,
    val query: String = "",
) {
    val isSearching: Boolean get() = SettingsHubSearchBar.isSearching(expanded, query)
}

object SettingsHubSearchBar {
    const val SEARCH_A11Y = "Search settings"
    const val CLOSE_A11Y = "Close search"

    fun isSearching(expanded: Boolean, query: String): Boolean = expanded || query.isNotEmpty()

    fun open(state: SettingsHubSearchBarState): SettingsHubSearchBarState =
        state.copy(expanded = true)

    fun updateQuery(state: SettingsHubSearchBarState, query: String): SettingsHubSearchBarState =
        state.copy(expanded = state.expanded || query.isNotEmpty(), query = query)

    fun close(state: SettingsHubSearchBarState): SettingsHubSearchBarState =
        SettingsHubSearchBarState(expanded = false, query = "")
}

fun settingsScopeMenu(state: SettingsSuiteUiState): SettingsScopeMenuModel =
    settingsScopeMenu(state.effectiveScope, state.visibleSnapshot)

fun settingsScopeMenu(
    scope: SettingsScope,
    snapshot: SettingsSuiteSnapshot?,
): SettingsScopeMenuModel {
    val environments = snapshot?.environments.orEmpty()
    val machineById = snapshot?.machines.orEmpty().associateBy { it.id }
    val allEnvIds = environments.map { it.id }.toSet()
    val selectedIds = scope.selectedEnvironmentIds
    val selectedCount = selectedIds?.count { it in allEnvIds }
    val projectGroups = snapshot?.projectGroups.orEmpty()
    return SettingsScopeMenuModel(
        title = SettingsScopeFilter.MENU_TITLE,
        active = SettingsScopeHeader.isFilterActive(scope),
        environmentsSubmenuTitle = SettingsScopeFilter.environmentsActionTitle(selectedCount, allEnvIds.size),
        allEnvironmentsLabel = SettingsScopeMenu.ALL_ENVIRONMENTS_LABEL,
        allEnvironmentsChecked = selectedIds == null,
        environments = environments.map { env ->
            val machine = machineById[env.id]
            SettingsScopeEnvironmentEntry(
                id = env.id,
                label = env.label,
                subtitle = (env.displayUrl ?: machine?.displayUrl)?.trim()?.takeIf { it.isNotEmpty() },
                machineKind = resolveScopeEnvironmentMachineKind(env, machine),
                checked = selectedIds == null || env.id in selectedIds,
            )
        },
        projectsSubmenuTitle = SettingsScopeFilter.projectTitle(scope.selectedProjectKey, projectGroups),
        allProjectsLabel = SettingsScopeMenu.ALL_PROJECTS_LABEL,
        allProjectsChecked = scope.selectedProjectKey == null,
        projects = projectGroups.map { group ->
            SettingsScopeProjectEntry(
                key = group.key,
                label = SettingsScopeFilter.projectTitle(group.key, projectGroups),
                checked = scope.selectedProjectKey == group.key,
            )
        },
    )
}

internal fun resolveScopeEnvironmentMachineKind(
    environment: SettingsEnvironment,
    machine: SettingsMachine? = null,
): EnvironmentMachineKind {
    when (machine?.machineKind?.trim()?.lowercase(Locale.ROOT).orEmpty()) {
        "mac-studio", "mac_studio", "studio" -> return EnvironmentMachineKind.MAC_STUDIO
        "mac-mini", "mac_mini", "mini" -> return EnvironmentMachineKind.MAC_MINI
        "laptop" -> return EnvironmentMachineKind.LAPTOP
        "desktop", "imac", "workstation" -> return EnvironmentMachineKind.DESKTOP
        "cloud", "vm" -> return EnvironmentMachineKind.CLOUD
        "linux", "wsl" -> return EnvironmentMachineKind.LINUX
        "server" -> return EnvironmentMachineKind.SERVER
    }
    val label = environment.label.trim().lowercase(Locale.ROOT)
    if (label.contains("mac studio") || label.contains("studio mac")) return EnvironmentMachineKind.MAC_STUDIO
    if (label.contains("mac mini")) return EnvironmentMachineKind.MAC_MINI
    if (label.contains("cloud")) return EnvironmentMachineKind.CLOUD
    val platform = environment.platform?.trim()?.lowercase(Locale.ROOT).orEmpty()
    if (platform == "linux" || platform == "wsl") return EnvironmentMachineKind.LINUX
    return when (classifyMachineFormFactor(environment.label, machine?.machineKind)) {
        MachineFormFactor.LAPTOP -> EnvironmentMachineKind.LAPTOP
        MachineFormFactor.DESKTOP -> EnvironmentMachineKind.DESKTOP
        MachineFormFactor.SERVER -> EnvironmentMachineKind.SERVER
        MachineFormFactor.UNKNOWN -> when (platform) {
            "macos", "darwin", "windows", "win32" -> EnvironmentMachineKind.DESKTOP
            else -> EnvironmentMachineKind.SERVER
        }
    }
}

private val ScopeMenuMinWidth = 220.dp
private val ScopeMenuIconSize = 20.dp

/**
 * Shared scope filter button and nested Material 3 menu used by both [SettingsHubScreen] and
 * [SettingsScopeHeaderButton] on scoped Settings sub-pages.
 */
@Composable
internal fun SettingsScopeMenuButton(
    viewModel: SettingsSuiteViewModel,
    state: SettingsSuiteUiState,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val model = settingsScopeMenu(state)
    var expanded by remember { mutableStateOf(false) }
    var panel by remember { mutableStateOf(SettingsScopeMenuPanel.ROOT) }
    val dismiss = {
        expanded = false
        panel = SettingsScopeMenuPanel.ROOT
    }

    Box(modifier) {
        IconButton(
            onClick = {
                panel = SettingsScopeMenuPanel.ROOT
                expanded = true
            },
            modifier = Modifier.sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget),
        ) {
            Icon(
                imageVector = Icons.Outlined.FilterList,
                contentDescription = localizedSettingsText(SettingsScopeFilter.A11Y),
                tint = colors.foreground,
            )
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = dismiss,
            modifier = Modifier.widthIn(min = ScopeMenuMinWidth),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            containerColor = colors.card,
            tonalElevation = 0.dp,
            shadowElevation = 8.dp,
        ) {
            when (panel) {
                SettingsScopeMenuPanel.ROOT -> ScopeRootPanel(
                    model = model,
                    onOpenEnvironments = { panel = SettingsScopeMenu.openSubmenu(SettingsScopeMenuPanel.ENVIRONMENTS) },
                    onOpenProjects = { panel = SettingsScopeMenu.openSubmenu(SettingsScopeMenuPanel.PROJECTS) },
                )
                SettingsScopeMenuPanel.ENVIRONMENTS -> ScopeEnvironmentsPanel(
                    model = model,
                    onBack = { panel = SettingsScopeMenu.navigateBack(panel) },
                    onSelectAll = {
                        viewModel.setScope(state.effectiveScope.copy(selectedEnvironmentIds = null))
                        dismiss()
                    },
                    onToggleEnvironment = { envId ->
                        val allIds = model.environments.map { it.id }.toSet()
                        val selected = state.effectiveScope.selectedEnvironmentIds ?: allIds
                        val next = if (envId in selected) selected - envId else selected + envId
                        viewModel.setScope(SettingsScopeFilter.select(state.effectiveScope, next, allIds))
                        dismiss()
                    },
                )
                SettingsScopeMenuPanel.PROJECTS -> ScopeProjectsPanel(
                    model = model,
                    onBack = { panel = SettingsScopeMenu.navigateBack(panel) },
                    onSelectAll = {
                        viewModel.setScope(state.effectiveScope.copy(selectedProjectKey = null))
                        dismiss()
                    },
                    onSelectProject = { key ->
                        viewModel.setScope(state.effectiveScope.copy(selectedProjectKey = key))
                        dismiss()
                    },
                )
            }
        }
    }
}

@Composable
private fun ScopeRootPanel(
    model: SettingsScopeMenuModel,
    onOpenEnvironments: () -> Unit,
    onOpenProjects: () -> Unit,
) {
    val colors = GoatTheme.colors
    Text(
        text = localizedSettingsText(model.title),
        style = MaterialTheme.typography.labelMedium,
        color = colors.foregroundMuted,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .semantics { heading() },
    )
    ScopeSubmenuEntryRow(label = localizedSettingsText(model.environmentsSubmenuTitle), onClick = onOpenEnvironments)
    ScopeSubmenuEntryRow(label = localizedSettingsText(model.projectsSubmenuTitle), onClick = onOpenProjects)
}

@Composable
private fun ScopeEnvironmentsPanel(
    model: SettingsScopeMenuModel,
    onBack: () -> Unit,
    onSelectAll: () -> Unit,
    onToggleEnvironment: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    ScopeSubmenuBackRow(title = localizedSettingsText(model.environmentsSubmenuTitle), onClick = onBack)
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    ScopeCheckableRow(
        title = localizedSettingsText(model.allEnvironmentsLabel),
        subtitle = null,
        checked = model.allEnvironmentsChecked,
        leadingIcon = null,
        onClick = onSelectAll,
    )
    model.environments.forEach { entry ->
        ScopeCheckableRow(
            title = entry.label,
            subtitle = entry.subtitle,
            checked = entry.checked,
            leadingIcon = {
                Icon(
                    imageVector = machineKindIcon(entry.machineKind),
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(ScopeMenuIconSize),
                )
            },
            onClick = { onToggleEnvironment(entry.id) },
        )
    }
}

@Composable
private fun ScopeProjectsPanel(
    model: SettingsScopeMenuModel,
    onBack: () -> Unit,
    onSelectAll: () -> Unit,
    onSelectProject: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    ScopeSubmenuBackRow(title = localizedSettingsText(model.projectsSubmenuTitle), onClick = onBack)
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    ScopeCheckableRow(
        title = localizedSettingsText(model.allProjectsLabel),
        subtitle = null,
        checked = model.allProjectsChecked,
        leadingIcon = null,
        onClick = onSelectAll,
    )
    model.projects.forEach { entry ->
        ScopeCheckableRow(
            title = entry.label,
            subtitle = null,
            checked = entry.checked,
            leadingIcon = null,
            onClick = { onSelectProject(entry.key) },
        )
    }
}

@Composable
private fun ScopeSubmenuEntryRow(label: String, onClick: () -> Unit) {
    val submenu = localizedSettingsText("Submenu")
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        onClick = onClick,
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { stateDescription = submenu },
        trailingIcon = {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(ScopeMenuIconSize),
            )
        },
        colors = MenuDefaults.itemColors(
            textColor = colors.foreground,
            trailingIconColor = colors.foregroundMuted,
        ),
    )
}

@Composable
private fun ScopeSubmenuBackRow(title: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        },
        onClick = onClick,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        leadingIcon = {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = stringResource(R.string.settings_suite_back),
                tint = colors.foreground,
                modifier = Modifier.size(ScopeMenuIconSize),
            )
        },
        colors = MenuDefaults.itemColors(
            textColor = colors.foreground,
            leadingIconColor = colors.foreground,
        ),
    )
}

@Composable
private fun ScopeCheckableRow(
    title: String,
    subtitle: String?,
    checked: Boolean,
    leadingIcon: (@Composable () -> Unit)?,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Column {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (subtitle != null) {
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        onClick = onClick,
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { selected = checked },
        leadingIcon = leadingIcon,
        trailingIcon = if (checked) {
            {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(ScopeMenuIconSize),
                )
            }
        } else {
            null
        },
        colors = MenuDefaults.itemColors(
            textColor = colors.foreground,
            leadingIconColor = colors.foregroundMuted,
            trailingIconColor = colors.foreground,
        ),
    )
}
