package ai.trygoat.bridge.notify

import org.json.JSONObject

class NotificationItem(
    val key: String,
    val identityHash: String,
    val packageName: String,
    val title: String?,
    val text: String?,
    val conversationTitle: String?,
    val canReply: Boolean,
    val postedAtMs: Long,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("key", key)
        .put("identityHash", identityHash)
        .put("packageName", packageName)
        .putOpt("title", title)
        .putOpt("text", text)
        .putOpt("conversationTitle", conversationTitle)
        .put("canReply", canReply)
        .put("postedAtMs", postedAtMs)
}

enum class ReplyAck(val wire: String) { UPDATED("updated"), REMOVED("removed"), NONE("none") }

/** What the notification service offers to the dispatcher. */
interface NotificationPort {
    /** Current notifications a host may see. */
    fun items(): List<NotificationItem>

    fun find(key: String): NotificationItem?

    /**
     * Sends a reply if the notification under [key] still has [identityHash], and waits up to two seconds for the app to react.
     * [reserve] runs first and can take a moment. Then the conversation is looked up again, and [check] runs directly before the
     * send. Both throw to stop it.
     */
    suspend fun reply(key: String, identityHash: String, text: String, reserve: () -> Unit, check: () -> Unit): ReplyResult
}

sealed interface ReplyResult {
    class Sent(val ack: ReplyAck) : ReplyResult

    /** Nothing was sent. */
    data object NotFound : ReplyResult
    data object ConversationChanged : ReplyResult
    data object Unavailable : ReplyResult
    data object NeedsUnlock : ReplyResult
    data object Failed : ReplyResult
}

