package si.goat.mobile.core.push

import android.content.Context
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

/**
 * A request that a notification button can answer. There is none for a secret, a sign-in, a decision or a request this phone does not
 * know: what a person types into a notification goes out as plain text and can stay in the history of Android.
 */
enum class NotificationRequestKind(internal val wire: String) {
    /** Approve and Deny. */
    APPROVAL("approval"),

    /** One question that takes words of one's own. */
    QUESTION("question"),
    ;

    internal companion object {
        fun fromWire(raw: String?): NotificationRequestKind? = entries.firstOrNull { it.wire == raw }
    }
}

/** What this phone's inbox says about [requestId], or null while it does not list it. */
internal fun listedNotificationRequest(client: GoatCoreClient?, environmentId: String, requestId: String): InboxQueueItem? =
    (client as? InboxQueueClient)?.let { runCatching { it.inboxQueue.value }.getOrNull() }?.items
        ?.firstOrNull { it.requestId == requestId && (it.environmentId == environmentId || it.machineId == environmentId) }

/** Whether the thread waits for a secret or a sign-in. What a person types into a notification of it now may be meant for that. */
internal fun threadAwaitsPrivateInput(client: GoatCoreClient?, environmentId: String, threadId: String): Boolean {
    fun raw(id: String) = RustWave2WireAndFindAdapter.unwrapThreadId(id, environmentId)
    return (client as? InboxQueueClient)?.let { runCatching { it.inboxQueue.value }.getOrNull() }?.items.orEmpty().any {
        (it.kind == InboxQueueKind.SECRET || it.kind == InboxQueueKind.HANDOFF) &&
            (it.environmentId == environmentId || it.machineId == environmentId) && raw(it.threadId) == raw(threadId)
    }
}

/** The buttons this request takes. Null for every request that has to be answered in the app. */
internal fun InboxQueueItem.notificationRequestKind(): NotificationRequestKind? {
    val isOpen = requestState == InboxPhase.READY && (responseCapability ?: InboxResponseCapability.LIVE) == InboxResponseCapability.LIVE
    if (!isOpen || !canOperate || paused || requiresBiometricPolicy()) return null
    return when (kind) {
        InboxQueueKind.APPROVAL -> NotificationRequestKind.APPROVAL.takeIf {
            questions.isEmpty() && approvalOptions?.map { option -> option.decision }?.containsAll(listOf("accept", "decline")) != false
        }
        InboxQueueKind.QUESTION -> NotificationRequestKind.QUESTION.takeIf { questions.singleOrNull()?.let { it.allowCustomAnswer && !it.multiSelect } == true }
        InboxQueueKind.DECISION, InboxQueueKind.HANDOFF, InboxQueueKind.SECRET -> null
    }
}

/** The inbox decides. [announced] is what the alert itself says, for a request that the inbox does not list yet. */
internal fun notificationRequestKind(
    context: Context, environmentId: String, requestId: String?, announced: NotificationRequestKind? = null,
): NotificationRequestKind? {
    val request = requestId ?: return null
    val listed = listedNotificationRequest(notificationClient(context), environmentId, request) ?: return announced
    return listed.notificationRequestKind()
}

internal fun notificationClient(context: Context): GoatCoreClient? {
    NotificationReplyActionReceiver.clientOverrideForTests?.let { return it() }
    return (context.applicationContext as? GoatNativeApplication)?.coreClient
}
