package si.goat.mobile.features.threads.list

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.isSubagentExcludedFromThreadsList

/** One machine's groups as the list shows them. */
internal data class ThreadsListGroupsMountState(
    val controller: ThreadGroupsAndAttentionController,
    val groups: ThreadGroupsUiState,
    val cards: List<ThreadGroupCardInfo>,
    /** False once the host said this phone may only read. */
    val canEditGroups: Boolean = true,
    val environmentId: String = "",
    /** The machine's name, shown when more than one machine has groups. */
    val machineLabel: String? = null,
    /** The groups the machine and project filters leave. */
    val shownGroups: List<ThreadGroupRecord> = groups.groups,
) {
    /** The groups came, and this phone may change them. */
    val canCreateGroup: Boolean get() = canEditGroups && groups.loaded
}

/** The groups of every connected machine. */
internal data class ThreadsGroupsMount(val machines: List<ThreadsListGroupsMountState>) {
    /** There is something to show even when no thread is listed. */
    val hasContent: Boolean
        get() = machines.any { it.shownGroups.isNotEmpty() || it.groups.errorMessage != null }

    fun machine(environmentId: String): ThreadsListGroupsMountState? = machines.firstOrNull { it.environmentId == environmentId }

    /**
     * The machines' groups. Without a group nothing stands here, as on web (`ThreadGroupSections.tsx:39`); React Native
     * shows none at all. A thread's menu starts the first group.
     */
    fun LazyListScope.sections(onOpenThreadByRef: (String, String) -> Unit) {
        val withGroups = machines.filter { it.shownGroups.isNotEmpty() }
        withGroups.forEach { machine ->
            item(key = "threads-manual-groups:${machine.environmentId}", contentType = ThreadsListItemContentType.THREAD_GROUPS) {
                MachineThreadGroups(machine, machine.machineLabel.takeIf { withGroups.size > 1 }, onOpenThreadByRef)
            }
        }
        // A machine without a section of its own still says why it refused a change.
        machines.filter { it.shownGroups.isEmpty() }.forEach { machine ->
            val message = machine.groups.errorMessage ?: return@forEach
            item(key = "threads-groups-error:${machine.environmentId}", contentType = ThreadsListItemContentType.THREAD_GROUPS) {
                ThreadGroupsErrorNotice(message, machine.machineLabel.takeIf { machines.size > 1 }, onDismiss = machine.controller::clearError)
            }
        }
    }

    /** The group entries of a thread's menu. */
    fun rowGroups(thread: ThreadSummary, metadata: ThreadListItemMetadata?, access: ThreadHostAccessSnapshot): ThreadRowGroups {
        val editable = machines.filter { it.canCreateGroup }
        if (editable.isEmpty()) return ThreadRowGroups()
        // Its own machine keeps the thread's groups, else the first one that relays it.
        val home = editable.firstOrNull { it.environmentId == thread.environmentId }
            ?: access.routesTo(thread.environmentId).firstNotNullOfOrNull { route -> editable.firstOrNull { it.environmentId == route.transportEnvironmentId } }
        val options = editable.flatMap { machine ->
            val card = threadGroupCards(listOf(thread), metadata?.let { mapOf(thread.id to it) }.orEmpty(), machine.environmentId, access).firstOrNull()
                ?: return@flatMap emptyList()
            machine.groups.groups.mapNotNull { group ->
                val isMember = card.isKnownTo(machine.environmentId) && group.memberOf(card) != null
                // Another machine's group is listed only while it holds the thread, so the thread can leave it.
                if (!isMember && (machine !== home || !card.canJoinGroup)) return@mapNotNull null
                ThreadRowGroupOption(machine.environmentId, group.groupId, group.title, isMember)
            }
        }
        return ThreadRowGroups(options = options, creationEnvironmentId = home?.environmentId?.takeIf { !thread.isArchived })
    }

    /** Runs a picked group entry on the machine that keeps the group. The group is read again, it may have changed. */
    fun perform(action: ThreadRowAction, thread: ThreadSummary, access: ThreadHostAccessSnapshot) {
        when (action) {
            is ThreadRowAction.MoveToGroup -> {
                val machine = machine(action.environmentId) ?: return
                val group = machine.groups.groups.firstOrNull { it.groupId == action.groupId } ?: return
                machine.controller.addMember(group.groupId, ThreadGroupMemberInputSpec(thread.id, wireMachineId(machine, thread, access)), group.revision)
            }
            is ThreadRowAction.RemoveFromGroup -> {
                val machine = machine(action.environmentId) ?: return
                val group = machine.groups.groups.firstOrNull { it.groupId == action.groupId } ?: return
                machine.controller.removeMember(group.groupId, ThreadGroupMemberRefSpec(thread.id, wireMachineId(machine, thread, access)), group.revision)
            }
            else -> Unit
        }
    }

