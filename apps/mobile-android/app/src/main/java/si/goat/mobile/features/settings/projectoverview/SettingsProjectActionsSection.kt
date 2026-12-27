package si.goat.mobile.features.settings.projectoverview

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.bot.AutomationToggleRow

/**
 * Actions of one checkout (RN `ProjectActionsSettings.tsx:122-288`, web `ProjectScriptsCard.tsx`): the switch for
 * the actions its `goat.json` declares, and the scripts saved in the project, which replace them on the host.
 */
@Composable
internal fun ProjectActionsSection(
    title: String,
    ref: ProjectRef,
    project: ProjectDetails,
    state: ProjectDetailsUiState,
    access: ProjectEditAccess,
    viewModel: ProjectDetailsViewModel,
) {
    val saving = ref in state.saving
    val editor = state.editors[ref]
    val inheritsNow = project.repositoryActionsEnabled && project.scripts.isEmpty()
    var removing by rememberSaveable(ref.projectId) { mutableStateOf<String?>(null) }
    LaunchedEffect(ref, project.workspaceRoot, inheritsNow) {
        if (inheritsNow) viewModel.loadRepositoryActions(ref, project.workspaceRoot)
    }

    AutomationInsetSection(title = title) {
        AutomationToggleRow(
            label = stringResource(R.string.settings_project_actions_inherit),
            subtitle = stringResource(R.string.settings_project_actions_inherit_detail),
            checked = project.repositoryActionsEnabled,
            enabled = access.canOperate && !saving,
            onCheckedChange = { viewModel.setRepositoryActionsEnabled(ref, it) },
        )
        if (project.scripts.isEmpty()) {
            SectionDivider()
            InheritedActions(project.repositoryActionsEnabled, state.repositoryActions[ref])
        }
        // While a draft is open the other rows wait, so opening one script never throws another draft away.
        val canStartEdit = !saving && editor == null
        project.scripts.forEach { script ->
            SectionDivider()
            if (editor?.scriptId == script.id) {
                ProjectScriptEditorForm(ref, editor, project.scripts, state, access, viewModel)
            } else {
                ScriptRow(script, stringResource(R.string.settings_project_actions_saved)) {
                    if (access.canEditScripts) {
                        RowIcon(Icons.Outlined.Edit, stringResource(R.string.settings_project_script_edit_a11y, script.name), canStartEdit) {
                            viewModel.openEditor(ref, script)
                        }
                        RowIcon(Icons.Outlined.DeleteOutline, stringResource(R.string.settings_project_script_remove_a11y, script.name), canStartEdit) {
                            removing = script.id
                        }
                    }
                }
            }
        }
        // An open editor stands where its script is. A new script, or one removed elsewhere meanwhile, has no row yet.
        if (editor == null || project.scripts.none { it.id == editor.scriptId }) SectionDivider()
        when {
            editor != null -> if (project.scripts.none { it.id == editor.scriptId }) {
                ProjectScriptEditorForm(ref, editor, project.scripts, state, access, viewModel)
            }
            access.canEditScripts -> SectionPadding {
                ProjectEditErrorText(state.errors[ref to ProjectEditArea.ACTIONS])
                GoatSecondaryButton(
                    text = stringResource(R.string.settings_project_script_add),
                    onClick = { viewModel.openEditor(ref, null) },
                    enabled = !saving,
                )
            }
            else -> SectionPadding {
                ProjectEditErrorText(state.errors[ref to ProjectEditArea.ACTIONS])
                ProjectReadOnlyText(access)
            }
        }
    }

    project.scripts.firstOrNull { it.id == removing }?.let { script ->
        ConfirmRemoval(
            title = stringResource(R.string.settings_project_script_remove_title, script.name),
            message = stringResource(R.string.settings_project_script_remove_body, project.title),
            onDismiss = { removing = null },
        ) { viewModel.removeScript(ref, script.id) }
    }
}

@Composable
internal fun ConfirmRemoval(title: String, message: String, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                onConfirm()
            }) { Text(stringResource(R.string.settings_suite_remove), color = colors.danger) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.settings_suite_cancel), color = colors.foreground) }
        },
        containerColor = colors.card,
    )
}

