package si.goat.mobile.features.artifacts

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult

const val ARTIFACT_PREFIX: String = "artifacts:v1"
const val ARTIFACT_CACHE_MAX_TEXTS: Int = 16
/** As long as an artifact can be (goat2-contracts ARTIFACT_MAX_TEXT_BYTES), so everything the phone showed opens again offline. */
const val ARTIFACT_CACHE_MAX_TEXT_BYTES: Int = 1024 * 1024
/** Entries from before sizes were kept were at most this long. */
private const val UNSIZED_TEXT_BYTES: Int = 512 * 1024
const val ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES: Int = 1024 * 1024
const val ARTIFACT_CACHE_MAX_DETAILS: Int = 32
const val ARTIFACT_CACHE_TTL_MS: Long = 7L * 24L * 60L * 60L * 1000L

data class CachedEntry<T>(val value: T, val savedAtMs: Long)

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
 * Bounded per-machine offline artifact cache over [kv], mirroring RN `createArtifactCache`
 * and synchronizing text/removal state with [RustWave2ArtifactsAdapter.sharedStore].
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

    fun textKeyArtifactId(key: String): String? {
        if (!key.startsWith(textPrefix)) return null
        val shaAt = key.lastIndexOf(':')
        if (shaAt <= textPrefix.length) return null
        val versionAt = key.lastIndexOf(':', shaAt - 1)
        return if (versionAt < textPrefix.length) null else key.substring(textPrefix.length, versionAt)
    }

    var closed = false
    fun active() = !closed && isCurrent()
    fun safe(block: () -> Unit) { if (active()) runCatching(block) }
    fun <T> checkTtl(entry: CachedEntry<T>?): CachedEntry<T>? =
        entry?.takeUnless { ttlMs != null && clock() - it.savedAtMs >= ttlMs }

    fun readTextIndex(): MutableList<Pair<String, Int>> {
        val raw = runCatching { kv.read(textIndexKey) }.getOrNull() ?: return mutableListOf()
        val index = ArtifactCacheCodec.decodeTextIndex(raw) ?: return mutableListOf()
        return index.keys.mapIndexed { pos, key -> key to (index.sizes?.getOrNull(pos) ?: UNSIZED_TEXT_BYTES) }.toMutableList()
    }
    fun writeTextIndex(entries: List<Pair<String, Int>>) =
        kv.write(textIndexKey, ArtifactCacheCodec.encodeTextIndex(entries.map { it.first }, entries.map { it.second }))
    fun readDetailIds(): List<String> =
        runCatching { kv.read(detailsIndexKey) }.getOrNull()?.let(ArtifactCacheCodec::decodeStringList).orEmpty()

    return object : ArtifactCache {
        override fun current() = active()

        override fun remove(artifactId: String) = safe {
            RustWave2ArtifactsAdapter.sharedStore.removeArtifact(environmentId, artifactId)
            kv.remove(detailKey(artifactId))
            val entries = readTextIndex()
            val kept = entries.filter { (key, _) -> if (textKeyArtifactId(key) != artifactId) true else { kv.remove(key); false } }
            if (kept.size != entries.size) writeTextIndex(kept)
            readList()?.let { listed ->
                kv.write(listKey, ArtifactCacheCodec.encodeCachedList(listed.value.filter { it.artifactId != artifactId }, listed.savedAtMs))
            }
        }

        override fun removeDetail(artifactId: String) = safe {
            kv.remove(detailKey(artifactId))
            val known = readDetailIds()
            val kept = known.filterNot { it == artifactId }
            if (kept.size != known.size) kv.write(detailsIndexKey, ArtifactCacheCodec.encodeStringList(kept))
        }

        override fun clear() {
            if (closed) return
            closed = true
            runCatching {
                RustWave2ArtifactsAdapter.sharedStore.clearEnvironment(environmentId)
                kv.read(textIndexKey)?.let { ArtifactCacheCodec.decodeTextIndex(it)?.keys }.orEmpty()
                    .forEach { if (textKeyArtifactId(it) != null) kv.remove(it) }
                readDetailIds().forEach { kv.remove(detailKey(it)) }
                kv.keys("$base:").forEach { kv.remove(it) }
                kv.remove(detailsIndexKey); kv.remove(textIndexKey); kv.remove(listKey)
            }
            onClear()
        }

        override fun readList(): CachedEntry<List<ArtifactRecord>>? =
            if (!active()) null else runCatching { kv.read(listKey) }.getOrNull()?.let { checkTtl(ArtifactCacheCodec.decodeCachedList(it)) }

        override fun writeList(list: List<ArtifactRecord>, now: Long, complete: Boolean) = safe {
            val listedIds = list.mapTo(HashSet()) { it.artifactId }
            val unlisted = readList()?.value.orEmpty().filter { it.artifactId !in listedIds }
            kv.write(listKey, ArtifactCacheCodec.encodeCachedList(if (complete) list else list + unlisted, now))
            if (!complete || unlisted.isEmpty()) return@safe
            val gone = unlisted.mapTo(HashSet()) { it.artifactId }
            gone.forEach { kv.remove(detailKey(it)) }
            val index = readTextIndex()
            val kept = index.filter { (key, _) ->
                val id = textKeyArtifactId(key)
                if (id == null || id !in gone) true else { kv.remove(key); false }
            }
            if (kept.size != index.size) writeTextIndex(kept)
        }

        override fun readDetail(artifactId: String): CachedEntry<ArtifactDetail>? =
            if (!active()) null else runCatching { kv.read(detailKey(artifactId)) }.getOrNull()?.let { checkTtl(ArtifactCacheCodec.decodeCachedDetail(it)) }

        override fun writeDetail(detail: ArtifactDetail, now: Long) = safe {
            val id = detail.artifact.artifactId
            val known = readDetailIds()
            val keys = known.filter { it != id } + id
            val drop = (keys.size - ARTIFACT_CACHE_MAX_DETAILS).coerceAtLeast(0)
            for (i in 0 until drop) kv.remove(detailKey(keys[i]))
            val kept = keys.drop(drop)
            if (kept.size != known.size || known.lastOrNull() != id) kv.write(detailsIndexKey, ArtifactCacheCodec.encodeStringList(kept))
            kv.write(detailKey(id), ArtifactCacheCodec.encodeCachedDetail(detail, now))
        }

        override fun readText(artifactId: String, versionId: String, sha: String): CachedEntry<String>? =
            if (!active()) null else runCatching { kv.read(textKey(artifactId, versionId, sha)) }.getOrNull()?.let { checkTtl(ArtifactCacheCodec.decodeCachedString(it)) }

        override fun writeText(artifactId: String, versionId: String, sha: String, text: String, now: Long) = safe {
            // The text counts as written. Stored, its quotes and line breaks take more.
            if (utf8ByteLength(text, ARTIFACT_CACHE_MAX_TEXT_BYTES) > ARTIFACT_CACHE_MAX_TEXT_BYTES) return@safe
            val key = textKey(artifactId, versionId, sha)
            val stored = ArtifactCacheCodec.encodeCachedString(text, now)
            val storedBytes = utf8ByteLength(stored, Int.MAX_VALUE)
            val entries = readTextIndex().filterNot { it.first == key }.toMutableList()
            entries.add(key to storedBytes)
            var total = entries.sumOf { it.second }
            var drop = 0
            while (drop < entries.size - 1 && (entries.size - drop > ARTIFACT_CACHE_MAX_TEXTS || total > ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES)) {
                kv.remove(entries[drop].first)
                total -= entries[drop++].second
            }
            kv.write(key, stored)
            writeTextIndex(entries.subList(drop, entries.size))
            RustWave2ArtifactsAdapter.sharedStore.putText(environmentId, artifactId, versionId, sha, text, now)
        }

        override fun pinnedIds(list: List<ArtifactRecord>): Set<String> =
            list.mapNotNull { rec -> rec.artifactId.takeIf { readDetail(it)?.let { d -> hasPinnedVersion(d.value) } == true } }.toSet()
    }
}

