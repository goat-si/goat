package si.goat.mobile.core

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Bounded thread-safe in-memory LRU cache for host-managed custom bot avatar bytes
 * (`/api/bots/avatars/av_<32hex>.<ext>`). Because avatar filenames are content-addressed/immutable,
 * caching by `(environmentId, url)` avoids redundant Pen HTTP transfers across BotsTab hero,
 * roster rows, chat header, empty state, and Home sheet recompositions.
 */
internal class LiveBotAvatarCache(
    private val maxEntries: Int = DEFAULT_MAX_ENTRIES,
    private val maxTotalBytes: Int = DEFAULT_MAX_TOTAL_BYTES,
) {
    private val lock = Any()
    private val cache = LinkedHashMap<String, ByteArray>(16, 0.75f, true)
    private var totalBytes: Int = 0
    private val inFlightLocks = HashMap<String, Mutex>()

    fun get(environmentId: String, url: String): ByteArray? = synchronized(lock) {
        cache[cacheKey(environmentId, url)]
    }

    fun put(environmentId: String, url: String, bytes: ByteArray) {
        if (bytes.isEmpty() || bytes.size > maxTotalBytes) return
        val key = cacheKey(environmentId, url)
        synchronized(lock) {
            cache.remove(key)?.let { totalBytes -= it.size }
            cache[key] = bytes
            totalBytes += bytes.size
            evictLocked()
        }
    }

    suspend fun getOrFetch(
        environmentId: String,
        url: String,
        fetch: suspend () -> ByteArray,
    ): ByteArray {
        require(avatarPath.matches(url)) { "Invalid bot avatar." }
        get(environmentId, url)?.let { return it }
        val key = cacheKey(environmentId, url)
        val mutex = synchronized(lock) { inFlightLocks.getOrPut(key) { Mutex() } }
        return try {
            mutex.withLock {
                get(environmentId, url)?.let { return@withLock it }
                val fetched = fetch()
                if (fetched.isNotEmpty()) put(environmentId, url, fetched)
                fetched
            }
        } finally {
            synchronized(lock) {
                if (!mutex.isLocked) inFlightLocks.remove(key)
            }
        }
    }

    fun clearEnvironment(environmentId: String) {
        val prefix = "$environmentId|"
        synchronized(lock) {
            val iter = cache.entries.iterator()
            while (iter.hasNext()) {
                val entry = iter.next()
                if (entry.key.startsWith(prefix)) {
                    totalBytes -= entry.value.size
                    iter.remove()
                }
            }
            inFlightLocks.entries.removeAll { it.key.startsWith(prefix) && !it.value.isLocked }
        }
    }

    private fun evictLocked() {
        val iter = cache.entries.iterator()
        while ((cache.size > maxEntries || totalBytes > maxTotalBytes) && iter.hasNext()) {
            val eldest = iter.next()
            totalBytes -= eldest.value.size
            iter.remove()
        }
    }

    private fun cacheKey(environmentId: String, url: String): String = "$environmentId|$url"

    companion object {
        const val DEFAULT_MAX_ENTRIES: Int = 64
        const val DEFAULT_MAX_TOTAL_BYTES: Int = 16 * 1024 * 1024
    }
}
