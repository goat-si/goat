package si.goat.mobile.features.artifacts

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ArtifactSheetContainer(
    title: String,
    onDismiss: () -> Unit,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        containerColor = colors.card,
        contentColor = colors.foreground,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 20.dp, end = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = onDismiss,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = "Close",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
            HorizontalDivider(color = colors.divider)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                content()
            }
        }
    }
}

/** RN Share sheet (ArtifactsBrowser.tsx:683-695). */
@Composable
internal fun ArtifactShareSheet(
    viewer: ArtifactViewerState,
    readyText: String,
    actionError: String?,
    onActionError: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()

    ArtifactSheetContainer(title = "Share", onDismiss = onDismiss) {
        SheetActionRow(
            label = "Share text",
            enabled = true,
            onClick = {
                if (!RichContentSharing.shareText(context, readyText)) {
                    onActionError("Could not share artifact.")
                }
            },
        )
        SheetActionRow(
            label = "Copy",
            enabled = true,
            onClick = {
                if (!RichContentSharing.copyText(context, readyText, label = viewer.artifact.title)) {
                    onActionError("Could not copy text.")
                }
            },
        )
        SheetActionRow(
            label = "Save file",
            enabled = true,
            onClick = {
                val fileName = artifactExportFileName(viewer.artifact)
                val mimeType = artifactMimeType(viewer.artifact.kind)
                // RN shareAsync writes the file off the UI thread (ArtifactsBrowser.tsx:110-120).
                scope.launch {
                    if (!RichContentSharing.shareBytesInBackground(context, fileName, mimeType, readyText.toByteArray(Charsets.UTF_8))) {
                        onActionError("Could not save file.")
                    }
                }
            },
        )
        if (actionError != null) {
            Text(
                text = actionError,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
                modifier = Modifier.padding(top = 8.dp),
            )
        }
    }
}

/** RN More sheet: Rename, Star/Unstar, Delete with confirmation (ArtifactsBrowser.tsx:696-722). */
@Composable
internal fun ArtifactMoreSheet(
    viewer: ArtifactViewerState,
    state: ArtifactsUiState,
    writable: Boolean,
    onOpenRename: () -> Unit,
    onRenameValueChange: (String) -> Unit,
    onSaveRename: () -> Unit,
    onCancelRename: () -> Unit,
    onToggleStar: () -> Unit,
    onOpenDeleteConfirm: () -> Unit,
    onConfirmDelete: () -> Unit,
    onCancelDelete: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val versionCount = viewer.artifact.versionCount ?: viewer.detail?.versions?.size ?: 0

    ArtifactSheetContainer(title = "More", onDismiss = onDismiss) {
        when {
            state.renameOpen -> {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = state.renameValue,
                        onValueChange = onRenameValueChange,
                        singleLine = true,
                        isError = state.renameError,
                        shape = RoundedCornerShape(GoatTokens.CardRadius),
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.focus,
                            unfocusedBorderColor = colors.border,
                            errorBorderColor = colors.danger,
                            focusedContainerColor = colors.screen,
                            unfocusedContainerColor = colors.screen,
                            focusedTextColor = colors.foreground,
                            unfocusedTextColor = colors.foreground,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget),
                    )
                    if (state.renameError) {
                        Text(
                            text = "Enter a title of 1 to 200 characters without control characters.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.danger,
                        )
                    }
                    SheetActionRow(
                        label = "Save",
                        enabled = writable && !state.actionBusy,
                        onClick = onSaveRename,
                    )
                    SheetActionRow(
                        label = "Cancel",
                        enabled = true,
                        onClick = onCancelRename,
                    )
                }
            }
            state.confirmDelete -> {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = artifactDeleteConfirmMessage(viewer.artifact.title, versionCount),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                        modifier = Modifier.padding(vertical = 4.dp),
                    )
                    SheetActionRow(
                        label = "Delete",
                        enabled = writable && !state.actionBusy,
                        color = colors.danger,
                        onClick = onConfirmDelete,
                    )
                    SheetActionRow(
                        label = "Cancel",
                        enabled = true,
                        onClick = onCancelDelete,
                    )
                }
            }
            else -> {
                SheetActionRow(
                    label = "Rename",
                    enabled = writable && !state.actionBusy,
                    onClick = onOpenRename,
                )
                SheetActionRow(
                    label = if (viewer.artifact.starred) "Unstar" else "Star",
                    enabled = writable && !state.actionBusy,
                    onClick = onToggleStar,
                )
                SheetActionRow(
                    label = "Delete",
                    enabled = writable && !state.actionBusy && viewer.detailSource == ArtifactSource.Live,
                    color = colors.danger,
                    onClick = onOpenDeleteConfirm,
                )
            }
        }
        if (state.actionError != null) {
            Text(
                text = state.actionError,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.danger,
                modifier = Modifier.padding(top = 8.dp),
            )
        }
    }
}

/** RN Versions sheet (ArtifactsBrowser.tsx:723-738). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ArtifactVersionsSheet(
    viewer: ArtifactViewerState,
    state: ArtifactsUiState,
    writable: Boolean,
    connected: Boolean,
    onSelectVersion: (Int) -> Unit,
    onTogglePin: (Int, Boolean) -> Unit,
    onRestoreVersion: (Int) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val versions = viewer.detail?.versions.orEmpty()

    ArtifactSheetContainer(title = "Versions", onDismiss = onDismiss) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (v in versions) {
                val toggle = pinToggle(versions, v.version, writable)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalArrangement = Arrangement.Center,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    CompactSheetButton(
                        label = "v${v.version}",
                        enabled = true,
                        onClick = { onSelectVersion(v.version) },
                    )
                    CompactSheetButton(
                        label = if (v.pinned) "Unpin" else "Pin",
                        enabled = !toggle.disabled && !state.actionBusy && !viewer.pinBusy,
                        onClick = { onTogglePin(v.version, !v.pinned) },
                    )
                    CompactSheetButton(
                        label = "Restore",
                        enabled = writable && !state.actionBusy,
                        onClick = { onRestoreVersion(v.version) },
                    )
                }
            }
            if (viewer.pinMessage != null) {
                Text(
                    text = viewer.pinMessage,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
            if (state.actionError != null) {
                Text(
                    text = state.actionError,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.danger,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
            if (state.actionError != null && connected) {
                SheetActionRow(
                    label = "Refresh",
                    enabled = true,
                    onClick = onRefresh,
                )
            }
        }
    }
}

@Composable
private fun SheetActionRow(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
    color: Color? = null,
) {
    val colors = GoatTheme.colors
    val resolved = (color ?: colors.foreground).let { if (enabled) it else it.copy(alpha = 0.4f) }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyLarge,
            color = resolved,
        )
    }
}

@Composable
private fun CompactSheetButton(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val textColor = if (enabled) colors.foreground else colors.foregroundMuted.copy(alpha = 0.45f)
    Row(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyLarge,
            color = textColor,
        )
    }
}
