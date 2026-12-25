package si.goat.mobile.features.threads.list

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.newTaskPendingDraftTitle
import si.goat.mobile.features.threads.newtask.resolveDraftProject

/** RN features/home/ThreadListFilters.tsx:25,323-326. */
internal fun usesProjectSheet(projectCount: Int): Boolean = projectCount > 8

/** RN features/home/ThreadListFilters.tsx:347-348,442-450. */
internal fun showThreadFilterReset(machine: String?, project: String?, terminalsSelected: Boolean): Boolean =
    machine != null || (!terminalsSelected && project != null)

internal enum class ThreadsSearchBack { IGNORE, DISMISS_KEYBOARD, CANCEL_SEARCH }

/** RN features/workspace/ThreadsTabHeader.tsx:66-77 and workspace-tabs-state.ts:213-220. */
internal fun threadsSearchBack(searchOpen: Boolean, keyboardVisible: Boolean): ThreadsSearchBack = when {
    !searchOpen -> ThreadsSearchBack.IGNORE
    keyboardVisible -> ThreadsSearchBack.DISMISS_KEYBOARD
    else -> ThreadsSearchBack.CANCEL_SEARCH
}

internal enum class TerminalRosterStatus { NEEDS_YOU, RUNNING, EXITED }

/** RN features/workspace/threadsTerminalsModel.ts:22-35. */
internal fun classifyTerminal(needsYou: Boolean, status: String, programState: String?): TerminalRosterStatus = when {
    needsYou || programState == "blocked" -> TerminalRosterStatus.NEEDS_YOU
    status == "exited" || status == "error" || programState == "error" -> TerminalRosterStatus.EXITED
    else -> TerminalRosterStatus.RUNNING
}

/** RN features/workspace/threadsTabFilter.ts:7. */
enum class ThreadsTabFilter {
    ALL,
    TERMINALS,
}

/**
 * Process-lifetime Terminals toggle state: survives tab switches and activity recreation,
 * resets to [ThreadsTabFilter.ALL] on a fresh process (RN features/workspace/threadsTabFilter.ts:9-30).
 */
class ThreadsTabFilterState(initial: ThreadsTabFilter = ThreadsTabFilter.ALL) {
    private val _filter = MutableStateFlow(initial)
    val filterFlow: StateFlow<ThreadsTabFilter> = _filter.asStateFlow()

    val current: ThreadsTabFilter
        get() = _filter.value

    fun set(next: ThreadsTabFilter) {
        _filter.value = next
    }

    fun toggle() {
        _filter.value = if (_filter.value == ThreadsTabFilter.TERMINALS) {
            ThreadsTabFilter.ALL
        } else {
            ThreadsTabFilter.TERMINALS
        }
    }

    fun reset() {
        _filter.value = ThreadsTabFilter.ALL
    }
}

/** Process-scoped singleton backing the phone Threads Terminals filter (RN threadsTabFilter.ts:10). */
object ProcessThreadsTabFilter {
    val state = ThreadsTabFilterState()

    fun resetForTests() {
        state.reset()
    }
}

/** RN packages/goat2-client/src/mobileTerminalSheet.ts:72-74. */
internal fun countRunningTerminals(statuses: Iterable<TerminalStatus>): Int =
    statuses.count { it == TerminalStatus.RUNNING || it == TerminalStatus.STARTING }

/** RN features/workspace/threadsTabFilter.ts:33-41. */
internal fun terminalMatchesMachine(
    selectedMachineId: String?,
    environmentId: String,
    threadId: String,
): Boolean {
    if (selectedMachineId == null) return true
    val remote = decodeRemoteMachineThreadId(threadId)
    val expected = if (remote != null) remoteMachineKey(environmentId, remote.first) else environmentId
    return selectedMachineId == expected
}

internal enum class ThreadsConnectionPillKind {
    SYNCING,
    DEGRADED,
}

internal data class ThreadsConnectionPill(
    val label: String,
    val kind: ThreadsConnectionPillKind,
)

/**
 * Quiet navbar connection status pill beside the GOAT brand
 * (RN features/home/workspace-connection-status.ts:78-184, WorkspaceConnectionTitle.tsx:38-78).
 * Healthy connected state returns null (PHIL-02: default is silent).
 */
