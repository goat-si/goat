package si.goat.mobile.features.memory

import java.util.Locale
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Maximum UTF-8 bytes allowed for a single memory entry edit (`64 KiB`, mirrors Rust `MAX_MEMORY_CONTENT_BYTES`). */
const val MAX_MEMORY_CONTENT_BYTES: Int = 65_536

/** Maximum number of active queued mutations before rejecting new writes (mirrors Rust `MAX_MUTATION_QUEUE`). */
const val MAX_MUTATION_QUEUE: Int = 128

/** Scope of a Memory v2 query or mutation. */
enum class MemoryScope(
    val rawValue: String,
    val displayTitle: String,
) {
    ALL("all", "All Scopes"),
    WORKSPACE("workspace", "Workspace"),
    PERSONAL("personal", "Personal"),
    ;

    val id: String get() = rawValue
}

/** Memory storage bucket distinguishing shared memory from bot-scoped memory. */
sealed class MemoryBucket {
    data object Shared : MemoryBucket()

    data class Bot(override val botId: String) : MemoryBucket()

    val isShared: Boolean
        get() = this is Shared

    open val botId: String?
        get() = null

    val displayTitle: String
        get() = when (this) {
            Shared -> "Shared"
            is Bot -> botId
        }
}

/** Classification of a memory entry shown in the browser. */
enum class MemoryEntryKind(
    val rawValue: String,
    val displayTitle: String,
) {
    FACT("fact", "Fact"),
    RULE("rule", "Rule"),
    PREFERENCE("preference", "Preference"),
    EPISODE("episode", "Episode"),
    ;

    val id: String get() = rawValue
}

/** One fact, rule, preference, or episode entry in the memory browser. */
data class MemoryEntry(
    val entryId: String,
    val environmentId: String = "env-local",
    val bucket: MemoryBucket,
    val scope: MemoryScope,
    val kind: MemoryEntryKind,
    val title: String,
    val content: String,
    val tags: List<String> = emptyList(),
    val revision: String,
    val updatedAtMs: Long,
    val readOnly: Boolean = false,
) {
    val id: String get() = entryId

    companion object {
        val previewCatalog: List<MemoryEntry> = listOf(
            MemoryEntry(
                entryId = "mem-shared-01",
                bucket = MemoryBucket.Shared,
                scope = MemoryScope.WORKSPACE,
                kind = MemoryEntryKind.RULE,
                title = "Never expose secrets in lock-screen push alerts",
                content = "Default notification privacy mode must stay safe_generic on all paired iOS and Android builds.",
                tags = listOf("security", "mobile"),
                revision = "rev-001",
                updatedAtMs = 1_766_000_500_000L,
                readOnly = true,
            ),
            MemoryEntry(
                entryId = "mem-shared-02",
                bucket = MemoryBucket.Shared,
                scope = MemoryScope.PERSONAL,
                kind = MemoryEntryKind.PREFERENCE,
                title = "Prefer concise status summaries",
                content = "Report verified file paths, exact test outcomes, and any unrun checks explicitly.",
                tags = listOf("workflow", "style"),
                revision = "rev-002",
                updatedAtMs = 1_766_000_450_000L,
                readOnly = false,
            ),
            MemoryEntry(
                entryId = "mem-bot-01",
                bucket = MemoryBucket.Bot(botId = "bot-main"),
                scope = MemoryScope.WORKSPACE,
                kind = MemoryEntryKind.FACT,
                title = "Primary build host is mac-studio",
                content = "mac-studio runs Xcode 16 and handles iOS 18 simulator verification over Direct LAN.",
                tags = listOf("infra", "ios"),
                revision = "rev-003",
                updatedAtMs = 1_766_000_420_000L,
                readOnly = false,
            ),
            MemoryEntry(
                entryId = "mem-bot-02",
                bucket = MemoryBucket.Bot(botId = "bot-review"),
                scope = MemoryScope.WORKSPACE,
                kind = MemoryEntryKind.EPISODE,
                title = "M4-B parity audit baseline",
                content = "Verified deterministic reducer parity between Rust M1-H2 stores and mobile ViewModels.",
                tags = listOf("parity", "audit"),
                revision = "rev-004",
                updatedAtMs = 1_766_000_390_000L,
                readOnly = false,
            ),
        )
    }
}

/** Active browser filter & search query state, including honest `incomplete` scan flags. */
data class MemorySearchState(
    val bucketFilter: MemoryBucket? = null,
    val scope: MemoryScope = MemoryScope.ALL,
    val kindFilter: MemoryEntryKind? = null,
    val query: String = "",
    /** True when the host reported an incomplete search scan (empty results never prove absence). */
    val incomplete: Boolean = false,
    val incompleteReason: String? = null,
)

