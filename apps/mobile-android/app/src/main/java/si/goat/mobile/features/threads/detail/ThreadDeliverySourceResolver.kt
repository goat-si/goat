package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import java.lang.ref.WeakReference
import java.util.Locale

/** Resolved source thread for a `<remote_reports>` or cross-thread delivery card. */
data class ThreadDeliverySourceResolution(
    val title: String?,
    val targetThreadId: String,
)

/**
 * Pure Kotlin port of RN `findRemoteReportSource` (`packages/goat2-client/src/shared/remoteReports.ts`)
 * and `remoteReportTarget` (`apps/mobile/src/features/threads/RemoteReportCard.tsx`): resolves a
 * source thread id (+ optional machine name, including remote-machine encoded IDs) against held
 * workspace threads so delivery cards display real thread titles and navigate across machines.
 *
 * Uses a bounded, identity-keyed weak cache of [ThreadDeliverySourceIndex] keyed by immutable
 * `(threads, hosts)` snapshot references + `currentEnvironmentId`, turning per-card O(9,639)
 * linear scans and `HashSet` allocation storms into O(1) lookups across steady 120Hz scrolling.
 */
object ThreadDeliverySourceResolver {
    private const val MAX_CACHED_INDEXES: Int = 4

    private val cacheLock = Any()
    private val cachedIndexes = ArrayList<CachedIndexEntry>(MAX_CACHED_INDEXES)

    internal var indexBuildCountForTests: Long = 0L
        private set

    fun resolve(
        threadId: String?,
        machine: String?,
        workspace: WorkspaceSnapshot,
        currentEnvironmentId: String? = null,
    ): ThreadDeliverySourceResolution? = resolve(
        threadId = threadId,
        machine = machine,
        threads = workspace.threads,
        hosts = workspace.hosts,
        currentEnvironmentId = currentEnvironmentId,
    )

    fun resolve(
        threadId: String?,
        machine: String?,
        threads: List<ThreadSummary>,
        hosts: List<HostConnectionSummary> = emptyList(),
        currentEnvironmentId: String? = null,
    ): ThreadDeliverySourceResolution? {
        val rawInput = threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val parsedInput = HostScopedThreadId.parse(rawInput)
        val decodedInput = decodeRemoteMachineThreadId(parsedInput.threadId)
        val targetRawId = decodedInput?.threadId ?: parsedInput.threadId
        val machineTokens = normalizedMachineTokens(machine ?: decodedInput?.nodeId ?: parsedInput.environmentId.ifBlank { null })

        val index = getOrBuildIndex(threads, hosts, currentEnvironmentId)
        val namesThisMachine = machineTokens.isEmpty() || machineTokens.none { it in index.otherMachineNames }
        val exactIdCandidates = index.candidatesByRawId[targetRawId].orEmpty()

        // 1. Exact machine + threadId match (including remote-machine encoded threads).
        if (machineTokens.isNotEmpty()) {
            val machineMatches = exactIdCandidates.filter { cand ->
                cand.machineTokens.any { it in machineTokens }
            }
            if (machineMatches.size == 1) {
                val hit = machineMatches.single()
                return ThreadDeliverySourceResolution(
                    title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                    targetThreadId = hit.scopedTargetId,
                )
            }
            if (machineMatches.size > 1) return null
        }

        // 2. Local/current-env thread when no other named machine claims it, or machine unnamed.
        val fallbackMatches = exactIdCandidates.filter { cand ->
            when {
                machineTokens.isEmpty() -> true
                cand.isLocalToCurrentEnv -> namesThisMachine
                else -> false
            }
        }
        if (fallbackMatches.size == 1) {
            val hit = fallbackMatches.single()
            return ThreadDeliverySourceResolution(
                title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                targetThreadId = hit.scopedTargetId,
            )
        }
        if (fallbackMatches.size > 1 && currentEnvironmentId != null) {
            val currentEnvOnly = fallbackMatches.filter { it.isLocalToCurrentEnv }
            if (currentEnvOnly.size == 1) {
                val hit = currentEnvOnly.single()
                return ThreadDeliverySourceResolution(
                    title = hit.summary.title.trim().takeIf { it.isNotEmpty() },
                    targetThreadId = hit.scopedTargetId,
                )
            }
        }

        // 3. Not held in workspace list: if a known host uniquely matches the named machine, still allow cross-machine navigation.
        if (machineTokens.isNotEmpty()) {
            var matchedHost: HostConnectionSummary? = null
            for ((host, tokens) in index.hostTokens) {
                if (tokens.any { it in machineTokens }) {
                    if (matchedHost != null) return null
                    matchedHost = host
                }
            }
            if (matchedHost != null) {
                return ThreadDeliverySourceResolution(
                    title = null,
                    targetThreadId = HostScopedThreadId.format(matchedHost.id, targetRawId),
                )
            }
            return null
        }

        // 4. Machine unnamed and thread not held: allow opening on current environment.
        return ThreadDeliverySourceResolution(
            title = null,
            targetThreadId = if (!currentEnvironmentId.isNullOrBlank()) {
                HostScopedThreadId.format(currentEnvironmentId, targetRawId)
            } else {
                targetRawId
            },
        )
    }

