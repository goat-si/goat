package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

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

data class LaunchPageCanonicalEntry(
    val remaining: Int,
    val totalCount: Int,
    val crossMachine: Boolean,
    val target: LaunchPageTarget,
)

data class LaunchPagesIndex(
    val unsent: Map<String, Int> = emptyMap(),
    val totals: Map<String, Int> = emptyMap(),
    val crossMachine: Map<String, Boolean> = emptyMap(),
    val targets: Map<String, LaunchPageTarget> = emptyMap(),
    val byCanonicalKey: Map<String, LaunchPageCanonicalEntry> = emptyMap(),
) {
    /** Resolves remaining unsent count across exact, host-scoped, and remote-node normalized keys. */
    fun unsentFor(thread: ThreadSummary): Int? {
        for (key in launchGroupLookupKeys(thread)) {
            unsent[key]?.let { return it }
        }
        return canonicalEntryFor(thread)?.remaining
    }

    /** Resolves host total count across exact, host-scoped, and remote-node normalized keys. */
    fun totalFor(thread: ThreadSummary): Int? {
        for (key in launchGroupLookupKeys(thread)) {
            totals[key]?.let { return it }
        }
        return canonicalEntryFor(thread)?.totalCount
    }

    /** Resolves cross-machine launch capability across exact and normalized keys. */
    fun crossMachineFor(thread: ThreadSummary): Boolean {
        for (key in launchGroupLookupKeys(thread)) {
            crossMachine[key]?.let { return it }
        }
        return canonicalEntryFor(thread)?.crossMachine == true
    }

    /** Resolves the backing wire [LaunchPageTarget] for a launcher thread at any depth. */
    fun targetFor(thread: ThreadSummary): LaunchPageTarget? {
        for (key in launchGroupLookupKeys(thread)) {
            targets[key]?.let { return it }
        }
        return canonicalEntryFor(thread)?.target
    }

    private fun canonicalEntryFor(thread: ThreadSummary): LaunchPageCanonicalEntry? {
        if (byCanonicalKey.isEmpty()) return null
        val (env, rawId) = normalizeThreadRefParts(thread.id, thread.environmentId)
        return byCanonicalKey[canonicalLaunchKey(env, rawId)]
            ?: byCanonicalKey[canonicalLaunchKey(thread.environmentId, rawId)]
    }
}

/**
 * Normalizes a thread reference in raw (`thr_1`), host-scoped (`env::thr_1` / `::$len:envthr_1`),
 * or RN remote-encoded (`goat2-remote:<nodeId>:<thr_1>`) format into `(environmentId, rawThreadId)`.
 */
internal fun normalizeThreadRefParts(rawId: String, defaultEnvironmentId: String = ""): Pair<String, String> {
    val trimmed = rawId.trim()
    val defaultEnv = defaultEnvironmentId.trim()
    if (trimmed.isEmpty()) return defaultEnv to ""
    decodeRemoteMachineThreadId(trimmed)?.let { (nodeId, threadId) ->
        val inner = HostScopedThreadId.parse(threadId, nodeId)
        val env = inner.environmentId.ifBlank { nodeId.trim() }
        return env to inner.threadId
    }
    val parsed = HostScopedThreadId.parse(trimmed, defaultEnv)
    decodeRemoteMachineThreadId(parsed.threadId)?.let { (nodeId, threadId) ->
        return nodeId.trim() to threadId.trim()
    }
    return parsed.environmentId.ifBlank { defaultEnv } to parsed.threadId
}

/** Canonical `(env, rawThreadId)` lookup key independent of `env::` or `goat2-remote:` wrapping. */
internal fun canonicalLaunchKey(environmentId: String, rawThreadId: String): String =
    "${environmentId.trim()}:${rawThreadId.trim()}"

/** Equivalent launch-group keys for [thread], ordered from exact [threadScopeKey] to normalized forms. */
internal fun launchGroupLookupKeys(thread: ThreadSummary): List<String> {
    val exact = threadScopeKey(thread)
    val (env, rawId) = normalizeThreadRefParts(thread.id, thread.environmentId)
    val canonical = canonicalLaunchKey(env.ifBlank { thread.environmentId }, rawId)
    val scoped = "${thread.environmentId}:${HostScopedThreadId.format(thread.environmentId, rawId)}"
    return buildList(3) {
        add(exact)
        if (canonical != exact) add(canonical)
        if (scoped != exact && scoped != canonical) add(scoped)
    }
}

internal fun isLaunchGroupExpandedFor(
    thread: ThreadSummary,
    parentKey: String,
    expandedMap: Map<String, Boolean>,
): Boolean {
    if (expandedMap.isEmpty()) return false
    expandedMap[parentKey]?.let { return it }
    for (key in launchGroupLookupKeys(thread)) {
        if (key != parentKey) expandedMap[key]?.let { return it }
    }
    return false
}

internal fun launchGroupLimitFor(
    thread: ThreadSummary,
    parentKey: String,
    limitsMap: Map<String, Int>,
): Int {
    if (limitsMap.isEmpty()) return THREAD_LIST_V2_LAUNCH_PAGE
    val found = limitsMap[parentKey] ?: launchGroupLookupKeys(thread).firstNotNullOfOrNull { limitsMap[it] }
    return (found ?: THREAD_LIST_V2_LAUNCH_PAGE).coerceAtLeast(THREAD_LIST_V2_LAUNCH_PAGE)
}

