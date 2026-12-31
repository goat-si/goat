package si.goat.mobile.features.bots.chat

import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.DockMessageEffect
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.quotes.ComposerQuote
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
import si.goat.mobile.features.threads.attach.rememberComposerAttachmentViewer
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.rememberComposerLineFit
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.features.threads.detail.ComposerModelPickerSheet
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.components.GoatSpinner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.LiveVoiceTriggerButton
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallRunning
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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

internal fun goatBotComposerPlaceholder(state: GoatBotFullUiState): String {
    val hasPendingApproval = state.rows.any { row ->
        row is GoatBotChatRow.Item &&
            row.entry is GoatBotEntry.Approval &&
            row.entry.request.requestId !in state.closedApprovalIds
    }
    return if (hasPendingApproval) DECLINE_PLACEHOLDER else "Ask anything"
}

private const val DECLINE_PLACEHOLDER = "Decline with feedback"

/** The state keeps the English sentence, and the field shows it in the person's language. */
@Composable
private fun localizedComposerPlaceholder(placeholder: String): String = stringResource(
    if (placeholder == DECLINE_PLACEHOLDER) R.string.b29_composer_decline_with_feedback else R.string.b29_composer_ask_anything,
)

/**
 * GOAT Bot chat composer matching RN `GoatBotComposer.tsx:310-420` and `GoatBotComposerMenu.tsx:37-61`
 * styled as the iOS trunk 27dp floating capsule (`GoatBotComposerViews.swift:10-220`):
 * - Attachment strip above the editor row
 * - `+` menu (Photo Library, Take Photo, Choose Files, New routine, Reset session, destructive Reset bot memory)
 * - Borderless editor inside the 27dp capsule
 * - Reused lane A3 `ComposerCompactModelTrigger` + `ComposerModelPickerSheet` when models are available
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
    val triggers = rememberGoatBotComposerTriggerController(slice, viewModel, coreClient, scope)

    val limitMessage = stringResource(R.string.a8_composer_err_max_attachments, COMPOSER_MAX_ATTACHMENTS)
    val attachmentNotice = if (slice.attachmentRelayUnavailable) stringResource(R.string.bot_attachment_relay_unavailable) else null
    val ingestPastedUris: (List<Uri>, () -> Unit) -> Unit = { uris, onRead ->
        if (attachmentNotice != null) {
            onRead()
            viewModel.reportAttachmentError(attachmentNotice)
        } else viewModel.importAttachments(slice.draftKey, uris.size, limitMessage, onRead) { index ->
            val pasted = BotPastedImages.copy(context, uris[index])
            if (pasted == null) {
                GoatBotAttachmentResolution(errorMessage = "Could not read the pasted image.")
            } else {
                val copied = resolveGoatBotAttachmentFromUri(context, pasted.file, fromVisualMediaPicker = true, maxVideoBytes = slice.maxUploadBytes)
                copied.copy(attachment = copied.attachment?.copy(mimeType = pasted.mimeType))
            }
        }
    }
    val latestIngestPasted by rememberUpdatedState(ingestPastedUris)
    val onDroppedImageUris = remember { { uris: List<Uri> -> latestIngestPasted(uris) {} } }

    var pickerDraft by rememberSaveable { mutableStateOf<String?>(null) }
    var pickerLimit by rememberSaveable { mutableStateOf<Long?>(null) }
    fun acceptPicked(uris: List<Uri>, media: Boolean) {
        val key = pickerDraft
        val limit = pickerLimit
        pickerDraft = null
        pickerLimit = null
        viewModel.importAttachments(key, uris.size, limitMessage) { index ->
            resolveGoatBotAttachmentFromUri(context, uris[index], fromVisualMediaPicker = media, maxVideoBytes = limit)
        }
    }
    val photoPickerLauncher = rememberLauncherForActivityResult(DynamicPickVisualMediaContract) { acceptPicked(it, true) }
    val filePickerLauncher = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { acceptPicked(it, false) }
    val takePhoto = rememberGoatBotTakePhoto(
        onPhoto = { key, read ->
            viewModel.importAttachments(key, 1, limitMessage) {
                val uri = read()
                if (uri == null) GoatBotAttachmentResolution(errorMessage = "Could not read the captured photo.")
                else resolveGoatBotAttachmentFromUri(context, uri, fromVisualMediaPicker = true, maxVideoBytes = null)
            }
        },
        onError = viewModel::reportAttachmentError,
    )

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

    val lineFit = rememberComposerLineFit()
    val mentionLabels = rememberMentionLabels()
    val expanded = slice.hasExtras || lineFit.needsSeveralLines(slice.composerText, mentionLabels)
    val selectedModel = slice.selectedModel
    val availableModels = slice.availableModels
    val hasModelPicker = selectedModel != null && availableModels.isNotEmpty()
    val showModelChip = selectedModel != null
    val showPlusButton = !slice.editsQueued &&
        (slice.composerMenuActions.isNotEmpty() || (!canSend && slice.attachmentsSupported))
    val copy = threadCopy()
    val stopLabel = copy(if (slice.isStoppingRun) "Stopping ${slice.botName}'s current turn" else "Stop ${slice.botName}'s current turn")

    Column(
        modifier = modifier
            .goatChatColumn()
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
            GoatBotTargetBar(
                target = chosenBot,
                bot = triggers.targetFace,
                onClear = triggers.onClearTargetBot,
            )
        }
        val hasDraft = slice.preparingAttachments || slice.composerText.isNotBlank() || slice.attachments.isNotEmpty()
        val dictationActive = voiceTranscriber != null &&
            isGoatBotDictationActive(slice.environmentId, slice.activeThreadId)
        val onPasteImages = ingestPastedUris.takeIf {
            !dictationActive && slice.canType && !slice.editsQueued && (slice.attachmentsSupported || attachmentNotice != null)
        }
        var pendingSecretDispatch by remember(slice.conversationKey) { mutableStateOf<(() -> Unit)?>(null) }
        pendingSecretDispatch?.let { sendAnyway ->
            val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
            AlertDialog(
                onDismissRequest = { pendingSecretDispatch = null },
                containerColor = colors.card,
                titleContentColor = colors.foreground,
                textContentColor = colors.foreground,
                title = { Text(if (isKo) "메시지에 비밀 키가 포함되어 있습니다" else "Secret key detected in message") },
                text = {
                    Text(
                        if (isKo) {
                            "전송하기 전에 API 키나 토큰을 숨길 수 있습니다."
                        } else {
                            "You can remove detected API keys or tokens before sending."
                        },
                    )
                },
                confirmButton = {
                    TextButton(onClick = {
                        val cleaned = si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(slice.composerText)
                        viewModel.updateComposerOf(slice.draftKey, cleaned)
                        pendingSecretDispatch = null
                    }) {
                        Text(if (isKo) "키 숨기기" else "Hide key")
                    }
                },
                dismissButton = {
                    TextButton(onClick = {
                        pendingSecretDispatch = null
                        sendAnyway()
                    }) {
                        Text(if (isKo) "그대로 보내기" else "Send anyway", color = colors.danger)
                    }
                },
            )
        }
        fun guardSecretSend(dispatch: () -> Unit) {
            if (si.goat.mobile.features.secrets.ComposerSecretScanner.detect(slice.composerText).isNotEmpty()) {
                pendingSecretDispatch = dispatch
            } else {
                dispatch()
            }
        }
        val hasExtras = slice.hasExtras || triggers.targetBot != null
        DockMessageEffect(
            LocalGoatNavigator.current.state.dockDraft, WorkspaceTab.BOTS,
            destination = slice.draftKey,
            // A queued message that is being edited is not a draft, so nothing would keep the words.
            ready = slice.draftKey != null && !slice.editsQueued,
            text = slice.composerText,
            isFree = !hasExtras,
            choices = listOf(slice.draftKey, slice.target, slice.attachments, slice.quote, slice.selectedModel),
            // With an open approval the words could read as its answer.
            canSend = slice.canSubmit && !typedApproval.isAsked,
            onText = viewModel::updateComposer,
            onSend = { guardSecretSend(triggers.onDispatchSend) },
        )
        BotTypedApprovalHint(typedApproval.word(slice.composerText, hasExtras), typedApproval.refusal(slice.composerText))
        slice.followUpMode?.takeIf { triggers.targetBot == null }?.let { GoatBotFollowUpModeRow(it, viewModel::selectFollowUpMode) }
        if (slice.editsQueued) GoatBotQueuedEditRow(viewModel::cancelQueuedEdit)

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
                        attachmentNotice = attachmentNotice,
                        disabled = !canSend && !slice.canAttach && !slice.attachmentRelayUnavailable,
                        onAction = { action ->
                            when (action) {
                                GoatBotComposerMenuAction.PHOTO_LIBRARY -> {
                                    val remaining = (COMPOSER_MAX_ATTACHMENTS - slice.attachments.size).coerceAtLeast(0)
                                    if (remaining <= 0) {
                                        viewModel.reportAttachmentError(limitMessage)
                                    } else {
                                        val maxItems = minOf(remaining, platformPickImagesMaxLimit()).coerceAtLeast(1)
                                        val mediaType = resolveGoatBotMediaPickerType(
                                            attachmentsSupported = slice.attachmentsSupported,
                                            maxUploadBytes = slice.maxUploadBytes,
                                        )
                                        runCatching {
                                            pickerDraft = slice.draftKey
                                            pickerLimit = slice.maxUploadBytes
                                            photoPickerLauncher.launch(
                                                DynamicPickVisualMediaInput(
                                                    request = PickVisualMediaRequest(mediaType),
                                                    maxItems = maxItems,
                                                ),
                                            )
                                        }.onFailure {
                                            viewModel.reportAttachmentError(context.getString(R.string.a8_composer_err_could_not_open_photo_library))
                                        }
                                    }
                                }
                                GoatBotComposerMenuAction.TAKE_PHOTO -> {
                                    if (slice.attachments.size >= COMPOSER_MAX_ATTACHMENTS) viewModel.reportAttachmentError(limitMessage)
                                    else takePhoto(slice.draftKey)
                                }
                                GoatBotComposerMenuAction.CHOOSE_FILES -> runCatching {
                                    pickerDraft = slice.draftKey
                                    pickerLimit = slice.maxUploadBytes
                                    filePickerLauncher.launch(arrayOf("*/*"))
                                }.onFailure {
                                    viewModel.reportAttachmentError(context.getString(R.string.a8_composer_err_could_not_open_file_picker))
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
            accessory = if (!slice.hasExtras) {
                null
            } else {
                {
                    Column {
                        slice.quote?.let { quote ->
                            ComposerQuote(quote, onRemove = if (slice.isSending || slice.editsQueued) null else ({ viewModel.setQuote(null) }))
                        }
                        if (slice.preparingAttachments) {
                            Row(
                                Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                GoatSpinner(Modifier.size(16.dp), color = colors.foregroundMuted, strokeWidth = 2.dp)
                                Text(stringResource(R.string.bot_preparing_attachment), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            }
                        }
                        if (slice.attachments.isNotEmpty()) GoatBotAttachmentStrip(
                            attachments = slice.attachments, onRemove = viewModel::removeAttachment, canRemove = !slice.isSending,
                        )
                    }
                }
            },
            field = {
                BotImagePasteTarget(onImages = onPasteImages) {
                    GoatComposerFieldText(
                        value = slice.composerText,
                        visualTransformation = mentionLabels,
                        reviseEdit = ComposerMentionLinks::keepWhole,
                        onValueChange = triggers.onTextEdited,
                        placeholder = localizedComposerPlaceholder(slice.placeholder),
                        enabled = slice.canType,
                        modifier = Modifier.adaptiveComposerInput(),
                        externalRevision = externalRevision + triggers.triggerRevision,
                        resetKey = slice.conversationKey,
                        onPasteImageUris = onPasteImages?.let { onDroppedImageUris },
                        onTextLayout = { lineFit.onTextLayout(it, expanded || dictationActive) },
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
                        ComposerCompactModelTrigger(
                            selection = activeSelection,
                            model = modelOption,
                            enabled = hasModelPicker && canSend,
                            onClick = viewModel::openModelPicker,
                            modifier = Modifier.weight(1f, fill = false),
                            expanded = expanded,
                        )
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
                            onDraftChange = { viewModel.updateComposerOf(slice.draftKey, it) },
                            onSend = { guardSecretSend(viewModel::send) },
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
                        onSend = { guardSecretSend { typedApproval.send(slice.composerText, hasExtras, triggers.onDispatchSend) } },
                        onStop = viewModel::stopActiveRun,
                        stopPending = slice.isStoppingRun,
                        sendContentDescription = copy("Send message"),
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
    attachmentNotice: String?,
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
                contentDescription = threadCopy()("Add to message"),
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }
        DropdownMenu(
            expanded = expanded && canOpen,
            onDismissRequest = { expanded = false },
            containerColor = colors.card,
        ) {
            if (attachmentNotice != null) {
                Text(attachmentNotice, Modifier.widthIn(max = 256.dp).padding(horizontal = 16.dp, vertical = 8.dp),
                    color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
            }
            actions.forEach { action ->
                val blocked = attachmentNotice != null && when (action) {
                    GoatBotComposerMenuAction.PHOTO_LIBRARY, GoatBotComposerMenuAction.TAKE_PHOTO, GoatBotComposerMenuAction.CHOOSE_FILES -> true
                    else -> false
                }
                val tint = if (blocked) colors.foregroundTertiary else if (action.destructive) colors.danger else colors.foreground
                val icon = when (action) {
                    GoatBotComposerMenuAction.PHOTO_LIBRARY -> Icons.Outlined.Image
                    GoatBotComposerMenuAction.TAKE_PHOTO -> Icons.Outlined.PhotoCamera
                    GoatBotComposerMenuAction.CHOOSE_FILES -> Icons.Outlined.FolderOpen
                    GoatBotComposerMenuAction.NEW_ROUTINE -> Icons.Outlined.Schedule
                    GoatBotComposerMenuAction.RESET_SESSION -> Icons.Outlined.Refresh
                    GoatBotComposerMenuAction.RESET_BOT_MEMORY -> Icons.Outlined.DeleteOutline
                }
                DropdownMenuItem(
                    enabled = !blocked,
                    text = {
                        Text(
                            text = stringResource(action.label),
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
internal fun GoatBotAttachmentStrip(
    attachments: List<GoatBotDraftAttachment>,
    onRemove: (String) -> Unit,
    canRemove: Boolean = true,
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
            canRemove = canRemove,
            onOpen = rememberComposerAttachmentViewer(mapped),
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
                        text = stringResource(R.string.action_ok),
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
            offersModelOptions = false,
        )
    }
}
