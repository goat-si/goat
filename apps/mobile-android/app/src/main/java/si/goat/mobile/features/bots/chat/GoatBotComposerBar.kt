package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.threads.composer.rememberMentionLabels
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.bots.work.BotImagePasteTarget
import si.goat.mobile.features.bots.work.BotPastedImages
import si.goat.mobile.features.bots.work.BotTypedApprovalComposer
import si.goat.mobile.features.bots.work.BotTypedApprovalHint
import si.goat.mobile.features.bots.work.rememberBotTypedApproval
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaContract
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension
import si.goat.mobile.features.threads.attach.platformPickImagesMaxLimit
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.features.threads.detail.CameraCaptureUriStore
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ComposerModelChip
import si.goat.mobile.features.threads.detail.ComposerModelPickerSheet
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.LiveVoiceTriggerButton
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallRunning

/**
 * Resolves the active [ComposerModelOption] for the GOAT Bot composer chip so the real active
 * provider glyph (never hardcoded null or generic CPU) is shown both before and after the host's
 * full provider catalog arrives.
 */
internal fun resolveBotComposerModelOption(
    selection: ComposerSelection,
    availableModels: List<ComposerModelOption>,
): ComposerModelOption {
    val exact = ComposerModelOption.resolve(
        models = availableModels,
        modelId = selection.modelId,
        providerInstanceId = selection.providerInstanceId,
    )
    val resolvedProvider = exact?.provider?.takeIf { it.isNotBlank() }
        ?: selection.providerInstanceId?.takeIf { it.isNotBlank() }
            ?.let { inst ->
                val kind = GoatProviderKind.resolve(inst, selection.modelId)
                if (kind != GoatProviderKind.GENERIC) kind.displayName else inst
            }
        ?: GoatProviderKind.resolve(null, selection.modelId)
            .takeIf { it != GoatProviderKind.GENERIC }
            ?.displayName
        ?: ""
    return exact?.copy(provider = resolvedProvider) ?: ComposerModelOption(
        id = selection.modelId,
        label = selection.modelLabel.ifBlank { selection.modelId },
        provider = resolvedProvider,
        efforts = selection.effort.takeIf { it.isNotBlank() }?.let(::listOf).orEmpty(),
        modes = emptyList(),
        providerInstanceId = selection.providerInstanceId,
    )
}

/**
 * Resolves 2-row expansion for [GoatBotComposerBar] matching `ThreadComposerBar` & iOS
 * `GoatBotComposerLayoutMode`: expands cleanly for attachments, explicit newlines, or soft-wrapped
 * multiline drafts with a hysteresis latch so layout never oscillates between 1-row and 2-row modes.
 */
internal fun resolveGoatBotComposerExpanded(
    text: String,
    hasAttachments: Boolean,
    wrappedLineCount: Int,
    latchedWrapLength: Int?,
): Pair<Boolean, Int?> {
    if (text.isEmpty()) return hasAttachments to null
    val nextLatch = when {
        wrappedLineCount > 1 -> latchedWrapLength ?: text.length
        latchedWrapLength != null && text.length < (latchedWrapLength - 4).coerceAtLeast(1) -> null
        else -> latchedWrapLength
    }
    val expanded = hasAttachments || text.contains('\n') || nextLatch != null
    return expanded to nextLatch
}

internal fun goatBotComposerPlaceholder(state: GoatBotFullUiState): String {
    val hasPendingApproval = state.rows.any { row ->
        row is GoatBotChatRow.Item &&
            row.entry is GoatBotEntry.Approval &&
            row.entry.request.requestId !in state.closedApprovalIds
    }
    return if (hasPendingApproval) "Decline with feedback" else "Ask anything"
}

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
    voiceTranscriber: VoiceTranscriber? = null,
    onStartLiveVoice: (() -> Unit)? = null,
    isFocused: Boolean = !state.homeSheetOpen,
    approvalAuthorizer: M4CBiometricAuthorizer? = null,
) {
    val slice = buildGoatBotComposerRenderSlice(state = state, botName = botName)
    GoatBotComposerBarContent(
        slice = slice,
        viewModel = viewModel,
        modifier = modifier,
        voiceTranscriber = voiceTranscriber,
        onStartLiveVoice = onStartLiveVoice,
        isFocused = isFocused,
        typedApproval = rememberBotTypedApproval(state, viewModel, approvalAuthorizer),
    )
}

