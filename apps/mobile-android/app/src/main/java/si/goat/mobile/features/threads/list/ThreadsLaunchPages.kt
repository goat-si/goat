package si.goat.mobile.features.threads.list

/**
 * Pure Kotlin port of RN `apps/mobile/src/features/threads/launchPages.ts` and
 * `resolveLauncherChildCounts` (`threadListV2LaunchFold.ts:401-430`) from PR #6838.
 */
data class LaunchPageSnapshot(
    val parentThreadId: String?,
    val remaining: Int,
    val totalCount: Int,
    val before: String? = null,
    val nodeId: String? = null,
    val loading: Boolean = false,
    val failed: Boolean = false,
)

data class LaunchPageSourceSnapshot(
    val environmentId: String,
    val crossMachineLaunchSupported: Boolean = false,
    val launches: List<LaunchPageSnapshot> = emptyList(),
)

data class LaunchPageTarget(
    val environmentId: String,
    val threadId: String,
    val nodeId: String?,
    val before: String?,
    val loading: Boolean,
    val failed: Boolean,
)

data class LaunchPagesIndex(
    val unsent: Map<String, Int> = emptyMap(),
    val totals: Map<String, Int> = emptyMap(),
    val crossMachine: Map<String, Boolean> = emptyMap(),
    val targets: Map<String, LaunchPageTarget> = emptyMap(),
)

/**
 * Indexes `launch_pages/1` and `launch_pages/2` snapshots by scoped launcher row key
 * (`apps/mobile/src/features/threads/launchPages.ts:25-56`).
 */
fun launchPagesByRowKey(sources: List<LaunchPageSourceSnapshot>): LaunchPagesIndex {
    if (sources.isEmpty()) return LaunchPagesIndex()
    val unsent = LinkedHashMap<String, Int>()
    val totals = LinkedHashMap<String, Int>()
    val crossMachine = LinkedHashMap<String, Boolean>()
    val targets = LinkedHashMap<String, LaunchPageTarget>()
    for (source in sources) {
        for (page in source.launches) {
            val tid = page.parentThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            if (page.remaining <= 0) continue
            val scopedTid = if (!page.nodeId.isNullOrBlank()) {
                "goat2-remote:${page.nodeId}:$tid"
            } else {
                tid
            }
            val rowKey = "${source.environmentId}:$scopedTid"
            unsent[rowKey] = page.remaining
            totals[rowKey] = page.totalCount
            crossMachine[rowKey] = source.crossMachineLaunchSupported
            targets[rowKey] = LaunchPageTarget(
                environmentId = source.environmentId,
                threadId = tid,
                nodeId = page.nodeId,
                before = page.before,
                loading = page.loading,
                failed = page.failed,
            )
        }
    }
    return LaunchPagesIndex(
        unsent = unsent,
        totals = totals,
        crossMachine = crossMachine,
        targets = targets,
    )
}

data class ResolvedLauncherChildCounts(
    val localTotal: Int,
    val hostUnsent: Int,
    val totalCount: Int,
)

/**
 * Computes exact launcher child totals combining loaded children, local SQLite rollup,
 * and host `launch_pages/1` or `launch_pages/2` without double-counting (`PR #6838`,
 * `threadListV2LaunchFold.ts:401-430`).
 */
fun resolveLauncherChildCounts(
    loadedCount: Int,
    sqliteTotal: Int,
    unsent: Int,
    hostTotal: Int? = null,
    hostCrossMachine: Boolean = false,
    unfoldedCount: Int = 0,
    sameMachineLoadedCount: Int = loadedCount,
): ResolvedLauncherChildCounts {
    val localTotal = maxOf(loadedCount.coerceAtLeast(0), sqliteTotal.coerceAtLeast(0))
    val safeUnsent = unsent.coerceAtLeast(0)
    val safeUnfolded = unfoldedCount.coerceAtLeast(0)
    val hostUnsent = if (hostTotal == null) {
        safeUnsent
    } else {
        val effectiveHostTotal = (hostTotal - safeUnfolded).coerceAtLeast(0)
        if (hostCrossMachine) {
            minOf(safeUnsent, effectiveHostTotal - localTotal).coerceAtLeast(0)
        } else {
            val sameMachineCached = minOf(
                localTotal,
                maxOf(0, sameMachineLoadedCount, effectiveHostTotal - safeUnsent),
            )
            minOf(safeUnsent, effectiveHostTotal - sameMachineCached).coerceAtLeast(0)
        }
    }
    return ResolvedLauncherChildCounts(
        localTotal = localTotal,
        hostUnsent = hostUnsent,
        totalCount = localTotal + hostUnsent,
    )
}

/**
 * Opening an expanded launch group triggers a lazy host read while fewer than one 25-row page
 * are available locally (`apps/mobile/src/features/threads/launchPages.ts:65-70`).
 */
fun opensWithLaunchRead(loaded: Int?, sqliteTotal: Int? = null): Boolean =
    maxOf(loaded ?: 0, sqliteTotal ?: 0) < THREAD_LIST_V2_LAUNCH_PAGE

/**
 * Projects a [LaunchPagesIndex] from live workspace thread summaries and metadata via
 * [launchPagesByRowKey] so `launch_pages/1` and `launch_pages/2` counts flow cleanly into
 * `buildThreadListV2Partition` (`PR #6838`).
 */
internal fun deriveLaunchPagesIndex(
    threads: List<si.goat.mobile.core.models.ThreadSummary>,
    metadataByThreadId: Map<String, si.goat.mobile.features.threads.ThreadListItemMetadata>,
): LaunchPagesIndex {
    if (threads.isEmpty()) return LaunchPagesIndex()
    val byEnv = LinkedHashMap<String, MutableList<LaunchPageSnapshot>>()
    val crossMachineByEnv = HashMap<String, Boolean>()
    for (thread in threads) {
        val meta = metadataByThreadId[thread.id]
        val unsent = meta?.launchUnsentCount ?: 0
        val total = maxOf(thread.childrenTotal, unsent)
        if (unsent <= 0 && thread.childrenTotal <= 0) continue
        val env = thread.environmentId.ifBlank { continue }
        val remaining = if (unsent > 0) unsent else thread.childrenTotal
        byEnv.getOrPut(env) { mutableListOf() }.add(
            LaunchPageSnapshot(
                parentThreadId = thread.id,
                remaining = remaining,
                totalCount = total,
            ),
        )
        if (meta?.remoteThreadCommandsSupported == true || meta?.isRemoteMachine == true) {
            crossMachineByEnv[env] = true
        }
    }
    if (byEnv.isEmpty()) return LaunchPagesIndex()
    val sources = byEnv.entries.map { (env, launches) ->
        LaunchPageSourceSnapshot(
            environmentId = env,
            crossMachineLaunchSupported = crossMachineByEnv[env] == true,
            launches = launches,
        )
    }
    return launchPagesByRowKey(sources)
}

internal fun hasSavedExpandedLaunchGroupNeedingRead(
    entries: List<ThreadListV2Entry>,
    seenKeys: MutableSet<String>,
): Boolean = entries.any { entry ->
    entry is ThreadListV2Entry.LaunchGroupRow &&
        entry.expanded &&
        opensWithLaunchRead(entry.loaded) &&
        seenKeys.add(entry.parentKey)
}