/**
 * Indexes `launch_pages/1` and `launch_pages/2` snapshots by scoped launcher row key
 * (`apps/mobile/src/features/threads/launchPages.ts:25-56`) plus normalized `(env, rawThreadId)`
 * lookup entries so remote peers (`peerNode::thr_...`) and local scoped threads always match.
 */
fun launchPagesByRowKey(sources: List<LaunchPageSourceSnapshot>): LaunchPagesIndex {
    if (sources.isEmpty()) return LaunchPagesIndex()
    val unsent = LinkedHashMap<String, Int>()
    val totals = LinkedHashMap<String, Int>()
    val crossMachine = LinkedHashMap<String, Boolean>()
    val targets = LinkedHashMap<String, LaunchPageTarget>()
    val byCanonicalKey = LinkedHashMap<String, LaunchPageCanonicalEntry>()
    for (source in sources) {
        for (page in source.launches) {
            val tid = page.parentThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            if (page.remaining <= 0) continue
            val cleanNodeId = page.nodeId?.trim()?.takeIf { it.isNotEmpty() }
            val scopedTid = if (cleanNodeId != null) {
                "goat2-remote:$cleanNodeId:$tid"
            } else {
                tid
            }
            val rowKey = "${source.environmentId}:$scopedTid"
            val target = LaunchPageTarget(
                environmentId = source.environmentId,
                threadId = tid,
                nodeId = cleanNodeId,
                before = page.before,
                loading = page.loading,
                failed = page.failed,
            )
            unsent[rowKey] = page.remaining
            totals[rowKey] = page.totalCount
            crossMachine[rowKey] = source.crossMachineLaunchSupported
            targets[rowKey] = target

            val (parsedEnv, rawTid) = normalizeThreadRefParts(tid, cleanNodeId ?: source.environmentId)
            val canonicalEnv = cleanNodeId ?: parsedEnv.ifBlank { source.environmentId }
            val canonicalKey = canonicalLaunchKey(canonicalEnv, rawTid)
            byCanonicalKey[canonicalKey] = LaunchPageCanonicalEntry(
                remaining = page.remaining,
                totalCount = page.totalCount,
                crossMachine = source.crossMachineLaunchSupported,
                target = target,
            )
        }
    }
    return LaunchPagesIndex(
        unsent = unsent,
        totals = totals,
        crossMachine = crossMachine,
        targets = targets,
        byCanonicalKey = byCanonicalKey,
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
 * Projects a [LaunchPagesIndex] from live wire `card_page` launch sources plus workspace thread
 * summaries and metadata via [launchPagesByRowKey] so `launch_pages/1` and `launch_pages/2`
 * counts flow cleanly into `buildThreadListV2Partition` (`PR #6838`).
 */
internal fun deriveLaunchPagesIndex(
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    wireSources: List<LaunchPageSourceSnapshot> = emptyList(),
): LaunchPagesIndex {
    if (threads.isEmpty() && wireSources.isEmpty()) return LaunchPagesIndex()
    val byEnv = LinkedHashMap<String, MutableList<LaunchPageSnapshot>>()
    val crossMachineByEnv = HashMap<String, Boolean>()
    val wireCanonicalKeys = HashSet<String>()
    for (source in wireSources) {
        for (page in source.launches) {
            val tid = page.parentThreadId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            if (page.remaining <= 0) continue
            val cleanNode = page.nodeId?.trim()?.takeIf { it.isNotEmpty() }
            val (parsedEnv, rawTid) = normalizeThreadRefParts(tid, cleanNode ?: source.environmentId)
            wireCanonicalKeys.add(canonicalLaunchKey(cleanNode ?: parsedEnv.ifBlank { source.environmentId }, rawTid))
        }
    }
    for (thread in threads) {
        val meta = metadataByThreadId[thread.id]
        val unsent = meta?.launchUnsentCount ?: 0
        val total = maxOf(thread.childrenTotal, unsent)
        if (unsent <= 0 && thread.childrenTotal <= 0) continue
        val env = thread.environmentId.ifBlank { continue }
        val (_, rawTid) = normalizeThreadRefParts(thread.id, env)
        if (canonicalLaunchKey(env, rawTid) in wireCanonicalKeys) continue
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
    val derivedSources = byEnv.entries.map { (env, launches) ->
        LaunchPageSourceSnapshot(
            environmentId = env,
            crossMachineLaunchSupported = crossMachineByEnv[env] == true,
            launches = launches,
        )
    }
    val combined = if (wireSources.isEmpty()) derivedSources else derivedSources + wireSources
    if (combined.isEmpty()) return LaunchPagesIndex()
    return launchPagesByRowKey(combined)
}

internal fun expandedLaunchGroupKeysNeedingRead(
    entries: List<ThreadListV2Entry>,
    seenKeys: MutableSet<String>,
): List<String> = buildList {
    for (entry in entries) {
        if (entry is ThreadListV2Entry.LaunchGroupRow &&
            entry.expanded &&
            opensWithLaunchRead(entry.loaded) &&
            seenKeys.add(entry.parentKey)
        ) {
            add(entry.parentKey)
        }
    }
}

internal fun hasSavedExpandedLaunchGroupNeedingRead(
    entries: List<ThreadListV2Entry>,
    seenKeys: MutableSet<String>,
): Boolean = expandedLaunchGroupKeysNeedingRead(entries, seenKeys).isNotEmpty()