/** Mutation payload queued for host dispatch. */
sealed class MemoryMutationKind {
    data class Edit(
        val title: String,
        val content: String,
        val tags: List<String>,
    ) : MemoryMutationKind()

    data class Delete(
        val reason: String?,
    ) : MemoryMutationKind()
}

/** Lifecycle state of a queued memory edit or delete mutation. */
sealed class MemoryMutationStatus {
    data object Queued : MemoryMutationStatus()
    data object InFlight : MemoryMutationStatus()
    data object Committed : MemoryMutationStatus()
    data class Conflict(val actualRevision: String) : MemoryMutationStatus()
    data class Failed(val reason: String) : MemoryMutationStatus()
    data object Cancelled : MemoryMutationStatus()

    val isPending: Boolean
        get() = this is Queued || this is InFlight
}

/** Queued edit or delete mutation with immutable target identity and optimistic revision guard. */
data class PendingMemoryMutation(
    val mutationId: String,
    val entryId: String,
    val targetBucket: MemoryBucket,
    val targetScope: MemoryScope,
    val expectedRevision: String,
    val kind: MemoryMutationKind,
    val status: MemoryMutationStatus = MemoryMutationStatus.Queued,
    val queuedAtMs: Long,
) {
    val id: String get() = mutationId
}

/** Hydrated snapshot returned by [MemoryClient]. */
data class MemorySnapshot(
    val entries: List<MemoryEntry>,
    val incomplete: Boolean = false,
    val incompleteReason: String? = null,
    val pendingMutations: List<PendingMemoryMutation> = emptyList(),
)

/** Typed error surface for M1-H2 Memory domain operations. */
sealed class MemoryDomainError(
    override val message: String,
) : Exception(message) {
    val errorDescription: String get() = message

    data class NotFound(
        val entryId: String,
    ) : MemoryDomainError("Memory entry \"$entryId\" was not found.")

    data class RevisionMismatch(
        val entryId: String,
        val expectedRevision: String,
        val actualRevision: String,
    ) : MemoryDomainError(
        "Memory entry \"$entryId\" changed remotely (expected $expectedRevision, actual $actualRevision).",
    )

    data class MutationNotFound(
        val mutationId: String,
    ) : MemoryDomainError("Memory mutation \"$mutationId\" was not found.")

    data class MutationQueueFull(
        val limit: Int,
    ) : MemoryDomainError(
        "Memory mutation queue reached capacity ($limit). Flush or cancel queued edits first.",
    )

    data class ReadOnlyEntry(
        val entryId: String,
    ) : MemoryDomainError("Memory entry \"$entryId\" is read-only and cannot be edited or deleted.")

    data object EmptyContent : MemoryDomainError("Memory content cannot be empty.")

    data class ContentTooLarge(
        val bytes: Int,
        val max: Int,
    ) : MemoryDomainError("Memory content exceeds limit ($bytes > $max bytes).")

    data object InvalidBotId : MemoryDomainError("Invalid memory bot id: cannot be empty.")

    data class InvalidMutationTransition(
        val mutationId: String,
        val reason: String,
    ) : MemoryDomainError("Invalid transition for mutation \"$mutationId\": $reason.")

    data object Offline : MemoryDomainError("Host is offline. Reconnect to browse or sync memory.")
}

/** Async transport contract for Memory v2 browsing, incomplete-scan status, and revision-checked mutations. */
interface MemoryClient {
    suspend fun loadSnapshot(): MemorySnapshot

    suspend fun queueEdit(
        entryId: String,
        expectedRevision: String,
        title: String,
        content: String,
        tags: List<String>,
        nowMs: Long,
    ): PendingMemoryMutation

    suspend fun queueDelete(
        entryId: String,
        expectedRevision: String,
        reason: String?,
        nowMs: Long,
    ): PendingMemoryMutation

    suspend fun cancelMutation(mutationId: String)

    suspend fun commitMutation(mutationId: String, nowMs: Long): MemorySnapshot

    suspend fun setIncompleteScan(incomplete: Boolean, reason: String?)
}

