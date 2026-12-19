package si.goat.mobile.features.cloudprojects

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.InternalComposeApi
import androidx.compose.runtime.currentComposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private enum class OverviewFilterSubmenu { ROOT, ENVIRONMENTS, PROJECTS }

/**
 * Reads [LocalGoatNavigator] when composed inside `GoatNavigationHost`, or returns `null` when
 * rendered standalone in unit tests/previews without a host.
 */
@OptIn(InternalComposeApi::class)
@Composable
internal fun currentGoatNavigatorOrNull(): GoatNavigator? {
    val locals = currentComposer.currentCompositionLocalMap
    return runCatching { locals[LocalGoatNavigator] }.getOrNull()
}

/**
 * Settings page app bar for `SettingsProjectOverview`: Back button, "Project overview" title, and
 * Android environment/project scope filter menu. Matches the app bar convention of
 * `SettingsDecisionInbox` (`DecisionHistoryScreen.kt:78-97,139-269`).
 *
 * RN truth:
 * - `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:94-98`
 * - `apps/mobile/src/features/settings/components/SettingsScreen.tsx:82-98`
 * - `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229`
 */
@Composable
internal fun ProjectOverviewTopBar(
    projects: List<ProjectGroup>,
    filter: ProjectOverviewFilterState,
    onBack: (() -> Unit)?,
    onSelectAllEnvironments: () -> Unit,
    onToggleEnvironment: (String) -> Unit,
    onSelectProject: (String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                    contentDescription = ProjectOverviewFilterLogic.BACK_LABEL,
                    tint = colors.foreground,
                )
            }
        }
        Text(
            text = ProjectOverviewFilterLogic.SCREEN_TITLE,
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .weight(1f)
                .padding(start = if (onBack != null) 4.dp else 12.dp)
                .semantics { heading() },
        )
        ProjectOverviewScopeFilter(
            projects = projects,
            filter = filter,
            onSelectAllEnvironments = onSelectAllEnvironments,
            onToggleEnvironment = onToggleEnvironment,
            onSelectProject = onSelectProject,
        )
    }
}

/**
 * Empty / no-project / no-checkout message matching RN `SettingsProjectOverviewRouteScreen.tsx:106-115`.
 */
@Composable
internal fun ProjectOverviewEmptyState(
    message: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = message,
        fontSize = 16.sp,
        color = GoatTheme.colors.foregroundMuted,
        modifier = modifier.padding(horizontal = 4.dp),
    )
}

/**
 * Recoverable error banner for failed or not-attached project overview loads, matching RN
 * `SettingsErrorNotice` (`apps/mobile/src/features/settings/components/SettingsStates.tsx:114-154`,
 * `SettingsProjectOverviewRouteScreen.tsx:214,279`, `settingsErrorCopy.ts:16-39`).
 */
@Composable
internal fun ProjectOverviewErrorState(
    message: String,
    loading: Boolean,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.danger, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Icon(
                imageVector = Icons.Outlined.ErrorOutline,
                contentDescription = null,
                tint = colors.danger,
                modifier = Modifier.size(18.dp).padding(top = 2.dp),
            )
            Text(
                text = message,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
                modifier = Modifier
                    .weight(1f)
                    .semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        Button(
            onClick = onRetry,
            enabled = !loading,
            shape = shape,
            modifier = Modifier
                .heightIn(min = 48.dp)
                .semantics { contentDescription = ProjectOverviewFilterLogic.RETRY_LABEL },
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.secondarySurface,
                contentColor = colors.foreground,
                disabledContainerColor = colors.secondarySurface,
                disabledContentColor = colors.foregroundMuted,
            ),
        ) {
            Text(ProjectOverviewFilterLogic.RETRY_LABEL, style = MaterialTheme.typography.labelMedium)
        }
    }
}

/**
 * Android Settings scope filter with Environments and Projects submenus and active icon state.
 *
 * RN truth: `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229`.
 */
