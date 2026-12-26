package si.goat.mobile.features.threads.detail

import android.content.Context
import android.content.SharedPreferences
import java.security.MessageDigest
import java.util.UUID

/**
 * The request id of an edit that was sent and has no answer yet. The computer runs a request once, so the same edit sent again
 * under the same id cannot run twice (iOS `ThreadBranchResend.swift`). An id is on disk before its request leaves the phone, so
 * this also holds after Android ended the app.
 */
internal object ThreadBranchRequests {
    private const val FILE = "goat_branch_requests"
    private const val LIMIT = 50

    /** Newest last. */
    private val waiting = LinkedHashMap<String, String>()
    @Volatile private var saved: SharedPreferences? = null

    @Synchronized
    fun attach(context: Context) {
        val file = context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE)
        if (saved === file) return
        saved = file
        file.all.entries.mapNotNull { (edit, value) -> (value as? String)?.let { edit to it } }
            .sortedBy { it.second.substringBefore(' ').toLongOrNull() ?: 0L }
            .forEach { (edit, value) -> waiting.putIfAbsent(edit, value.substringAfter(' ')) }
    }

    /** Names one edit: another message, text, turn or file plan is another request. */
    fun key(threadKey: String, runId: String, text: String, restore: ThreadBranchRestore?, inputId: String? = null): String {
        val parts = listOf(threadKey, runId, text, restore?.checkpointTurn?.toString().orEmpty(), restore?.planHash.orEmpty()) + listOfNotNull(inputId)
        val digest = MessageDigest.getInstance("SHA-256").digest(parts.joinToString("\u0000").toByteArray(Charsets.UTF_8))
        return digest.joinToString("") { "%02x".format(it) }
    }

    @Synchronized
    fun idFor(edit: String, nowMs: Long = System.currentTimeMillis()): String = waiting[edit] ?: "crq-${UUID.randomUUID()}".also { id ->
        waiting[edit] = id
        val changes = saved?.edit()?.putString(edit, "$nowMs $id")
        while (waiting.size > LIMIT) waiting.keys.first().let { waiting.remove(it); changes?.remove(it) }
        changes?.commit()
    }

    /** The computer answered, so the edit is over. The same words sent once more are a new edit. */
    @Synchronized
    fun answered(edit: String) {
        waiting.remove(edit)
        saved?.edit()?.remove(edit)?.commit()
    }

    /** As if Android had ended the app. With [andSaved] nothing is left on disk either. */
    @Synchronized
    internal fun forgetForTests(andSaved: Boolean) {
        if (andSaved) saved?.edit()?.clear()?.commit()
        saved = null
        waiting.clear()
    }
}