internal fun resolveThreadsConnectionPill(
    connectionState: CoreConnectionState,
    isOffline: Boolean,
    isLoading: Boolean,
    hasMachines: Boolean,
): ThreadsConnectionPill? {
    if (isOffline) {
        return ThreadsConnectionPill("Offline", ThreadsConnectionPillKind.DEGRADED)
    }
    return when (connectionState) {
        is CoreConnectionState.Connected -> if (isLoading) {
            ThreadsConnectionPill("Syncing…", ThreadsConnectionPillKind.SYNCING)
        } else {
            null
        }
        is CoreConnectionState.Connecting -> {
            val target = connectionState.targetLabel.trim()
            val label = if (target.isNotEmpty()) "Reconnecting to $target" else "Reconnecting to computer…"
            ThreadsConnectionPill(label, ThreadsConnectionPillKind.DEGRADED)
        }
        is CoreConnectionState.Reconnecting -> {
            val target = connectionState.targetLabel.trim()
            val label = if (target.isNotEmpty()) "Reconnecting to $target" else "Reconnecting to computer…"
            ThreadsConnectionPill(label, ThreadsConnectionPillKind.DEGRADED)
        }
        is CoreConnectionState.Error,
        is CoreConnectionState.AuthExpired,
        -> ThreadsConnectionPill("Computer unreachable", ThreadsConnectionPillKind.DEGRADED)
        CoreConnectionState.Disconnected -> if (hasMachines) {
            ThreadsConnectionPill("Not connected", ThreadsConnectionPillKind.DEGRADED)
        } else {
            null
        }
        is CoreConnectionState.Unbound -> if (hasMachines) {
            ThreadsConnectionPill("Not connected", ThreadsConnectionPillKind.DEGRADED)
        } else {
            null
        }
    }
}

/**
 * Filter menu / sheet project row (RN features/home/home-list-filter-menu.ts:20-27,
 * features/home/projectFilterLabels.ts:46-79).
 */
data class ThreadProjectOption(
    val key: String,
    val label: String,
    val scratch: Boolean = false,
    val machines: String? = null,
)

/**
 * Builds the Threads tab's project filter options from the project catalog and threads,
 * scoped to [selectedMachineId] and sorted by latest activity descending then title
 * (RN features/home/homeThreadList.ts:46-180, features/home/projectFilterLabels.ts:46-79).
 */
internal fun buildThreadProjectOptions(
    paletteProjects: List<PaletteProject>,
    threads: List<ThreadSummary>,
    hosts: List<HostConnectionSummary>,
    selectedMachineId: String?,
    grouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
): List<ThreadProjectOption> {
    val hostLabelsById = hosts.associate { it.id to it.name }
    val activeThreads = threads.filter { thread ->
        !thread.isArchived && (selectedMachineId == null || threadMatchesMachine(thread, selectedMachineId, hostLabelsById))
    }

    data class Accumulator(
        val key: String,
        val label: String,
        val scratch: Boolean,
        val root: String,
        val machineNames: LinkedHashSet<String> = linkedSetOf(),
        var latestEpochMs: Long = Long.MIN_VALUE,
    )

    val byKey = linkedMapOf<String, Accumulator>()

    paletteProjects
        .filter { !it.archived && (selectedMachineId == null || it.environmentId == selectedMachineId) }
        .forEach { project ->
            val rawTitle = project.title.trim()
            val key = grouping.projectKey(project)
            val isScratch = key == SCRATCH_PROJECT_KEY
            val label = if (isScratch) {
                "No project"
            } else {
                canonicalRepositoryDisplayLabel(
                    workspaceRoot = project.workspaceRoot,
                    projectName = rawTitle,
                ) ?: rawTitle
            }
            val acc = byKey.getOrPut(key) { Accumulator(key = key, label = label, scratch = isScratch, root = project.workspaceRoot) }
            hostLabelsById[project.environmentId]?.takeIf { it.isNotBlank() }?.let(acc.machineNames::add)
        }

    activeThreads.forEach { thread ->
        val acc = byKey[grouping.threadKey(thread)] ?: return@forEach
        if (thread.updatedEpochMs > acc.latestEpochMs) acc.latestEpochMs = thread.updatedEpochMs
    }

    val titleCounts = byKey.values.groupingBy { it.label.lowercase() }.eachCount()

    return byKey.values
        .sortedWith(
            compareByDescending<Accumulator> { it.latestEpochMs }
                .thenBy { it.label.lowercase() }
                .thenBy { it.key },
        )
        .map { acc ->
            val shared = (titleCounts[acc.label.lowercase()] ?: 0) > 1
            val machinesLabel = if (!acc.scratch && (acc.machineNames.size > 1 || (shared && acc.machineNames.isNotEmpty()))) {
                val machines = acc.machineNames.joinToString(", ")
                // Projects kept apart by path can share a name on one machine, so the path tells them apart.
                if (shared && grouping.mode != SettingsProjectGrouping.REPOSITORY) "$machines · ${acc.root}" else machines
            } else {
                null
            }
            ThreadProjectOption(
                key = acc.key,
                label = acc.label,
                scratch = acc.scratch,
                machines = machinesLabel,
            )
        }
}

