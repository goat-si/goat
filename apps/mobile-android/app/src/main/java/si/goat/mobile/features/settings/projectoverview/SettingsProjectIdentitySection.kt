package si.goat.mobile.features.settings.projectoverview

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Inventory2
import androidx.compose.material.icons.outlined.Layers
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.pages.SettingsProjectCheckout

/**
 * The host-backed cards of Settings > Project overview, once per checkout in scope: folder and icon, actions, and
 * the task folder with its secret names (web `ProjectsSettingsPage.tsx:200-218`, RN `ProjectActionsSettings.tsx`).
 */
internal fun LazyListScope.projectDetailItems(
    checkouts: List<SettingsProjectCheckout>,
    environments: List<SettingsEnvironment>,
    state: ProjectDetailsUiState,
    viewModel: ProjectDetailsViewModel,
) {
    checkouts.forEach { checkout ->
        val ref = ProjectRef(checkout.environmentId, checkout.id)
        val project = state.projects[ref]
        val machine = checkout.environmentLabel.takeIf { checkouts.size > 1 }
        if (project == null) {
            if (checkout.environmentId !in state.loaded) {
                item(key = "project-pending:$ref") {
                    ProjectDetailsPending(checkout, checkout.environmentId in state.unavailable) { viewModel.retry(checkout.environmentId) }
                }
            }
            return@forEach
        }
        val access = state.access(environments.firstOrNull { it.id == checkout.environmentId })
        item(key = "project-identity:$ref") {
            ProjectIdentitySection(cardTitle(R.string.settings_project_identity_title, machine), ref, project, state, access, viewModel)
        }
        item(key = "project-defaults:$ref") {
            ProjectDefaultsSection(cardTitle(R.string.b25_project_defaults, machine), ref, project, state, access, viewModel)
        }
        item(key = "project-actions:$ref") {
            ProjectActionsSection(cardTitle(R.string.settings_suite_actions, machine), ref, project, state, access, viewModel)
        }
        item(key = "project-task-folder:$ref") {
            ProjectTaskFolderSection(cardTitle(R.string.settings_project_task_title, machine), ref, project, state, access, viewModel)
        }
    }
}

/** With several checkouts in scope, each card says which machine it changes. */
@Composable
private fun cardTitle(title: Int, machine: String?): String =
    listOfNotNull(stringResource(title), machine).joinToString(" \u00b7 ")

@Composable
private fun ProjectDetailsPending(checkout: SettingsProjectCheckout, unavailable: Boolean, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            if (unavailable) stringResource(R.string.settings_project_unavailable, checkout.environmentLabel)
            else stringResource(R.string.settings_project_loading),
            style = GoatType.Caption,
            color = colors.foregroundMuted,
        )
        if (unavailable) GoatSecondaryButton(text = stringResource(R.string.settings_suite_retry), onClick = onRetry)
    }
}