/** Deterministic Mutex-guarded in-memory client implementing [MemoryClient] with read-only, revision, and queue guards. */
class PreviewMemoryClient(
    entries: List<MemoryEntry> = MemoryEntry.previewCatalog,
    incomplete: Boolean = false,
    incompleteReason: String? = null,
    isOffline: Boolean = false,
) : MemoryClient {
    private val mutex = Mutex()
    private val entriesById = LinkedHashMap<String, MemoryEntry>()
    private val mutationsById = LinkedHashMap<String, PendingMemoryMutation>()
    private var incomplete: Boolean = incomplete
    private var incompleteReason: String? = incompleteReason
    private var offline: Boolean = isOffline
    private var nextMutationSeq: Long = 1L
    private var nextRevisionSeq: Long = 100L

    init {
        for (entry in entries) {
            entriesById[entry.entryId] = entry
        }
    }

    suspend fun setOffline(offline: Boolean) {
        mutex.withLock {
            this.offline = offline
        }
    }

    override suspend fun setIncompleteScan(incomplete: Boolean, reason: String?) {
        mutex.withLock {
            this.incomplete = incomplete
            this.incompleteReason = reason
        }
    }

    suspend fun upsertRemoteEntry(entry: MemoryEntry) {
        mutex.withLock {
            entriesById[entry.entryId] = entry
            for (mutationId in mutationsById.keys.toList()) {
                val mutation = mutationsById[mutationId] ?: continue
                if (mutation.entryId == entry.entryId &&
                    mutation.status is MemoryMutationStatus.Queued &&
                    (mutation.expectedRevision != entry.revision ||
                        mutation.targetBucket != entry.bucket ||
                        mutation.targetScope != entry.scope)
                ) {
                    mutationsById[mutationId] = mutation.copy(
                        status = MemoryMutationStatus.Conflict(actualRevision = entry.revision),
                    )
                }
            }
        }
    }

    suspend fun mutation(id: String): PendingMemoryMutation? = mutex.withLock {
        mutationsById[id]
    }

    override suspend fun loadSnapshot(): MemorySnapshot = mutex.withLock {
        if (offline) throw MemoryDomainError.Offline
        makeSnapshot()
    }

    override suspend fun queueEdit(
        entryId: String,
        expectedRevision: String,
        title: String,
        content: String,
        tags: List<String>,
        nowMs: Long,
    ): PendingMemoryMutation = mutex.withLock {
        if (offline) throw MemoryDomainError.Offline
        ensureQueueCapacity()
        val entry = requireWritableMatchingRevision(entryId = entryId, expectedRevision = expectedRevision)
        if (content.trim().isEmpty()) {
            throw MemoryDomainError.EmptyContent
        }
        val byteCount = content.toByteArray(Charsets.UTF_8).size
        if (byteCount > MAX_MEMORY_CONTENT_BYTES) {
            throw MemoryDomainError.ContentTooLarge(bytes = byteCount, max = MAX_MEMORY_CONTENT_BYTES)
        }
        val cleanedTitle = title.trim()
        val normalizedTags = normalizeTags(tags)
        insertMutation(
            entry = entry,
            expectedRevision = expectedRevision,
            kind = MemoryMutationKind.Edit(
                title = cleanedTitle,
                content = content,
                tags = normalizedTags,
            ),
            nowMs = nowMs,
        )
    }

    override suspend fun queueDelete(
        entryId: String,
        expectedRevision: String,
        reason: String?,
        nowMs: Long,
    ): PendingMemoryMutation = mutex.withLock {
        if (offline) throw MemoryDomainError.Offline
        ensureQueueCapacity()
        val entry = requireWritableMatchingRevision(entryId = entryId, expectedRevision = expectedRevision)
        val cleanedReason = reason?.trim()?.takeIf { it.isNotEmpty() }
        insertMutation(
            entry = entry,
            expectedRevision = expectedRevision,
            kind = MemoryMutationKind.Delete(reason = cleanedReason),
            nowMs = nowMs,
        )
    }

    override suspend fun cancelMutation(mutationId: String) {
        mutex.withLock {
            val mutation = mutationsById[mutationId]
                ?: throw MemoryDomainError.MutationNotFound(mutationId = mutationId)
            if (mutation.status !is MemoryMutationStatus.Queued) {
                throw MemoryDomainError.InvalidMutationTransition(
                    mutationId = mutationId,
                    reason = "only queued mutations may be cancelled",
                )
            }
            mutationsById[mutationId] = mutation.copy(status = MemoryMutationStatus.Cancelled)
        }
    }

    override suspend fun commitMutation(mutationId: String, nowMs: Long): MemorySnapshot = mutex.withLock {
        if (offline) throw MemoryDomainError.Offline
        val mutation = mutationsById[mutationId]
            ?: throw MemoryDomainError.MutationNotFound(mutationId = mutationId)
        if (mutation.status is MemoryMutationStatus.Committed) {
            return@withLock makeSnapshot()
        }
        val conflictStatus = mutation.status as? MemoryMutationStatus.Conflict
        if (conflictStatus != null) {
            throw MemoryDomainError.RevisionMismatch(
                entryId = mutation.entryId,
                expectedRevision = mutation.expectedRevision,
                actualRevision = conflictStatus.actualRevision,
            )
        }
        if (!mutation.status.isPending) {
            throw MemoryDomainError.InvalidMutationTransition(
                mutationId = mutationId,
                reason = "only pending mutations may be committed",
            )
        }

        val liveEntry = entriesById[mutation.entryId]
        if (liveEntry != null) {
            if (liveEntry.readOnly) {
                mutationsById[mutationId] = mutation.copy(
                    status = MemoryMutationStatus.Failed(reason = "entry became read-only"),
                )
                throw MemoryDomainError.ReadOnlyEntry(entryId = mutation.entryId)
            }
            if (liveEntry.bucket != mutation.targetBucket ||
                liveEntry.scope != mutation.targetScope ||
                liveEntry.revision != mutation.expectedRevision
            ) {
                mutationsById[mutationId] = mutation.copy(
                    status = MemoryMutationStatus.Conflict(actualRevision = liveEntry.revision),
                )
                throw MemoryDomainError.RevisionMismatch(
                    entryId = mutation.entryId,
                    expectedRevision = mutation.expectedRevision,
                    actualRevision = liveEntry.revision,
                )
            }
        } else if (mutation.kind is MemoryMutationKind.Edit) {
            mutationsById[mutationId] = mutation.copy(
                status = MemoryMutationStatus.Failed(reason = "entry no longer exists"),
            )
            throw MemoryDomainError.NotFound(entryId = mutation.entryId)
        }

        when (val kind = mutation.kind) {
            is MemoryMutationKind.Edit -> {
                val existing = entriesById[mutation.entryId]
                if (existing != null) {
                    val newRev = makeNextRevision()
                    entriesById[mutation.entryId] = existing.copy(
                        title = kind.title.ifEmpty { existing.title },
                        content = kind.content,
                        tags = kind.tags,
                        revision = newRev,
                        updatedAtMs = nowMs,
                    )
                }
            }

            is MemoryMutationKind.Delete -> {
                entriesById.remove(mutation.entryId)
            }
        }

        mutationsById[mutationId] = mutation.copy(status = MemoryMutationStatus.Committed)
        makeSnapshot()
    }

    private fun makeSnapshot(): MemorySnapshot {
        val pending = mutationsById.values
            .filter { it.status.isPending }
            .sortedWith(
                compareBy<PendingMemoryMutation> { it.queuedAtMs }
                    .thenBy { it.mutationId },
            )
        return MemorySnapshot(
            entries = entriesById.values.toList(),
            incomplete = incomplete,
            incompleteReason = incompleteReason,
            pendingMutations = pending,
        )
    }

    private fun ensureQueueCapacity() {
        val activeCount = mutationsById.values.count { it.status.isPending }
        if (activeCount >= MAX_MUTATION_QUEUE) {
            throw MemoryDomainError.MutationQueueFull(limit = MAX_MUTATION_QUEUE)
        }
    }

    private fun requireWritableMatchingRevision(
        entryId: String,
        expectedRevision: String,
    ): MemoryEntry {
        val existingPending = mutationsById.values.firstOrNull {
            it.entryId == entryId && it.status.isPending
        }
        if (existingPending != null) {
            throw MemoryDomainError.InvalidMutationTransition(
                mutationId = existingPending.mutationId,
                reason = "entry \"$entryId\" already has a pending mutation; undo or flush it first",
            )
        }
        val entry = entriesById[entryId] ?: throw MemoryDomainError.NotFound(entryId = entryId)
        if (entry.readOnly) {
            throw MemoryDomainError.ReadOnlyEntry(entryId = entryId)
        }
        if (entry.revision != expectedRevision) {
            throw MemoryDomainError.RevisionMismatch(
                entryId = entryId,
                expectedRevision = expectedRevision,
                actualRevision = entry.revision,
            )
        }
        return entry
    }

    private fun insertMutation(
        entry: MemoryEntry,
        expectedRevision: String,
        kind: MemoryMutationKind,
        nowMs: Long,
    ): PendingMemoryMutation {
        val seq = nextMutationSeq
        nextMutationSeq += 1L
        val mutationId = "memmut_${seq.toString().padStart(6, '0')}"
        val mutation = PendingMemoryMutation(
            mutationId = mutationId,
            entryId = entry.entryId,
            targetBucket = entry.bucket,
            targetScope = entry.scope,
            expectedRevision = expectedRevision,
            kind = kind,
            status = MemoryMutationStatus.Queued,
            queuedAtMs = nowMs,
        )
        mutationsById[mutationId] = mutation
        return mutation
    }

    private fun makeNextRevision(): String {
        val seq = nextRevisionSeq
        nextRevisionSeq += 1L
        return "rev-${seq.toString().padStart(3, '0')}"
    }

    private fun normalizeTags(tags: List<String>): List<String> {
        val unique = linkedSetOf<String>()
        for (raw in tags) {
            val trimmed = raw.trim().lowercase(Locale.ROOT)
            if (trimmed.isNotEmpty()) {
                unique.add(trimmed)
            }
        }
        return unique.sorted()
    }
}
