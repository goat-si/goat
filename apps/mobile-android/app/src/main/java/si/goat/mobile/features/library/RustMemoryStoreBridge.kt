package si.goat.mobile.features.library

import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport as Ffi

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
    private const val PKG = UniFFINativeClientBridge.PKG

    @Volatile private var factoryOverride: ((String) -> RustMemoryStoreHandle)? = null
    internal fun setFactoryOverrideForTests(factory: ((String) -> RustMemoryStoreHandle)?) { factoryOverride = factory }

    // BETA7_DIRECT_UNIFFI_BIND: return `expo.modules.goatpenrs.core.MemoryStoreHandle(environmentId)` directly
    fun open(environmentId: String): RustMemoryStoreHandle {
        factoryOverride?.let { return it(environmentId) }
        if (UniFFINativeClientBridge.isAvailable()) {
            runCatching {
                val cls = Ffi.loadClassOrNull("$PKG.MemoryStoreHandle") ?: return@runCatching null
                UniFfiMemoryStoreHandle(Ffi.constructRecord(cls, environmentId))
            }.getOrNull()?.let { return it }
        }
        return InProcessMemoryStoreHandle(environmentId)
    }
}

private class UniFfiMemoryStoreHandle(private val raw: Any) : RustMemoryStoreHandle {
    private val pkg = UniFFINativeClientBridge.PKG
    private fun toBucket(b: RustMemoryBucket): Any = when (b) {
        RustMemoryBucket.Shared -> Ffi.readObjectInstance("$pkg.FfiMemoryBucket\$Shared")
        is RustMemoryBucket.Bot -> Ffi.constructRecord(Ffi.requireClass("$pkg.FfiMemoryBucket\$Bot"), b.botId)
    }
    private fun toEntry(e: RustMemoryEntry): Any = Ffi.constructRecord(
        Ffi.requireClass("$pkg.FfiMemoryEntry"), e.entryId, e.environmentId, toBucket(e.bucket),
        Ffi.enumConstant("$pkg.FfiMemoryScope", e.scope.name), Ffi.enumConstant("$pkg.FfiMemoryEntryKind", e.kind.name),
        e.title, e.content, e.tags, e.revision, e.updatedAtMs, e.readOnly,
    )
    @Suppress("UNCHECKED_CAST")
    private fun fromEntry(o: Any): RustMemoryEntry {
        val b = Ffi.readProperty(o, "bucket")
        val bucket = if (b?.javaClass?.simpleName == "Bot") RustMemoryBucket.Bot(Ffi.readString(b, "botId")) else RustMemoryBucket.Shared
        val sc = Ffi.readProperty(o, "scope")?.toString().orEmpty()
        val kd = Ffi.readProperty(o, "kind")?.toString().orEmpty()
        return RustMemoryEntry(
            Ffi.readString(o, "entryId"), Ffi.readString(o, "environmentId"), bucket,
            RustMemoryScope.entries.firstOrNull { it.name.equals(sc, true) } ?: RustMemoryScope.ALL,
            RustMemoryEntryKind.entries.firstOrNull { it.name.equals(kd, true) } ?: RustMemoryEntryKind.FACT,
            Ffi.readString(o, "title"), Ffi.readString(o, "content"),
            (Ffi.readProperty(o, "tags") as? List<String>).orEmpty(),
            Ffi.readString(o, "revision"), Ffi.readLong(o, "updatedAtMs"), Ffi.readBoolean(o, "readOnly"),
        )
    }
    private fun toMut(m: Any?, nowMs: Long): RustPendingMemoryMutation {
        val obj = m ?: error("MemoryStoreHandle mutation returned null")
        return RustPendingMemoryMutation(Ffi.readString(obj, "mutationId"), Ffi.readString(obj, "entryId"), Ffi.readString(obj, "expectedRevision"), Ffi.readLong(obj, "queuedAtMs", nowMs))
    }

    override fun hydrateEntries(entries: List<RustMemoryEntry>, incomplete: Boolean, incompleteReason: String?) {
        Ffi.invokeInstance(raw, "hydrateEntries", entries.map(::toEntry), incomplete, incompleteReason)
    }
    override fun upsertRemoteEntry(entry: RustMemoryEntry) { Ffi.invokeInstance(raw, "upsertRemoteEntry", toEntry(entry)) }
    override fun setSearchState(bucketFilter: RustMemoryBucket?, scope: RustMemoryScope, kindFilter: RustMemoryEntryKind?, query: String) {
        Ffi.invokeInstance(raw, "setSearchState", bucketFilter?.let(::toBucket), Ffi.enumConstant("$pkg.FfiMemoryScope", scope.name), kindFilter?.let { Ffi.enumConstant("$pkg.FfiMemoryEntryKind", it.name) }, query)
    }
    override fun listEntries(): List<RustMemoryEntry> = (Ffi.invokeInstance(raw, "listEntries") as? List<*>).orEmpty().mapNotNull { it?.let(::fromEntry) }
    @Suppress("UNCHECKED_CAST")
    override fun knownBotIds(): List<String> = (Ffi.invokeInstance(raw, "knownBotIds") as? List<String>).orEmpty()
    override fun queueEdit(entryId: String, expectedRevision: String, draft: MemoryEntryDraft, nowMs: Long) =
        toMut(Ffi.invokeInstance(raw, "queueEdit", entryId, expectedRevision, draft.title, draft.content, draft.tags, nowMs), nowMs)
    override fun queueDelete(entryId: String, expectedRevision: String, reason: String?, nowMs: Long) =
        toMut(Ffi.invokeInstance(raw, "queueDelete", entryId, expectedRevision, reason, nowMs), nowMs)
    override fun close() { runCatching { (raw as? AutoCloseable)?.close() } }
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
