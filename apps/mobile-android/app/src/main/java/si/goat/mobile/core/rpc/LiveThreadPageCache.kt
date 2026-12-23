package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.ffi.UniFFINativeClientBridge

/** A page saved on this phone. [savedAtMs] is null for one an older version of the app saved. */
internal class SavedThreadPage(val page: ParsedThreadPage, val raw: String, val savedAtMs: Long?)

/**
 * The newest messages of each thread as the phone last saw them (Rust ConversationCache). A thread now loads in two parts, so
 * the parts are joined here: saving only the first would leave 30 lines for the next time the phone is offline.
 */
internal class LiveThreadPageCache(private val bridge: NativeClientBridge) {
    @Volatile private var surfacesOverride: LiveGoatCoreClientSurfaces? = null
    @Volatile private var directStore: RustThreadBaselineStore? = null
    @Volatile private var bridgeSurfaces: LiveGoatCoreClientSurfaces? = null

    fun attachSurfaces(surfaces: LiveGoatCoreClientSurfaces?) {
        surfacesOverride = surfaces
    }

    /** Null when nothing is saved. A row without a message counts as nothing: streamed text once overwrote whole pages. */
    fun load(environmentId: String, threadId: String): SavedThreadPage? {
        val raw = loadRaw(environmentId, threadId)?.second?.takeIf { it.isNotBlank() } ?: return null
        val page = runCatching { LiveGoatCoreClientProjections.parseThreadPage(raw) }.getOrNull()?.takeIf { it.items.isNotEmpty() } ?: return null
        return SavedThreadPage(page, raw, SAVED_AT.find(raw)?.groupValues?.get(1)?.toLongOrNull())
    }

    /** Saves the newest page. Older saved lines stay when this page reaches back to them. */
    fun saveNewest(environmentId: String, threadId: String, seq: Long, raw: String, nowMs: Long) {
        if (environmentId.isBlank() || threadId.isBlank() || seq < 0L || raw.isBlank()) return
        val joined = loadRaw(environmentId, threadId)?.let { (_, saved) -> join(saved, raw, mustOverlap = true) }
        saveRaw(environmentId, threadId, seq, (joined ?: raw).savedAt(nowMs))
    }

    /** Puts the page that ends right before the saved one in front of it. */
    fun saveOlder(environmentId: String, threadId: String, olderRaw: String) {
        val (seq, saved) = loadRaw(environmentId, threadId) ?: return
        val savedAt = SAVED_AT.find(saved)?.groupValues?.get(1)?.toLongOrNull()
        val joined = join(olderRaw, saved, mustOverlap = false) ?: return
        saveRaw(environmentId, threadId, seq, if (savedAt == null) joined else joined.savedAt(savedAt))
    }

    private fun loadRaw(environmentId: String, threadId: String): Pair<Long, String>? = runCatching {
        val direct = if (surfacesOverride == null) resolveDirectStore() else null
        if (direct != null) return@runCatching direct.loadThreadBaselineJson(environmentId, threadId, required = true)
        val record = (surfacesOverride ?: resolveBridgeSurfaces())?.loadThreadBaseline(environmentId, threadId, required = true)
        record?.let { it.baselineSeq to it.baseline.toString(Charsets.UTF_8) }
    }.getOrNull()

    private fun saveRaw(environmentId: String, threadId: String, seq: Long, raw: String) {
        runCatching {
            val direct = if (surfacesOverride == null) resolveDirectStore() else null
            if (direct != null) direct.saveThreadBaselineJson(environmentId, threadId, seq, raw, essential = false)
            else (surfacesOverride ?: resolveBridgeSurfaces())?.saveThreadBaselineJson(environmentId, threadId, seq, raw, essential = false)
        }
    }

    private fun resolveDirectStore(): RustThreadBaselineStore? {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride?.let { return it(bridge) }
        return directStore ?: DirectFleetBoardUsageUniFfi.createThreadBaselineStore(bridge)?.also { directStore = it }
    }

    private fun resolveBridgeSurfaces(): LiveGoatCoreClientSurfaces? {
        bridgeSurfaces?.let { return it }
        val backend = runCatching { (bridge as? UniFFINativeClientBridge)?.conversationCacheBackend }.getOrNull() ?: return null
        return LiveGoatCoreClientSurfaces().apply { attachRustConversationCacheForTest(backend) }.also { bridgeSurfaces = it }
    }

    internal companion object {
        /** As many lines as one page held before it was split. The cache keeps 3 MiB for all threads. */
        const val MAX_SAVED_LINES = 100
        private val SAVED_AT = Regex("^\\s*\\{\"savedAtMs\":(\\d+)")

        private fun String.savedAt(ms: Long): String {
            val body = SAVED_AT.replace(this, "{").trimStart().removePrefix("{").trimStart().removePrefix(",")
            return "{\"savedAtMs\":$ms" + (if (body.startsWith("}")) "" else ",") + body
        }

        /**
         * One page out of two that touch, or null when they do not. With [mustOverlap] both must hold the same line, which also
         * tells a thread that was written anew on the computer from the one saved here.
         */
        fun join(olderRaw: String, newerRaw: String, mustOverlap: Boolean): String? {
            val older = runCatching { JSONObject(olderRaw) }.getOrNull() ?: return null
            val newer = runCatching { JSONObject(newerRaw) }.getOrNull() ?: return null
            val before = older.linesBySeq() ?: return null
            val after = newer.linesBySeq() ?: return null
            val firstNew = after.keys.minOrNull() ?: return null
            val lastOld = before.keys.maxOrNull() ?: return null
            val touches = if (mustOverlap) after.any { (seq, line) -> before[seq]?.isSameLineAs(line) == true } else lastOld < firstNew
            if (!touches) return null
            val lines = before.filterKeys { it < firstNew }.toSortedMap().values + after.toSortedMap().values
            val kept = lines.takeLast(MAX_SAVED_LINES)
            newer.remove("savedAtMs")
            return newer.put("lines", JSONArray(kept)).put("hasMore", kept.size < lines.size || older.optBoolean("hasMore", false)).toString()
        }

        private fun JSONObject.linesBySeq(): Map<Long, JSONObject>? {
            val lines = optJSONArray("lines") ?: return null
            return (0 until lines.length()).mapNotNull(lines::optJSONObject).filter { it.optLong("seq", 0L) > 0L }.associateBy { it.optLong("seq") }
        }

        private fun JSONObject.isSameLineAs(other: JSONObject) =
            optString("type") == other.optString("type") && optString("at") == other.optString("at")
    }
}
