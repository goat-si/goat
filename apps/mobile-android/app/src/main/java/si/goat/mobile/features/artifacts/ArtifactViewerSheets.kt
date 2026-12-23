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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ArtifactSheetContainer(
    title: String,
    onDismiss: () -> Unit,
    content: @Composable () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    GoatModalSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        title = title,
        onClose = onDismiss,
    ) {
        GoatHairline()
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            content()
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

    ArtifactSheetContainer(title = stringResource(R.string.action_share), onDismiss = onDismiss) {
        SheetActionRow(
            label = stringResource(R.string.artifacts_share_text),
            enabled = true,
            onClick = {
                if (!RichContentSharing.shareText(context, readyText)) {
                    onActionError(context.getString(R.string.artifacts_share_failed))
                }
            },
        )
        SheetActionRow(
            label = stringResource(R.string.action_copy),
            enabled = true,
            onClick = {
                if (!RichContentSharing.copyText(context, readyText, label = viewer.artifact.title)) {
                    onActionError(context.getString(R.string.artifacts_copy_failed))
                }
            },
        )
        SheetActionRow(
            label = stringResource(R.string.files_save_file),
            enabled = true,
            onClick = {
                val exported = ArtifactExporter.export(viewer.artifact, readyText)
                // RN shareAsync writes the file off the UI thread (ArtifactsBrowser.tsx:110-120).
                scope.launch {
                    if (!RichContentSharing.shareBytesInBackground(context, exported.fileName, exported.mimeType, exported.bytes)) {
                        onActionError(context.getString(R.string.artifacts_save_failed))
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
    canEdit: Boolean,
    onEditText: () -> Unit,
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
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val versionCount = viewer.artifact.versionCount ?: viewer.detail?.versions?.size ?: 0

    ArtifactSheetContainer(title = stringResource(R.string.common_more), onDismiss = onDismiss) {
        when {
            state.renameOpen -> {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    GoatTextField(
                        value = state.renameValue,
                        onValueChange = onRenameValueChange,
                        placeholder = stringResource(R.string.artifacts_rename),
                        singleLine = true,
                        errorMessage = if (state.renameError) {
                            stringResource(R.string.artifacts_rename_invalid)
                        } else {
                            null
                        },
                    )
                    SheetActionRow(
                        label = stringResource(R.string.action_save),
                        enabled = writable && !state.actionBusy,
                        onClick = onSaveRename,
                    )
                    SheetActionRow(
                        label = stringResource(R.string.action_cancel),
                        enabled = true,
                        onClick = onCancelRename,
                    )
                }
            }
            state.confirmDelete -> {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = artifactDeleteConfirmMessage(viewer.artifact.title, versionCount, strings),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                        modifier = Modifier.padding(vertical = 4.dp),
                    )
                    SheetActionRow(
                        label = stringResource(R.string.action_delete),
                        enabled = writable && !state.actionBusy,
                        color = colors.danger,
                        onClick = onConfirmDelete,
                    )
                    SheetActionRow(
                        label = stringResource(R.string.action_cancel),
                        enabled = true,
                        onClick = onCancelDelete,
                    )
                }
            }
            else -> {
                SheetActionRow(
                    label = stringResource(R.string.b25_a4_art_edit),
                    enabled = writable && canEdit && !state.actionBusy,
                    onClick = onEditText,
                )
                SheetActionRow(
                    label = stringResource(R.string.artifacts_rename),
                    enabled = writable && !state.actionBusy,
                    onClick = onOpenRename,
                )
                SheetActionRow(
                    label = stringResource(
                        if (viewer.artifact.starred) R.string.artifacts_unstar else R.string.artifacts_star,
                    ),
                    enabled = writable && !state.actionBusy,
                    onClick = onToggleStar,
                )
                SheetActionRow(
                    label = stringResource(R.string.action_delete),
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
    machineLabel: String,
    onSelectVersion: (Int) -> Unit,
    onTogglePin: (Int, Boolean) -> Unit,
    onRestoreVersion: (Int) -> Unit,
    onRefresh: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val versions = viewer.detail?.versions.orEmpty()

    ArtifactSheetContainer(title = stringResource(R.string.artifacts_versions), onDismiss = onDismiss) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (v in versions) {
                val toggle = pinToggle(versions, v.version, writable)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalArrangement = Arrangement.Center,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    CompactSheetButton(
                        label = stringResource(R.string.artifacts_version_short, v.version),
                        enabled = true,
                        onClick = { onSelectVersion(v.version) },
                    )
                    CompactSheetButton(
                        label = stringResource(if (v.pinned) R.string.threads_unpin else R.string.threads_pin),
                        enabled = !toggle.disabled && !state.actionBusy && !viewer.pinBusy,
                        onClick = { onTogglePin(v.version, !v.pinned) },
                    )
                    CompactSheetButton(
                        label = stringResource(R.string.artifacts_restore),
                        enabled = writable && !state.actionBusy,
                        onClick = { onRestoreVersion(v.version) },
                    )
                }
            }
            // The details with this note are not above a full page.
            versions.firstNotNullOfOrNull { pinToggle(versions, it.version, writable).reason }?.let { reason ->
                val strings = ResourcesArtifactStrings(LocalContext.current.resources)
                Text(
                    text = when (reason) {
                        PinDisableReason.LIMIT -> artifactPinLimitNoteMessage(strings)
                        PinDisableReason.OFFLINE -> artifactPinOfflineNoteMessage(machineLabel, strings)
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(top = 6.dp),
                )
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
                    label = stringResource(R.string.action_refresh),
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
