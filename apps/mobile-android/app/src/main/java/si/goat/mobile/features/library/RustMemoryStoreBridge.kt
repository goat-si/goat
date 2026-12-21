package si.goat.mobile.features.library

import si.goat.mobile.core.ffi.Wave2DirectCorePlatformUniFfi

enum class RustMemoryScope { WORKSPACE, PERSONAL, ALL }
enum class RustMemoryEntryKind { FACT, RULE, PREFERENCE, EPISODE }

sealed interface RustMemoryBucket {
    data object Shared : RustMemoryBucket
    data class Bot(val botId: String) : RustMemoryBucket
}

data class RustMemoryEntry(
    val entryId: String, val environmentId: String, val bucket: RustMemoryBucket,
    val scope: RustMemoryScope, val kind: RustMemoryEntryKind, val title: String,
    val content: String, val tags: List<String>, val revision: String,
    val updatedAtMs: Long, val readOnly: Boolean,
)

data class MemoryEntryDraft(val title: String, val content: String, val tags: List<String> = emptyList())
data class RustPendingMemoryMutation(val mutationId: String, val entryId: String, val expectedRevision: String, val queuedAtMs: Long)

/** Domain interface mirroring `crates/goat2-client-ffi/src/domains_parity_ffi/memory.rs` (`MemoryStoreHandle`). */
interface RustMemoryStoreHandle : AutoCloseable {
    fun hydrateEntries(entries: List<RustMemoryEntry>, incomplete: Boolean, incompleteReason: String?)
    fun upsertRemoteEntry(entry: RustMemoryEntry)
    fun setSearchState(bucketFilter: RustMemoryBucket?, scope: RustMemoryScope, kindFilter: RustMemoryEntryKind?, query: String)
    fun listEntries(): List<RustMemoryEntry>
    fun knownBotIds(): List<String>
    fun queueEdit(entryId: String, expectedRevision: String, draft: MemoryEntryDraft, nowMs: Long): RustPendingMemoryMutation
    fun queueDelete(entryId: String, expectedRevision: String, reason: String?, nowMs: Long): RustPendingMemoryMutation
    override fun close() = Unit
}

object RustMemoryStoreBridge {
    @Volatile private var factoryOverride: ((String) -> RustMemoryStoreHandle)? = null
    internal fun setFactoryOverrideForTests(factory: ((String) -> RustMemoryStoreHandle)?) { factoryOverride = factory }

    fun open(environmentId: String): RustMemoryStoreHandle {
        factoryOverride?.let { return it(environmentId) }
        return Wave2DirectCorePlatformUniFfi.openMemoryStore(environmentId)
            ?: InProcessMemoryStoreHandle(environmentId)
    }
}

private class InProcessMemoryStoreHandle(private val environmentId: String) : RustMemoryStoreHandle {
    private val lock = Any()
    private val entries = LinkedHashMap<String, RustMemoryEntry>()
    private var bucketFilter: RustMemoryBucket? = null
    private var scope: RustMemoryScope = RustMemoryScope.ALL
    private var kindFilter: RustMemoryEntryKind? = null
    private var query = ""
    private var seq = 0L

    override fun hydrateEntries(entries: List<RustMemoryEntry>, incomplete: Boolean, incompleteReason: String?) = synchronized(lock) {
        this.entries.clear(); entries.forEach { this.entries[it.entryId] = it.copy(environmentId = environmentId) }
    }
    override fun upsertRemoteEntry(entry: RustMemoryEntry) = synchronized(lock) { entries[entry.entryId] = entry.copy(environmentId = environmentId) }
    override fun setSearchState(bucketFilter: RustMemoryBucket?, scope: RustMemoryScope, kindFilter: RustMemoryEntryKind?, query: String) = synchronized(lock) {
        this.bucketFilter = bucketFilter; this.scope = scope; this.kindFilter = kindFilter; this.query = query.trim().lowercase()
    }
    override fun listEntries(): List<RustMemoryEntry> = synchronized(lock) {
        entries.values.filter { e ->
            (bucketFilter == null || e.bucket == bucketFilter) && (scope == RustMemoryScope.ALL || e.scope == scope) &&
                (kindFilter == null || e.kind == kindFilter) &&
                (query.isEmpty() || e.title.lowercase().contains(query) || e.content.lowercase().contains(query) || e.tags.any { it.lowercase().contains(query) })
        }
    }
    override fun knownBotIds(): List<String> = synchronized(lock) { entries.values.mapNotNull { (it.bucket as? RustMemoryBucket.Bot)?.botId }.distinct().sorted() }
    private fun checkMutable(entryId: String, expectedRevision: String) {
        val cur = entries[entryId] ?: throw IllegalArgumentException("Unknown memory entry '$entryId'")
        require(!cur.readOnly) { "Memory entry '$entryId' is read-only" }
        require(cur.revision == expectedRevision) { "Memory revision conflict for '$entryId': expected '$expectedRevision', actual '${cur.revision}'" }
    }
    override fun queueEdit(entryId: String, expectedRevision: String, draft: MemoryEntryDraft, nowMs: Long) = synchronized(lock) {
        checkMutable(entryId, expectedRevision); RustPendingMemoryMutation("mut-${++seq}", entryId, expectedRevision, nowMs)
    }
    override fun queueDelete(entryId: String, expectedRevision: String, reason: String?, nowMs: Long) = synchronized(lock) {
        checkMutable(entryId, expectedRevision); RustPendingMemoryMutation("mut-${++seq}", entryId, expectedRevision, nowMs)
    }
}
