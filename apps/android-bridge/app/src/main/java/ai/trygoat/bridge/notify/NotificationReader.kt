package ai.trygoat.bridge.notify

import android.app.Notification
import android.app.RemoteInput
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import ai.trygoat.bridge.access.SensitivePackageGuard

/** Reads what a host may know about a notification. */
class NotificationReader(
    private val guard: SensitivePackageGuard,
    private val matcher: ProtectedTextMatcher,
    private val hashes: KeyedHash,
) {
    /** Like [read], and null for a notification whose content cannot be unpacked, which an app can cause on older versions. */
    fun readOrNull(posted: StatusBarNotification): NotificationItem? = runCatching { read(posted) }.getOrNull()

    /** Null for protected apps, progress, media, background services and the summary of a group. */
    fun read(posted: StatusBarNotification): NotificationItem? {
        val notification = posted.notification
        if (guard.isBlocked(posted.packageName) || isNoise(notification)) return null
        val extras = notification.extras
        val conversation = extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString()?.takeIf { it.isNotBlank() }
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString()
        val text = latestMessage(notification)
            ?: extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.takeIf { it.isNotBlank() }
            ?: extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()
        val (shownTitle, shownText, shownRoom) =
            matcher.maskMessage(title?.take(MAX_TEXT), text?.take(MAX_TEXT), conversation?.take(MAX_TEXT))
        return NotificationItem(
            key = posted.key,
            identityHash = identity(posted).orEmpty(),
            packageName = posted.packageName,
            title = shownTitle,
            text = shownText,
            conversationTitle = shownRoom,
            canReply = replyAction(notification) != null && identity(posted) != null,
            postedAtMs = posted.postTime,
        )
    }

    /**
     * In a group chat the title names the sender of the last message, so the name of the room is used where there is one. Null when
     * nothing names the conversation: Android 15 empties the title of notifications it considers sensitive.
     */
    fun identity(posted: StatusBarNotification): String? {
        val extras = posted.notification.extras
        val conversation = extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString()?.takeIf { it.isNotBlank() }
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val room = posted.notification.shortcutId ?: conversation.orEmpty()
        if (room.isBlank() && title.isBlank()) return null
        return hashes.short(posted.packageName, room, conversation ?: title)
    }

    fun replyAction(notification: Notification): Notification.Action? {
        val actions = notification.actions.orEmpty().filter { freeFormInput(it) != null }
        return actions.firstOrNull { it.semanticAction == Notification.Action.SEMANTIC_ACTION_REPLY } ?: actions.firstOrNull()
    }

    fun freeFormInput(action: Notification.Action): RemoteInput? =
        action.remoteInputs.orEmpty().firstOrNull { it.allowFreeFormInput }

    private fun latestMessage(notification: Notification): String? =
        NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(notification)
            ?.messages
            ?.lastOrNull { !it.text.isNullOrBlank() }
            ?.text
            ?.toString()

    private fun isNoise(notification: Notification): Boolean {
        val extras = notification.extras
        val hasProgress = extras.getInt(Notification.EXTRA_PROGRESS_MAX, 0) > 0 ||
            extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE, false)
        val isSummary = notification.flags and Notification.FLAG_GROUP_SUMMARY != 0
        return hasProgress || isSummary || notification.category in QUIET_CATEGORIES
    }

    private companion object {
        const val MAX_TEXT = 2000
        val QUIET_CATEGORIES = setOf(Notification.CATEGORY_PROGRESS, Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_SERVICE)
    }
}

/** Apps post the same conversation again for every small change. Only new content becomes an event. */
class NotificationEventFilter {
    private val seen = object : LinkedHashMap<String, String>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, String>): Boolean = size > MAX_KEYS
    }

    @Synchronized
    fun isNew(item: NotificationItem): Boolean {
        val content = listOf(item.identityHash, item.title.orEmpty(), item.text.orEmpty()).joinToString("\u0000")
        return seen.put(item.key, content) != content
    }

    @Synchronized
    fun forget(key: String) {
        seen.remove(key)
    }

    private companion object {
        const val MAX_KEYS = 300
    }
}

