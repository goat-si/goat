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
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.HourglassEmpty
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.TrackChanges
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
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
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
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef

/** Two rows and a glimpse of the third stay visible over the keyboard. The rest scrolls. */
private val BannersMaxHeightWithKeyboard = 132.dp
private const val BANNERS_MAX_SCREEN_FRACTION = 0.4f

/**
 * [ThreadOperationalBanners] in a bounded, scrolling column, so any number of rows leaves room for the composer below.
 */
@Composable
internal fun ThreadOperationalBannersSlot(content: @Composable () -> Unit) {
    val keyboardOpen = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val maxHeight = if (keyboardOpen) BannersMaxHeightWithKeyboard
    else (LocalConfiguration.current.screenHeightDp * BANNERS_MAX_SCREEN_FRACTION).dp
    Column(Modifier.fillMaxWidth().heightIn(max = maxHeight).verticalScroll(rememberScrollState())) { content() }
}

/**
 * The thread's operational state above the composer (RN ComposerStatusBanners.tsx and ComposerNotices.tsx): the wait on
 * the model, background work, the goal, Persistence mode and tasks. Each row shows only while it has something to say.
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
    navigator: GoatNavigator,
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

    // After opening or a reconnect the snapshot is not streaming yet, so only a card without a run means idle.
    val parentBusy = state.isStreaming || card.let { it == null || it.activeRunId != null }
    val surroundings = rememberThreadSurroundings(coreClient, ref, card?.processes.orEmpty(), parentBusy)
    val background = surroundings.background
    if (background.isNotEmpty()) {
        ThreadBackgroundWorkBanner(
            tasks = background,
            stopping = ThreadOperationsController.STOP_BACKGROUND in pending.inFlight || background.any { it.id in pending.stoppingTaskIds },
            canStop = canOperateThread,
            onOpen = if (navigator.canOpen(GoatRouteName.ThreadBackgroundWork)) {
                { navigator.navigate(GoatRoute.ThreadBackgroundWork(ref)) }
            } else {
                null
            },
            onStop = { operations.stopBackgroundWork(background) },
        )
    }

    card?.goal?.let { goal ->
        ThreadGoalBanner(
            goal = goal,
            working = state.isStreaming,
            canControl = canOperateThread && operations.canControl,
            enabled = ThreadOperationsController.GOAL !in pending.inFlight,
            onControl = operations::controlGoal,
        )
    }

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
        val tasks = remember(taskList, state.isStreaming, state.runBoundaries, selection.providerInstanceId, selection.modelId) {
            presentThreadTasks(
                list = taskList,
                isStreaming = state.isStreaming,
                runs = state.runBoundaries,
                keepAcrossRuns = GoatProviderKind.resolve(selection.providerInstanceId, selection.modelId) == GoatProviderKind.CLAUDE,
            )
        }
        if (tasks != null) ThreadTasksProgressBanner(tasks)
    }
}

private data class ThreadSurroundings(val background: List<ThreadBackgroundTask> = emptyList(), val isBotSession: Boolean = false)

/** Persistence mode is on and the model has it (RN useThreadPersistence.tsx). A catalog still loading does not hide it. */
private fun showsPersistence(state: ThreadUiState): Boolean {
    val selection = state.composerSelection
    if (!composerChipIndicators(selection, null).persistent) return false
    val model = ComposerModelOption.resolve(state.availableModels, selection.modelId, selection.providerInstanceId)
    return model == null || ModelPickerState.persistenceSource(model) != PersistenceSource.NONE
}

/** What the thread list knows about this thread: its running children, and whether it is a bot's own chat. */
@Composable
private fun rememberThreadSurroundings(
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
private fun ThreadBackgroundWorkBanner(
    tasks: List<ThreadBackgroundTask>,
    stopping: Boolean,
    canStop: Boolean,
    onOpen: (() -> Unit)?,
    onStop: () -> Unit,
) {
    ThreadBannerCard {
        ThreadBannerRow(
            icon = if (tasks.any { it.isSubagent }) Icons.Outlined.People else Icons.Outlined.Terminal,
            title = ThreadOperationalCopy.backgroundTitle(tasks),
            detail = if (tasks.size > 1) tasks.mapNotNull { it.label }.joinToString() else null,
            textModifier = if (onOpen == null) {
                Modifier
            } else {
                Modifier.clickable(role = Role.Button, onClickLabel = ThreadOperationalCopy.openBackground(), onClick = onOpen)
            },
        ) {
            ThreadBannerAction(
                label = if (stopping) ThreadOperationalCopy.stopping() else ThreadOperationalCopy.stop(),
                description = ThreadOperationalCopy.stopBackground(),
                enabled = canStop && !stopping,
                onClick = onStop,
            )
        }
    }
}

@Composable
private fun ThreadGoalBanner(
    goal: ThreadGoal,
    working: Boolean,
    canControl: Boolean,
    enabled: Boolean,
    onControl: (GoalControlAction) -> Unit,
) {
    ThreadBannerCard {
        ThreadBannerRow(
            icon = Icons.Outlined.TrackChanges,
            title = listOfNotNull(ThreadOperationalCopy.goalTitle(goal, working), ThreadOperationalCopy.goalUsage(goal)).joinToString(" · "),
            detail = goal.objective,
            detailLines = 2,
            actions = if (canControl) {
                {
                    @Composable
                    fun action(label: String, action: GoalControlAction) = ThreadBannerAction(
                        label, ThreadOperationalCopy.goalAction(label), enabled,
                    ) { onControl(action) }
                    if (goal.canPause) action(ThreadOperationalCopy.pause(), GoalControlAction.PAUSE)
                    if (goal.canResume && !working) action(ThreadOperationalCopy.resume(), GoalControlAction.RESUME)
                    action(ThreadOperationalCopy.clear(), GoalControlAction.CLEAR)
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
