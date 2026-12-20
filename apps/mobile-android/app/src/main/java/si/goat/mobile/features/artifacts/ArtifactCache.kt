package si.goat.mobile.features.artifacts

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult

/** RN `ARTIFACT_PREFIX` (artifactsCache.ts:11). */
const val ARTIFACT_PREFIX: String = "artifacts:v1"

/** Texts kept per machine; the least recently written go first (artifactsCache.ts:13). */
const val ARTIFACT_CACHE_MAX_TEXTS: Int = 16

/** Largest stored text kept per entry (artifactsCache.ts:15). */
const val ARTIFACT_CACHE_MAX_TEXT_BYTES: Int = 512 * 1024

/** Total stored size of every cached text of one machine together (artifactsCache.ts:20). */
const val ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES: Int = 1024 * 1024

/** Artifact details kept per machine; the least recently written go first (artifactsCache.ts:22). */
const val ARTIFACT_CACHE_MAX_DETAILS: Int = 32

/** Offline copy TTL matching RN `DISPLAY_TTL` (pairedDisplayCache.ts:5, 7 days). */
const val ARTIFACT_CACHE_TTL_MS: Long = 7L * 24L * 60L * 60L * 1000L

/** RN `Cached<T>` (artifactsCache.ts:24-27). */
data class CachedEntry<T>(
    val value: T,
    val savedAtMs: Long,
)

/** RN `ArtifactCache` (artifactsCache.ts:43-59). */
interface ArtifactCache {
    fun current(): Boolean
    fun remove(artifactId: String)
    fun removeDetail(artifactId: String) = Unit
    fun clear()
    fun readList(): CachedEntry<List<ArtifactRecord>>?
    fun writeList(list: List<ArtifactRecord>, now: Long, complete: Boolean = false)
    fun readDetail(artifactId: String): CachedEntry<ArtifactDetail>?
    fun writeDetail(detail: ArtifactDetail, now: Long)
    fun readText(artifactId: String, versionId: String, sha: String): CachedEntry<String>?
    fun writeText(artifactId: String, versionId: String, sha: String, text: String, now: Long)
    fun pinnedIds(list: List<ArtifactRecord>): Set<String>
}

/**
 * Creates a bounded per-machine offline artifact cache over [kv], porting RN `createArtifactCache`
 * (artifactsCache.ts:61-198) line by line.
 */
