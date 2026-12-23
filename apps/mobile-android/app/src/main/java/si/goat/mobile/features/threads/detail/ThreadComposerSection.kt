package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.liveview.overlay.Wave11FDictationControl
import si.goat.mobile.features.liveview.overlay.wave11fDictationActive
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.secrets.ComposerPasteRoute
import si.goat.mobile.features.secrets.LocalComposerSecretPaste
import si.goat.mobile.features.secrets.SecretVaultStrings
import si.goat.mobile.features.secrets.ThreadComposerSecretsSlot
import si.goat.mobile.features.secrets.rememberSecretProviders
import si.goat.mobile.features.secrets.rememberThreadComposerSecrets
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.composer.ThreadDraftAttachmentStrip
import si.goat.mobile.features.threads.composer.rememberComposerSendChoice
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallRunning
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceEntry
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.LocalGoatComposerSendChoice

private data class ThreadComposerFeedSlice(
    val errorMessage: String?,
    val hasOpenRequest: Boolean,
    val hasPendingApproval: Boolean,
    /** A saved approval shows, and nobody knows yet whether it is still open. */
    val isCheckingApproval: Boolean,
    val canOperateThread: Boolean,
    val heldTurnId: String?,
    val hasUsageLimitCard: Boolean,
    val link: ThreadLinkPresentation,
    val hasMessages: Boolean,
    /** False for a thread that is gone, or on a computer this phone has to sign in to. */
    val canReceive: Boolean,
)

private fun ThreadFeedUiState.composerSlice() = ThreadComposerFeedSlice(
    errorMessage = errorMessage,
    hasOpenRequest = question != null || approval != null || secretRequest != null || handoffRequest != null || pendingResend != null || usageLimitRecovery != null,
    // A saved approval takes no answer yet, so what is typed stays an ordinary message.
    hasPendingApproval = approval != null && !approvalClosed && presentation.confirmsRequests,
    isCheckingApproval = approval != null && !presentation.confirmsRequests,
    canOperateThread = canOperateThread,
    heldTurnId = heldTurnId,
    hasUsageLimitCard = usageLimitRecovery != null,
    link = presentation.link,
    hasMessages = presentation is ThreadContentPresentation.Ready,
    canReceive = (presentation as? ThreadContentPresentation.Unavailable)?.problem.let { it != ThreadLoadProblem.DELETED && it != ThreadLoadProblem.SIGN_IN },
)

