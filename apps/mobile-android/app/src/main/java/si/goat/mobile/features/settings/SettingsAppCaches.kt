package si.goat.mobile.features.settings

import android.content.Context
import java.io.File
import kotlinx.coroutines.withContext
import org.json.JSONArray
import si.goat.mobile.core.ffi.DirectThreadBaselineCacheUniFfi
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.media.studio.UnifiedMediaCache

/** The threads saved for offline reading, by scope: "environment:thread", or the older JSON pair. */
internal interface ThreadBaselineCache {
    fun sizes(): Map<String, Long>
    fun remove(scopes: List<String>)
}

/** Bytes that clearing would free. [byEnvironment] is measured per computer and [shared] belongs to no single one. */
internal data class SettingsCacheSizes(val byEnvironment: Map<String, Long> = emptyMap(), val shared: Long = 0L)

/**
 * What "Clear caches" may delete. The list names each cache, because the cache folder also holds work in progress:
 * goat-bot-paste keeps the images pasted into a draft that is not sent yet.
 */
internal class SettingsAppCaches(
    private val context: () -> Context?,
    private val baselines: () -> ThreadBaselineCache?,
    private val media: Media = UnifiedMedia,
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) {
    interface Media {
        fun sizeBytes(): Long
        fun clearAll()
        fun clearEnvironment(environmentId: String)
    }

    object UnifiedMedia : Media {
        override fun sizeBytes(): Long = UnifiedMediaCache.diskCacheStats()?.let { it.imageBytes + it.videoBytes } ?: 0L
        override fun clearAll() = UnifiedMediaCache.clearAll()
        override fun clearEnvironment(environmentId: String) {
            UnifiedMediaCache.purgeEnvironment(environmentId)
        }
    }

    fun measure(environmentIds: List<String>): SettingsCacheSizes {
        val saved = runCatching { baselines()?.sizes() }.getOrNull().orEmpty()
        return SettingsCacheSizes(
            byEnvironment = environmentIds.associateWith { id -> saved.entries.sumOf { (scope, bytes) -> if (scope.isOf(id)) bytes else 0L } },
            shared = runCatching { media.sizeBytes() }.getOrDefault(0L) + clearableFiles().sumOf { it.length() },
        )
    }

    /** Throws when the saved threads could not be removed, so the page never claims a clear that did not happen. */
    fun clearEnvironment(environmentId: String) {
        baselines()?.let { cache -> cache.remove(cache.sizes().keys.filter { it.isOf(environmentId) }) }
        media.clearEnvironment(environmentId)
    }

    fun clearShared() {
        media.clearAll()
        clearableFiles().forEach { it.delete() }
    }

    private fun clearableFiles(): List<File> {
        val root = context()?.cacheDir ?: return emptyList()
        val copies = SHARE_FOLDERS.flatMap { File(root, it).walkTopDown().filter(File::isFile).toList() }
        // A comment that is still being written refers to its pasted images, so only old ones go.
        val oldPastes = File(root, REVIEW_PASTE_FOLDER).walkTopDown().filter { it.isFile && nowMs() - it.lastModified() > REVIEW_PASTE_KEEP_MS }
        return copies + oldPastes
    }

    private fun String.isOf(environmentId: String): Boolean {
        if (environmentId.isBlank()) return false
        if (startsWith("$environmentId:")) return true
        return startsWith("[") && runCatching { JSONArray(this).optString(0) }.getOrNull() == environmentId
    }

    companion object {
        const val SHARED_ID = "shared-media"
        const val SHARED_LABEL = "Media and shared files"

        /** Copies made for the share sheet. The original stays on the computer. */
        private val SHARE_FOLDERS = listOf("rich-content-shares", "bot-library")
        private const val REVIEW_PASTE_FOLDER = "review-pasted"
        private const val REVIEW_PASTE_KEEP_MS = 24 * 60 * 60 * 1000L
    }
}

internal fun LiveSettingsSuiteService.newAppCaches() =
    SettingsAppCaches(contextProvider, baselines = { DirectThreadBaselineCacheUniFfi.open(runtime.bridge) })

internal suspend fun LiveSettingsSuiteService.measureCachesImpl(): SettingsCacheSizes = withContext(diskIoDispatcher) {
    appCaches.measure(runtime.workspaceFlow.value.hosts.map { it.id })
}

internal fun cacheRows(ws: WorkspaceSnapshot, sizes: SettingsCacheSizes): List<SettingsEnvironmentCache> =
    ws.hosts.map { SettingsEnvironmentCache(it.id, it.name, sizes.byEnvironment[it.id] ?: 0L) } +
        SettingsEnvironmentCache(SettingsAppCaches.SHARED_ID, SettingsAppCaches.SHARED_LABEL, sizes.shared)

/** Clears one row, or everything when [id] is null. */
internal suspend fun LiveSettingsSuiteService.clearCachesImpl(id: String?): M4CResult<SettingsSuiteSnapshot> {
    val failed = withContext(diskIoDispatcher) {
        runCatching {
            when (id) {
                null -> {
                    runtime.workspaceFlow.value.hosts.forEach { appCaches.clearEnvironment(it.id) }
                    appCaches.clearShared()
                }
                SettingsAppCaches.SHARED_ID -> appCaches.clearShared()
                else -> appCaches.clearEnvironment(id)
            }
        }.isFailure
    }
    return if (failed) M4CResult.Failure(M4CServiceError.ValidationFailed("Could not clear cached data.")) else loadSnapshot()
}
