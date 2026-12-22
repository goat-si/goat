package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.isSubagentExcludedFromThreadsList

internal data class ThreadsListGroupsMountState(
    val controller: ThreadGroupsAndAttentionController,
    val groups: ThreadGroupsUiState,
    val attention: LiveAttentionUiState,
    val cards: List<ThreadGroupCardInfo>,
    /** False once the host said this phone may only read. */
    val canEditGroups: Boolean = true,
)

@Composable
internal fun rememberThreadsListGroupsMountState(
    coreClient: GoatCoreClient,
    environmentId: String?,
    allThreads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
): ThreadsListGroupsMountState? {
    val liveRpc = coreClient as? LiveViewHostRpc ?: return null
    val controllerScope = remember(liveRpc, environmentId) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    val controller = remember(liveRpc, environmentId, controllerScope) {
        ThreadGroupsAndAttentionController(
            rpc = liveRpc,
            environmentId = environmentId,
            scope = controllerScope,
        )
    }
    DisposableEffect(controller, controllerScope) {
        controller.start()
        onDispose {
            controller.stop()
            controllerScope.cancel()
        }
    }
    val groups by controller.groupsState.collectAsStateWithLifecycle()
    val attention by controller.attentionState.collectAsStateWithLifecycle()
    val access by ThreadHostAccessStore.snapshot.collectAsStateWithLifecycle()
    val hasGroups = groups.groups.isNotEmpty()
    val hiddenThreadIds = remember(allThreads, metadataByThreadId, hasGroups) {
        if (hasGroups) threadsHiddenUnderBots(allThreads, metadataByThreadId, coreClient.workspace.value.bots) else emptySet()
    }
    val cards = remember(allThreads, metadataByThreadId, environmentId, access.routes, hiddenThreadIds) {
        threadGroupCards(allThreads, metadataByThreadId, environmentId, access, hiddenThreadIds)
    }
    return ThreadsListGroupsMountState(
        controller = controller,
        groups = groups,
        attention = attention,
        cards = cards,
        canEditGroups = environmentId?.let(access::accessFor)?.canOperate != false,
    )
}

/**
 * The thread cards a group can show. A thread can join when the groups' host has it: its own threads, or those of a
 * machine it relays, which the host knows by that machine's id. Threads the list hides cannot join.
 */
internal fun threadGroupCards(
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    groupsEnvironmentId: String?,
    access: ThreadHostAccessSnapshot,
    hiddenThreadIds: Set<String> = emptySet(),
): List<ThreadGroupCardInfo> = threads
    .filterNot { isSubagentExcludedFromThreadsList(metadataByThreadId[it.id]) }
    .map { thread ->
        val meta = metadataByThreadId[thread.id]
        val status = meta?.status
        val onGroupsHost = thread.environmentId == groupsEnvironmentId
        val wireMachineId = if (onGroupsHost) null else access.routeThrough(groupsEnvironmentId, thread.environmentId)?.machineNodeId
        ThreadGroupCardInfo(
            threadId = thread.id,
            machineId = thread.environmentId.ifBlank { null },
            title = thread.title,
            status = status?.name?.lowercase() ?: if (thread.isRunning) "running" else "idle",
            needsYou = thread.needsAttention || status == ThreadListStatus.APPROVAL || status == ThreadListStatus.INPUT,
            openPrCount = if (thread.pullRequestNumber != null) 1 else 0,
            wireMachineId = wireMachineId,
            canJoinGroup = !thread.isArchived && thread.id !in hiddenThreadIds &&
                groupsEnvironmentId != null && (onGroupsHost || wireMachineId != null),
        )
    }

internal fun LazyListScope.threadsListAttentionAndGroupsHeader(
    mount: ThreadsListGroupsMountState?,
    defaultEnvironmentId: String,
    onOpenThreadByRef: (String, String) -> Unit,
) {
    if (mount == null) return
    val openThread: (String) -> Unit = { tid ->
        // Attention events carry the host's own thread id; cards carry the phone's.
        val card = mount.cards.firstOrNull { it.threadId == tid }
            ?: mount.cards.firstOrNull { it.machineId == defaultEnvironmentId && rawThreadIdOf(it.threadId) == tid }
        onOpenThreadByRef(card?.machineId ?: defaultEnvironmentId, card?.threadId ?: tid)
    }
    if (mount.attention.visibleEvents.isNotEmpty() || mount.attention.gap != null) {
        item(key = "threads-live-attention", contentType = ThreadsListItemContentType.LIVE_ATTENTION) {
            LiveAttentionStrip(
                state = mount.attention,
                onOpenThread = openThread,
                onDismissEvent = mount.controller::dismissAttentionEvent,
                onDismissGap = mount.controller::dismissAttentionGap,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }
    }
    if (mount.groups.groups.isNotEmpty()) {
        item(key = "threads-manual-groups", contentType = ThreadsListItemContentType.THREAD_GROUPS) {
            ThreadGroupsSection(
                state = mount.groups,
                cards = mount.cards,
                onOpenThread = openThread,
                onToggleCollapse = mount.controller::toggleCollapse,
                onToggleBoard = mount.controller::toggleBoard,
                onCreateGroup = { title -> mount.controller.createGroup(title) },
                onRenameGroup = mount.controller::renameGroup,
                onMoveGroup = mount.controller::moveGroup,
                onDeleteGroup = mount.controller::deleteGroup,
                onForceStop = { tid, machineId, ownerMachine ->
                    mount.controller.forceStopMember(tid, machineId, ownerMachine)
                },
                onAddMember = if (mount.canEditGroups) mount.controller::addMember else null,
                onRemoveMember = if (mount.canEditGroups) mount.controller::removeMember else null,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }
    } else if (mount.groups.loaded && mount.canEditGroups) {
        item(key = "threads-create-first-group", contentType = ThreadsListItemContentType.THREAD_GROUPS) {
            ThreadGroupsCreateEntry(
                state = mount.groups,
                onCreateGroup = { title -> mount.controller.createGroup(title) },
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
    }
}
