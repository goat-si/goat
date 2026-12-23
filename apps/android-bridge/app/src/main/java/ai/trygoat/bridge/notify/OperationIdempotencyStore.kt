package ai.trygoat.bridge.notify

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject

/**
 * Remembers which replies were sent for 60 seconds, so a host that lost the answer can ask again without sending twice. The
 * entry is written to disk before the reply goes out and holds a hash of the request, never its text.
 */
class OperationIdempotencyStore(
    private val preferences: SharedPreferences,
    private val now: () -> Long = System::currentTimeMillis,
) {
    enum class Status { NEW, DUPLICATE, CONFLICT }

    class Lookup(val status: Status, val ack: String)

    @Synchronized
    fun find(operationId: String, fingerprint: String): Lookup {
        val entry = entries().firstOrNull { it.getString("id") == operationId } ?: return Lookup(Status.NEW, "none")
        val status = if (entry.getString("fingerprint") == fingerprint) Status.DUPLICATE else Status.CONFLICT
        return Lookup(status, entry.optString("ack", "none"))
    }

    /** False when the id is taken or the entry could not be written. Then nothing may be sent. */
    @Synchronized
    fun reserve(operationId: String, fingerprint: String): Boolean {
        val entries = entries()
        if (entries.any { it.getString("id") == operationId }) return false
        val entry = JSONObject().put("id", operationId).put("fingerprint", fingerprint).put("at", now())
        return write(entries + entry)
    }

    @Synchronized
    fun recordAck(operationId: String, ack: String) {
        val entries = entries()
        entries.firstOrNull { it.getString("id") == operationId }?.put("ack", ack) ?: return
        write(entries)
    }

    /** Only for a reply that certainly did not go out. */
    @Synchronized
    fun release(operationId: String) {
        write(entries().filterNot { it.getString("id") == operationId })
    }

    private fun entries(): List<JSONObject> {
        val stored = preferences.getString(KEY, null) ?: return emptyList()
        val array = runCatching { JSONArray(stored) }.getOrNull() ?: return emptyList()
        val time = now()
        // A clock that moved back keeps the entry: suppressing once too often is safer than sending twice.
        return (0 until array.length()).map(array::getJSONObject).filter { time - it.getLong("at") < WINDOW_MS }
    }

    private fun write(entries: List<JSONObject>): Boolean =
        preferences.edit().putString(KEY, JSONArray(entries.takeLast(MAX_ENTRIES)).toString()).commit()

    companion object {
        const val WINDOW_MS = 60_000L
        private const val MAX_ENTRIES = 200
        private const val KEY = "operations"
    }
}

