package ai.trygoat.bridge.notify

import org.json.JSONObject

/** A button of a notification that takes no text. [index] counts all buttons of the notification. */
class NotificationAction(val index: Int, val title: String)

class NotificationItem(
    val key: String,
    val identityHash: String,
    val packageName: String,
    val title: String?,
    val text: String?,
    val conversationTitle: String?,
    val canReply: Boolean,
    val postedAtMs: Long,
    val actions: List<NotificationAction> = emptyList(),
    /** Covers everything the person would see, so another content is another hash. */
    val contentHash: String = "",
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

    /** The keys of all notifications that are there, or nothing when Android does not say. */
    fun liveKeys(): Set<String>

    /** Presses the button [target] if the notification still has the same content. [reserve] and [check] work as in [reply]. */
    suspend fun act(target: ActionTarget, reserve: () -> Unit, check: () -> Unit): ActionResult
}

sealed interface ActionResult {
    /** Android took it. [ack] says whether the app reacted. */
    class Sent(val ack: ReplyAck) : ActionResult

    /** Android failed while it took it, so nobody can tell. */
    data object Unknown : ActionResult

    /** Nothing was sent. */
    data object Changed : ActionResult
    data object Blocked : ActionResult
    data object NeedsUnlock : ActionResult
    data object Failed : ActionResult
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

