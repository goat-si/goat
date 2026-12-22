package si.goat.mobile.features.settings

import android.content.Context
import java.io.File
import kotlinx.coroutines.withContext
import si.goat.mobile.core.ffi.DirectThreadBaselineCacheUniFfi
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.media.studio.UnifiedMediaCache

/** The threads, lists and snapshots Rust keeps for offline reading. Drafts, pairings and unsent messages are not in it. */
internal interface ThreadBaselineCache {
    /** Bytes per computer. */
    fun sizes(): Map<String, Long>

    /** Removes the copies of one computer, or of all when [environmentId] is null, and gives the space back. */
    fun clear(environmentId: String?)
}

/** Bytes that clearing would free. [byEnvironment] is measured per computer and [shared] belongs to no single one. */
internal data class SettingsCacheSizes(val byEnvironment: Map<String, Long> = emptyMap(), val shared: Long = 0L)

/**
 * What "Clear caches" may delete. The list names each cache, because the cache folder also holds work in progress:
 * goat-bot-paste and review-pasted keep images that a saved draft points at, however old they are.
 */
internal class SettingsAppCaches(
    private val context: () -> Context?,
    private val baselines: () -> ThreadBaselineCache?,
    private val media: Media = UnifiedMedia,
    /** The lists have to load again from every computer. */
    private val onSavedCleared: () -> Unit = {},
) {
    interface Media {
        fun sizeBytes(): Long
        fun clearAll()
    }

    object UnifiedMedia : Media {
        override fun sizeBytes(): Long = UnifiedMediaCache.diskCacheStats()?.let { it.imageBytes + it.videoBytes } ?: 0L
        override fun clearAll() = UnifiedMediaCache.clearAll()
    }

    fun measure(environmentIds: List<String>): SettingsCacheSizes {
        val saved = runCatching { baselines()?.sizes() }.getOrNull().orEmpty()
        return SettingsCacheSizes(
            byEnvironment = environmentIds.associateWith { id -> saved[id] ?: 0L },
            shared = runCatching { media.sizeBytes() }.getOrDefault(0L) + clearableFiles().sumOf { it.length() },
        )
    }

    /** Throws when the saved threads could not be removed, so the page never claims a clear that did not happen. */
    fun clearEnvironment(environmentId: String) = clearSaved(environmentId)

    /** Also the copies of computers that were removed since, which have no row of their own. */
    fun clearAll() {
        clearSaved(null)
        clearShared()
    }

    private fun clearSaved(environmentId: String?) {
        val cache = baselines() ?: return
        // Also after an error: part of the copies may be gone, and an old cursor would skip them.
        try {
            cache.clear(environmentId)
        } finally {
            onSavedCleared()
        }
    }

    fun clearShared() {
        media.clearAll()
        clearableFiles().forEach { it.delete() }
    }

    private fun clearableFiles(): List<File> {
        val root = context()?.cacheDir ?: return emptyList()
        return SHARE_FOLDERS.flatMap { File(root, it).walkTopDown().filter(File::isFile).toList() }
    }

    companion object {
        const val SHARED_ID = "shared-media"
        const val SHARED_LABEL = "Media and shared files"

        /** Copies made for the share sheet. The original stays on the computer. */
        private val SHARE_FOLDERS = listOf("rich-content-shares", "bot-library")
    }
}

internal fun LiveSettingsSuiteService.newAppCaches() =
    SettingsAppCaches(
        contextProvider,
        baselines = { DirectThreadBaselineCacheUniFfi.open(runtime.bridge) },
        onSavedCleared = runtime.cardRestart::afterCacheClear,
    )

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
                null -> appCaches.clearAll()
                SettingsAppCaches.SHARED_ID -> appCaches.clearShared()
                else -> appCaches.clearEnvironment(id)
            }
        }.isFailure
    }
    return if (failed) M4CResult.Failure(M4CServiceError.ValidationFailed("Could not clear cached data.")) else loadSnapshot()
}