    /** Clears all cached snapshot indexes (invoked on `ComponentCallbacks2.onTrimMemory`). */
    fun clearCache() {
        synchronized(cacheLock) {
            cachedIndexes.clear()
        }
    }

    internal fun cachedIndexCountForTests(): Int = synchronized(cacheLock) {
        pruneDeadEntriesLocked()
        cachedIndexes.size
    }

    internal fun clearForTests() {
        synchronized(cacheLock) {
            cachedIndexes.clear()
            indexBuildCountForTests = 0L
        }
    }

    private fun getOrBuildIndex(
        threads: List<ThreadSummary>,
        hosts: List<HostConnectionSummary>,
        currentEnvironmentId: String?,
    ): ThreadDeliverySourceIndex {
        val threadsSize = threads.size
        val hostsSize = hosts.size
        synchronized(cacheLock) {
            pruneDeadEntriesLocked()
            for (i in cachedIndexes.indices.reversed()) {
                val entry = cachedIndexes[i]
                if (entry.matches(threads, threadsSize, hosts, hostsSize, currentEnvironmentId)) {
                    if (i != cachedIndexes.lastIndex) {
                        cachedIndexes.removeAt(i)
                        cachedIndexes.add(entry)
                    }
                    return entry.index
                }
            }
        }
        val built = buildIndex(threads, hosts, currentEnvironmentId)
        synchronized(cacheLock) {
            pruneDeadEntriesLocked()
            // Re-check in case another thread raced and populated the exact same snapshot index.
            for (i in cachedIndexes.indices.reversed()) {
                val entry = cachedIndexes[i]
                if (entry.matches(threads, threadsSize, hosts, hostsSize, currentEnvironmentId)) {
                    return entry.index
                }
            }
            indexBuildCountForTests += 1L
            while (cachedIndexes.size >= MAX_CACHED_INDEXES) {
                cachedIndexes.removeAt(0)
            }
            cachedIndexes.add(
                CachedIndexEntry(
                    threadsRef = WeakReference(threads),
                    threadsSize = threadsSize,
                    hostsRef = WeakReference(hosts),
                    hostsSize = hostsSize,
                    currentEnvironmentId = currentEnvironmentId,
                    index = built,
                ),
            )
        }
        return built
    }

    private fun pruneDeadEntriesLocked() {
        var i = cachedIndexes.size - 1
        while (i >= 0) {
            val entry = cachedIndexes[i]
            if (entry.threadsRef.get() == null || entry.hostsRef.get() == null) {
                cachedIndexes.removeAt(i)
            }
            i--
        }
    }

