package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustFillState
import si.goat.mobile.core.ffi.RustFillStatus
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustMainGroupKind

/** A group of the main list, as its machine counts it, and how far this phone has read it. */
data class MainGroup(
    val id: RustFillGroupId,
    /** The machine its threads run on. */
    val machineId: String,
    val kind: RustMainGroupKind,
    val projectId: String?,
    val counts: RustGroupCounts,
    val latestActivityMs: Long?,
    /** The computer cannot be asked now. */
    val isStale: Boolean,
    val state: RustFillState = RustFillState.OPEN,
) {
    val isRead: Boolean get() = state == RustFillState.DONE && !isStale
}

/**
 * How much of the main list this phone has. Computers that send only active threads first count the rest in groups, and the app reads those in
 * the background.
 */
data class MainListFill(
    /** A computer counts groups. Otherwise the computers send whole lists, and nothing here applies. */
    val isActive: Boolean = false,
    val status: RustFillStatus = RustFillStatus(),
    val groups: List<MainGroup> = emptyList(),
    /** Machines that named every group. */
    val completeMachineIds: Set<String> = emptySet(),
    /** Machines that named at least every project and the threads without one. */
    val topLevelMachineIds: Set<String> = emptySet(),
    /** Machines that did not name every group, or none yet. A thread that is missing there may still exist. */
    val unknownMachineIds: Set<String> = emptySet(),
    /** Threads that a computer removed since the app started and has not sent again. */
    val goneThreadIds: Set<String> = emptySet(),
) {
    /** The part of the list that a filter leaves: one machine, the groups that can hold threads of one project, or both. */
    fun scope(machineId: String? = null, isInProject: ((MainGroup) -> Boolean)? = null): MainListScope {
        if (!isActive) return MainListScope()
        if (machineId == null && isInProject == null) return MainListScope(status.isComplete, status.isLoading, status.hasFailed, status.canLoadMore)
        val onMachine = groups.filter { machineId == null || it.machineId == machineId }
        val own = if (isInProject == null) onMachine else onMachine.filter(isInProject)
        val isLoading = own.any { it.state == RustFillState.READING } || status.isLoading && own.any { it.state == RustFillState.OPEN && !it.isStale }
        val machines = if (machineId != null) listOf(machineId) else onMachine.map { it.machineId }
        val completeIds = if (isInProject == null) completeMachineIds else topLevelMachineIds
        return MainListScope(
            isComplete = own.all { it.isRead } && machines.all { it in completeIds },
            isLoading = isLoading,
            hasFailed = own.any { it.state == RustFillState.FAILED },
            canLoadMore = !isLoading && own.any { it.state == RustFillState.OPEN && !it.isStale },
            groupIds = own.map { it.id },
        )
    }
}

/** The state of one part of the main list. */
data class MainListScope(
    /** Only then is a number of its threads exact. */
    val isComplete: Boolean = true,
    val isLoading: Boolean = false,
    val hasFailed: Boolean = false,
    /** More threads come only when the person asks for them. */
    val canLoadMore: Boolean = false,
    /** Empty for the whole list. */
    val groupIds: List<RustFillGroupId> = emptyList(),
)