internal const val SCRATCH_PROJECT_KEY = "__scratch__"

internal fun normalizeProjectKey(projectName: String): String {
    val trimmed = projectName.trim()
    if (trimmed == SCRATCH_PROJECT_KEY) return SCRATCH_PROJECT_KEY
    if (isPathProjectKey(trimmed)) return trimmed
    return stripManagedBareRepoSuffix(trimmed).lowercase()
}

internal fun threadMatchesMachine(
    thread: ThreadSummary,
    selectedMachineId: String?,
    hostLabelsById: Map<String, String> = emptyMap(),
): Boolean {
    if (selectedMachineId == null) return true
    if (thread.environmentId.isNotBlank()) return thread.environmentId == selectedMachineId
    val selectedName = hostLabelsById[selectedMachineId] ?: return false
    return thread.environmentName == selectedName
}

internal fun threadMatchesProject(
    thread: ThreadSummary,
    selectedProjectKey: String?,
    grouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
    metadata: ThreadListItemMetadata? = null,
): Boolean = selectedProjectKey == null || grouping.threadKey(thread, metadata) == normalizeProjectKey(selectedProjectKey)

/** Whether an unsent task is in the machine and project the list shows. */
internal fun pendingDraftInScope(draft: PendingThreadDraft, input: ThreadListV2Input): Boolean =
    (input.selectedMachineId == null || draft.environmentId == input.selectedMachineId) &&
        (input.selectedProjectKey == null || input.projectGrouping.draftKey(draft) == normalizeProjectKey(input.selectedProjectKey))

/**
 * The saved new-task drafts in the list's machine, project and search scope (RN `useThreadListV2.ts:440-457`).
 * A draft without a project belongs to no machine or project, so either filter hides it.
 */
internal fun filterNewTaskDrafts(
    drafts: List<NewTaskDraftState>,
    catalog: NewTaskCatalog,
    selectedMachineId: String?,
    selectedProjectKey: String?,
    searchQuery: String,
    grouping: ThreadProjectGrouping = ThreadProjectGrouping.Default,
): List<NewTaskDraftState> {
    val query = searchQuery.trim()
    return drafts.filter { draft ->
        (selectedMachineId == null || draft.project?.environmentId == selectedMachineId) &&
            (selectedProjectKey == null || draftProjectKey(draft, catalog, grouping) == normalizeProjectKey(selectedProjectKey)) &&
            (query.isEmpty() || newTaskPendingDraftTitle(draft).contains(query, ignoreCase = true))
    }
}

/** The same key [buildThreadProjectOptions] gives the draft's project in the filter. */
private fun draftProjectKey(draft: NewTaskDraftState, catalog: NewTaskCatalog, grouping: ThreadProjectGrouping): String? {
    val project = resolveDraftProject(catalog, draft.project) ?: return null
    if (project.isScratch || project.id == SCRATCH_PROJECT_KEY) return SCRATCH_PROJECT_KEY
    return grouping.projectKey(PaletteProject(project.environmentId, project.id, project.title, project.workspaceRoot))
}