@Composable
private fun ProjectIdentitySection(
    title: String,
    ref: ProjectRef,
    project: ProjectDetails,
    state: ProjectDetailsUiState,
    access: ProjectEditAccess,
    viewModel: ProjectDetailsViewModel,
) {
    val colors = GoatTheme.colors
    val saving = ref in state.saving
    val error = state.errors[ref to ProjectEditArea.IDENTITY]
    var editing by rememberSaveable { mutableStateOf<IdentityEdit?>(null) }
    val stopEditing = {
        editing = null
        viewModel.clearError(ref, ProjectEditArea.IDENTITY)
    }
    // A task folder's root is its primary member, and members are settings.
    val canMoveFolder = if (project.members.isEmpty()) access.canOperate else access.canEditScripts
    AutomationInsetSection(title = title) {
        SectionPadding {
            Text(stringResource(R.string.settings_project_folder), style = GoatType.RowTitle, color = colors.foreground)
            if (editing == IdentityEdit.FOLDER) {
                var path by rememberSaveable { mutableStateOf(project.workspaceRoot) }
                GoatTextField(
                    value = path,
                    onValueChange = { path = it },
                    placeholder = "~/Projects/app",
                    enabled = !saving,
                    monospace = true,
                    contentDescription = stringResource(R.string.settings_project_folder_a11y),
                )
                ProjectEditErrorText(error)
                if (!canMoveFolder) ProjectReadOnlyText(access)
                EditorButtons(R.string.settings_project_folder_save, saving, stopEditing, canSave = canMoveFolder) {
                    viewModel.saveFolder(ref, path) { stopEditing() }
                }
            } else {
                GoatSelectionContainer { Text(project.workspaceRoot, style = GoatType.Mono, color = colors.foregroundMuted) }
                if (canMoveFolder) {
                    GoatSecondaryButton(
                        text = stringResource(R.string.settings_project_folder_change),
                        onClick = { editing = IdentityEdit.FOLDER },
                        enabled = !saving && editing == null,
                    )
                }
            }
        }
        SectionDivider()
        SectionPadding {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (editing != IdentityEdit.ICON) ProjectIconBadge(project.icon)
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.settings_project_icon), style = GoatType.RowTitle, color = colors.foreground)
                    Text(iconDescription(project.icon), style = GoatType.Caption, color = colors.foregroundMuted)
                }
            }
            if (editing == IdentityEdit.ICON) {
                ProjectIconEditor(project, saving, error, access, stopEditing) { icon -> viewModel.saveIcon(ref, icon) { stopEditing() } }
            } else {
                ProjectEditErrorText(error.takeIf { editing == null })
                if (access.canOperate) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        GoatSecondaryButton(
                            text = stringResource(R.string.settings_project_icon_customize),
                            onClick = { editing = IdentityEdit.ICON },
                            enabled = !saving && editing == null,
                        )
                        if (project.icon != null) {
                            GoatSecondaryButton(
                                text = stringResource(R.string.settings_project_icon_reset),
                                onClick = { viewModel.saveIcon(ref, null) },
                                enabled = !saving && editing == null,
                            )
                        }
                    }
                } else {
                    ProjectReadOnlyText(access)
                }
            }
        }
    }
}

private enum class IdentityEdit { FOLDER, ICON }

@Composable
private fun iconDescription(icon: ProjectIconValue?): String {
    fun colorOf(color: String) = ProjectIcons.COLORS[color]
    return when (icon) {
        null -> stringResource(R.string.settings_project_icon_default)
        is ProjectIconValue.Emoji -> stringResource(R.string.settings_project_icon_emoji)
        is ProjectIconValue.Monogram ->
            listOfNotNull(stringResource(R.string.settings_project_icon_monogram), colorOf(icon.color)?.let { stringResource(it) })
                .joinToString(" \u00b7 ")
        is ProjectIconValue.Symbol ->
            // Web offers a few symbols this app has no drawing or translated name for.
            listOfNotNull(stringResource(ProjectIcons.SYMBOLS[icon.name] ?: R.string.settings_project_icon_symbol), colorOf(icon.color)?.let { stringResource(it) })
                .joinToString(" \u00b7 ")
    }
}

