package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.cutover.SecureSecretStore

/**
 * A pairing generation must change when a machine is unpaired or paired again, and remain stable
 * across app restarts. RN binds display copies to the pairing (persistence/pairedDisplayCache.ts).
 */
interface GoatArtifactCacheScope {
    fun artifactCacheScope(environmentId: String): String?
}

interface ArtifactCache {
    val invalidation: StateFlow<Long>? get() = null
    val generation: Long get() = 0
    fun readList(): List<ArtifactRecord>?
    fun listSavedAtMs(): Long? = null
    fun writeList(records: List<ArtifactRecord>)
    fun readDetail(id: String): ArtifactDetail?
    fun writeDetail(detail: ArtifactDetail)
    fun readText(id: String, version: Int): String?
    fun writeText(id: String, version: Int, text: String)
    fun remove(id: String)
    fun clear()
}

/** Encrypted store-backed, pairing-scoped cache; RN features/artifacts/artifactsCache.ts:11-22. */
class EncryptedArtifactCache(
    private val store: SecureSecretStore,
    scope: String,
    private val now: () -> Long = System::currentTimeMillis,
) : ArtifactCache {
    private val key = "artifacts:v1:" + scope
    private val ttl = 7L * 24 * 60 * 60 * 1000
    override val invalidation = synchronized(lock) { epochs.getOrPut(key) { MutableStateFlow(0L) } }
    override val generation = invalidation.value

    companion object {
        private val lock = Any()
        private val epochs = mutableMapOf<String, MutableStateFlow<Long>>()
    }
    private fun current() = invalidation.value == generation

    private fun root(): JSONObject = store.getString(key)?.let(::JSONObject) ?: JSONObject()
    private fun save(root: JSONObject) { check(store.putString(key, root.toString())) { "Could not save offline artifact copy" } }
    private fun wrap(value: Any) = JSONObject().put("savedAtMs", now()).put("value", value)
    private fun ranked(root: JSONObject, value: Any): JSONObject {
        val rank = root.optLong("rank", 0) + 1
        root.put("rank", rank)
        return wrap(value).put("rank", rank)
    }
    private fun value(container: JSONObject, key: String): Any? {
        val item = container.optJSONObject(key) ?: return null
        if (now() - item.optLong("savedAtMs") >= ttl) return null
        return item.opt("value")
    }
    private fun entries(root: JSONObject, name: String): JSONObject =
        root.optJSONObject(name) ?: JSONObject().also { root.put(name, it) }
    private fun record(record: ArtifactRecord) = JSONObject()
        .put("id", record.id).put("title", record.title).put("kind", record.kind)
        .put("latest", record.latestVersion).put("updated", record.updatedAtMs)
        .put("pinned", record.pinnedCount ?: JSONObject.NULL).put("starred", record.starred)
        .put("versions", record.versionCount)
    private fun record(value: JSONObject) = ArtifactRecord(
        value.getString("id"), value.getString("title"), value.getString("kind"),
        value.getInt("latest"), value.getLong("updated"),
        if (value.isNull("pinned")) null else value.getInt("pinned"),
        value.getBoolean("starred"), value.getInt("versions"),
    )
    private fun detail(value: ArtifactDetail) = JSONObject().put("artifact", record(value.artifact))
        .put("versions", JSONArray().also { array -> value.versions.forEach {
            array.put(JSONObject().put("version", it.version).put("pinned", it.pinned))
        } })
    private fun detail(value: JSONObject): ArtifactDetail {
        val versions = value.getJSONArray("versions")
        return ArtifactDetail(record(value.getJSONObject("artifact")), (0 until versions.length()).map {
            val version = versions.getJSONObject(it)
            ArtifactVersion(version.getInt("version"), version.getBoolean("pinned"), "")
        })
    }
    override fun readList(): List<ArtifactRecord>? = synchronized(lock) {
        if (!current()) return@synchronized null
        val array = value(root(), "list") as? JSONArray ?: return@synchronized null
        (0 until array.length()).map { record(array.getJSONObject(it)) }
    }
    override fun listSavedAtMs(): Long? = synchronized(lock) {
        if (!current()) return@synchronized null
        val item = root().optJSONObject("list") ?: return@synchronized null
        item.optLong("savedAtMs").takeIf { now() - it < ttl }
    }
    override fun writeList(records: List<ArtifactRecord>) = synchronized(lock) {
        if (!current()) return@synchronized
        val root = root()
        val previous = readList().orEmpty().map { it.id }.toSet()
        val gone = previous - records.map { it.id }.toSet()
        gone.forEach { removeFrom(root, it) }
        root.put("list", wrap(JSONArray().also { array -> records.forEach { array.put(record(it)) } }))
        save(root)
    }
    override fun readDetail(id: String): ArtifactDetail? = synchronized(lock) {
        if (!current()) return@synchronized null
        val root = root()
        (value(entries(root, "details"), id) as? JSONObject)?.let(::detail)
    }
    override fun writeDetail(detail: ArtifactDetail) = synchronized(lock) {
        if (!current()) return@synchronized
        val root = root()
        val details = entries(root, "details")
        details.put(detail.artifact.id, ranked(root, detail(detail)))
        while (details.length() > 32) details.remove(oldest(details))
        save(root)
    }
    override fun readText(id: String, version: Int): String? = synchronized(lock) {
        if (!current()) return@synchronized null
        val root = root()
        value(entries(root, "texts"), textKey(id, version)) as? String
    }
    override fun writeText(id: String, version: Int, text: String) = synchronized(lock) {
        if (!current()) return@synchronized
        val root = root()
        val wrapped = ranked(root, text)
        val bytes = storedTextBytes(wrapped)
        if (bytes > 512 * 1024) return@synchronized
        val texts = entries(root, "texts")
        texts.put(textKey(id, version), wrapped)
        fun total() = texts.keys().asSequence().sumOf { storedTextBytes(texts.getJSONObject(it)) }
        while (texts.length() > 16 || total() > 1024 * 1024) texts.remove(oldest(texts))
        save(root)
    }
    override fun remove(id: String) = synchronized(lock) {
        if (!current()) return@synchronized
        val root = root()
        removeFrom(root, id)
        val old = readList()
        if (old != null) root.put("list", wrap(JSONArray().also { a -> old.filterNot { it.id == id }.forEach { a.put(record(it)) } }))
        save(root)
    }
    private fun removeFrom(root: JSONObject, id: String) {
        entries(root, "details").remove(id)
        val texts = entries(root, "texts")
        texts.keys().asSequence().filter { it.startsWith("${id.length}:$id:") }.toList().forEach(texts::remove)
    }
    override fun clear() = synchronized(lock) {
        if (!current()) return@synchronized
        check(store.remove(key)) { "Could not clear offline artifact copies" }
        invalidation.value = generation + 1
    }
    private fun textKey(id: String, version: Int) = "${id.length}:$id:$version"
    private fun storedTextBytes(item: JSONObject): Int = JSONObject()
        .put("value", item.getString("value")).put("savedAtMs", item.getLong("savedAtMs"))
        .toString().toByteArray(Charsets.UTF_8).size
    private fun oldest(items: JSONObject): String = items.keys().asSequence().minBy { items.getJSONObject(it).optLong("rank", 0) }
}
