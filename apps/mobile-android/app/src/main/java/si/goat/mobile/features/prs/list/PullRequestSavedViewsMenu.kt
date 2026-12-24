package si.goat.mobile.features.prs.list

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestSavedViewsMenu.tsx:21-196`.
 */
@Composable
fun PullRequestSavedViewsChip(
    uiState: PullRequestListUiState,
    onApplyView: (PullRequestSavedView) -> Unit,
    onRequestSave: () -> Unit,
    onRequestRename: (PullRequestSavedView) -> Unit,
    onUpdateView: (PullRequestSavedView) -> Unit,
    onDeleteView: (PullRequestSavedView) -> Unit,
    onRequestClearUnreadable: () -> Unit,
) {
    val tr = appCopy()
    var expanded by remember { mutableStateOf(false) }
    val scope = PullRequestSavedViewScope(
        environmentId = uiState.selectedEnvironmentId,
        controls = uiState.controls,
        query = if (uiState.searchOpen) uiState.typedQuery else "",
    )
    val selectedView = uiState.savedViews.firstOrNull { it.id == uiState.selectedSavedViewId }
        ?: uiState.savedViews.firstOrNull { pullRequestViewMatches(it, scope) }
    val modified = selectedView != null && !pullRequestViewMatches(selectedView, scope)
    val disabledAll = !uiState.savedViewsReady || uiState.savedViewsBusy

    val nodes = buildList {
        if (uiState.savedViewsStatus == SavedViewsStatus.OVERFLOW) {
            add(PullRequestMenuNode("overflow-notice", tr("Some saved views are not shown."), enabled = false))
        }
        if (uiState.savedViewsStatus == SavedViewsStatus.UNREADABLE) {
            add(PullRequestMenuNode("unreadable-notice", tr("Saved views could not be read."), enabled = false))
            add(PullRequestMenuNode("clear", tr("Clear saved views"), destructive = true, enabled = !disabledAll))
        }
        uiState.savedViews.forEach { view ->
            add(
                PullRequestMenuNode(
                    id = "apply:${view.id}",
                    title = view.name,
                    checked = selectedView?.id == view.id && !modified,
                    enabled = !disabledAll,
                    isName = true,
                ),
            )
        }
        val limitReached = uiState.savedViews.size >= PULL_REQUEST_SAVED_VIEWS_MAX_COUNT
        add(
            PullRequestMenuNode(
                id = "save",
                title = if (limitReached) tr("Limit reached, delete a view first") else tr("Save current view…"),
                enabled = !disabledAll && uiState.savedViewsStatus != SavedViewsStatus.UNREADABLE && !limitReached,
            ),
        )
        if (selectedView != null) {
            if (modified) {
                add(PullRequestMenuNode("update", tr("Update saved view"), enabled = !disabledAll))
            }
            add(PullRequestMenuNode("rename", tr("Rename view…"), enabled = !disabledAll))
            add(PullRequestMenuNode("delete", tr("Delete view"), destructive = true, enabled = !disabledAll))
        }
    }

    val chipLabel = if (selectedView != null) {
        "${selectedView.name}${if (modified) " *" else ""}"
    } else {
        tr("Views")
    }

    Box {
        PullRequestFilterChip(
            label = chipLabel,
            selected = selectedView != null,
            accessibilityLabel = tr("Saved pull request views"),
            onClick = { expanded = true },
        )
        PullRequestNestedMenu(
            expanded = expanded,
            title = tr("Saved pull request views"),
            nodes = nodes,
            onDismiss = { expanded = false },
            onSelect = { id ->
                if (disabledAll) return@PullRequestNestedMenu
                val matched = uiState.savedViews.firstOrNull { "apply:${it.id}" == id }
                when {
                    matched != null -> onApplyView(matched)
                    id == "clear" -> onRequestClearUnreadable()
                    id == "save" -> onRequestSave()
                    id == "rename" && selectedView != null -> onRequestRename(selectedView)
                    id == "update" && selectedView != null -> onUpdateView(selectedView)
                    id == "delete" && selectedView != null -> onDeleteView(selectedView)
                }
            },
        )
    }
}

/** Prompt dialog for saving or renaming a PR view (`PullRequestSavedViewsMenu.tsx:69-99`). */
@Composable
fun PullRequestSavedViewNameDialog(
    title: String,
    initialValue: String,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val tr = appCopy()
    var text by remember(initialValue) { mutableStateOf(initialValue) }
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = {
            Text(tr(title), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        },
        text = {
            Column {
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it.take(PULL_REQUEST_VIEW_NAME_MAX_LENGTH + 10) },
                    singleLine = true,
                    placeholder = {
                        Text(tr("View name"), color = colors.foregroundTertiary)
                    },
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(text) }) {
                Text(stringResource(R.string.action_save), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_cancel), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            }
        },
    )
}

@Composable
fun PullRequestConfirmDialog(
    title: String,
    message: String,
    confirmText: String,
    destructive: Boolean = false,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = { Text(tr(title), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(tr.message(message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(
                    tr(confirmText),
                    style = MaterialTheme.typography.labelLarge,
                    color = if (destructive) colors.danger else colors.foreground,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_cancel), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            }
        },
    )
}

@Composable
fun PullRequestAlertDialog(
    title: String,
    message: String,
    onDismiss: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        title = { Text(tr(title), style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(tr.message(message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_ok), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
        },
    )
}