    fun createGroupWith(title: String, environmentId: String, thread: ThreadSummary, projectId: String?, access: ThreadHostAccessSnapshot) {
        val machine = machine(environmentId) ?: return
        val wireMachineId = wireMachineId(machine, thread, access)
        machine.controller.createGroup(
            title = title,
            // The groups' machine knows the project only for its own threads.
            projectId = projectId?.takeIf { it.isNotBlank() && wireMachineId == null },
            members = listOf(ThreadGroupMemberInputSpec(thread.id, wireMachineId)),
        )
    }

    private fun wireMachineId(machine: ThreadsListGroupsMountState, thread: ThreadSummary, access: ThreadHostAccessSnapshot): String? =
        if (thread.environmentId == machine.environmentId) null else access.routeThrough(machine.environmentId, thread.environmentId)?.machineNodeId
}

/** The filters of the list that decide which groups show. */
internal class ThreadGroupsScope(
    private val selectedMachineId: String?,
    selectedProjectKey: String?,
    private val grouping: ThreadProjectGrouping,
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
) {
    private val projectKey = selectedProjectKey?.let(::normalizeProjectKey)
    private val projectThreadIds: Set<String>? = projectKey?.let { key ->
        threads.filter { grouping.threadKey(it, metadataByThreadId[it.id]) == key }.mapTo(HashSet()) { it.id }
    }

    /** Groups made for the selected project or machine, or holding one of its threads (web `projectSections`). */
    fun shown(environmentId: String, groups: List<ThreadGroupRecord>, cards: List<ThreadGroupCardInfo>): List<ThreadGroupRecord> {
        if (projectThreadIds == null && selectedMachineId == null) return groups
        return groups.filter { group ->
            val held = cards.filter { it.isKnownTo(environmentId) && group.memberOf(it) != null }
            val onMachine = selectedMachineId == null || environmentId == selectedMachineId || held.any { it.machineId == selectedMachineId }
            onMachine && (projectThreadIds == null || held.any { it.threadId in projectThreadIds } || isForProject(environmentId, group))
        }
    }

    private fun isForProject(environmentId: String, group: ThreadGroupRecord): Boolean {
        val projectId = group.projectId ?: return false
        val project = grouping.projects.firstOrNull { it.environmentId == environmentId && it.id == projectId } ?: return false
        return grouping.projectKey(project) == projectKey
    }
}

/**
 * Where the groups stand among the list's [entries]: after Pinned, the bots fold and Priority and before the other
 * threads, as web puts a project's sections before its own threads.
 */
internal fun threadGroupsIndex(entries: List<ThreadListV2Entry>): Int {
    val hasTopSection = entries.any { it is ThreadListV2Entry.PriorityHeader || it is ThreadListV2Entry.PinnedHeader }
    val index = entries.indexOfFirst { entry ->
        when (entry) {
            is ThreadListV2Entry.BotsFoldHeader, is ThreadListV2Entry.BotsFoldRow, is ThreadListV2Entry.PinnedHeader,
            is ThreadListV2Entry.PriorityHeader,
            -> false
            is ThreadListV2Entry.ThreadsDivider, is ThreadListV2Entry.ShelfHeader, is ThreadListV2Entry.ProjectHeader, is ThreadListV2Entry.PendingRow,
            is ThreadListV2Entry.PastJobsRow,
            -> true
            else -> !hasTopSection
        }
    }
    return if (index >= 0) index else entries.size
}

/** Follows the connected machines' groups while the Threads tab is on screen. */
@Composable
internal fun rememberThreadsGroupsMount(
    hub: ThreadGroupsHub?,
    state: ThreadsUiState,
    access: ThreadHostAccessSnapshot,
    bots: () -> List<BotSummary>,
): ThreadsGroupsMount? {
    if (hub == null) return null
    val context = LocalContext.current
    remember(hub, context) { hub.attach(context) }
    val machineIds = remember(state.fleetMachines, state.isOffline, access) { threadGroupMachineIds(state.fleetMachines, state.isOffline, access) }
    LaunchedEffect(hub, machineIds) { hub.follow(machineIds) }
    LifecycleStartEffect(hub) {
        hub.setOnScreen(true)
        onStopOrDispose { hub.setOnScreen(false) }
    }
    val controllers by hub.machines.collectAsStateWithLifecycle()
    val scope = remember(state.selectedMachineId, state.selectedProjectKey, state.projectGrouping, state.allThreads, state.metadataByThreadId) {
        ThreadGroupsScope(state.selectedMachineId, state.selectedProjectKey, state.projectGrouping, state.allThreads, state.metadataByThreadId)
    }
    val machines = controllers.mapNotNull { controller ->
        key(controller) { rememberMachineGroups(controller, state, access, scope, bots) }
    }
    return ThreadsGroupsMount(machines)
}

