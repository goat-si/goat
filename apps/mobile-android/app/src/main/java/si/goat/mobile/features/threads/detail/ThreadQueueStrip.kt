package si.goat.mobile.features.threads.detail

import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import si.goat.mobile.features.threads.composer.rememberMentionLabels
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.width
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.secrets.ComposerSecretReferences
import si.goat.mobile.features.secrets.SentSecretChips
import si.goat.mobile.features.secrets.takeKeysIntoEdit
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.resolveThreadQueueOperationsClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus

/**
 * Compact collapsible queue strip (`B18-DTL-04` / `S2-10`, RN `ThreadQueueControl.tsx`) above the
 * composer for server-queued messages and held turns:
 * - Inline **Edit** (`edit_queued`)
 * - **Reorder Up / Down** (`reorder_queued`)
 * - **Promote to Steer** (`promote_to_steer`), while a turn runs that takes it
 * - **Hold** and release the whole queue (`hold_queue`)
 * - **Resume queue** (`resume_queue`) & **Stop held turn** (`stop_held_turn`)
 * - **Remove** (`cancel_queued`)
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadQueueStrip(
    queuedItems: List<OutboxMessageItem>,
    threadKey: String = "",
    heldTurnId: String? = null,
    heldTurnReason: String? = null,
    canOperateThread: Boolean = true,
    initialExpanded: Boolean = false,
    onEdit: (inputId: String, newText: String) -> Unit,
    /** The text as the computer gets it. Null when it cannot be sent, and the field stays open with the person's words. */
    prepareEdit: (newText: String) -> String? = { it },
    onMoveUp: (inputId: String) -> Unit,
    onMoveDown: (inputId: String) -> Unit,
    onPromoteToSteer: (inputId: String) -> Unit,
    onCancel: (inputId: String) -> Unit,
    onResumeQueue: (() -> Unit)? = null,
    onStopHeldTurn: ((nativeTurnId: String) -> Unit)? = null,
    isRunning: Boolean = false,
    canSteer: Boolean = true,
    isHeld: Boolean = false,
    holdBusy: Boolean = false,
    onSetHeld: ((Boolean) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    if (queuedItems.isEmpty() && heldTurnId.isNullOrBlank()) return
    val colors = GoatTheme.colors
    val copy = threadCopy()
    var expanded by remember(queuedItems.isEmpty(), heldTurnId) { mutableStateOf(initialExpanded) }
    var editingId by remember { mutableStateOf<String?>(null) }
    var editDraft by remember { mutableStateOf(TextFieldValue()) }
    // Secrets the message names. The field never holds their markup, so they show as chips below it.
    var editSecrets by remember { mutableStateOf(emptyList<String>()) }
    // Removing a queued message cannot be undone, so its × asks first instead of removing on the first tap.
    var confirmingRemoveId by remember { mutableStateOf<String?>(null) }
    confirmingRemoveId?.let { inputId ->
        GoatConfirmDialog(
            title = stringResource(R.string.hb_queue_remove_title),
            message = stringResource(R.string.hb_queue_remove_message),
            confirmLabel = stringResource(R.string.hb_queue_remove),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmingRemoveId = null
                if (queuedItems.any { it.id == inputId }) onCancel(inputId)
            },
            onDismiss = { confirmingRemoveId = null },
        )
    }

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 44.dp)
                    .clickable(enabled = queuedItems.isNotEmpty(), role = Role.Button) {
                        expanded = !expanded
                    }
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val summary = when {
                    queuedItems.isNotEmpty() -> copy(ComposerCopy.queueCountSummary(queuedItems.size, ko = false))
                    else -> copy(ComposerCopy.heldTurnSummary(heldTurnReason, ko = false))
                }
                Text(
                    text = summary,
                    style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                val canRelease = isHeld && onSetHeld != null
                if (queuedItems.isNotEmpty() && isHeld) {
                    Text(text = copy(ThreadQueueHoldCopy.held(ko = false)), style = PendingBodyStyle, color = colors.foregroundMuted)
                }
                // While a run is active the queue already continues by itself, so Resume would do nothing.
                if (queuedItems.isNotEmpty() && (canRelease || (onResumeQueue != null && !isRunning))) {
                    GoatPillButton(
                        text = copy(ComposerCopy.resumeLabel(ko = false)),
                        icon = Icons.Rounded.PlayArrow,
                        enabled = canOperateThread && !holdBusy,
                        onClick = { if (canRelease) onSetHeld?.invoke(false) else onResumeQueue?.invoke() },
                    )
                }
                if (queuedItems.isNotEmpty() && !isHeld && onSetHeld != null) {
                    GoatPillButton(
                        text = copy(ThreadQueueHoldCopy.hold(ko = false)),
                        icon = Icons.Rounded.Pause,
                        enabled = canOperateThread && !holdBusy,
                        onClick = { onSetHeld(true) },
                    )
                }
                if (!heldTurnId.isNullOrBlank() && onStopHeldTurn != null) {
                    GoatPillButton(
                        text = copy(ComposerCopy.stopHeldTurnLabel(ko = false)),
                        icon = Icons.Rounded.Stop,
                        destructive = true,
                        enabled = canOperateThread,
                        onClick = { onStopHeldTurn(heldTurnId) },
                    )
                }
                if (queuedItems.isNotEmpty()) {
                    ThreadDisclosureChevron(
                        expanded = expanded,
                        pointsRight = false,
                        size = 13.dp,
                        color = colors.foregroundMuted,
                    )
                }
            }

            if (expanded && queuedItems.isNotEmpty()) {
                HorizontalDivider(color = colors.border, thickness = GoatTokens.BorderWidth)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    queuedItems.forEachIndexed { index, item ->
                        val isMutable = canOperateThread && item.status != OutboxStatus.SENDING
                        val isEditing = editingId == item.id
                        if (isEditing) {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                val parts = ThreadMentionDraft.of(editDraft.text)
                                if (parts.hasChips) {
                                    ThreadMentionChipRow(parts, enabled = isMutable, onChange = { editDraft = TextFieldValue(it, TextRange(parts.body.length)) })
                                }
                                GoatTextField(
                                    value = parts.shownIn(editDraft),
                                    onValueChange = { typed ->
                                        // Keys are looked for in the words the field shows. The references of the message join them again after.
                                        val shown = parts.shownIn(editDraft)
                                        val (words, names) = takeKeysIntoEdit(threadKey, shown, ComposerMentionLinks.keepWhole(shown, typed), editSecrets)
                                        editDraft = parts.withBody(words)
                                        editSecrets = names
                                    },
                                    visualTransformation = rememberMentionLabels(),
                                    placeholder = copy(ComposerCopy.editQueuedPlaceholder(ko = false)),
                                    enabled = isMutable,
                                    singleLine = false,
                                    minLines = 2,
                                )
                                SentSecretChips(editSecrets)
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    GoatPrimaryButton(
                                        text = copy(ComposerCopy.saveLabel(ko = false)),
                                        enabled = isMutable && (editDraft.text.isNotBlank() || editSecrets.isNotEmpty()),
                                        onClick = {
                                            val updated = prepareEdit(ComposerSecretReferences.outgoingText(editDraft.text.trim(), editSecrets))
                                                ?: return@GoatPrimaryButton
                                            editingId = null
                                            editDraft = TextFieldValue()
                                            onEdit(item.id, updated)
                                        },
                                    )
                                    GoatPillButton(
                                        text = copy(ComposerCopy.cancelLabel(ko = false)),
                                        onClick = {
                                            editingId = null
                                            editDraft = TextFieldValue()
                                        },
                                    )
                                }
                            }
                        } else {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = remember(item.text) { ComposerSecretReferences.readable(ComposerContextDisplay.forReading(item.text)) }.ifBlank {
                                        copy(if (item.attachments.isNotEmpty()) "Attachments" else "Queued message")
                                    },
                                    style = PendingBodyStyle,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                if (canSteer && item.canSteerNow) {
                                    QueueStripIconAction(
                                        icon = Icons.Rounded.Bolt,
                                        label = copy(ComposerCopy.steerNowA11y(ko = false)),
                                        enabled = isMutable,
                                        onClick = { onPromoteToSteer(item.id) },
                                    )
                                }
                                QueueStripIconAction(
                                    icon = Icons.Outlined.Edit,
                                    label = copy(ComposerCopy.editQueuedPlaceholder(ko = false)),
                                    enabled = isMutable,
                                    onClick = {
                                        editingId = item.id
                                        val (draft, names) = ComposerSecretReferences.strip(ComposerContextDisplay.forDraft(item.text))
                                        editDraft = TextFieldValue(draft, TextRange(ThreadMentionDraft.of(draft).body.length))
                                        editSecrets = names
                                    },
                                )
                                if (index > 0) {
                                    QueueStripIconAction(
                                        icon = Icons.Rounded.KeyboardArrowUp,
                                        label = copy(ComposerCopy.moveUpA11y(ko = false)),
                                        enabled = isMutable,
                                        onClick = { onMoveUp(item.id) },
                                    )
                                }
                                if (index < queuedItems.lastIndex) {
                                    QueueStripIconAction(
                                        icon = Icons.Rounded.KeyboardArrowDown,
                                        label = copy(ComposerCopy.moveDownA11y(ko = false)),
                                        enabled = isMutable,
                                        onClick = { onMoveDown(item.id) },
                                    )
                                }
                                // Set apart from Edit and Move: each 36dp button takes touches 6dp past its edges, so 12dp
                                // here leaves 8dp that belongs to neither, and a near miss does not land on Remove.
                                Spacer(Modifier.width(12.dp))
                                QueueStripIconAction(
                                    icon = Icons.Outlined.Close,
                                    label = copy(ComposerCopy.removeQueuedA11y(ko = false)),
                                    enabled = isMutable,
                                    onClick = { confirmingRemoveId = item.id },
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
private fun QueueStripIconAction(
    icon: ImageVector,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(36.dp)
            .workLogPressable(onTap = if (enabled) onClick else null, onLongPress = null)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
            modifier = Modifier.size(16.dp),
        )
    }
}

