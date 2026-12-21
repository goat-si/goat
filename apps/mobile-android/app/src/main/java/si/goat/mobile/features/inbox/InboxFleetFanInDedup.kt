package si.goat.mobile.features.inbox

import java.io.ByteArrayOutputStream
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItem

/**
 * Port of RN `#6417` Inbox fan-in deduplication, `from.host` origin tracking, deterministic
 * multi-Hub relay selection, and `NOT_RESUMABLE` gating
 * (`packages/client-runtime/src/state/decisionInbox.ts:242-355, 620-955`).
 */
object InboxFleetFanInDedup {
    private const val REMOTE_THREAD_PREFIX = "goat2-remote:"

    data class DecodedRemoteThread(
        val nodeId: String,
        val threadId: String,
    )

    /**
     * Strict RFC 3986 percent-decoder matching JS `decodeURIComponent`: preserves literal `+`
     * and returns `null` on truncated or non-hex `%` sequences.
     */
    internal fun decodeUriComponentStrict(raw: String): String? {
        if ('%' !in raw) return raw
        val out = ByteArrayOutputStream(raw.length)
        var i = 0
        while (i < raw.length) {
            val ch = raw[i]
            if (ch == '%') {
                if (i + 2 >= raw.length) return null
                val hi = Character.digit(raw[i + 1], 16)
                val lo = Character.digit(raw[i + 2], 16)
                if (hi < 0 || lo < 0) return null
                out.write((hi shl 4) or lo)
                i += 3
            } else {
                val bytes = ch.toString().toByteArray(Charsets.UTF_8)
                out.write(bytes, 0, bytes.size)
                i += 1
            }
        }
        return runCatching { String(out.toByteArray(), Charsets.UTF_8) }.getOrNull()
    }

    /** Decodes `goat2-remote:<urlEncodedNodeId>:<rawThreadId>` (`remoteThreadIdentity.ts`). */
    fun decodeRemoteMachineThreadId(threadId: String): DecodedRemoteThread? {
        if (!threadId.startsWith(REMOTE_THREAD_PREFIX)) return null
        val rest = threadId.removePrefix(REMOTE_THREAD_PREFIX)
        val sep = rest.indexOf(':')
        if (sep !in 1 until rest.lastIndex) return null
        val rawNode = rest.substring(0, sep)
        val decodedNode = decodeUriComponentStrict(rawNode)?.trim() ?: return null
        val rawThread = rest.substring(sep + 1).trim()
        if (decodedNode.isEmpty() || rawThread.isEmpty()) return null
        return DecodedRemoteThread(nodeId = decodedNode, threadId = rawThread)
    }

    /** Resolves the originating remote host (`from.host`) if relayed through a Hub, or null when direct. */
    fun forwardedRemoteHost(item: InboxQueueItem): String? {
        val envId = item.environmentId?.trim().orEmpty()
        val explicitHost = item.fromHost?.trim()?.takeIf { it.isNotEmpty() }
        if (explicitHost != null) {
            return explicitHost.takeIf { it != envId }
        }
        val decoded = decodeRemoteMachineThreadId(item.threadId)
        if (decoded != null) {
            return decoded.nodeId.takeIf { it != envId }
        }
        val machine = item.machineId.trim()
        if (machine.isNotEmpty() && envId.isNotEmpty() && machine != envId) {
            return machine
        }
        return null
    }

    /** Canonical owner node/environment id for an item. */
    fun canonicalOwnerId(item: InboxQueueItem): String =
        forwardedRemoteHost(item)
            ?: item.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: item.machineId.trim()

    /** Raw (unprefixed) thread id for canonical owner-thread identity. */
    fun rawThreadId(item: InboxQueueItem): String {
        val decoded = decodeRemoteMachineThreadId(item.threadId)
        if (decoded != null) return decoded.threadId
        val parsed = HostScopedThreadId.parse(item.threadId, item.environmentId.orEmpty())
        val innerDecoded = decodeRemoteMachineThreadId(parsed.threadId)
        return innerDecoded?.threadId ?: parsed.threadId.ifBlank { item.threadId }
    }

