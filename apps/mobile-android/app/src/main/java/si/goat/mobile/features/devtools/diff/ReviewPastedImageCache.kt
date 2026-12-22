package si.goat.mobile.features.devtools.diff

import android.util.Log
import java.io.File
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.threads.detail.ThreadDraftPersistence
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** The images of review comments, kept as files until the message that carries them is sent. */
internal object ReviewPastedImageCache {
    const val FOLDER = "review-pasted"
    private const val KEEP_MS = 24 * 60 * 60 * 1000L

    /**
     * Deletes files older than a day that nothing uses: not the comment being written ([writing]), no unsent message,
     * and no message that waits for its machine. When the drafts or the queue cannot be read, everything stays.
     */
    fun prune(
        cacheDir: File,
        writing: Collection<String>,
        queuedPayloads: () -> List<String>?,
        drafts: ThreadDraftPersistence? = ThreadDraftStore.defaultPersistence,
        now: Long = System.currentTimeMillis(),
    ) {
        val expired = File(cacheDir, FOLDER).listFiles()?.filter { it.isFile && it.lastModified() in 1 until now - KEEP_MS }.orEmpty()
        if (expired.isEmpty()) return
        // Drafts first: a message joins the queue before its draft is cleared, so it is seen in one of the two.
        val drafted = drafts?.loadAll()?.values?.flatMap { draft -> draft.attachments.mapNotNull { it.uriString } } ?: return
        val queued = queuedPayloads() ?: return
        val used = drafted + writing + queued
        for (file in expired) {
            // Names start with a random id, so a name found in an address or a payload is this file.
            if (used.none { file.name in it } && !file.delete()) Log.w("ReviewPastedImages", "Could not remove an expired image")
        }
    }

    /** What waits to be sent on this phone; null while the client that knows is not up yet. */
    fun queuedPayloads(client: GoatCoreClient): List<String>? {
        if (!LiveHostRuntimeRegistry.reachesLiveHosts(client)) return emptyList()
        val runtime = LiveHostRuntimeRegistry.resolve(client) ?: return null
        return runCatching { runtime.bridge.listOutboxEntries(null).map { it.payloadJson } }.getOrNull()
    }
}
