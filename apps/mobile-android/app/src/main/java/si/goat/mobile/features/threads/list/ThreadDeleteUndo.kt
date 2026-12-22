package si.goat.mobile.features.threads.list

import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.archive.DeletedThreadRecoveryCodec

/**
 * The receipt that restores the thread that was just deleted, or null when its host kept none.
 * `list_delete_receipts` answers the unrestored receipts, newest first (crates/goat2-contracts `ThreadDeleteReceipt`).
 */
internal suspend fun findDeleteReceipt(rpc: LiveViewHostRpc, environmentId: String, threadId: String): String? {
    val result = rpc.performLiveViewRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")
    val root = (result as? CoreValueResult.Success)?.let { runCatching { JSONObject(it.value) }.getOrNull() } ?: return null
    val rawId = rawThreadIdOf(threadId)
    return DeletedThreadRecoveryCodec.parseDeleteReceipts(root).firstOrNull { it.threadId == rawId }?.receiptId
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