    fun canonicalOwnerThreadKey(ownerId: String, rawThreadId: String): String =
        "$ownerId\u0000$rawThreadId"

    /**
     * Effective response capability (`#6417` `decisionInbox.ts` + `InboxDecisionDetail.tsx`).
     * Truncated Hub-forwarded remote items or items without an authoritative `requestId` resolve
     * to [InboxResponseCapability.NOT_RESUMABLE] so synthetic answers are never dispatched.
     */
    fun effectiveResponseCapability(item: InboxQueueItem): InboxResponseCapability {
        val cap = item.responseCapability
        if (cap == InboxResponseCapability.NOT_RESUMABLE || cap == InboxResponseCapability.OTHER) {
            return InboxResponseCapability.NOT_RESUMABLE
        }
        if (item.requestId.isNullOrBlank() && item.kind in setOf(
                InboxQueueKind.APPROVAL,
                InboxQueueKind.DECISION,
                InboxQueueKind.QUESTION,
            )
        ) {
            return InboxResponseCapability.NOT_RESUMABLE
        }
        return cap ?: InboxResponseCapability.LIVE
    }

    fun isDecisionResumable(item: InboxQueueItem): Boolean =
        effectiveResponseCapability(item) == InboxResponseCapability.LIVE

    fun isQuestionResumable(item: InboxQueueItem): Boolean =
        effectiveResponseCapability(item) == InboxResponseCapability.LIVE

    fun isApprovalResumable(item: InboxQueueItem, grouped: Boolean): Boolean {
        if (item.responseCapability == InboxResponseCapability.NOT_RESUMABLE ||
            item.responseCapability == InboxResponseCapability.OTHER
        ) {
            return false
        }
        if (item.requestId.isNullOrBlank()) return false
        return if (grouped) {
            item.responseCapability == null || item.responseCapability == InboxResponseCapability.LIVE
        } else {
            item.responseCapability == InboxResponseCapability.LIVE
        }
    }

    /**
     * Picks one deterministic relay Hub `environmentId` per canonical `(ownerId, rawThreadId)`
     * across relayed items (`selectRelayByCanonicalThread` in `decisionInbox.ts:288-329`).
     * Lexicographically smallest Hub environmentId wins (preferring LIVE over non-resumable).
     */
    fun selectRelayByCanonicalThread(items: List<InboxQueueItem>): Map<String, String> {
        val chosen = LinkedHashMap<String, Pair<String, Boolean>>()
        for (item in items) {
            val remoteHost = forwardedRemoteHost(item) ?: continue
            val hubEnv = item.environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: continue
            val key = canonicalOwnerThreadKey(remoteHost, rawThreadId(item))
            val isLive = effectiveResponseCapability(item) == InboxResponseCapability.LIVE
            val existing = chosen[key]
            val better = when {
                existing == null -> true
                isLive != existing.second -> isLive
                else -> hubEnv < existing.first
            }
            if (better) chosen[key] = hubEnv to isLive
        }
        return chosen.mapValues { it.value.first }
    }