@Composable
private fun rememberMachineGroups(
    controller: ThreadGroupsAndAttentionController,
    state: ThreadsUiState,
    access: ThreadHostAccessSnapshot,
    scope: ThreadGroupsScope,
    bots: () -> List<BotSummary>,
): ThreadsListGroupsMountState? {
    val environmentId = controller.environmentId ?: return null
    val groups by controller.groupsState.collectAsStateWithLifecycle()
    val hasGroups = groups.groups.isNotEmpty()
    // Most machines have no group, and then no card is needed.
    val cards = remember(state.allThreads, state.metadataByThreadId, access.routes, hasGroups, state.showGoatBotThreads) {
        if (!hasGroups) {
            emptyList()
        } else {
            val hidden = threadsHiddenUnderBots(state.allThreads, state.metadataByThreadId, bots(), state.showGoatBotThreads)
            threadGroupCards(state.allThreads, state.metadataByThreadId, environmentId, access, hidden)
        }
    }
    val shown = remember(groups.groups, cards, scope) { scope.shown(environmentId, groups.groups, cards) }
    return ThreadsListGroupsMountState(
        controller = controller,
        groups = groups,
        cards = cards,
        canEditGroups = access.accessFor(environmentId)?.canOperate != false,
        environmentId = environmentId,
        machineLabel = state.fleetMachines.firstOrNull { it.id == environmentId }?.label,
        shownGroups = shown,
    )
}

@Composable
private fun ThreadGroupsErrorNotice(message: String, machineLabel: String?, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            if (machineLabel != null) {
                Text(stringResource(R.string.b22_list_groups_on_machine, machineLabel), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
            }
            Text(message, style = MaterialTheme.typography.bodySmall, color = colors.danger)
        }
        TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
            Text(stringResource(R.string.action_dismiss), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
        }
    }
}

@Composable
private fun MachineThreadGroups(machine: ThreadsListGroupsMountState, machineLabel: String?, onOpenThreadByRef: (String, String) -> Unit) {
    val controller = machine.controller
    ThreadGroupsSection(
        state = machine.groups,
        cards = machine.cards,
        shownGroups = machine.shownGroups,
        machineLabel = machineLabel,
        onOpenThread = { threadId ->
            val card = machine.cards.firstOrNull { it.threadId == threadId }
            onOpenThreadByRef(card?.machineId ?: machine.environmentId, card?.threadId ?: threadId)
        },
        onToggleCollapse = controller::toggleCollapse,
        onToggleBoard = controller::toggleBoard,
        onRenameGroup = controller::renameGroup,
        onMoveGroup = controller::moveGroup,
        onDeleteGroup = controller::deleteGroup,
        onForceStop = { threadId, machineId, ownerMachine -> controller.forceStopMember(threadId, machineId, ownerMachine) },
        onAddMember = if (machine.canEditGroups) controller::addMember else null,
        onRemoveMember = if (machine.canEditGroups) controller::removeMember else null,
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
        val status = ThreadsLiveStatusReconciler.resolveLiveRawStatus(thread, metadataByThreadId[thread.id])
        val onGroupsHost = thread.environmentId == groupsEnvironmentId
        val wireMachineId = if (onGroupsHost) null else access.routeThrough(groupsEnvironmentId, thread.environmentId)?.machineNodeId
        ThreadGroupCardInfo(
            threadId = thread.id,
            machineId = thread.environmentId.ifBlank { null },
            title = thread.title,
            status = status,
            needsYou = thread.needsAttention || status == ThreadListStatus.APPROVAL || status == ThreadListStatus.INPUT ||
                status == ThreadListStatus.REQUEST,
            openPrCount = if (thread.pullRequestNumber != null) 1 else 0,
            wireMachineId = wireMachineId,
            canJoinGroup = !thread.isArchived && thread.id !in hiddenThreadIds &&
                groupsEnvironmentId != null && (onGroupsHost || wireMachineId != null),
            canForceStop = status == ThreadListStatus.WORKING || thread.isRunning,
        )
    }
