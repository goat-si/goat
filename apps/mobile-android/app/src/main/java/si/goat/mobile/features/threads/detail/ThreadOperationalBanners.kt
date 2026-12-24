package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.HourglassEmpty
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatProviderKind
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.accountOf
import si.goat.mobile.navigation.GoatThreadRef

/**
 * The thread's operational state above the composer (RN ComposerStatusBanners.tsx and ComposerNotices.tsx): the wait on
 * the model, Persistence mode and tasks. Each row shows only while it has something to say. The goal and the running work have
 * their own line, see [ThreadStatusLineSlot].
 */
@Composable
internal fun ThreadOperationalBanners(
    operations: ThreadOperationsController,
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    state: ThreadUiState,
    canOperateThread: Boolean,
    hasOpenRequest: Boolean,
    /** The usage-limit card already explains this wait and offers its own Retry. */
    showsUsageLimitCard: Boolean,
    onChangeModel: () -> Unit,
    onStop: () -> Unit,
) {
    val card by operations.card.collectAsStateWithLifecycle()
    val pending by operations.pending.collectAsStateWithLifecycle()
    val taskList by operations.tasks.collectAsStateWithLifecycle()

    val wait = card?.providerWait?.takeUnless { showsUsageLimitCard && it.failureClass == "usage_limit" }
    val notice = remember(wait, state.items) {
        ThreadOperationalCopy.providerWait(
            wait = wait,
            itemRunning = wait != null && state.items.any { it.runId == wait.runId && it.toolCall?.status == ToolCallStatus.RUNNING },
            lastActivityMs = state.items.firstOrNull { it.kind == ThreadMessageKind.USER }?.createdAtEpochMs,
        )
    }
    if (wait != null && notice != null) {
        ThreadProviderWaitBanner(
            notice = notice,
            canRetry = canOperateThread && ThreadOperationsController.RETRY !in pending.inFlight,
            canChangeModel = canOperateThread && state.availableModels.isNotEmpty(),
            onRetry = { operations.retryProviderWait(wait.runId) },
            onChangeModel = onChangeModel,
        )
    }

    val surroundings = rememberThreadSurroundings(coreClient, ref, card?.processes.orEmpty(), isThreadBusy(state, card))
    if (!surroundings.isBotSession && showsPersistence(state)) {
        val persistence = presentThreadPersistence(
            card = card,
            isStreaming = state.isStreaming,
            isOffline = state.isOffline,
            isStopping = state.runStopPhase != ThreadRunStopPhase.NONE,
            hasOpenRequest = hasOpenRequest,
            hasQueuedMessages = state.outbox.isNotEmpty(),
            canOperate = canOperateThread && operations.canControl,
            pending = pending.persistence,
        )
        ThreadPersistenceBanner(
            persistence = persistence,
            enabled = ThreadOperationsController.PERSISTENCE !in pending.inFlight,
            onPause = { operations.controlPersistence(PersistenceControlAction.PAUSE, it) },
            onResume = { operations.controlPersistence(PersistenceControlAction.RESUME, it) },
            onStop = onStop,
        )
    }

    // An open question or approval needs the room and the attention.
    if (!hasOpenRequest) {
        val selection = state.composerSelection
        val driver = state.availableModels.accountOf(selection)?.providerDriver
        val tasks = remember(taskList, state.isStreaming, state.runBoundaries, selection.providerInstanceId, selection.modelId, driver) {
            presentThreadTasks(
                list = taskList,
                isStreaming = state.isStreaming,
                runs = state.runBoundaries,
                keepAcrossRuns = GoatProviderKind.resolveInstance(driver, selection.providerInstanceId, modelId = selection.modelId) == GoatProviderKind.CLAUDE,
            )
        }
        if (tasks != null) ThreadTasksProgressBanner(tasks)
    }
}

internal data class ThreadSurroundings(val background: List<ThreadBackgroundTask> = emptyList(), val isBotSession: Boolean = false)

/** Persistence mode is on and the model has it (RN useThreadPersistence.tsx). A catalog still loading does not hide it. */
private fun showsPersistence(state: ThreadUiState): Boolean {
    val selection = state.composerSelection
    if (!composerChipIndicators(selection, null).persistent) return false
    val model = ComposerModelOption.resolve(state.availableModels, selection.modelId, selection.providerInstanceId)
    return model == null || ModelPickerState.persistenceSource(model) != PersistenceSource.NONE
}

/** After opening or a reconnect the snapshot is not streaming yet, so only a card without a run means idle. */
internal fun isThreadBusy(state: ThreadUiState, card: ThreadOperationalCard?): Boolean = state.isStreaming || card == null || card.activeRunId != null

/** What the thread list knows about this thread: its running children, and whether it is a bot's own chat. */
@Composable
internal fun rememberThreadSurroundings(
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    processes: List<ThreadBackgroundTask>,
    parentBusy: Boolean,
): ThreadSurroundings {
    val flow = remember(coreClient, ref, processes, parentBusy) {
        val metadata = (coreClient as? ThreadsListClient)?.threadsListMetadata
            ?: MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
        combine(coreClient.workspace, metadata) { workspace, byId ->
            ThreadSurroundings(
                background = threadBackgroundTasks(ref, workspace, byId, processes, parentBusy),
                isBotSession = resolveThreadChromeMetadata(ref, byId)?.isBotSession == true,
            )
        }.distinctUntilChanged()
    }
    return flow.collectAsStateWithLifecycle(initialValue = ThreadSurroundings()).value
}

