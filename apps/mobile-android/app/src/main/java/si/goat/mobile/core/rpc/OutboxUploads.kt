package si.goat.mobile.core.rpc

import android.content.Context
import android.content.SharedPreferences
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.features.threads.OutboxStatus

/**
 * The messages whose files go up right now, and the ones that never left this phone.
 *
 * The core counts a message as sent once it is claimed. When its claim is lost, it waits for a person, because the computer may have
 * it. A file goes up inside that claim, so a message that only lost its upload would wait too. This remembers, also after Android
 * ended the app, which messages have not left yet. They are queued again under the same request id.
 */
internal class OutboxUploads(private val bridge: NativeClientBridge, private val clockMs: () -> Long) {
    /** One upload. [generation] is the one of its newest claim, which the core compares when the upload fails. */
    class Running(val entry: NativeOutboxEntryRecord, val environmentId: String, val socketId: String, @Volatile var generation: Long)

    private val running = ConcurrentHashMap<String, Running>()

    /** Entry id to the computer it goes through. */
    private val unsent = ConcurrentHashMap<String, String>()
    @Volatile private var saved: SharedPreferences? = null

    fun attach(context: Context) {
        val file = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        file.all.forEach { (entryId, environmentId) -> if (environmentId is String) unsent.putIfAbsent(entryId, environmentId) }
        saved = file
    }

    /** Starts an upload. Null when its files go up on this connection already, and the claim that was just made is for that one. */
    fun begin(entry: NativeOutboxEntryRecord, environmentId: String, socketId: String, generation: Long): Running? {
        running[entry.entryId]?.takeIf { it.socketId == socketId }?.let {
            it.generation = generation
            return null
        }
        unsent[entry.entryId] = environmentId
        saved?.edit()?.putString(entry.entryId, environmentId)?.commit()
        return Running(entry, environmentId, socketId, generation).also { running[entry.entryId] = it }
    }

    /** False once another connection took the message over. */
    fun isCurrent(upload: Running): Boolean = running[upload.entry.entryId] === upload

    fun end(upload: Running) {
        running.remove(upload.entry.entryId, upload)
    }

    /** The message goes to the computer now. From here on only an answer tells whether it arrived. */
    fun leaves(entryId: String) {
        if (unsent.remove(entryId) != null) saved?.edit()?.remove(entryId)?.commit()
    }

    /** Queues the messages among [entries] again that wait for a person although they never left. True when there was one. */
    fun requeueUnsent(entries: List<NativeOutboxEntryRecord>): Boolean = unsent.isNotEmpty() && entries.count { entry ->
        unsent.containsKey(entry.entryId) && entry.status != OutboxStatus.SENDING &&
            entry.lastError?.endsWith(OutboxOutcomes.UNANSWERED) == true && bridge.retryOutboxEntry(entry.entryId, clockMs())
    } > 0

    /** [requeueUnsent] for one computer. Call it while nothing else delivers there. */
    fun requeueUnsent(environmentId: String): Boolean {
        if (environmentId !in unsent.values) return false
        val entries = bridge.listOutboxEntries(environmentId)
        if (!OutboxReadMemory.lastReadFailed) {
            val waiting = entries.mapTo(HashSet()) { it.entryId }
            unsent.filter { (entryId, owner) -> owner == environmentId && entryId !in waiting }.keys.forEach(::leaves)
        }
        return requeueUnsent(entries)
    }

    private companion object {
        const val FILE = "goat_outbox_unsent"
    }
}