/**
 * Renders the thread's [WorktreeSetupCard] / [WorktreePreparingHeader] and modal
 * [WorktreeSetupDetailsSheet] above the feed when worktree setup is active or failed.
 */
@Composable
internal fun ThreadWorktreeSetupSlot(
    feed: ThreadFeedUiState,
    controller: ThreadFeedController,
    canWork: Boolean,
    onOpenThread: ((String) -> Unit)?,
) {
    val snapshot = feed.worktreeSetup
    val preparing = feed.latestRunStatus == ThreadFeedRunStatus.PREPARING
    if (snapshot == null && !preparing) return
    var detailsOpen by remember(snapshot?.threadId) { mutableStateOf(false) }
    val turnStarted = feed.rows.any { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking }
    val context = LocalContext.current
    remember(context) { ThreadWorkLocallyJournal.attach(context) }
    val isMoving by controller.workLocally.isRunning.collectAsStateWithLifecycle()
    val onWorkLocally: (() -> Unit)? = if (canWork && !isMoving && onOpenThread != null && controller.canWorkLocally()) {
        {
            controller.workLocally.start(
                context.noBackupFilesDir, texts = ThreadWorkLocallyTexts.of(context.resources), onOpenThread = onOpenThread,
            )
        }
    } else {
        null
    }
    if (snapshot == null) {
        WorktreePreparingHeader()
    } else {
        WorktreeSetupCard(
            snapshot = snapshot,
            turnStarted = turnStarted,
            detailsOpen = detailsOpen,
            foldAvailable = feed.rows.any { it is ThreadFeedRow.RunFold },
            onOpenDetails = { detailsOpen = true },
            onCancel = controller::cancelWorktreeSetup,
            onWorkLocally = onWorkLocally,
        )
        if (detailsOpen) {
            WorktreeSetupDetailsSheet(
                snapshot = snapshot,
                turnStarted = turnStarted,
                onCancel = controller::cancelWorktreeSetup,
                onWorkLocally = onWorkLocally,
                onClose = { detailsOpen = false },
            )
        }
    }
}

