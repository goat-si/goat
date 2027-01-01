package si.goat.mobile.features.issues

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatFormSheetBack
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.designsystem.theme.GoatTheme

/** Title, description, labels and assignees of an existing issue (WEB forge/IssueWriteControls.tsx). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun IssueEditSheet(editor: IssueEditorState, isSaving: Boolean, locale: Locale, viewModel: IssuesViewModel) {
    // Swiping away while the answer is on its way would hide whether it was saved.
    val form = rememberGoatFormSheet(isDirty = editor.hasEdits, isBusy = isSaving, onClose = viewModel::closeEditor)
    ModalBottomSheet(
        onDismissRequest = viewModel::closeEditor,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = form.state,
        properties = form.properties,
        containerColor = GoatTheme.colors.card,
    ) {
        GoatFormSheetBack(form)
        IssueEditForm(editor, isSaving, locale, viewModel, onClose = form.close)
    }
}

@Composable
internal fun IssueEditForm(editor: IssueEditorState, isSaving: Boolean, locale: Locale, viewModel: IssuesViewModel, onClose: () -> Unit = viewModel::closeEditor) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding()) {
        GoatSheetHeader(
            title = IssuesStrings.editIssue(locale),
            subtitle = "#${editor.original.number}",
            onClose = onClose,
            closeEnabled = !isSaving,
        )
        Column(
            modifier = Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            editor.error?.let { GoatFeedbackBanner(message = it, isDanger = true) }
            OutlinedTextField(
                value = editor.title,
                onValueChange = { text -> viewModel.updateEditor { copy(title = text.take(IssueEditorState.MAX_TITLE)) } },
                label = { Text(IssuesStrings.titleLabel(locale)) },
                enabled = !isSaving,
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            if (editor.canEditBody) {
                OutlinedTextField(
                    value = editor.body,
                    onValueChange = { text -> viewModel.updateEditor { copy(body = text.take(IssueEditorState.MAX_BODY)) } },
                    label = { Text(IssuesStrings.descriptionLabel(locale)) },
                    enabled = !isSaving,
                    minLines = 5,
                    maxLines = 14,
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                Text(
                    text = IssuesStrings.longDescriptionLocked(locale),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            if (editor.canEditMetadata) {
                IssuePeopleAndLabels(
                    metadata = NewIssueMetadata(
                        labels = editor.labels,
                        assignees = editor.assignees,
                        query = editor.query,
                        labelOptions = editor.labelOptions,
                        assigneeOptions = editor.assigneeOptions,
                        optionsTruncated = editor.optionsTruncated,
                        isLoadingOptions = editor.isLoadingOptions,
                    ),
                    enabled = !isSaving,
                    locale = locale,
                    onSearch = viewModel::searchCandidates,
                    onToggleLabel = { name -> viewModel.updateEditor { copy(labels = labels.toggled(name)) } },
                    onToggleAssignee = { name -> viewModel.updateEditor { copy(assignees = assignees.toggled(name)) } },
                )
            }
        }
        GoatPrimaryButton(
            text = IssuesStrings.save(locale),
            onClick = viewModel::saveEditor,
            enabled = editor.canSave && !isSaving,
            fullWidth = true,
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
        )
    }
}

/** One search over labels and people, with the found ones as chips; the edit sheet and the new issue form share it. */
@Composable
internal fun IssuePeopleAndLabels(
    metadata: NewIssueMetadata,
    enabled: Boolean,
    locale: Locale,
    onSearch: (String) -> Unit,
    onToggleLabel: (String) -> Unit,
    onToggleAssignee: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        GoatSearchField(
            query = metadata.query,
            placeholder = IssuesStrings.searchLabelsAndPeople(locale),
            onQueryChange = onSearch,
            modifier = Modifier.fillMaxWidth(),
        )
        NameChoices(IssuesStrings.labels(locale), metadata.labels, metadata.labelOptions, enabled, onToggleLabel)
        NameChoices(IssuesStrings.assignees(locale), metadata.assignees, metadata.assigneeOptions, enabled, onToggleAssignee)
        val note = metadata.error ?: when {
            metadata.isLoadingOptions -> IssuesStrings.loading(locale)
            metadata.optionsTruncated -> IssuesStrings.partOfTheList(locale)
            else -> null
        }
        if (note != null) Text(note, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}

/** The chosen names first, so one that the search leaves out can still be taken off. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NameChoices(title: String, chosen: List<String>, options: List<String>, enabled: Boolean, onToggle: (String) -> Unit) {
    val names = remember(chosen, options) { (chosen + options).distinct() }
    if (names.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
            color = GoatTheme.colors.foreground,
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            names.forEach { name ->
                val selected = name in chosen
                FilterChip(
                    selected = selected,
                    onClick = { onToggle(name) },
                    enabled = enabled && (selected || chosen.size < IssueEditorState.MAX_NAMES),
                    label = { Text(name) },
                    leadingIcon = if (selected) ({ Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(16.dp)) }) else null,
                )
            }
        }
    }
}

/** Closes as completed or reopens with one tap; the menu beside it also closes as not planned. */
@Composable
internal fun IssueStateButton(state: IssueState, enabled: Boolean, locale: Locale, onChange: (IssueStateReason) -> Unit) {
    var choosing by remember { mutableStateOf(false) }
    TextButton(
        onClick = { onChange(if (state == IssueState.OPEN) IssueStateReason.COMPLETED else IssueStateReason.REOPENED) },
        enabled = enabled,
    ) {
        Text(
            text = if (state == IssueState.OPEN) IssuesStrings.closeIssue(locale) else IssuesStrings.reopenIssue(locale),
            color = GoatTheme.colors.foreground,
        )
    }
    if (state != IssueState.OPEN) return
    Box {
        IconButton(onClick = { choosing = true }, enabled = enabled) {
            Icon(
                imageVector = Icons.Rounded.KeyboardArrowDown,
                contentDescription = IssuesStrings.closeReason(locale),
                tint = GoatTheme.colors.foregroundMuted,
            )
        }
        GoatMenu(
            expanded = choosing,
            onDismissRequest = { choosing = false },
            items = listOf(IssueStateReason.COMPLETED, IssueStateReason.NOT_PLANNED).map { reason ->
                GoatMenuAction(
                    id = reason.wire,
                    title = IssuesStrings.closeAs(reason, locale),
                    onClick = {
                        choosing = false
                        onChange(reason)
                    },
                )
            },
        )
    }
}
