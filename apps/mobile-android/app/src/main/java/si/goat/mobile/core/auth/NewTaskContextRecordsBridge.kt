package si.goat.mobile.core.auth

import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.ffi.RustComposerSendPath
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.PreparedComposerWirePayload

/** Hands the picked rows of a new task from its draft to the call that starts it. */
object NewTaskContextRecordsBridge {
    private const val MAX_STAGED_DRAFTS = 64
    private val staged = ConcurrentHashMap<String, List<ComposerContextWireRecord>>()

    fun stage(requestKey: String, records: List<ComposerContextWireRecord>) {
        val cleanKey = requestKey.trim()
        if (cleanKey.isEmpty()) return
        if (records.isEmpty()) {
            staged.remove(cleanKey)
            return
        }
        if (staged.size >= MAX_STAGED_DRAFTS && !staged.containsKey(cleanKey)) {
            staged.keys().asSequence().firstOrNull()?.let { staged.remove(it) }
        }
        staged[cleanKey] = records
    }

    fun remove(requestKey: String) {
        val cleanKey = requestKey.trim()
        if (cleanKey.isNotEmpty()) staged.remove(cleanKey)
    }

    /**
     * The text and records of start_thread for a message to [target], with the rows staged under [requestKey]. [pullRequestReference] is
     * added to a text that does not name it. Null when the message must not be sent.
     */
    internal fun prepareStart(requestKey: String, text: String, target: String, pullRequestReference: String? = null): PreparedComposerWirePayload? {
        val records = staged.remove(requestKey.trim()).orEmpty()
        val written = text.trim()
        val reference = pullRequestReference?.trim()?.takeIf { it.isNotEmpty() && it !in written }
        val whole = when {
            reference == null -> written
            written.isEmpty() -> reference
            else -> "$written\n\nPR: $reference"
        }
        return ComposerContextWire.linkPlainMentions(whole, records)?.let { ComposerContextWire.prepare(it, records, RustComposerSendPath.START_THREAD, target) }
    }

    internal fun clearForTest() {
        staged.clear()
    }
}
