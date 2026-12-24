package si.goat.mobile.features.devtools.diff

import android.content.Context
import android.util.Log
import java.io.File
import java.lang.ref.WeakReference
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** The images of review comments, kept as files until the message that carries them is sent. */
internal object ReviewPastedImageCache {
    const val FOLDER = "review-pasted"
    private const val KEEP_MS = 24 * 60 * 60 * 1000L

    /** The drafts that were given review images. Drafts live in memory, so the ones of this process are all there are. */
    private val carriers = LinkedHashSet<Carrier>()

    private class Carrier(store: ThreadDraftStore, val threadKey: String) {
        private val store = WeakReference(store)
        private val storeId = System.identityHashCode(store)
        val isGone: Boolean get() = store.get() == null
        fun files() = store.get()?.get(threadKey)?.attachments.orEmpty()
        override fun equals(other: Any?) = other is Carrier && other.storeId == storeId && other.threadKey == threadKey
        override fun hashCode() = 31 * storeId + threadKey.hashCode()
    }

    fun noteCarrier(store: ThreadDraftStore, threadKey: String) = synchronized(carriers) {
        carriers.removeAll { it.isGone }
        carriers.add(Carrier(store, threadKey))
        Unit
    }

    /**
     * Deletes files older than a day that nothing uses: not the comment being written ([writing]), no unsent message,
     * and no message that waits for its machine. A file in use is kept for another day. Without a draft store, or while
     * the queue cannot be read, everything stays.
     */
    fun prune(
        context: Context,
        client: GoatCoreClient,
        drafts: ThreadDraftStore?,
        writing: List<ComposerAttachment>,
        now: Long = System.currentTimeMillis(),
        queued: () -> List<String>? = { queuedPayloads(client) },
    ) {
        if (drafts == null) return
        val expired = File(context.cacheDir, FOLDER).listFiles()?.filter { it.isFile && it.lastModified() in 1 until now - KEEP_MS }.orEmpty()
        if (expired.isEmpty()) return
        val carried = synchronized(carriers) { carriers.toList() }.flatMap { it.files() }
        // Drafts saved by an app version that keeps them, and drafts a queued message was taken back into.
        val saved = ThreadDraftStore.createSharedPreferencesPersistence(context).loadAll().values.flatMap { it.attachments }
        val shown = client.workspace.value.threads.flatMap { drafts.get(it.id).attachments }
        // The queue last: a message joins it before its draft is cleared, so it is seen in one of the two.
        val waiting = queued() ?: return
        val used = (writing + carried + saved + shown).mapNotNull { it.uriString } + waiting
        for (file in expired) {
            // Names start with a random id, so a name found in an address or a payload is this file.
            val done = if (used.any { file.name in it }) file.setLastModified(now) else file.delete()
            if (!done) Log.w("ReviewPastedImages", "Could not renew or remove an expired image")
        }
    }

    /** What waits to be sent on this phone; null while the client that knows is not up yet. */
    private fun queuedPayloads(client: GoatCoreClient): List<String>? {
        if (!LiveHostRuntimeRegistry.reachesLiveHosts(client)) return emptyList()
        val runtime = LiveHostRuntimeRegistry.resolve(client) ?: return null
        return runCatching { runtime.bridge.listOutboxEntries(null).map { it.payloadJson } }.getOrNull()
    }
}
