package si.goat.mobile.features.goatbotfull

import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FolderOpen
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.UUID
import si.goat.mobile.ui.features.thread.CameraCaptureUriStore
import si.goat.mobile.ui.features.thread.ComposerModelChip
import si.goat.mobile.ui.features.thread.ComposerModelPickerSheet
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val MAX_ATTACHMENT_PICK_COUNT = 8
private val COMPOSER_CAPSULE_RADIUS = 27.dp

/**
 * GOAT Bot chat composer matching RN `GoatBotComposer.tsx:310-420` and `GoatBotComposerMenu.tsx:37-61`
 * styled as the iOS trunk 27dp floating capsule (`GoatBotComposerViews.swift:10-220`):
 * - Attachment strip above the editor row
 * - `+` menu (Photo Library, Take Photo, Choose Files, New routine, Reset session, destructive Reset bot memory)
 * - Borderless editor inside the 27dp capsule
 * - Reused lane A3 `ComposerModelChip` + `ComposerModelPickerSheet` when models are available
 * - Dictation mic hidden on Android (`apps/mobile/src/native/voiceTranscription.ts:3-12` returns null)
 * - Circular danger Stop replacing circular primary Send while a turn is active and the draft is empty
 */
@Composable
internal fun GoatBotComposerBar(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val snapshot = state.snapshot
    val canSend = snapshot?.isOnline == true
    val oversize = GoatBotComposerRules.isOversize(state.composerText)

    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(MAX_ATTACHMENT_PICK_COUNT),
    ) { uris ->
        if (uris.isNotEmpty()) {
            viewModel.addAttachments(uris.map { resolveAttachmentFromUri(context, it, isImage = true) })
        }
    }
    // Full-resolution capture into an owned pending MediaStore row (lane A3 CameraCaptureUriStore): the
    // attachment carries the photo's content URI and real size for the uploader (review round 1 #3).
    var pendingCaptureUri by rememberSaveable { mutableStateOf<String?>(null) }
    val cameraLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { saved ->
        val uri = pendingCaptureUri?.let(Uri::parse) ?: return@rememberLauncherForActivityResult
        pendingCaptureUri = null
        if (saved && CameraCaptureUriStore.finalizePendingCaptureUri(context, uri)) {
            viewModel.addAttachments(listOf(resolveAttachmentFromUri(context, uri, isImage = true)))
        } else {
            CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
        }
    }
    val filePickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        if (uris.isNotEmpty()) {
            viewModel.addAttachments(uris.map { resolveAttachmentFromUri(context, it, isImage = false) })
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (oversize) {
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(12.dp),
                color = colors.dangerSurface,
                border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Text(
                    text = GoatBotComposerRules.oversizeMessage(state.composerText),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }

        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(COMPOSER_CAPSULE_RADIUS)),
            shape = RoundedCornerShape(COMPOSER_CAPSULE_RADIUS),
            color = colors.card,
            contentColor = colors.foreground,
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (state.attachments.isNotEmpty()) {
                    GoatBotAttachmentStrip(
                        attachments = state.attachments,
                        onRemove = viewModel::removeAttachment,
                    )
                }

                val selectedModel = snapshot?.selectedModel
                val availableModels = snapshot?.availableModels.orEmpty()
                if (selectedModel != null && availableModels.isNotEmpty()) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        ComposerModelChip(
                            selection = selectedModel,
                            model = availableModels.firstOrNull { it.id == selectedModel.modelId },
                            onClick = viewModel::openModelPicker,
                        )
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.Bottom,
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    val showPlusButton = state.composerMenuActions.isNotEmpty() ||
                        (!canSend && snapshot?.attachmentsSupported == true)
                    if (showPlusButton) {
                        GoatBotComposerPlusMenu(
                            // Take Photo needs a pending MediaStore row, which Android offers from API 29.
                            actions = state.composerMenuActions.filter {
                                it != GoatBotComposerMenuAction.TAKE_PHOTO || Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                            },
                            disabled = !canSend,
                            onAction = { action ->
                                when (action) {
                                    GoatBotComposerMenuAction.PHOTO_LIBRARY -> runCatching {
                                        photoPickerLauncher.launch(
                                            PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
                                        )
                                    }.onFailure {
                                        viewModel.reportAttachmentError("Could not open Photo Library.")
                                    }
                                    GoatBotComposerMenuAction.TAKE_PHOTO -> {
                                        val uri = CameraCaptureUriStore.createPendingCaptureUri(context)
                                        if (uri == null) {
                                            viewModel.reportAttachmentError("Camera is unavailable on this device.")
                                        } else {
                                            pendingCaptureUri = uri.toString()
                                            runCatching { cameraLauncher.launch(uri) }.onFailure {
                                                pendingCaptureUri = null
                                                CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
                                                viewModel.reportAttachmentError("Camera is unavailable on this device.")
                                            }
                                        }
                                    }
                                    GoatBotComposerMenuAction.CHOOSE_FILES -> runCatching {
                                        filePickerLauncher.launch(arrayOf("*/*"))
                                    }.onFailure {
                                        viewModel.reportAttachmentError("Could not open file picker.")
                                    }
                                    GoatBotComposerMenuAction.NEW_ROUTINE -> viewModel.requestNewRoutineDraft()
                                    GoatBotComposerMenuAction.RESET_SESSION -> viewModel.resetSession()
                                    GoatBotComposerMenuAction.RESET_BOT_MEMORY -> viewModel.requestResetBotMemory()
                                }
                            },
                        )
                    }

                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .padding(horizontal = 6.dp, vertical = 12.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (state.composerText.isEmpty()) {
                            Text(
                                text = GoatBotComposerRules.placeholder(botName),
                                style = MaterialTheme.typography.bodyLarge,
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        BasicTextField(
                            value = state.composerText,
                            onValueChange = viewModel::updateComposer,
                            enabled = canSend,
                            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                            cursorBrush = SolidColor(colors.foreground),
                            maxLines = 6,
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                            keyboardActions = KeyboardActions(onSend = { if (state.canSubmit) viewModel.send() }),
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }

                    // Dictation mic stays hidden on Android because RN `native/voiceTranscription.ts` returns null.
                    @Suppress("SimplifyBooleanWithConstants")
                    if (GoatBotVoiceSupport.TRANSCRIBER_AVAILABLE_ANDROID) {
                        // Intentionally unreachable on Android until native transcriber support lands.
                    }

                    if (state.showsStopAction) {
                        val stopLabel = if (state.isStoppingRun) {
                            "Stopping $botName's current turn"
                        } else {
                            "Stop $botName's current turn"
                        }
                        Box(
                            modifier = Modifier
                                .size(GoatTokens.MinTouchTarget)
                                .alpha(if (state.isStoppingRun) 0.5f else 1f)
                                .clickable(
                                    enabled = !state.isStoppingRun,
                                    role = Role.Button,
                                    onClick = viewModel::stopActiveRun,
                                )
                                .semantics { contentDescription = stopLabel },
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(34.dp)
                                    .clip(CircleShape)
                                    .background(colors.danger),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Stop,
                                    contentDescription = null,
                                    tint = colors.onPrimary,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
                    } else {
                        val sendEnabled = state.canSubmit && !state.isSending
                        Box(
                            modifier = Modifier
                                .size(GoatTokens.MinTouchTarget)
                                .alpha(if (sendEnabled) 1f else 0.35f)
                                .clickable(
                                    enabled = sendEnabled,
                                    role = Role.Button,
                                    onClick = viewModel::send,
                                )
                                .semantics { contentDescription = "Send message" },
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(34.dp)
                                    .clip(CircleShape)
                                    .background(colors.primary),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.ArrowUpward,
                                    contentDescription = null,
                                    tint = colors.onPrimary,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun GoatBotComposerPlusMenu(
    actions: List<GoatBotComposerMenuAction>,
    disabled: Boolean,
    onAction: (GoatBotComposerMenuAction) -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val canOpen = !disabled && actions.isNotEmpty()
    Box {
        IconButton(
            onClick = { if (canOpen) expanded = true },
            enabled = canOpen,
            modifier = Modifier
                .size(GoatTokens.MinTouchTarget)
                .alpha(if (canOpen) 1f else 0.5f),
        ) {
            Icon(
                imageVector = Icons.Rounded.Add,
                contentDescription = "Add to message",
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }
        DropdownMenu(
            expanded = expanded && canOpen,
            onDismissRequest = { expanded = false },
            containerColor = colors.card,
        ) {
            actions.forEach { action ->
                val tint = if (action.destructive) colors.danger else colors.foreground
                val icon = when (action) {
                    GoatBotComposerMenuAction.PHOTO_LIBRARY -> Icons.Outlined.Image
                    GoatBotComposerMenuAction.TAKE_PHOTO -> Icons.Outlined.PhotoCamera
                    GoatBotComposerMenuAction.CHOOSE_FILES -> Icons.Outlined.FolderOpen
                    GoatBotComposerMenuAction.NEW_ROUTINE -> Icons.Outlined.Schedule
                    GoatBotComposerMenuAction.RESET_SESSION -> Icons.Outlined.Refresh
                    GoatBotComposerMenuAction.RESET_BOT_MEMORY -> Icons.Outlined.DeleteOutline
                }
                DropdownMenuItem(
                    text = {
                        Text(
                            text = action.label,
                            style = MaterialTheme.typography.bodyMedium,
                            color = tint,
                        )
                    },
                    leadingIcon = {
                        Icon(
                            imageVector = icon,
                            contentDescription = null,
                            tint = tint,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    onClick = {
                        expanded = false
                        onAction(action)
                    },
                )
            }
        }
    }
}

@Composable
private fun GoatBotAttachmentStrip(
    attachments: List<GoatBotDraftAttachment>,
    onRemove: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 10.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        attachments.forEach { item ->
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Row(
                    modifier = Modifier.padding(start = 10.dp, end = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (item.isImage) Icons.Outlined.Image else Icons.Outlined.Description,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "${item.name} (${item.sizeLabel})",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 160.dp),
                    )
                    IconButton(
                        onClick = { onRemove(item.id) },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = "Remove attachment",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }
    }
}

/** Confirmation dialogs and model sheet owned by the GOAT Bot composer (`GoatBotScreen.tsx:1355`, `GoatBotComposerPane.tsx:345`). */
@Composable
internal fun GoatBotComposerDialogs(
    state: GoatBotFullUiState,
    botName: String,
    viewModel: GoatBotFullViewModel,
) {
    val colors = GoatTheme.colors
    if (state.pendingResetMemoryConfirmation) {
        AlertDialog(
            onDismissRequest = viewModel::cancelResetBotMemory,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foreground,
            title = {
                Text(
                    text = GoatBotResetMemoryCopy.title(botName),
                    style = MaterialTheme.typography.titleMedium,
                )
            },
            text = {
                Text(
                    text = GoatBotResetMemoryCopy.message(botName),
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmResetBotMemory,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = GoatBotResetMemoryCopy.CONFIRM,
                        color = colors.danger,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelResetBotMemory,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = GoatBotResetMemoryCopy.CANCEL,
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
        )
    }

    if (state.draftOccupiedAlertVisible) {
        AlertDialog(
            onDismissRequest = viewModel::dismissDraftOccupiedAlert,
            containerColor = colors.card,
            titleContentColor = colors.foreground,
            textContentColor = colors.foreground,
            title = {
                Text(
                    text = GoatBotDraftGuardCopy.DRAFT_OCCUPIED_TITLE,
                    style = MaterialTheme.typography.titleMedium,
                )
            },
            text = {
                Text(
                    text = GoatBotDraftGuardCopy.DRAFT_OCCUPIED_MESSAGE,
                    style = MaterialTheme.typography.bodyMedium,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::dismissDraftOccupiedAlert,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = GoatBotDraftGuardCopy.OK,
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            },
        )
    }

    val snapshot = state.snapshot
    if (state.modelPickerOpen && snapshot != null && snapshot.availableModels.isNotEmpty() && snapshot.selectedModel != null) {
        ComposerModelPickerSheet(
            models = snapshot.availableModels,
            selection = snapshot.selectedModel,
            onSelect = viewModel::selectModel,
            onDismiss = viewModel::closeModelPicker,
        )
    }
}

private fun resolveAttachmentFromUri(
    context: Context,
    uri: Uri,
    isImage: Boolean,
): GoatBotDraftAttachment {
    var name = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
        ?: if (isImage) "photo.jpg" else "file"
    var size = 0L
    val mimeType = context.contentResolver.getType(uri)
        ?: if (isImage) "image/jpeg" else "application/octet-stream"
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (nameIdx >= 0) {
                        cursor.getString(nameIdx)?.takeIf { it.isNotBlank() }?.let { name = it }
                    }
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        size = cursor.getLong(sizeIdx).coerceAtLeast(0L)
                    }
                }
            }
    }
    return GoatBotDraftAttachment(
        id = "${uri}-${UUID.randomUUID()}",
        name = name,
        mimeType = mimeType,
        sizeBytes = size,
        uriString = uri.toString(),
        isImage = isImage || mimeType.startsWith("image/", ignoreCase = true),
    )
}
