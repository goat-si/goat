package si.goat.mobile.features.inbox

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.R
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.navigation.GoatDecisionTarget
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** The inbox feed follows the connection, so a missing request is only reported after this wait. */
private const val TARGET_WAIT_MS = 1_500L
private const val NOTICE_CLOCK_MS = 60_000L

/** The thread id as its computer names it. */
internal val InboxQueueItem.rawThreadId: String get() = HostScopedThreadId.parse(threadId, environmentId.orEmpty()).threadId

/** Whether a link points at this request. Parts the link does not know are not compared. */
internal fun InboxQueueItem.isRequestOf(target: GoatDecisionTarget): Boolean {
    val environments = setOfNotNull(environmentId, machineId)
    val targetThread = target.threadId?.let { HostScopedThreadId.parse(it).threadId }
    return (target.requestId == null || target.requestId == requestId || target.requestId == id) &&
        (target.environmentId == null || target.environmentId in environments) &&
        (targetThread == null || targetThread == rawThreadId || targetThread == threadId)
}

internal fun GoatNavigator.openInboxThread(environmentId: String, threadId: String) {
    if (environmentId.isBlank() || threadId.isBlank()) return
    selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId))))
}

internal fun GoatNavigator.openInboxThread(scopedThreadId: String) {
    val scoped = HostScopedThreadId.parse(scopedThreadId)
    openInboxThread(scoped.environmentId, scoped.threadId)
}

/** Opens a side chat once it exists, unless the person has gone to another page meanwhile. */
internal fun GoatNavigator.inboxSideChatOpener(): ((threadId: String) -> Unit)? {
    if (!canOpen(GoatRouteName.Thread)) return null
    val route = topRoute
    val tab = selectedTab
    return { threadId -> if (topRoute == route && selectedTab == tab) openInboxThread(threadId) }
}

/** Opens the machine's own page, where its update is, or the machine list for one this phone is not paired with. */
internal fun decisionMachineOpener(navigator: GoatNavigator, pairedIds: List<String>): ((InboxQueueItem) -> Unit)? {
    if (!navigator.canOpen(GoatRouteName.Settings) || !navigator.canOpen(GoatRouteName.SettingsEnvironments)) return null
    return { item ->
        val paired = item.machineId.takeIf { it in pairedIds && navigator.canOpen(GoatRouteName.SettingsEnvironmentDetail) }
        navigator.openSettings(
            paired?.let(GoatRoute::SettingsEnvironmentDetail)
                ?: requireNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments)),
        )
    }
}

/** True once the hosts have answered and none of them lists the request the link asked for. */
@Composable
internal fun rememberDecisionTargetMissing(
    target: GoatDecisionTarget?,
    found: Boolean,
    queueLoading: Boolean,
    workspace: WorkspaceSnapshot,
): Boolean {
    val connecting = workspace.connectionState is CoreConnectionState.Connecting || workspace.connectionState is CoreConnectionState.Reconnecting
    val waiting = target != null && !found && !queueLoading && !workspace.isLoading && !connecting
    var missing by remember(target, waiting) { mutableStateOf(false) }
    LaunchedEffect(target, waiting) {
        if (!waiting) return@LaunchedEffect
        delay(TARGET_WAIT_MS)
        missing = true
    }
    return missing
}

@Composable
internal fun rememberDecisionNotices(
    client: GoatCoreClient,
    workspace: WorkspaceSnapshot,
    queue: InboxQueueSnapshot,
    actions: InboxActionState,
    currentId: String?,
): DecisionNotices {
    val metadataFlow = remember(client) { (client as? ThreadsListClient)?.threadsListMetadata ?: MutableStateFlow(emptyMap()) }
    val metadata by metadataFlow.collectAsStateWithLifecycle()
    val unreadable by InboxUnreadableThreadsStore.threads.collectAsStateWithLifecycle()
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(NOTICE_CLOCK_MS)
            nowMs = System.currentTimeMillis()
        }
    }
    return remember(workspace, metadata, queue, unreadable, actions, currentId, nowMs) {
        decisionNotices(workspace, metadata, queue, unreadable, actions, currentId, nowMs)
    }
}

@Composable
internal fun DecisionTargetMissing(onOpenOrigin: (() -> Unit)?) {
    GoatInboxActionCard {
        Text(stringResource(R.string.decisions_target_missing), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground)
        onOpenOrigin?.let { GoatInboxActionPill(stringResource(R.string.decisions_target_open_task), false, true, onClick = it) }
    }
}

/** Scrolls to the request a notification opened and outlines it. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun DecisionTargetHighlight(highlighted: Boolean, content: @Composable () -> Unit) {
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(highlighted) { if (highlighted) requester.bringIntoView() }
    Column(Modifier.bringIntoViewRequester(requester), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (highlighted) Text(
            stringResource(R.string.decisions_target_notice), style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foreground,
        )
        Box(if (highlighted) Modifier.border(GoatTokens.BorderWidth * 2, GoatTheme.colors.primary, RoundedCornerShape(20.dp)) else Modifier) { content() }
    }
}