@Composable
internal fun ThreadComposerSection(
    threadId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    viewModel: ThreadViewModel,
    feedController: ThreadFeedController,
    controlCoordinator: ThreadControlCoordinator,
    draftStore: ThreadDraftStore?,
    wave11f: Wave11FThreadSurfaces,
    onOpenThread: ((String) -> Unit)? = null,
    operations: ThreadOperationsController,
    ref: GoatThreadRef,
    /** Outlives the composition, so a send in progress is not cut off by leaving the thread. */
    scope: CoroutineScope,
    /** The cards of open requests. They share the height of the other bars. */
    requests: @Composable () -> Unit = {},
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val feedSliceFlow = remember(feedController) {
        feedController.uiState
            .map { it.composerSlice() }
            .distinctUntilChanged()
    }
    val initialFeedSlice = remember(feedController) { feedController.uiState.value.composerSlice() }
    val feedSlice by feedSliceFlow.collectAsStateWithLifecycle(initialValue = initialFeedSlice)
    ThreadLinkAnnouncements(feedSlice.link)
    val threadKey = coreClient.threadKey(ref.environmentId, ref.threadId)
    val providerSubagent = remember(coreClient, threadKey, feedSlice.canOperateThread, state.hasSnapshot) {
        if (state.hasSnapshot) providerSubagentThread(coreClient, threadKey, feedSlice.canOperateThread) else null
    }
    if (providerSubagent != null) {
        requests()
        ThreadProviderSubagentBar(
            modelLabel = state.composerSelection.modelLabel.ifBlank { state.title },
            status = stringResource(if (state.isStreaming) R.string.bots_status_running else R.string.bots_status_idle),
            onOpenParent = providerSubagent.parentThreadKey?.let { parent -> onOpenThread?.let { open -> { open(parent) } } },
        )
        return
    }
    val compactFirst = rememberCompactBeforeSend(
        coreClient, threadKey, scope, state,
        isIdle = state.hasSnapshot && !state.isOffline && !state.isStreaming && !state.isSending && state.outbox.isEmpty() &&
            !feedSlice.hasOpenRequest && feedSlice.heldTurnId == null && feedSlice.canOperateThread && state.items.isNotEmpty(),
    )

    val secrets = rememberThreadComposerSecrets(ref.environmentId, ref.threadId)
    val popover = state.popoverState
    if (popover != null && popover.isVisible) {
        ThreadComposerPopover(
            state = popover,
            onSelect = { row ->
                val addsSecret = row.id == ComposerTriggerMenuLogic.SECRET_COMMAND_ID
                if (addsSecret) secrets.open()
                viewModel.selectPopoverRow(
                    row = if (addsSecret) row.copy(insertText = "") else row,
                    onOpenBoard = { wave11f.openBoard() },
                    onOpenThread = onOpenThread,
                )
            },
            onDismiss = viewModel::dismissPopover,
        )
    }

    if (state.feedbackMessage != null || (feedSlice.errorMessage != null && !feedSlice.hasOpenRequest)) {
        val generic = stringResource(R.string.b23t_notice_generic)
        Box(modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp)) {
            GoatFeedbackBanner(
                message = state.feedbackMessage ?: ThreadNoticeText.clean(feedSlice.errorMessage.orEmpty()) { generic },
                isWarning = true,
                onDismiss = { viewModel.dismissFeedback(); feedController.dismissError() },
            )
        }
    }

    val liveVoice = rememberThreadLiveVoiceEntry(coreClient, environmentId, threadId, state.title)

    val declineAttachmentNotice = stringResource(R.string.b22t_decline_without_files)
    val context = LocalContext.current
    // The draft stays: the person picks another model and sends the same message.
    val refusesModel: () -> Boolean = remember(viewModel, context) {
        {
            val model = viewModel.uiState.value.takeUnless { isCommandDraft(it.draftText) }?.let(::unavailableModel)
            if (model != null) viewModel.showFeedback(context.getString(R.string.b22t_model_unavailable, model.label))
            model != null
        }
    }
    val opensSecretSheet: () -> Boolean = remember(viewModel, secrets) {
        { secrets.opensFor(viewModel.uiState.value.draftText) { viewModel.updateDraftText("") } }
    }
    val send: () -> Unit = remember(viewModel, feedController, wave11f, onOpenThread, declineAttachmentNotice, compactFirst, refusesModel, opensSecretSheet) {
        {
            if (!opensSecretSheet() && !declineApprovalWithDraft(viewModel, feedController, declineAttachmentNotice) && !refusesModel()) {
                val compacts = compactFirst.compactThenSend(viewModel) {
                    viewModel.sendMessage(ComposerDispatchMode.QUEUE, onOpenBoard = wave11f::openBoard, onOpenThread = onOpenThread)
                }
                if (!compacts) viewModel.sendMessage(onOpenBoard = wave11f::openBoard, onOpenThread = onOpenThread)
            }
        }
    }
    val sendAlternate: () -> Unit = remember(viewModel, feedController, wave11f, onOpenThread, declineAttachmentNotice, refusesModel, opensSecretSheet) {
        {
            if (!opensSecretSheet() && !declineApprovalWithDraft(viewModel, feedController, declineAttachmentNotice) && !refusesModel()) {
                viewModel.sendAlternateMessage(onOpenBoard = wave11f::openBoard, onOpenThread = onOpenThread)
            }
        }
    }
    val attachLongPaste: (String) -> Boolean = remember(viewModel, context) {
        { text ->
            val file = if (!viewModel.uiState.value.hasSnapshot) null else ThreadLongPaste.save(context, text, viewModel.uiState.value.attachments.map { it.name })
            val attached = file != null && viewModel.addAttachments(listOf(file)) == 0
            if (attached) viewModel.showFeedback(context.getString(R.string.b22t_pasted_as_file))
            attached
        }
    }
    val pasteScope = rememberCoroutineScope()
    val pasteController = remember(context, coreClient, viewModel) {
        ThreadComposerPasteController(context, coreClient, viewModel, pasteScope)
    }
    ThreadComposerDropEffect(isReady = state.hasSnapshot && !state.isSending, scope = pasteScope, paste = pasteController) {
        val answer = (coreClient as? ComposerAttachHostCalls)?.getComposerFileAttachmentCapability(environmentId)
        (answer as? CoreValueResult.Success<ComposerFileAttachmentCapability>)?.value?.takeIf { it.supported }?.maxUploadBytes
    }
    val takeKeysOut: (String) -> ComposerPasteRoute = remember(pasteController, secrets) {
        { text ->
            pasteController.pasteText(secrets.threadKey, text).also {
                if (it is ComposerPasteRoute.FilledRequest) viewModel.showFeedback(SecretVaultStrings.of().filledRequest)
            }
        }
    }

    ThreadBarsColumn(
        hasOpenRequest = feedSlice.hasOpenRequest,
        notices = {
            requests()
            ThreadWorkspaceBannerSlot(
                coreClient = coreClient,
                threadKey = threadKey,
                isOnline = !state.isOffline,
                canOperateThread = feedSlice.canOperateThread,
                turnEpoch = state.runBoundaries.lastOrNull(),
            )
            ThreadComputerUseGrantSlot(
                coreClient = coreClient, threadKey = threadKey, isActive = state.isStreaming && !state.isOffline, canOperateThread = feedSlice.canOperateThread,
                turnEpoch = state.runBoundaries.lastOrNull()?.runId, newestUse = remember(state.items) { newestComputerUse(state.items) },
                onProblem = viewModel::showFeedback,
            )
            ThreadOperationalBanners(
                operations = operations,
                coreClient = coreClient,
                ref = ref,
                state = state,
                canOperateThread = feedSlice.canOperateThread,
                hasOpenRequest = feedSlice.hasOpenRequest,
                showsUsageLimitCard = feedSlice.hasUsageLimitCard,
                onChangeModel = viewModel::openModelPicker,
                onStop = viewModel::stopRun,
            )
        },
        line = {
            ThreadStatusLineSlot(
                operations = operations, coreClient = coreClient, ref = ref, state = state,
                canOperateThread = feedSlice.canOperateThread, navigator = si.goat.mobile.navigation.LocalGoatNavigator.current,
            )
        },
        queue = {
            ThreadQueueStripSlot(
                coreClient = coreClient,
                isRunning = state.isStreaming,
                onFeedback = viewModel::showFeedback,
                outbox = state.outbox,
                heldTurnId = feedSlice.heldTurnId,
                canOperateThread = feedSlice.canOperateThread,
                controlCoordinator = controlCoordinator,
                onCancelOutbox = viewModel::cancelOutbox,
            )
            ThreadCompactBeforeSendNotice(compactFirst)
            ThreadModelSwitchHoldNotice(viewModel.modelSwitchHold)
        },
    )

    ThreadComposerSecretsSlot(secrets, state.draftText, state.isSending, rememberSecretProviders(coreClient, ref.environmentId), viewModel::updateDraftText, viewModel::showFeedback)

    val hasSecrets = secrets.areWaiting()
    val composerState = remember(state, hasSecrets) { if (hasSecrets) state.copy(hasSecrets = true) else state }
    // The capsule's send button reads the choice from here: a long press offers Steer or Queue while a run is active.
    CompositionLocalProvider(
        LocalThreadOpenNotice provides ThreadOpenNotice(feedSlice.link, feedSlice.hasMessages, onRetry = viewModel::retryLoad),
        LocalComposerLongPaste provides attachLongPaste,
        LocalComposerSecretPaste provides takeKeysOut,
        LocalGoatComposerSendChoice provides rememberComposerSendChoice(state.sendPresentation, onSend = send, onAlternateSend = sendAlternate),
    ) {
        ThreadComposerBar(
            state = composerState, onDraftChange = viewModel::updateDraftText, onSend = send, onAlternateSend = sendAlternate,
            onPasteImageUris = pasteController::paste,
            onSelectionChange = viewModel::updateComposerCursor,
            onStop = viewModel::stopRun, onOpenModelPicker = viewModel::openModelPicker, onRemoveAttachment = viewModel::removeAttachment,
            attachButton = {
                ComposerAttachmentMenuButton(
                    threadId = threadId,
                    environmentId = environmentId,
                    coreClient = coreClient,
                    existingAttachmentCount = state.attachments.size,
                    disabled = !state.hasSnapshot || state.isSending,
                    isDraft = false,
                    onAddSecret = secrets::open,
                    onAttachmentsAdded = { picked ->
                        viewModel.addAttachments(picked).also {
                            if (draftStore != null) DurableAttachmentCopies.keepPicked(context, threadKey, picked, draftStore)
                        }
                    },
                )
            },
            attachmentsStrip = {
                ThreadDraftAttachmentStrip(
                    attachments = state.attachments,
                    onRemove = viewModel::removeAttachment,
                )
            },
            dictation = if (wave11f.dictationTranscriber == null) null else { m -> Wave11FDictationControl(wave11f, draftStore, state.title, !state.hasSnapshot || state.isSending, state.draftText, viewModel::updateDraftText, send, m) }, // Hook for Wave 11F (N5-201)
            dictationActive = wave11fDictationActive(wave11f), // Hook for Wave 11F (N5-201)
            sendAllowed = feedSlice.canOperateThread && feedSlice.canReceive,
            hasPendingApproval = feedSlice.hasPendingApproval,
            // "Decline with feedback" would promise an answer that is not given yet.
            placeholder = if (feedSlice.isCheckingApproval) ComposerCopy.placeholderAskAnything() else null,
            onStartLiveVoice = liveVoice?.let { entry -> entry::open },
            liveVoiceActive = rememberLiveVoiceCallRunning(),
        )
    }
}