fun createArtifactCache(
    kv: ArtifactKeyValueStore,
    environmentId: String,
    ttlMs: Long? = null,
    clock: () -> Long = System::currentTimeMillis,
    isCurrent: () -> Boolean = { true },
    onClear: () -> Unit = {},
): ArtifactCache {
    val base = "$ARTIFACT_PREFIX:$environmentId"
    val listKey = "$base:list"
    val detailsIndexKey = "$base:details"
    val textIndexKey = "$base:text-index"
    val textPrefix = "$base:text:"
    fun detailKey(id: String) = "$base:detail:$id"
    fun textKey(id: String, versionId: String, sha: String) = "$textPrefix$id:$versionId:$sha"

    // `<base>:text:<artifactId>:<versionId>:<sha>`: artifact id lies between prefix and last two colons.
    fun textKeyArtifactId(key: String): String? {
        if (!key.startsWith(textPrefix)) return null
        val shaAt = key.lastIndexOf(':')
        if (shaAt <= textPrefix.length) return null
        val versionAt = key.lastIndexOf(':', shaAt - 1)
        return if (versionAt < textPrefix.length) null else key.substring(textPrefix.length, versionAt)
    }

    var closed = false

    fun active(): Boolean = !closed && isCurrent()

    fun safe(block: () -> Unit) {
        if (!active()) return
        runCatching(block)
    }

    fun <T> checkTtl(entry: CachedEntry<T>?): CachedEntry<T>? {
        if (entry == null) return null
        if (ttlMs != null && clock() - entry.savedAtMs >= ttlMs) return null
        return entry
    }

    fun readTextIndex(): MutableList<Pair<String, Int>> {
        val raw = runCatching { kv.read(textIndexKey) }.getOrNull() ?: return mutableListOf()
        val index = ArtifactCacheCodec.decodeTextIndex(raw) ?: return mutableListOf()
        return index.keys.mapIndexed { pos, key ->
            key to (index.sizes?.getOrNull(pos) ?: ARTIFACT_CACHE_MAX_TEXT_BYTES)
        }.toMutableList()
    }

    fun writeTextIndex(entries: List<Pair<String, Int>>) {
        kv.write(
            textIndexKey,
            ArtifactCacheCodec.encodeTextIndex(entries.map { it.first }, entries.map { it.second }),
        )
    }

    fun readDetailIds(): List<String> {
        val raw = runCatching { kv.read(detailsIndexKey) }.getOrNull() ?: return emptyList()
        return ArtifactCacheCodec.decodeStringList(raw) ?: emptyList()
    }

    return object : ArtifactCache {
        override fun current(): Boolean = active()

        override fun remove(artifactId: String) = safe {
            kv.remove(detailKey(artifactId))
            val entries = readTextIndex()
            val kept = entries.filter { (key, _) ->
                if (textKeyArtifactId(key) != artifactId) {
                    true
                } else {
                    kv.remove(key)
                    false
                }
            }
            if (kept.size != entries.size) writeTextIndex(kept)
            val listed = readList()
            if (listed != null) {
                kv.write(
                    listKey,
                    ArtifactCacheCodec.encodeCachedList(
                        listed.value.filter { it.artifactId != artifactId },
                        listed.savedAtMs,
                    ),
                )
            }
        }

        override fun removeDetail(artifactId: String) = safe {
            kv.remove(detailKey(artifactId))
            val known = readDetailIds()
            val kept = known.filterNot { it == artifactId }
            if (kept.size != known.size) {
                kv.write(detailsIndexKey, ArtifactCacheCodec.encodeStringList(kept))
            }
        }

        override fun clear() {
            if (closed) return
            closed = true
            runCatching {
                val keys = kv.read(textIndexKey)
                    ?.let { ArtifactCacheCodec.decodeTextIndex(it)?.keys }
                    .orEmpty()
                for (key in keys) {
                    if (textKeyArtifactId(key) != null) kv.remove(key)
                }
                for (id in readDetailIds()) {
                    kv.remove(detailKey(id))
                }
                kv.remove(detailsIndexKey)
                kv.remove(textIndexKey)
                kv.remove(listKey)
            }
            onClear()
        }

        override fun readList(): CachedEntry<List<ArtifactRecord>>? {
            if (!active()) return null
            val raw = runCatching { kv.read(listKey) }.getOrNull() ?: return null
            return checkTtl(ArtifactCacheCodec.decodeCachedList(raw))
        }

        override fun writeList(list: List<ArtifactRecord>, now: Long, complete: Boolean) = safe {
            val listedIds = list.mapTo(HashSet()) { it.artifactId }
            val previous = readList()?.value.orEmpty()
            val unlisted = previous.filter { it.artifactId !in listedIds }
            val stored = if (complete) list else list + unlisted
            kv.write(listKey, ArtifactCacheCodec.encodeCachedList(stored, now))
            if (!complete) return@safe
            val gone = unlisted.mapTo(HashSet()) { it.artifactId }
            if (gone.isEmpty()) return@safe
            for (id in gone) kv.remove(detailKey(id))
            val index = readTextIndex()
            val kept = index.filter { (key, _) ->
                val id = textKeyArtifactId(key)
                if (id == null || id !in gone) {
                    true
                } else {
                    kv.remove(key)
                    false
                }
            }
            if (kept.size != index.size) writeTextIndex(kept)
        }

        override fun readDetail(artifactId: String): CachedEntry<ArtifactDetail>? {
            if (!active()) return null
            val raw = runCatching { kv.read(detailKey(artifactId)) }.getOrNull() ?: return null
            return checkTtl(ArtifactCacheCodec.decodeCachedDetail(raw))
        }

        override fun writeDetail(detail: ArtifactDetail, now: Long) = safe {
            val id = detail.artifact.artifactId
            val known = readDetailIds()
            val keys = known.filter { it != id } + id
            val dropCount = (keys.size - ARTIFACT_CACHE_MAX_DETAILS).coerceAtLeast(0)
            for (i in 0 until dropCount) {
                kv.remove(detailKey(keys[i]))
            }
            val kept = keys.drop(dropCount)
            if (kept.size != known.size || known.lastOrNull() != id) {
                kv.write(detailsIndexKey, ArtifactCacheCodec.encodeStringList(kept))
            }
            kv.write(detailKey(id), ArtifactCacheCodec.encodeCachedDetail(detail, now))
        }

        override fun readText(artifactId: String, versionId: String, sha: String): CachedEntry<String>? {
            if (!active()) return null
            val raw = runCatching { kv.read(textKey(artifactId, versionId, sha)) }.getOrNull() ?: return null
            return checkTtl(ArtifactCacheCodec.decodeCachedString(raw))
        }

        override fun writeText(artifactId: String, versionId: String, sha: String, text: String, now: Long) = safe {
            // UTF-8 takes at least one byte per UTF-16 unit: a longer text is rejected unread.
            if (text.length > ARTIFACT_CACHE_MAX_TEXT_BYTES) return@safe
            val key = textKey(artifactId, versionId, sha)
            val stored = ArtifactCacheCodec.encodeCachedString(text, now)
            val storedBytes = utf8ByteLength(stored, ARTIFACT_CACHE_MAX_TEXT_BYTES)
            if (storedBytes > ARTIFACT_CACHE_MAX_TEXT_BYTES) return@safe
            val entries = readTextIndex().filterNot { it.first == key }.toMutableList()
            entries.add(key to storedBytes)
            var total = entries.sumOf { it.second }
            var drop = 0
            while (
                drop < entries.size - 1 &&
                (entries.size - drop > ARTIFACT_CACHE_MAX_TEXTS || total > ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES)
            ) {
                kv.remove(entries[drop].first)
                total -= entries[drop].second
                drop += 1
            }
            kv.write(key, stored)
            writeTextIndex(entries.subList(drop, entries.size))
        }

        override fun pinnedIds(list: List<ArtifactRecord>): Set<String> {
            val ids = mutableSetOf<String>()
            for (record in list) {
                val detail = readDetail(record.artifactId)
                if (detail != null && hasPinnedVersion(detail.value)) {
                    ids.add(record.artifactId)
                }
            }
            return ids
        }
    }
}