    private fun buildIndex(
        threads: List<ThreadSummary>,
        hosts: List<HostConnectionSummary>,
        currentEnvironmentId: String?,
    ): ThreadDeliverySourceIndex {
        val hostNameById = HashMap<String, String>(hosts.size * 2)
        val nodeIdsById = HashMap<String, Set<String>>(hosts.size * 2)
        val otherMachineNames = HashSet<String>()
        val hostTokens = ArrayList<Pair<HostConnectionSummary, Set<String>>>(hosts.size)
        for (host in hosts) {
            hostNameById[host.id] = host.name
            nodeIdsById[host.id] = host.nodeIds
            val tokens = buildSet {
                addNormalizedMachineTokens(host.name, this)
                addNormalizedMachineTokens(host.id, this)
                host.nodeIds.forEach { addNormalizedMachineTokens(it, this) }
            }
            hostTokens.add(host to tokens)
            if (currentEnvironmentId == null || host.id != currentEnvironmentId) {
                otherMachineNames.addAll(tokens)
            }
        }
        val candidatesByRawId = HashMap<String, MutableList<DescribedCandidate>>(
            ((threads.size * 4) / 3 + 1).coerceAtLeast(16),
        )
        for (summary in threads) {
            val scoped = HostScopedThreadId.parse(summary.id, summary.environmentId)
            val remoteDecoded = decodeRemoteMachineThreadId(scoped.threadId)
            val candidateRawId = remoteDecoded?.threadId ?: scoped.threadId
            val isRemoteEncoded = remoteDecoded != null
            val envId = scoped.environmentId.ifBlank { summary.environmentId }
            val hubName = hostNameById[envId].orEmpty()
            val candidateMachines = buildSet {
                if (isRemoteEncoded) {
                    val remoteLabel = summary.environmentName.trim()
                    if (remoteLabel.isNotEmpty() && !remoteLabel.equals(hubName, ignoreCase = true) && !remoteLabel.equals(envId, ignoreCase = true)) {
                        addNormalizedMachineTokens(remoteLabel, this)
                    }
                    addNormalizedMachineTokens(remoteDecoded?.nodeId, this)
                } else {
                    val envName = summary.environmentName.ifBlank { hubName }
                    addNormalizedMachineTokens(envName, this)
                    addNormalizedMachineTokens(envId, this)
                    nodeIdsById[envId]?.forEach { addNormalizedMachineTokens(it, this) }
                }
            }
            if (isRemoteEncoded || (currentEnvironmentId != null && envId.isNotBlank() && envId != currentEnvironmentId)) {
                otherMachineNames.addAll(candidateMachines)
            }
            val candidate = DescribedCandidate(
                summary = summary,
                scopedTargetId = formatTargetId(summary, envId, scoped.threadId),
                machineTokens = candidateMachines,
                isLocalToCurrentEnv = !isRemoteEncoded && (currentEnvironmentId == null || envId.isBlank() || envId == currentEnvironmentId),
            )
            candidatesByRawId.getOrPut(candidateRawId) { ArrayList(2) }.add(candidate)
        }
        return ThreadDeliverySourceIndex(
            candidatesByRawId = candidatesByRawId,
            otherMachineNames = otherMachineNames,
            hostTokens = hostTokens,
        )
    }

    private fun formatTargetId(summary: ThreadSummary, envId: String, threadIdOnEnv: String): String =
        if (envId.isNotBlank()) HostScopedThreadId.format(envId, threadIdOnEnv) else summary.id

    private fun normalizedMachineTokens(raw: String?): Set<String> {
        val trimmed = raw?.trim()?.takeIf { it.isNotEmpty() } ?: return emptySet()
        return buildSet { addNormalizedMachineTokens(trimmed, this) }
    }

    private fun addNormalizedMachineTokens(raw: String?, out: MutableSet<String>) {
        val trimmed = raw?.trim()?.takeIf { it.isNotEmpty() } ?: return
        val lower = trimmed.lowercase(Locale.US)
        out.add(lower)
        val parenStart = lower.indexOf('(')
        val parenEnd = lower.indexOf(')', startIndex = (parenStart + 1).coerceAtLeast(0))
        if (parenStart > 0 && parenEnd > parenStart) {
            lower.substring(0, parenStart).trim().takeIf { it.isNotEmpty() }?.let(out::add)
            lower.substring(parenStart + 1, parenEnd).trim().takeIf { it.isNotEmpty() }?.let(out::add)
        }
    }

    private class CachedIndexEntry(
        val threadsRef: WeakReference<List<ThreadSummary>>,
        val threadsSize: Int,
        val hostsRef: WeakReference<List<HostConnectionSummary>>,
        val hostsSize: Int,
        val currentEnvironmentId: String?,
        val index: ThreadDeliverySourceIndex,
    ) {
        fun matches(
            threads: List<ThreadSummary>,
            threadsSize: Int,
            hosts: List<HostConnectionSummary>,
            hostsSize: Int,
            currentEnvironmentId: String?,
        ): Boolean =
            this.threadsSize == threadsSize &&
                this.hostsSize == hostsSize &&
                this.currentEnvironmentId == currentEnvironmentId &&
                threadsRef.get() === threads &&
                hostsRef.get() === hosts
    }

    private class ThreadDeliverySourceIndex(
        val candidatesByRawId: Map<String, List<DescribedCandidate>>,
        val otherMachineNames: Set<String>,
        val hostTokens: List<Pair<HostConnectionSummary, Set<String>>>,
    )

    private data class DescribedCandidate(
        val summary: ThreadSummary,
        val scopedTargetId: String,
        val machineTokens: Set<String>,
        val isLocalToCurrentEnv: Boolean,
    )
}