/** Monochrome preview: the chosen color is named beside it and drawn where project lists use it. */
@Composable
internal fun ProjectIconBadge(icon: ProjectIconValue?, size: Dp = 40.dp) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Segment)
    Box(
        Modifier.size(size).background(colors.groupedCard, shape).border(GoatLayout.HairlineWidth, colors.border, shape),
        contentAlignment = Alignment.Center,
    ) {
        when (icon) {
            is ProjectIconValue.Monogram -> Text(icon.text, style = GoatType.SectionTitle, color = colors.foreground, maxLines = 1)
            is ProjectIconValue.Emoji -> Text(icon.emoji, style = GoatType.HeaderTitle, maxLines = 1)
            else -> Icon(
                symbolGlyph((icon as? ProjectIconValue.Symbol)?.name),
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

private fun symbolGlyph(name: String?): ImageVector = when (name) {
    "code" -> Icons.Outlined.Code
    "terminal" -> Icons.Outlined.Terminal
    "globe" -> Icons.Outlined.Public
    "database" -> Icons.Outlined.Storage
    "cpu" -> Icons.Outlined.Memory
    "box" -> Icons.Outlined.Inventory2
    "layers" -> Icons.Outlined.Layers
    "wrench" -> Icons.Outlined.Build
    "book" -> Icons.AutoMirrored.Outlined.MenuBook
    else -> Icons.Outlined.Folder
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ProjectIconEditor(
    project: ProjectDetails,
    saving: Boolean,
    error: ProjectEditError?,
    access: ProjectEditAccess,
    onCancel: () -> Unit,
    onSave: (ProjectIconValue) -> Unit,
) {
    val current = project.icon
    var style by rememberSaveable { mutableIntStateOf(if (current is ProjectIconValue.Emoji) 1 else if (current is ProjectIconValue.Symbol) 2 else 0) }
    var monogram by rememberSaveable { mutableStateOf((current as? ProjectIconValue.Monogram)?.text ?: ProjectIcons.suggestedMonogram(project.title)) }
    var emoji by rememberSaveable { mutableStateOf((current as? ProjectIconValue.Emoji)?.emoji.orEmpty()) }
    var symbol by rememberSaveable { mutableStateOf((current as? ProjectIconValue.Symbol)?.name ?: ProjectIcons.SYMBOLS.keys.first()) }
    var color by rememberSaveable {
        mutableStateOf((current as? ProjectIconValue.Monogram)?.color ?: (current as? ProjectIconValue.Symbol)?.color ?: ProjectIcons.DEFAULT_COLOR)
    }
    val choice = when (style) {
        0 -> ProjectIconValue.Monogram(monogram, color)
        1 -> ProjectIconValue.Emoji(emoji)
        else -> ProjectIconValue.Symbol(symbol, color)
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        ProjectIconBadge(choice)
        GoatSegmentedControl(
            options = listOf(
                stringResource(R.string.settings_project_icon_monogram),
                stringResource(R.string.settings_project_icon_emoji),
                stringResource(R.string.settings_project_icon_symbol),
            ),
            selectedIndex = style,
            onSelect = { if (!saving) style = it },
            modifier = Modifier.weight(1f),
        )
    }
    when (style) {
        0 -> GoatTextField(
            value = monogram,
            onValueChange = { monogram = it },
            placeholder = ProjectIcons.suggestedMonogram(project.title),
            enabled = !saving,
            contentDescription = stringResource(R.string.settings_project_icon_monogram_label),
        )
        1 -> GoatTextField(
            value = emoji,
            onValueChange = { emoji = it },
            placeholder = stringResource(R.string.settings_project_icon_emoji),
            enabled = !saving,
            contentDescription = stringResource(R.string.settings_project_icon_emoji),
        )
        else -> FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ProjectIcons.SYMBOLS.forEach { (name, label) ->
                GoatChip(label = stringResource(label), selected = symbol == name, enabled = !saving, onClick = { symbol = name })
            }
        }
    }
    if (style != 1) ProjectColorPicker(color, !saving) { color = it }
    ProjectEditErrorText(error)
    if (!access.canOperate) ProjectReadOnlyText(access)
    EditorButtons(R.string.settings_project_icon_save, saving, onCancel, canSave = access.canOperate) { onSave(choice) }
}

@Composable
private fun ProjectColorPicker(color: String, enabled: Boolean, onPick: (String) -> Unit) {
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    SectionLabel(R.string.settings_project_icon_color)
    Box {
        GoatChip(
            label = ProjectIcons.COLORS[color]?.let { stringResource(it) } ?: color,
            enabled = enabled,
            trailingIcon = Icons.Outlined.ExpandMore,
            onClick = { open = true },
        )
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = colors.card) {
            ProjectIcons.COLORS.forEach { (name, label) ->
                DropdownMenuItem(
                    text = { Text(stringResource(label), style = GoatType.Body, color = colors.foreground) },
                    onClick = {
                        onPick(name)
                        open = false
                    },
                )
            }
        }
    }
}

/** The folders of a multi-folder project, and the names of the secret variables its processes get. */
@Composable
private fun ProjectTaskFolderSection(
    title: String,
    ref: ProjectRef,
    project: ProjectDetails,
    state: ProjectDetailsUiState,
    access: ProjectEditAccess,
    viewModel: ProjectDetailsViewModel,
) {
    val colors = GoatTheme.colors
    val saving = ref in state.saving
    var adding by rememberSaveable { mutableStateOf(false) }
    var removing by rememberSaveable { mutableStateOf<String?>(null) }
    val stopAdding = {
        adding = false
        viewModel.clearError(ref, ProjectEditArea.MEMBERS)
    }
    AutomationInsetSection(title = title) {
        SectionPadding {
            Text(stringResource(R.string.settings_project_task_members), style = GoatType.RowTitle, color = colors.foreground)
            if (project.members.none { !it.primary }) {
                Text(stringResource(R.string.settings_project_task_empty), style = GoatType.Caption, color = colors.foregroundMuted)
            }
        }
        project.members.forEach { member ->
            SectionDivider()
            Row(
                Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget).padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(member.label.ifEmpty { member.path }, style = GoatType.Body, color = colors.foreground)
                    Text(member.path, style = GoatType.Mono, color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    if (member.primary) {
                        Text(stringResource(R.string.settings_project_task_primary), style = GoatType.Caption, color = colors.foregroundMuted)
                    }
                }
                if (!member.primary && access.canEditScripts) {
                    RowIcon(Icons.Outlined.Close, stringResource(R.string.settings_project_task_remove_a11y, member.path), !saving) {
                        removing = member.path
                    }
                }
            }
        }
        SectionDivider()
        SectionPadding {
            val error = state.errors[ref to ProjectEditArea.MEMBERS]
            when {
                !access.canEditScripts -> ProjectReadOnlyText(access)
                adding -> {
                    var path by rememberSaveable { mutableStateOf("") }
                    GoatTextField(
                        value = path,
                        onValueChange = { path = it },
                        placeholder = "~/Projects/docs",
                        enabled = !saving,
                        monospace = true,
                        contentDescription = stringResource(R.string.settings_project_folder_a11y),
                    )
                    ProjectEditErrorText(error)
                    EditorButtons(R.string.settings_project_task_add, saving, stopAdding) { viewModel.addMember(ref, path) { stopAdding() } }
                }
                else -> {
                    ProjectEditErrorText(error)
                    GoatSecondaryButton(text = stringResource(R.string.settings_project_task_add), onClick = { adding = true }, enabled = !saving)
                }
            }
        }
        SectionDivider()
        SectionPadding {
            Text(stringResource(R.string.settings_project_secrets), style = GoatType.RowTitle, color = colors.foreground)
            if (project.allSecretNames.isEmpty()) {
                Text(stringResource(R.string.settings_project_secrets_empty), style = GoatType.Caption, color = colors.foregroundMuted)
            } else {
                Text(project.allSecretNames.joinToString("\n"), style = GoatType.Mono, color = colors.foreground)
                Text(stringResource(R.string.settings_project_secrets_detail), style = GoatType.Caption, color = colors.foregroundMuted)
            }
        }
    }
    project.members.firstOrNull { it.path == removing }?.let { member ->
        ConfirmRemoval(
            title = stringResource(R.string.settings_project_task_remove_title, member.label.ifEmpty { member.path }),
            message = stringResource(R.string.settings_project_task_remove_body),
            onDismiss = { removing = null },
        ) { viewModel.removeMember(ref, member.path) }
    }
}