@Composable
private fun GoatBotComposerBarContent(
    slice: GoatBotComposerRenderSlice,
    viewModel: GoatBotFullViewModel,
    modifier: Modifier,
    voiceTranscriber: VoiceTranscriber?,
    onStartLiveVoice: (() -> Unit)?,
    isFocused: Boolean,
    typedApproval: BotTypedApprovalComposer,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val coreClient = LocalRichContentScope.current?.host as? GoatCoreClient
    val canSend = slice.canSend
    val oversize = GoatBotComposerRules.isOversize(slice.composerText)
    val latestExistingCount by rememberUpdatedState(slice.attachments.size)
    val latestMaxUploadBytes by rememberUpdatedState(slice.maxUploadBytes)
    val triggers = rememberGoatBotComposerTriggerController(slice, viewModel, coreClient, scope)

    fun ingestPickedUris(
        uris: List<Uri>,
        fromVisualMediaPicker: Boolean,
        resolve: suspend (Uri) -> GoatBotAttachmentResolution = { uri ->
            resolveGoatBotAttachmentFromUri(
                context = context,
                uri = uri,
                fromVisualMediaPicker = fromVisualMediaPicker,
                maxVideoBytes = latestMaxUploadBytes,
            )
        },
        onRead: () -> Unit = {},
    ) {
        if (uris.isEmpty()) return onRead()
        scope.launch {
            try {
                val remaining = (COMPOSER_MAX_ATTACHMENTS - latestExistingCount).coerceAtLeast(0)
                if (remaining <= 0) {
                    viewModel.reportAttachmentError("You can attach up to $COMPOSER_MAX_ATTACHMENTS items per message.")
                    return@launch
                }
                val cappedUris = uris.take(remaining)
                val overflow = uris.size > remaining
                val resolved = cappedUris.map { uri -> resolve(uri) }
                val accepted = resolved.mapNotNull { it.attachment }
                val firstError = resolved.firstNotNullOfOrNull { it.errorMessage }
                    ?: if (overflow) "You can attach up to $COMPOSER_MAX_ATTACHMENTS items per message." else null
                if (accepted.isNotEmpty()) viewModel.addAttachments(accepted)
                if (firstError != null) viewModel.reportAttachmentError(firstError)
            } finally {
                onRead()
            }
        }
    }

    // Pasted images join the message as a pick's files do (RN GoatBotComposer.tsx:365).
    val ingestPastedUris = { uris: List<Uri>, onRead: () -> Unit ->
        ingestPickedUris(uris, fromVisualMediaPicker = true, onRead = onRead, resolve = { uri ->
            val pasted = BotPastedImages.copy(context, uri)
            if (pasted == null) {
                GoatBotAttachmentResolution(errorMessage = "Could not read the pasted image.")
            } else {
                val copied = resolveGoatBotAttachmentFromUri(context, pasted.file, fromVisualMediaPicker = true, maxVideoBytes = latestMaxUploadBytes)
                copied.copy(attachment = copied.attachment?.copy(mimeType = pasted.mimeType))
            }
        })
    }
    val latestIngestPasted by rememberUpdatedState(ingestPastedUris)
    val onDroppedImageUris = remember { { uris: List<Uri> -> latestIngestPasted(uris) {} } }

    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = DynamicPickVisualMediaContract,
    ) { uris ->
        ingestPickedUris(uris, fromVisualMediaPicker = true)
    }
    // Full-resolution capture into an owned pending MediaStore row (lane A3 CameraCaptureUriStore): the
    // attachment carries the photo's content URI and real size for the uploader (review round 1 #3).
    var pendingCaptureUri by rememberSaveable { mutableStateOf<String?>(null) }
    val cameraLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { saved ->
        val uri = pendingCaptureUri?.let(Uri::parse) ?: return@rememberLauncherForActivityResult
        pendingCaptureUri = null
        scope.launch {
            if (!saved) {
                withContext(NonCancellable + Dispatchers.IO) {
                    CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
                }
                return@launch
            }
            val finalized = withContext(NonCancellable + Dispatchers.IO) {
                CameraCaptureUriStore.finalizePendingCaptureUri(context, uri)
            }
            if (!finalized) {
                withContext(NonCancellable + Dispatchers.IO) {
                    CameraCaptureUriStore.deletePendingCaptureUri(context, uri)
                }
                viewModel.reportAttachmentError("Could not read the captured photo.")
                return@launch
            }
            val resolved = resolveGoatBotAttachmentFromUri(
                context = context,
                uri = uri,
                fromVisualMediaPicker = true,
                maxVideoBytes = latestMaxUploadBytes,
            )
            resolved.attachment?.let { viewModel.addAttachments(listOf(it)) }
            resolved.errorMessage?.let(viewModel::reportAttachmentError)
        }
    }
    val filePickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        ingestPickedUris(uris, fromVisualMediaPicker = false)
    }

    val clearTracker = remember(slice.conversationKey) {
        GoatBotExternalClearTracker(initialSendGeneration = slice.sendGeneration)
    }
    val externalRevision = clearTracker.previewRevision(
        sendGeneration = slice.sendGeneration,
        composerText = slice.composerText,
    )
    SideEffect {
        clearTracker.commit(
            sendGeneration = slice.sendGeneration,
            composerText = slice.composerText,
        )
    }

    var wrappedLineCount by remember(slice.conversationKey) { mutableStateOf(1) }
    var latchedWrapLength by remember(slice.conversationKey) { mutableStateOf<Int?>(null) }
    val (expanded, nextLatch) = resolveGoatBotComposerExpanded(
        text = slice.composerText,
        hasAttachments = slice.attachments.isNotEmpty(),
        wrappedLineCount = wrappedLineCount,
        latchedWrapLength = latchedWrapLength,
    )
    SideEffect {
        if (nextLatch != latchedWrapLength) latchedWrapLength = nextLatch
    }
    val selectedModel = slice.selectedModel
    val availableModels = slice.availableModels
    val hasModelPicker = selectedModel != null && availableModels.isNotEmpty()
    val showModelChip = selectedModel != null
    val showPlusButton = slice.composerMenuActions.isNotEmpty() ||
        (!canSend && slice.attachmentsSupported)
    val stopLabel = if (slice.isStoppingRun) {
        "Stopping ${slice.botName}'s current turn"
    } else {
        "Stop ${slice.botName}'s current turn"
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset)
            .padding(top = 4.dp, bottom = 10.dp),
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
                    text = GoatBotComposerRules.oversizeMessage(slice.composerText),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }

        if (triggers.sections.isNotEmpty()) {
            GoatBotTriggerPopover(
                sections = triggers.sections,
                onSelect = triggers.onSelectRow,
                onDismiss = triggers.onDismissPopover,
            )
        }
        triggers.targetBot?.let { chosenBot ->
            GoatBotTargetChip(
                target = chosenBot,
                onClear = triggers.onClearTargetBot,
            )
        }
        val hasDraft = slice.composerText.isNotBlank() || slice.attachments.isNotEmpty()
        val dictationActive = voiceTranscriber != null &&
            isGoatBotDictationActive(slice.environmentId, slice.activeThreadId)
        val onPasteImages = ingestPastedUris.takeIf { canSend && slice.attachmentsSupported && !dictationActive }
        val hasExtras = slice.attachments.isNotEmpty() || triggers.targetBot != null
        BotTypedApprovalHint(typedApproval.word(slice.composerText, hasExtras))
        slice.followUpMode?.let { GoatBotFollowUpModeRow(it, viewModel::selectFollowUpMode) }

        GoatComposerCapsule(
            modifier = Modifier.fillMaxWidth(),
            expanded = expanded || dictationActive,
            leading = {
                if (showPlusButton) {
                    GoatBotComposerPlusMenu(
                        // Take Photo needs a pending MediaStore row, which Android offers from API 29.
                        actions = slice.composerMenuActions.filter {
                            it != GoatBotComposerMenuAction.TAKE_PHOTO || Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
                        },
                        disabled = !canSend,
                        onAction = { action ->
                            when (action) {
                                GoatBotComposerMenuAction.PHOTO_LIBRARY -> {
                                    val remaining = (COMPOSER_MAX_ATTACHMENTS - slice.attachments.size).coerceAtLeast(0)
                                    if (remaining <= 0) {
                                        viewModel.reportAttachmentError("You can attach up to $COMPOSER_MAX_ATTACHMENTS items per message.")
                                    } else {
                                        val maxItems = minOf(remaining, platformPickImagesMaxLimit()).coerceAtLeast(1)
                                        val mediaType = resolveGoatBotMediaPickerType(
                                            attachmentsSupported = slice.attachmentsSupported,
                                            maxUploadBytes = slice.maxUploadBytes,
                                        )
                                        runCatching {
                                            photoPickerLauncher.launch(
                                                DynamicPickVisualMediaInput(
                                                    request = PickVisualMediaRequest(mediaType),
                                                    maxItems = maxItems,
                                                ),
                                            )
                                        }.onFailure {
                                            viewModel.reportAttachmentError("Could not open Photo Library.")
                                        }
                                    }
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
                } else {
                    Spacer(Modifier.width(14.dp))
                }
            },
            accessory = if (slice.attachments.isEmpty()) {
                null
            } else {
                {
                    GoatBotAttachmentStrip(
                        attachments = slice.attachments,
                        onRemove = viewModel::removeAttachment,
                    )
                }
            },
            field = {
                BotImagePasteTarget(onImages = onPasteImages) {
                    GoatComposerFieldText(
                        value = slice.composerText,
                        visualTransformation = rememberMentionLabels(),
                        reviseEdit = ComposerMentionLinks::keepWhole,
                        onValueChange = triggers.onTextEdited,
                        placeholder = slice.placeholder,
                        enabled = slice.canType,
                        externalRevision = externalRevision + triggers.triggerRevision,
                        resetKey = slice.conversationKey,
                        onPasteImageUris = onPasteImages?.let { onDroppedImageUris },
                        onTextLayout = { layout ->
                            if (layout.lineCount != wrappedLineCount) wrappedLineCount = layout.lineCount
                        },
                    )
                }
            },
            rail = if (!showModelChip && voiceTranscriber == null) {
                null
            } else {
                {
                    if (showModelChip && !dictationActive) {
                        val activeSelection = selectedModel!!
                        val modelOption = resolveBotComposerModelOption(activeSelection, availableModels)
                        if (expanded) {
                            ComposerModelChip(
                                selection = activeSelection,
                                model = modelOption,
                                onClick = { if (hasModelPicker && canSend) viewModel.openModelPicker() },
                            )
                        } else {
                            ComposerCompactModelTrigger(
                                selection = activeSelection,
                                model = modelOption,
                                enabled = hasModelPicker && canSend,
                                onClick = viewModel::openModelPicker,
                            )
                        }
                    }
                    if (voiceTranscriber != null) {
                        GoatBotDictationControl(
                            environmentId = slice.environmentId,
                            threadId = slice.activeThreadId,
                            botName = slice.botName,
                            transcriber = voiceTranscriber,
                            draftText = slice.composerText,
                            disabled = !canSend,
                            isFocused = isFocused,
                            onDraftChange = viewModel::updateComposer,
                            onSend = viewModel::send,
                        )
                    }
                }
            },
            action = {
                if (!hasDraft && !slice.showsStopAction && !dictationActive && onStartLiveVoice != null) {
                    LiveVoiceTriggerButton(
                        enabled = canSend && !slice.isSending,
                        isActive = rememberLiveVoiceCallRunning(),
                        onClick = onStartLiveVoice,
                    )
                } else {
                    GoatComposerSendButton(
                        canSend = slice.canSubmit && !slice.isSending && !triggers.isSendingWithContext && !dictationActive && !typedApproval.busy,
                        isRunning = slice.showsStopAction,
                        onSend = { typedApproval.send(slice.composerText, hasExtras, triggers.onDispatchSend) },
                        onStop = viewModel::stopActiveRun,
                        stopPending = slice.isStoppingRun,
                        sendContentDescription = "Send message",
                        stopContentDescription = stopLabel,
                    )
                }
            },
        )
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
    val mapped = remember(attachments) {
        attachments.map { item ->
            val isImg = item.isImage || isImageMimeOrExtension(item.name, item.mimeType)
            ComposerAttachment(
                id = item.id,
                name = item.name,
                kind = if (isImg) AttachmentKind.IMAGE else AttachmentKind.FILE,
                sizeLabel = item.sizeLabel,
                uriString = item.uriString,
                mimeType = item.mimeType,
                sizeBytes = item.sizeBytes,
            )
        }
    }
    Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
        ComposerAttachmentStrip(
            attachments = mapped,
            onRemove = onRemove,
        )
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
