package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiFillGroup
import expo.modules.goatpenrs.core.FfiFillGroupId
import expo.modules.goatpenrs.core.FfiMainGroups
import expo.modules.goatpenrs.core.FfiOrderedThread
import expo.modules.goatpenrs.core.FfiSectionCheckout
import expo.modules.goatpenrs.core.FfiSectionMachine
import expo.modules.goatpenrs.core.FfiSectionProject
import expo.modules.goatpenrs.core.FfiSectionRepository
import expo.modules.goatpenrs.core.FfiSectionRepositoryOrigin
import expo.modules.goatpenrs.core.FfiSectionThread
import expo.modules.goatpenrs.core.FfiThreadOrder
import expo.modules.goatpenrs.core.FillPlannerHandle
import expo.modules.goatpenrs.core.orderThreads as nativeOrderThreads
import expo.modules.goatpenrs.core.projectSections as nativeProjectSections

/** thread_list_ffi.rs through the generated bindings. */
internal object DirectThreadListUniFfi : ThreadListFfi {
    override fun fillPlanner(): RustFillPlanner = NativeFillPlanner(FillPlannerHandle())

    override fun orderThreads(threads: List<RustOrderedThread>, order: RustThreadOrder): List<Int> =
        nativeOrderThreads(threads.map { FfiOrderedThread(it.id, it.createdMs, it.updatedMs) }, FfiThreadOrder.valueOf(order.name)).map { it.toInt() }

    override val hasProjectSections = true

    override fun projectSections(
        projects: List<RustSectionProject>, threads: List<RustSectionThread>, machines: List<RustSectionMachine>, order: RustThreadOrder,
    ): List<RustProjectSection> = nativeProjectSections(
        projects.map { FfiSectionProject(it.nodeId, it.id, it.title, it.hasCustomTitle, it.workspaceRoot, it.repository?.let(::toFfi), it.createdMs, it.updatedMs) },
        threads.map {
            val checkout = when {
                !it.hasCheckout -> FfiSectionCheckout.NotReported
                it.mainRoot == null -> FfiSectionCheckout.OutsideRepository
                else -> FfiSectionCheckout.MainRoot(it.mainRoot)
            }
            FfiSectionThread(
                id = it.id, nodeId = it.nodeId, projectId = it.projectId, workspaceRoot = it.workspaceRoot, cwd = it.cwd, worktreePath = it.worktreePath, checkout = checkout,
                repositoryKey = it.repositoryKey, rootCommitSha = it.rootCommitSha, isPinned = false, isSnoozed = it.isSnoozed, createdMs = it.createdMs, updatedMs = it.updatedMs,
                latestUserMessageMs = it.latestUserMessageMs,
            )
        },
        machines.map { FfiSectionMachine(it.nodeId, it.name) }, FfiThreadOrder.LAST_ACTIVITY, FfiThreadOrder.valueOf(order.name),
    ).map { section ->
        RustProjectSection(
            section.key, RustProjectSectionKind.valueOf(section.kind.name), section.label, section.machineName, section.pathHint,
            section.projects.map { RustSectionProjectRef(it.nodeId, it.projectId) }, section.threadIds,
        )
    }

    private fun toFfi(from: RustSectionRepository) = FfiSectionRepository(
        from.canonicalKey, from.displayName, from.name, from.rootPath, from.originKey?.let { FfiSectionRepositoryOrigin(it, from.originName) },
    )

    fun mainGroups(from: FfiMainGroups) = RustMainGroups(
        from.nodeId, from.isStale, from.hasEveryGroup, from.hasAllTopLevel,
        from.groups.map {
            val counts = RustGroupCounts(it.counts.total.toLong(), it.counts.running.toLong(), it.counts.needsYou.toLong(), it.counts.unread.toLong())
            RustMainGroup(it.groupKey, RustMainGroupKind.valueOf(it.kind.name), it.projectId, it.botId, counts, it.latestActivityMs, it.latestSeq.toLong())
        },
        from.epoch,
    )
}

private class NativeFillPlanner(private val handle: FillPlannerHandle) : RustFillPlanner {
    override fun setGroups(groups: List<RustFillGroup>, hasEveryRow: Boolean) = handle.setGroups(
        groups.map { FfiFillGroup(toFfi(it.id), it.machineId, it.total.coerceAtLeast(0L).toULong(), it.latestActivityMs, it.isOwnerMissing, it.isStale) },
        hasEveryRow,
    )
    override fun restartHost(hostId: String) = handle.restartHost(hostId)
    override fun restartMachine(hostId: String, nodeId: String?) = handle.restartMachine(hostId, nodeId)
    override fun nextReads() = handle.nextReads().map { RustFillRead(it.token.toLong(), id(it.id), it.projectPageJson) }
    override fun finishRead(token: Long, threadIds: List<String>, nextCursor: String?, oldestMs: Long?) =
        handle.finishRead(token.toULong(), threadIds, nextCursor, oldestMs)?.let { RustFilledGroup(id(it.id), it.threadIds) }
    override fun failRead(token: Long) = handle.failRead(token.toULong())
    override fun loadMore(only: List<RustFillGroupId>) = handle.loadMore(only.map(::toFfi))
    override fun retry() = handle.retry()
    override fun status() = handle.status().let { RustFillStatus(it.isComplete, it.isLoading, it.hasFailed, it.canLoadMore) }
    override fun groupStates() = handle.groupStates().associate { id(it.id) to RustFillState.valueOf(it.state.name) }

    private fun id(from: FfiFillGroupId) = RustFillGroupId(from.hostId, from.nodeId, from.groupKey)
    private fun toFfi(id: RustFillGroupId) = FfiFillGroupId(id.hostId, id.nodeId, id.groupKey)
}