    /**
     * Deduplicates [InboxQueueItem]s across direct peer connections and multi-Hub relays (`#6417`):
     * - Direct owner (`forwardedRemoteHost == null`) always wins over Hub-relayed copies.
     * - Among multiple Hub relays for the same canonical item, the deterministic relay Hub
     *   (lexicographically smallest Hub `environmentId`, preferring LIVE over truncated) wins.
     * - Preserves stable order of winning items and attaches resolved `fromHost` when relayed.
     */
    fun deduplicateQueueItems(items: List<InboxQueueItem>): List<InboxQueueItem> {
        if (items.isEmpty()) return items
        val chosenRelay = selectRelayByCanonicalThread(items)
        data class Candidate(
            val index: Int,
            val item: InboxQueueItem,
            val direct: Boolean,
            val live: Boolean,
            val hubPreferred: Boolean,
            val envId: String,
        )

        val winners = LinkedHashMap<String, Candidate>(items.size)
        for ((index, rawItem) in items.withIndex()) {
            val remoteHost = forwardedRemoteHost(rawItem)
            val item = if (remoteHost != null && rawItem.fromHost.isNullOrBlank()) {
                rawItem.copy(fromHost = remoteHost)
            } else {
                rawItem
            }
            val ownerId = canonicalOwnerId(item)
            val rawTid = rawThreadId(item)
            val threadCanon = canonicalOwnerThreadKey(ownerId, rawTid)
            val reqOrId = item.requestId?.trim()?.takeIf { it.isNotEmpty() } ?: item.id
            val canonKey = when (item.kind) {
                InboxQueueKind.DECISION -> "decision\u0000$ownerId\u0000$reqOrId"
                else -> "${item.kind.name}\u0000$threadCanon\u0000$reqOrId"
            }
            val envId = item.environmentId?.trim().orEmpty()
            val direct = remoteHost == null
            val live = effectiveResponseCapability(item) == InboxResponseCapability.LIVE
            val hubPreferred = !direct && chosenRelay[threadCanon] == envId
            val candidate = Candidate(index, item, direct, live, hubPreferred, envId)
            val existing = winners[canonKey]
            val replace = when {
                existing == null -> true
                candidate.direct != existing.direct -> candidate.direct
                candidate.live != existing.live -> candidate.live
                candidate.hubPreferred != existing.hubPreferred -> candidate.hubPreferred
                candidate.envId != existing.envId -> candidate.envId < existing.envId
                else -> false
            }
            if (replace) {
                winners[canonKey] = if (existing != null) candidate.copy(index = existing.index) else candidate
            }
        }
        return winners.values.sortedBy { it.index }.map { it.item }
    }

    /**
     * Deduplicates workspace [InboxItem]s by canonical `(ownerId, rawThreadId, itemId)`:
     * direct owner wins over Hub relay, and among multiple Hubs the lexicographically smallest
     * Hub `environmentId` wins deterministically.
     */
    fun deduplicateWorkspaceItems(items: List<InboxItem>): List<InboxItem> {
        if (items.size <= 1) return items
        data class WorkspaceCandidate(
            val index: Int,
            val item: InboxItem,
            val direct: Boolean,
            val hubEnvId: String,
        )
        val seen = LinkedHashMap<String, WorkspaceCandidate>(items.size)
        for ((index, item) in items.withIndex()) {
            val parsed = HostScopedThreadId.parse(item.threadId)
            val remote = decodeRemoteMachineThreadId(parsed.threadId)
            val ownerId = remote?.nodeId ?: parsed.environmentId.ifBlank { item.environmentName }
            val rawTid = remote?.threadId ?: parsed.threadId.ifBlank { item.threadId }
            val key = "$ownerId\u0000$rawTid\u0000${item.id}"
            val direct = remote == null
            val hubEnvId = parsed.environmentId.trim()
            val existing = seen[key]
            val replace = when {
                existing == null -> true
                direct != existing.direct -> direct
                !direct && hubEnvId != existing.hubEnvId -> hubEnvId < existing.hubEnvId
                else -> false
            }
            if (replace) {
                val slot = existing?.index ?: index
                seen[key] = WorkspaceCandidate(slot, item, direct, hubEnvId)
            }
        }
        return seen.values.sortedBy { it.index }.map { it.item }
    }

    /** Deduplicates [DecisionRecord]s across direct + multi-Hub responses, preserving `from.host`. */
    fun deduplicateDecisionRecords(records: List<DecisionRecord>): List<DecisionRecord> {
        if (records.size <= 1) return records
        val winners = LinkedHashMap<String, Triple<Int, DecisionRecord, Boolean>>(records.size)
        for ((index, rec) in records.withIndex()) {
            val envId = rec.environmentId?.trim().orEmpty()
            val remoteHost = rec.host?.trim()?.takeIf { it.isNotEmpty() && it != envId }
            val ownerId = remoteHost ?: envId
            val key = "$ownerId\u0000${rec.id}"
            val direct = remoteHost == null
            val existing = winners[key]
            val replace = when {
                existing == null -> true
                direct != existing.third -> direct
                else -> envId < existing.second.environmentId.orEmpty()
            }
            if (replace) {
                val slot = existing?.first ?: index
                winners[key] = Triple(slot, rec, direct)
            }
        }
        return winners.values.sortedBy { it.first }.map { it.second }
    }
}