/** Renders the server-queued message / held-turn strip above the composer when active (`S1-P0-9`). */
@Composable
internal fun ThreadQueueStripSlot(
    outbox: List<OutboxMessageItem>,
    heldTurnId: String? = null,
    canOperateThread: Boolean,
    controlCoordinator: ThreadControlCoordinator,
    onCancelOutbox: (String) -> Unit,
    coreClient: GoatCoreClient,
    isRunning: Boolean,
    onFeedback: (String) -> Unit,
    canSteer: Boolean = true,
) {
    val liveServerState by remember(controlCoordinator.resolvedThreadKey) {
        si.goat.mobile.features.threads.ServerQueueAndHoldStore.observe(controlCoordinator.resolvedThreadKey)
    }.collectAsStateWithLifecycle()
    val serverQueued = remember(outbox, liveServerState.queuedInputs) {
        val fromOutbox = outbox.filter { ThreadControlCoordinator.isServerQueuedInputId(it.id) }
        si.goat.mobile.features.threads.ServerQueueAndHoldStore.mergeOutbox(liveServerState.queuedInputs, fromOutbox)
    }
    val effectiveHeldTurnId = liveServerState.startHold?.nativeTurnId ?: heldTurnId
    val holdScope = rememberCoroutineScope()
    val holdController = remember(coreClient, controlCoordinator.resolvedThreadKey) {
        ThreadQueueHoldController(
            threadKey = controlCoordinator.resolvedThreadKey,
            resolveClient = { resolveThreadQueueOperationsClient(coreClient) },
            scope = holdScope,
            onFeedback = onFeedback,
        )
    }
    val hold by holdController.state.collectAsStateWithLifecycle()
    // The card republishes its hold flag here (ThreadCard.queueHeld), also when another device changed it.
    val cardHeldFlow = remember(coreClient, controlCoordinator.resolvedThreadKey) {
        (coreClient as? ThreadsListClient)?.threadsListMetadata
            ?.map { it[controlCoordinator.resolvedThreadKey]?.hasQueuedMessages }
            ?.distinctUntilChanged() ?: flowOf(null)
    }
    val cardHeld by cardHeldFlow.collectAsStateWithLifecycle(initialValue = null)
    LaunchedEffect(holdController, serverQueued.isNotEmpty(), liveServerState.queueRevision, cardHeld) {
        if (serverQueued.isNotEmpty()) holdController.refresh()
    }
    val queueRevision = holdController.newestRevision(liveServerState.queueRevision)
    if ((serverQueued.isEmpty() && effectiveHeldTurnId.isNullOrBlank()) || !controlCoordinator.isAvailable) return
    val serverIds = remember(serverQueued) { serverQueued.map { it.id } }
    // Child reports and board wakes hold a place in the queue but show as their own cards in the feed.
    val ownQueued = remember(serverQueued) { serverQueued.filterNot { it.isInternalDelivery } }
    if (ownQueued.isEmpty() && effectiveHeldTurnId.isNullOrBlank()) return
    ThreadQueueStrip(
        queuedItems = ownQueued,
        threadKey = controlCoordinator.resolvedThreadKey,
        heldTurnId = effectiveHeldTurnId,
        heldTurnReason = liveServerState.startHold?.reason,
        canOperateThread = canOperateThread,
        onEdit = { id, text -> controlCoordinator.editQueuedInput(id, text, queueRevision) },
        prepareEdit = { text -> ComposerContextWire.expandCapabilities(text).also { if (it == null) onFeedback(ComposerContextWire.REFUSED) } },
        onMoveUp = { id -> controlCoordinator.moveQueuedInputUp(serverIds, id, queueRevision) },
        onMoveDown = { id -> controlCoordinator.moveQueuedInputDown(serverIds, id, queueRevision) },
        onPromoteToSteer = { id -> controlCoordinator.promoteQueuedToSteer(id) },
        onCancel = onCancelOutbox,
        onResumeQueue = { controlCoordinator.resumeQueue(queueRevision) },
        onStopHeldTurn = { nativeId -> controlCoordinator.stopHeldTurn(nativeId) },
        isRunning = isRunning,
        canSteer = isRunning && canSteer,
        isHeld = hold.held == true,
        holdBusy = hold.busy,
        onSetHeld = if (holdController.isAvailable) holdController::setHeld else null,
    )
}

