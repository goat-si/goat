package ai.trygoat.bridge.notify

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.os.Build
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
        val (title, text, conversation) = content(notification)
        val buttons = notification.actions.orEmpty().withIndex().filter { (_, action) -> pressIntent(action) != null }
        val shown = matcher.maskMessage(
            title?.take(MAX_TEXT),
            text?.take(MAX_TEXT),
            conversation?.take(MAX_TEXT),
            *buttons.map { it.value.title.toString().take(MAX_BUTTON) }.toTypedArray(),
        )
        return NotificationItem(
            key = posted.key,
            identityHash = identity(posted).orEmpty(),
            packageName = posted.packageName,
            title = shown[0],
            text = shown[1],
            conversationTitle = shown[2],
            canReply = replyAction(notification) != null && identity(posted) != null,
            postedAtMs = posted.postTime,
            actions = buttons.mapIndexed { at, button -> NotificationAction(button.index, shown[3 + at].orEmpty()) },
            contentHash = contentHash(posted),
        )
    }

    /** Title, text and name of the room. */
    private fun content(notification: Notification): Triple<String?, String?, String?> {
        val extras = notification.extras
        val text = latestMessage(notification)
            ?: extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.toString()?.takeIf { it.isNotBlank() }
            ?: extras.getCharSequence(Notification.EXTRA_TEXT)?.toString()
        val conversation = extras.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE)?.toString()?.takeIf { it.isNotBlank() }
        return Triple(extras.getCharSequence(Notification.EXTRA_TITLE)?.toString(), text, conversation)
    }

    /** Changes with every new post, because an app can give the same button another effect without another word on it. */
    fun contentHash(posted: StatusBarNotification): String {
        val (title, text, conversation) = content(posted.notification)
        val buttons = posted.notification.actions.orEmpty().map { it.title?.toString().orEmpty() }
        val parts = listOf(posted.key, posted.packageName, posted.postTime.toString(), title.orEmpty(), text.orEmpty(), conversation.orEmpty())
        return hashes.full(*(parts + buttons).toTypedArray())
    }

    /**
     * What a button sends that a host may press, or null. Left out are replies, which have their own way, buttons that open a screen
     * directly, because it could be one of a protected app, and buttons made by a protected app. Before Android 12 nobody can ask
     * whether a button opens a screen, so none is offered there.
     */
    fun pressIntent(action: Notification.Action): PendingIntent? {
        val intent = action.actionIntent ?: return null
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || intent.isActivity || action.title.isNullOrBlank()) return null
        val takesInput = !action.remoteInputs.isNullOrEmpty() || !action.dataOnlyRemoteInputs.isNullOrEmpty()
        if (takesInput || action.semanticAction == Notification.Action.SEMANTIC_ACTION_REPLY) return null
        val maker = intent.creatorPackage ?: return null
        return intent.takeUnless { guard.isBlocked(maker) }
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
        const val MAX_BUTTON = 100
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