@Composable
private fun ProjectOverviewScopeFilter(
    projects: List<ProjectGroup>,
    filter: ProjectOverviewFilterState,
    onSelectAllEnvironments: () -> Unit,
    onToggleEnvironment: (String) -> Unit,
    onSelectProject: (String?) -> Unit,
) {
    val colors = GoatTheme.colors
    var openMenu by remember { mutableStateOf<OverviewFilterSubmenu?>(null) }
    val active = ProjectOverviewFilterLogic.hasActiveFilter(filter)
    val environmentSummary = ProjectOverviewFilterLogic.environmentSummary(projects, filter)
    val selectedProjectLabel = ProjectOverviewFilterLogic.selectedProjectLabel(projects, filter)
    val availableEnvironments = ProjectOverviewFilterLogic.availableEnvironments(projects, filter.explicitEnvironments)
    val selectableProjects = ProjectOverviewFilterLogic.selectableProjectGroups(projects, filter)

    Box {
        IconButton(
            onClick = { openMenu = OverviewFilterSubmenu.ROOT },
            modifier = Modifier
                .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                .then(
                    if (active) Modifier.background(colors.primary.copy(alpha = 0.14f), CircleShape) else Modifier,
                )
                .semantics {
                    contentDescription = ProjectOverviewFilterLogic.FILTER_ACCESSIBILITY_LABEL
                    selected = active
                    stateDescription = if (active) "Active filter" else "All environments and projects"
                },
        ) {
            Icon(
                imageVector = if (active) Icons.Filled.FilterList else Icons.Outlined.FilterList,
                contentDescription = null,
                tint = if (active) colors.primary else colors.foreground,
            )
        }
        DropdownMenu(
            expanded = openMenu != null,
            onDismissRequest = { openMenu = null },
            containerColor = colors.card,
        ) {
            when (openMenu) {
                OverviewFilterSubmenu.ROOT -> {
                    Text(
                        text = ProjectOverviewFilterLogic.SCOPE_TITLE,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    DropdownMenuItem(
                        text = { Text(environmentSummary, color = colors.foreground) },
                        trailingIcon = {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                            )
                        },
                        onClick = { openMenu = OverviewFilterSubmenu.ENVIRONMENTS },
                    )
                    DropdownMenuItem(
                        text = { Text(selectedProjectLabel, color = colors.foreground) },
                        trailingIcon = {
                            Icon(
                                imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                            )
                        },
                        onClick = { openMenu = OverviewFilterSubmenu.PROJECTS },
                    )
                }
                OverviewFilterSubmenu.ENVIRONMENTS -> {
                    OverviewSubmenuBackItem(title = environmentSummary) { openMenu = OverviewFilterSubmenu.ROOT }
                    OverviewFilterCheckItem(
                        label = ProjectOverviewFilterLogic.ALL_CONNECTED_ENVIRONMENTS_LABEL,
                        checked = filter.selectedEnvironmentIds == null,
                    ) {
                        openMenu = null
                        onSelectAllEnvironments()
                    }
                    availableEnvironments.forEach { env ->
                        OverviewFilterCheckItem(
                            label = env.label,
                            subtitle = env.displayUrl,
                            checked = filter.selectedEnvironmentIds == null || env.environmentId in filter.selectedEnvironmentIds,
                        ) {
                            openMenu = null
                            onToggleEnvironment(env.environmentId)
                        }
                    }
                }
                OverviewFilterSubmenu.PROJECTS -> {
                    OverviewSubmenuBackItem(title = selectedProjectLabel) { openMenu = OverviewFilterSubmenu.ROOT }
                    OverviewFilterCheckItem(
                        label = ProjectOverviewFilterLogic.ALL_PROJECTS_LABEL,
                        checked = filter.selectedProjectKey == null,
                    ) {
                        openMenu = null
                        onSelectProject(null)
                    }
                    selectableProjects.forEach { group ->
                        OverviewFilterCheckItem(
                            label = ProjectOverviewFilterLogic.projectMenuLabel(group),
                            checked = filter.selectedProjectKey == group.id,
                        ) {
                            openMenu = null
                            onSelectProject(group.id)
                        }
                    }
                }
                null -> Unit
            }
        }
    }
}

@Composable
private fun OverviewSubmenuBackItem(title: String, onBack: () -> Unit) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = { Text(title, color = colors.foregroundMuted, style = MaterialTheme.typography.labelLarge) },
        leadingIcon = {
            Icon(
                imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                contentDescription = ProjectOverviewFilterLogic.BACK_LABEL,
                tint = colors.foregroundMuted,
            )
        },
        onClick = onBack,
    )
}

@Composable
private fun OverviewFilterCheckItem(
    label: String,
    checked: Boolean,
    subtitle: String? = null,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            if (subtitle.isNullOrBlank()) {
                Text(label, color = colors.foreground)
            } else {
                Column {
                    Text(label, color = colors.foreground)
                    Text(subtitle, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        trailingIcon = {
            if (checked) {
                Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground)
            }
        },
        modifier = Modifier.semantics { selected = checked },
        onClick = onClick,
    )
}