/** Resolves the thread's workspace root from [workspace] for ProposedPlan "Save to workspace". */
internal fun resolveThreadWorkspaceRoot(workspace: WorkspaceSnapshot, ref: GoatThreadRef): String? {
    val summary = workspace.threads.firstOrNull { s ->
        val parsed = HostScopedThreadId.parse(s.id, s.environmentId)
        parsed.threadId == ref.threadId && (ref.environmentId.isBlank() || parsed.environmentId == ref.environmentId)
    }
    return summary?.threadCwd?.takeIf { it.isNotBlank() }
        ?: summary?.workspaceRoot?.takeIf { it.isNotBlank() }
}

/** Resolves the thread's workspace root from [coreClient]'s current workspace snapshot. */
internal fun resolveThreadWorkspaceRoot(coreClient: GoatCoreClient, ref: GoatThreadRef): String? =
    resolveThreadWorkspaceRoot(coreClient.workspace.value, ref)

/** Navigates to the Scheduled Tasks settings route when the person taps "Open automation". */
internal fun openAutomationSettings(navigator: GoatNavigator): ((String) -> Unit)? =
    if (navigator.canOpen(GoatRouteName.SettingsScheduledTasks)) {
        {
            GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTasks)?.let(navigator::navigate)
        }
    } else {
        null
    }

