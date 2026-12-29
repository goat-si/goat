package si.goat.mobile.core.rpc

import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

/**
 * Maintains stable `clientRequestId` values per unsettled `resolve_request` command so retries after
 * half-open drops or timeouts reuse the exact same idempotency key (matching iOS `InboxClientMemory`).
 */
internal class StableResolutionRequestKeys(
    private val maxEntries: Int = 256,
    private val idGenerator: () -> String = { "crq-${UUID.randomUUID()}" },
) {
    private val lock = Any()
    private val keys = object : LinkedHashMap<String, String>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>?): Boolean = size > maxEntries
    }

    fun keyFor(environmentId: String, rawThreadId: String, params: JSONObject): String {
        val signature = signatureOf(environmentId, rawThreadId, params)
        return synchronized(lock) {
            keys.getOrPut(signature) { idGenerator() }
        }
    }

    fun settle(environmentId: String, rawThreadId: String, params: JSONObject) {
        val signature = signatureOf(environmentId, rawThreadId, params)
        synchronized(lock) { keys.remove(signature) }
    }

    internal fun signatureOf(environmentId: String, rawThreadId: String, params: JSONObject): String =
        "$environmentId\n$rawThreadId\n${canonicalJson(params)}"

    companion object {
        internal fun isAmbiguousRejectionReason(reason: String?): Boolean {
            val lowered = reason?.trim()?.lowercase().orEmpty()
            return lowered.isEmpty() ||
                lowered == "timeout" ||
                lowered == "timed_out" ||
                lowered == "unknown" ||
                lowered == "unavailable" ||
                lowered == "disconnected"
        }

        internal fun canonicalJson(value: Any?): String = when (value) {
            null, JSONObject.NULL -> "null"
            is JSONObject -> {
                val sortedKeys = value.keys().asSequence().toList().sorted()
                sortedKeys.joinToString(prefix = "{", postfix = "}", separator = ",") { k ->
                    "${JSONObject.quote(k)}:${canonicalJson(value.opt(k))}"
                }
            }
            is JSONArray -> {
                (0 until value.length()).joinToString(prefix = "[", postfix = "]", separator = ",") { i ->
                    canonicalJson(value.opt(i))
                }
            }
            is String -> JSONObject.quote(value)
            else -> value.toString()
        }
    }
}