/** Counts UTF-8 bytes of [text], stopping early once [cap] is exceeded (mirrors `@goat2/client` `utf8ByteLength`). */
internal fun utf8ByteLength(text: String, cap: Int): Int {
    var bytes = 0
    var i = 0
    while (i < text.length) {
        val ch = text[i]
        bytes += when {
            ch.code < 0x80 -> 1
            ch.code < 0x800 -> 2
            Character.isHighSurrogate(ch) && i + 1 < text.length && Character.isLowSurrogate(text[i + 1]) -> {
                i += 1
                4
            }
            else -> 3
        }
        if (bytes > cap) return bytes
        i += 1
    }
    return bytes
}

/**
 * Shared invalidation epoch per environment, mirroring RN `artifactEpochs` in `useArtifactCache.ts`.
 * When any route clears a machine's cache on denial, every mounted browser/viewer for that machine
 * transitions to [ArtifactCacheState.Denied].
 */
internal object ArtifactCacheEpochStore {
    private val _epochs = MutableStateFlow<Map<String, Int>>(emptyMap())
    val epochs: StateFlow<Map<String, Int>> = _epochs.asStateFlow()

    fun currentEpoch(environmentId: String): Int = _epochs.value[environmentId] ?: 0

    fun bump(environmentId: String) {
        _epochs.update { current ->
            current + (environmentId to ((current[environmentId] ?: 0) + 1))
        }
    }

    internal fun resetForTesting() {
        _epochs.value = emptyMap()
    }
}

/** RN `useArtifactCache` return states: `null` (Loading), `"denied"` (Denied), or open [ArtifactCache] (Ready). */
sealed interface ArtifactCacheState {
    data object Loading : ArtifactCacheState
    data object Denied : ArtifactCacheState
    data class Ready(val cache: ArtifactCache) : ArtifactCacheState
}

private class EphemeralKeyValueStore : ArtifactKeyValueStore {
    private val map = linkedMapOf<String, String>()
    override fun read(key: String): String? = map[key]
    override fun write(key: String, value: String) { map[key] = value }
    override fun remove(key: String) { map.remove(key) }
    override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
}

/**
 * Opens the machine's offline artifact cache through [GoatRichContentHost.openArtifactCache] and
 * tracks open / denied / loading states (RN `useArtifactCache`, useArtifactCache.ts:118-137).
 */
@Composable
fun rememberArtifactCache(
    host: GoatRichContentHost,
    environmentId: String,
): ArtifactCacheState {
    val epochs by ArtifactCacheEpochStore.epochs.collectAsStateWithLifecycle()
    val currentEpoch = epochs[environmentId] ?: 0

    data class LoadedCache(
        val environmentId: String,
        val openedEpoch: Int,
        val cache: ArtifactCache?,
        val denied: Boolean,
    )

    var loaded by remember(host, environmentId) { mutableStateOf<LoadedCache?>(null) }

    LaunchedEffect(host, environmentId) {
        val openedEpoch = ArtifactCacheEpochStore.currentEpoch(environmentId)
        when (val result = host.openArtifactCache(environmentId)) {
            is HostCallResult.Success -> {
                val cache = createArtifactCache(
                    kv = result.value,
                    environmentId = environmentId,
                    ttlMs = ARTIFACT_CACHE_TTL_MS,
                    isCurrent = { ArtifactCacheEpochStore.currentEpoch(environmentId) == openedEpoch },
                    onClear = { ArtifactCacheEpochStore.bump(environmentId) },
                )
                loaded = LoadedCache(environmentId, openedEpoch, cache, denied = false)
            }
            is HostCallResult.Failure -> {
                if (result.error.isDenied) {
                    ArtifactCacheEpochStore.bump(environmentId)
                    loaded = LoadedCache(environmentId, openedEpoch, cache = null, denied = true)
                } else {
                    // Matches RN when displayStore is absent: an ephemeral store lets the screen render its offline/error state.
                    val fallback = createArtifactCache(
                        kv = EphemeralKeyValueStore(),
                        environmentId = environmentId,
                        ttlMs = ARTIFACT_CACHE_TTL_MS,
                        isCurrent = { ArtifactCacheEpochStore.currentEpoch(environmentId) == openedEpoch },
                        onClear = { ArtifactCacheEpochStore.bump(environmentId) },
                    )
                    loaded = LoadedCache(environmentId, openedEpoch, fallback, denied = false)
                }
            }
        }
    }

    val snapshot = loaded
    if (snapshot == null || snapshot.environmentId != environmentId) {
        return ArtifactCacheState.Loading
    }
    if (snapshot.denied || snapshot.openedEpoch != currentEpoch || snapshot.cache == null) {
        return ArtifactCacheState.Denied
    }
    return ArtifactCacheState.Ready(snapshot.cache)
}