/** The one card shape of every row above the composer, shared with the queue strip. */
@Composable
internal fun ThreadBannerCard(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatRadius.Card),
        color = colors.card,
        border = BorderStroke(GoatLayout.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp).then(modifier).fillMaxWidth(),
    ) {
        Column(Modifier.fillMaxWidth()) { content() }
    }
}

@Composable
internal fun ThreadBannerIcon(icon: ImageVector, tint: Color = GoatTheme.colors.foregroundMuted) {
    Icon(imageVector = icon, contentDescription = null, tint = tint, modifier = Modifier.size(16.dp))
}

@Composable
private fun ThreadBannerAction(label: String, description: String, enabled: Boolean = true, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = description }
            .padding(horizontal = 6.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            style = PendingNoteStyle.copy(fontWeight = FontWeight.Medium),
            color = if (enabled) colors.foreground else colors.foregroundTertiary,
            maxLines = 1,
        )
    }
}

/** Icon, text and actions. The actions wrap below the text when large type leaves no room beside it. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ThreadBannerRow(
    icon: ImageVector,
    title: String,
    detail: String? = null,
    detailLines: Int = 1,
    iconTint: Color = GoatTheme.colors.foregroundMuted,
    textModifier: Modifier = Modifier,
    actions: (@Composable RowScope.() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    FlowRow(
        modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 6.dp),
        horizontalArrangement = Arrangement.End,
        verticalArrangement = Arrangement.Center,
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .widthIn(min = 160.dp)
                .heightIn(min = GoatLayout.MinTouchTarget)
                .then(textModifier)
                .padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ThreadBannerIcon(icon, iconTint)
            Column(Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!detail.isNullOrBlank()) {
                    Text(
                        text = detail,
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                        maxLines = detailLines,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (actions != null) {
            Row(Modifier.align(Alignment.CenterVertically), verticalAlignment = Alignment.CenterVertically, content = actions)
        }
    }
}

@Composable
private fun ThreadProviderWaitBanner(
    notice: ThreadProviderWaitNotice,
    canRetry: Boolean,
    canChangeModel: Boolean,
    onRetry: () -> Unit,
    onChangeModel: () -> Unit,
) {
    ThreadBannerCard(
        Modifier.semantics { liveRegion = if (notice.offersRecovery) LiveRegionMode.Assertive else LiveRegionMode.Polite },
    ) {
        ThreadBannerRow(
            icon = if (notice.offersRecovery) Icons.Outlined.ErrorOutline else Icons.Outlined.HourglassEmpty,
            iconTint = if (notice.offersRecovery) GoatTheme.colors.danger else GoatTheme.colors.foregroundMuted,
            title = notice.title,
            detail = notice.detail,
            detailLines = 3,
            actions = if (notice.offersRecovery) {
                {
                    ThreadBannerAction(ThreadOperationalCopy.retry(), ThreadOperationalCopy.retry(), canRetry, onRetry)
                    ThreadBannerAction(
                        ThreadOperationalCopy.changeModel(), ThreadOperationalCopy.changeModel(), canChangeModel, onChangeModel,
                    )
                }
            } else {
                null
            },
        )
    }
}

@Composable
private fun ThreadPersistenceBanner(
    persistence: ThreadPersistencePresentation,
    enabled: Boolean,
    onPause: (String) -> Unit,
    onResume: (String) -> Unit,
    onStop: () -> Unit,
) {
    ThreadBannerCard(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
        ThreadBannerRow(
            icon = if (persistence.status == ThreadPersistenceStatus.PAUSED) Icons.Rounded.Pause else Icons.Rounded.AllInclusive,
            title = "${ThreadOperationalCopy.persistence()} · ${ThreadOperationalCopy.persistenceState(persistence.status)}",
        ) {
            @Composable
            fun action(label: String, enabled: Boolean = true, onClick: () -> Unit) =
                ThreadBannerAction(label, ThreadOperationalCopy.persistenceAction(label), enabled, onClick)
            // The action that waits for the host keeps its place, so Stop does not move under the finger.
            when (persistence.status) {
                ThreadPersistenceStatus.PAUSING -> action(ThreadOperationalCopy.pause(), enabled = false) {}
                ThreadPersistenceStatus.RESUMING -> action(ThreadOperationalCopy.resume(), enabled = false) {}
                else -> Unit
            }
            persistence.pauseRunId?.let { runId -> action(ThreadOperationalCopy.pause(), enabled) { onPause(runId) } }
            persistence.resumeRunId?.let { runId -> action(ThreadOperationalCopy.resume(), enabled) { onResume(runId) } }
            if (persistence.canStop) action(ThreadOperationalCopy.stop(), onClick = onStop)
        }
    }
}
