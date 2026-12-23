package ai.trygoat.bridge.notify

import ai.trygoat.bridge.pairing.toHex
import org.json.JSONObject
import java.security.MessageDigest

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

object NotificationIdentity {
    /** Names one conversation. Apps reuse a notification key for another chat, and then this value differs. */
    fun hash(packageName: String, room: String, title: String): String = digest(listOf(packageName, room, title)).copyOf(8).toHex()

    fun fingerprint(key: String, identityHash: String, text: String): String = digest(listOf(key, identityHash, text)).toHex()

    /** Each part is hashed with its length, so parts cannot run into each other. */
    private fun digest(parts: List<String>): ByteArray {
        val sha = MessageDigest.getInstance("SHA-256")
        for (part in parts) {
            val bytes = part.toByteArray()
            sha.update((bytes.size.toString() + ":").toByteArray())
            sha.update(bytes)
        }
        return sha.digest()
    }
}

/** What the notification service offers to the dispatcher. */
interface NotificationPort {
    /** Current notifications a host may see. */
    fun items(): List<NotificationItem>

    fun find(key: String): NotificationItem?

    /**
     * Sends a reply if the notification under [key] still has [identityHash], and waits up to two seconds for the app to react.
     * [beforeSend] runs directly before the send and throws to stop it.
     */
    suspend fun reply(key: String, identityHash: String, text: String, beforeSend: () -> Unit): ReplyResult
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