private data class ThreadModelPickerSlice(
    val showSheet: Boolean,
    val availableModels: List<ComposerModelOption>,
    val selection: ComposerSelection,
)

@Composable
internal fun ThreadBoardBindingSync(
    viewModel: ThreadViewModel,
    wave11f: Wave11FThreadSurfaces,
) {
    val boardBinding by wave11f.board.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel, boardBinding != null) {
        viewModel.setHasBoard(boardBinding != null)
    }
}

@Composable
internal fun ThreadModelPickerSlot(viewModel: ThreadViewModel) {
    val pickerFlow = remember(viewModel) {
        viewModel.uiState
            .map { ThreadModelPickerSlice(it.showModelPickerSheet, it.availableModels, it.composerSelection) }
            .distinctUntilChanged()
    }
    val initial = remember(viewModel) {
        val current = viewModel.uiState.value
        ThreadModelPickerSlice(current.showModelPickerSheet, current.availableModels, current.composerSelection)
    }
    val picker by pickerFlow.collectAsStateWithLifecycle(initialValue = initial)
    if (picker.showSheet) {
        ComposerModelPickerSheet(
            models = picker.availableModels,
            selection = picker.selection,
            onSelect = viewModel::updateComposerSelection,
            onDismiss = viewModel::dismissModelPicker,
        )
    }
}

@Composable
internal fun JumpToBottomPill(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    GoatHeaderCircleButton(
        icon = Icons.Rounded.KeyboardArrowDown,
        contentDescription = threadCopy()("Scroll to end"),
        onClick = onClick,
        modifier = modifier,
    )
}