internal fun utf8ByteLength(text: String, cap: Int): Int {
    var bytes = 0; var i = 0
    while (i < text.length) {
        val ch = text[i]
        bytes += when {
            ch.code < 0x80 -> 1
            ch.code < 0x800 -> 2
            Character.isHighSurrogate(ch) && i + 1 < text.length && Character.isLowSurrogate(text[i + 1]) -> { i += 1; 4 }
            else -> 3
        }
        if (bytes > cap) return bytes
        i += 1
    }
    return bytes
}

internal object ArtifactCacheEpochStore {
    private val _epochs = MutableStateFlow<Map<String, Int>>(emptyMap())
    val epochs: StateFlow<Map<String, Int>> = _epochs.asStateFlow()
    fun currentEpoch(environmentId: String): Int = _epochs.value[environmentId] ?: 0
    fun bump(environmentId: String) { _epochs.update { it + (environmentId to ((it[environmentId] ?: 0) + 1)) } }
    internal fun resetForTesting() { _epochs.value = emptyMap() }
}

sealed interface ArtifactCacheState {
    data object Loading : ArtifactCacheState
    data object Denied : ArtifactCacheState
    data class Ready(val cache: ArtifactCache) : ArtifactCacheState
}

private class EphemeralKeyValueStore : ArtifactKeyValueStore {
    private val map = linkedMapOf<String, String>()
    override fun read(key: String) = map[key]
    override fun write(key: String, value: String) { map[key] = value }
    override fun remove(key: String) { map.remove(key) }
    override fun keys(prefix: String) = map.keys.filter { it.startsWith(prefix) }
}

@Composable
fun rememberArtifactCache(host: GoatRichContentHost, environmentId: String): ArtifactCacheState {
    val epochs by ArtifactCacheEpochStore.epochs.collectAsStateWithLifecycle()
    val currentEpoch = epochs[environmentId] ?: 0
    data class LoadedCache(val environmentId: String, val openedEpoch: Int, val cache: ArtifactCache?, val denied: Boolean)
    var loaded by remember(host, environmentId) { mutableStateOf<LoadedCache?>(null) }

    LaunchedEffect(host, environmentId) {
        val openedEpoch = ArtifactCacheEpochStore.currentEpoch(environmentId)
        val openKv = { kv: ArtifactKeyValueStore ->
            createArtifactCache(kv, environmentId, ARTIFACT_CACHE_TTL_MS,
                isCurrent = { ArtifactCacheEpochStore.currentEpoch(environmentId) == openedEpoch },
                onClear = { ArtifactCacheEpochStore.bump(environmentId) })
        }
        loaded = when (val result = host.openArtifactCache(environmentId)) {
            is HostCallResult.Success -> LoadedCache(environmentId, openedEpoch, openKv(result.value), denied = false)
            is HostCallResult.Failure -> if (result.error.isDenied) {
                ArtifactCacheEpochStore.bump(environmentId)
                LoadedCache(environmentId, openedEpoch, cache = null, denied = true)
            } else {
                LoadedCache(environmentId, openedEpoch, openKv(EphemeralKeyValueStore()), denied = false)
            }
        }
    }

    val snapshot = loaded
    return when {
        snapshot == null || snapshot.environmentId != environmentId -> ArtifactCacheState.Loading
        snapshot.denied || snapshot.openedEpoch != currentEpoch || snapshot.cache == null -> ArtifactCacheState.Denied
        else -> ArtifactCacheState.Ready(snapshot.cache)
    }
}