@Composable
private fun InheritedActions(enabled: Boolean, actions: RepositoryActions?) {
    if (enabled && actions is RepositoryActions.Declared && actions.scripts.isNotEmpty()) {
        val source = stringResource(R.string.settings_project_actions_from_file, actions.path)
        actions.scripts.forEachIndexed { index, script ->
            if (index > 0) SectionDivider()
            ScriptRow(script, source) {}
        }
        return
    }
    val notice = when {
        !enabled -> stringResource(R.string.settings_project_actions_off)
        actions is RepositoryActions.Declared -> stringResource(R.string.settings_project_actions_none_declared, actions.path)
        actions is RepositoryActions.Invalid -> stringResource(R.string.settings_project_actions_invalid, actions.path)
        actions == RepositoryActions.Missing -> stringResource(R.string.settings_project_actions_missing)
        actions == RepositoryActions.Unreadable -> stringResource(R.string.settings_project_actions_unreadable)
        else -> stringResource(R.string.settings_project_actions_loading)
    }
    SectionPadding { Text(notice, style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted) }
}

@Composable
private fun ScriptRow(script: ProjectScriptItem, source: String, actions: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    val meta = listOf(source) + ProjectScripts.badges(script).map { stringResource(it) }
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(script.name, style = GoatType.RowTitle, color = colors.foreground)
            SelectionContainer {
                Text(script.command, style = GoatType.Mono, color = colors.foregroundMuted, maxLines = 4, overflow = TextOverflow.Ellipsis)
            }
            script.previewUrl?.let {
                Text(
                    stringResource(R.string.settings_project_script_preview_line, it),
                    style = GoatType.Caption,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(meta.joinToString(" \u00b7 "), style = GoatType.Caption, color = colors.foregroundMuted)
        }
        actions()
    }
}

