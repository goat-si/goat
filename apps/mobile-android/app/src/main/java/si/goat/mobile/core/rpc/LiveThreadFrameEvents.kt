package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject

internal data class ThreadUsageEvent(
    val scopedThreadId: String,
    val subId: String,
    val usageJson: JSONObject,
    val updatedAt: String,
)

internal data class ThreadFindMatchesEvent(
    val reqId: String,
    val scopedThreadId: String,
    val total: Int,
    val truncated: Boolean,
    val incomplete: Boolean,
    val scannedThroughSeq: Long,
    val matchesJson: JSONArray,
)

internal data class ThreadGroupsSnapshot(
    val subId: String,
    val groups: List<JSONObject>,
    val nextCursor: String? = null,
    val hasMore: Boolean = false,
)

internal data class AttentionFrameSnapshot(
    val subId: String,
    val events: List<JSONObject>,
    val hasGap: Boolean,
)
