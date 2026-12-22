package si.goat.mobile.features.threads.list

import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc

/**
 * The receipt that restores the thread that was just deleted, or null when its host kept none.
 * `list_delete_receipts` answers the unrestored receipts, newest first (crates/goat2-contracts `ThreadDeleteReceipt`).
 */
internal suspend fun findDeleteReceipt(rpc: LiveViewHostRpc, environmentId: String, threadId: String): String? {
    val result = rpc.performLiveViewRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")
    val root = (result as? CoreValueResult.Success)?.let { runCatching { JSONObject(it.value) }.getOrNull() } ?: return null
    val receipts = root.optJSONArray("deleteReceipts") ?: root.optJSONObject("value")?.optJSONArray("deleteReceipts") ?: JSONArray()
    val rawId = rawThreadIdOf(threadId)
    return (0 until receipts.length()).mapNotNull(receipts::optJSONObject)
        .firstOrNull { it.optString("threadId") == rawId && it.isNull("restoredAt") }
        ?.optString("receiptId")?.takeIf { it.isNotBlank() }
}

/** Brings a deleted thread back. Its card returns with the host's next card frame. */
internal suspend fun restoreDeletedThread(rpc: LiveViewHostRpc, environmentId: String, receiptId: String): CoreActionResult {
    val params = JSONObject().put("receiptId", receiptId)
    return when (val result = rpc.performLiveViewRpc(environmentId, "restore_deleted_thread", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure ->
            if (result.isUnavailable) CoreActionResult.Unavailable(result.message) else CoreActionResult.Rejected(result.message, result.errorCode)
    }
}