/** Add or edit one script (web `ProjectScriptsCard` editor). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ProjectScriptEditorForm(
    ref: ProjectRef,
    editor: ProjectScriptEditor,
    scripts: List<ProjectScriptItem>,
    state: ProjectDetailsUiState,
    access: ProjectEditAccess,
    viewModel: ProjectDetailsViewModel,
) {
    val colors = GoatTheme.colors
    val saving = ref in state.saving
    val draft = editor.draft
    val edit = { next: ProjectScriptDraft -> viewModel.updateDraft(ref, next) }
    SectionPadding {
        Text(
            stringResource(
                if (editor.scriptId == null) R.string.settings_project_script_new_title else R.string.settings_project_script_edit_title,
            ),
            style = GoatType.SectionTitle,
            color = colors.foreground,
        )
        GoatTextField(
            value = draft.name,
            onValueChange = { edit(draft.copy(name = it)) },
            placeholder = stringResource(R.string.settings_project_script_name_placeholder),
            enabled = !saving,
            contentDescription = stringResource(R.string.settings_project_script_name),
        )
        GoatTextField(
            value = draft.command,
            onValueChange = { edit(draft.copy(command = it)) },
            placeholder = "pnpm install",
            enabled = !saving,
            singleLine = false,
            minLines = 2,
            maxLines = 8,
            monospace = true,
            contentDescription = stringResource(R.string.settings_project_script_command),
        )
        SectionLabel(R.string.settings_project_script_icon)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ProjectScripts.ICONS.forEach { icon ->
                GoatChip(
                    label = stringResource(ProjectScripts.iconLabel(icon)),
                    selected = draft.icon == icon,
                    enabled = !saving,
                    onClick = { edit(draft.copy(icon = icon)) },
                )
            }
        }
        SectionLabel(R.string.settings_project_script_triggers)
    }
    val trigger: @Composable (Int, Boolean, (Boolean) -> Unit) -> Unit = { label, checked, onChange ->
        AutomationToggleRow(label = stringResource(label), subtitle = null, checked = checked, enabled = !saving, onCheckedChange = onChange)
    }
    trigger(R.string.settings_project_script_on_worktree, draft.runOnWorktreeCreate) {
        edit(draft.copy(runOnWorktreeCreate = it, waitForSetup = it && draft.waitForSetup))
    }
    if (draft.runOnWorktreeCreate) {
        RoleMoves(R.string.settings_project_script_setup_moves, ProjectScripts.setupOwner(scripts, editor.scriptId))
        trigger(R.string.settings_project_script_wait_setup, draft.waitForSetup) { edit(draft.copy(waitForSetup = it)) }
    }
    trigger(R.string.settings_project_script_on_settle, draft.runOnSettle) { edit(draft.copy(runOnSettle = it)) }
    if (draft.runOnSettle) RoleMoves(R.string.settings_project_script_settle_moves, ProjectScripts.settleOwner(scripts, editor.scriptId))
    trigger(R.string.settings_project_script_stop_settle, draft.stopOnSettle) { edit(draft.copy(stopOnSettle = it)) }
    trigger(R.string.settings_project_script_as_check, draft.runAsCheck) {
        edit(draft.copy(runAsCheck = it, checkInSharedCheckout = it && draft.checkInSharedCheckout))
    }
    if (draft.runAsCheck) {
        RoleMoves(R.string.settings_project_script_check_moves, ProjectScripts.checkOwner(scripts, editor.scriptId))
        trigger(R.string.settings_project_script_check_shared, draft.checkInSharedCheckout) { edit(draft.copy(checkInSharedCheckout = it)) }
    }
    SectionPadding {
        SectionLabel(R.string.settings_project_script_preview)
        GoatTextField(
            value = draft.previewUrl,
            onValueChange = { edit(draft.copy(previewUrl = it, autoOpenPreview = it.isNotBlank() && draft.autoOpenPreview)) },
            placeholder = "http://localhost:3000",
            enabled = !saving,
            monospace = true,
            contentDescription = stringResource(R.string.settings_project_script_preview),
        )
    }
    if (draft.previewUrl.isNotBlank()) {
        trigger(R.string.settings_project_script_auto_preview, draft.autoOpenPreview) { edit(draft.copy(autoOpenPreview = it)) }
    }
    SectionPadding {
        ProjectEditErrorText(state.errors[ref to ProjectEditArea.ACTIONS])
        if (!access.canEditScripts) ProjectReadOnlyText(access)
        EditorButtons(R.string.settings_project_script_save, saving, { viewModel.closeEditor(ref) }, canSave = access.canEditScripts) {
            viewModel.saveScript(ref)
        }
    }
}

@Composable
private fun RoleMoves(@StringRes text: Int, owner: ProjectScriptItem?) {
    if (owner == null) return
    Text(
        stringResource(text, owner.name),
        style = GoatType.Caption,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 16.dp),
    )
}

@Composable
internal fun EditorButtons(
    @StringRes save: Int,
    saving: Boolean,
    onCancel: () -> Unit,
    canSave: Boolean = true,
    onSave: () -> Unit,
) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatPrimaryButton(text = stringResource(save), onClick = onSave, enabled = !saving && canSave)
        GoatSecondaryButton(text = stringResource(R.string.settings_suite_cancel), onClick = onCancel, enabled = !saving)
    }
}

@Composable
internal fun SectionPadding(content: @Composable () -> Unit) =
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) { content() }

@Composable
internal fun SectionDivider() = HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = GoatTheme.colors.divider)

@Composable
internal fun SectionLabel(@StringRes text: Int) =
    Text(stringResource(text), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted)

@Composable
internal fun RowIcon(icon: ImageVector, description: String, enabled: Boolean, onClick: () -> Unit) {
    val tint = GoatTheme.colors.foregroundMuted.copy(alpha = if (enabled) 1f else 0.38f)
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(GoatLayout.MinTouchTarget)) {
        Icon(icon, contentDescription = description, tint = tint, modifier = Modifier.size(20.dp))
    }
}

@Composable
internal fun ProjectEditErrorText(error: ProjectEditError?) {
    val message = when (error) {
        is ProjectEditError.Copy -> stringResource(error.text)
        is ProjectEditError.Host -> error.message
        null -> return
    }
    Text(
        message,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        style = GoatType.Caption,
        color = GoatTheme.colors.danger,
    )
}

/** Why the controls are missing: nothing may change here, or only the settings-backed parts may not. */
@Composable
internal fun ProjectReadOnlyText(access: ProjectEditAccess) = Text(
    stringResource(if (access.canOperate) R.string.settings_project_scripts_read_only else R.string.settings_project_read_only),
    style = GoatType.Caption,
    color = GoatTheme.colors.foregroundMuted,
)
