package ai.trygoat.bridge.notify

import android.app.KeyguardManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.BridgeRuntime
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

/** Passes notifications on and answers them through the reply action of the app, also while the screen is off. */
class NotificationBridgeService : NotificationListenerService(), NotificationPort {
    private val changes = MutableSharedFlow<Pair<String, ReplyAck>>(extraBufferCapacity = 64)
    private val filter = NotificationEventFilter()
    private val runtime: BridgeRuntime get() = (application as BridgeApplication).runtime

    override fun onListenerConnected() = runtime.attachNotifications(this)

    override fun onListenerDisconnected() {
        runtime.detachNotifications(this)
        requestRebind(ComponentName(this, javaClass))
    }

    override fun onDestroy() {
        runtime.detachNotifications(this)
        super.onDestroy()
    }

    override fun onNotificationPosted(posted: StatusBarNotification) {
        changes.tryEmit(posted.key to ReplyAck.UPDATED)
        val item = runtime.notificationReader.readOrNull(posted) ?: return
        if (filter.isNew(item)) runtime.emitContent("notification_posted", item.toJson())
    }

    override fun onNotificationRemoved(posted: StatusBarNotification) {
        changes.tryEmit(posted.key to ReplyAck.REMOVED)
        filter.forget(posted.key)
        val item = runtime.notificationReader.readOrNull(posted) ?: return
        val payload = JSONObject()
            .put("key", item.key)
            .put("identityHash", item.identityHash)
            .put("packageName", item.packageName)
        runtime.emitContent("notification_removed", payload)
    }

    override fun items(): List<NotificationItem> = current().mapNotNull(runtime.notificationReader::readOrNull)

    override fun find(key: String): NotificationItem? = live(key)?.let(runtime.notificationReader::readOrNull)

    override suspend fun reply(key: String, identityHash: String, text: String, reserve: () -> Unit, check: () -> Unit): ReplyResult {
        val posted = live(key) ?: return ReplyResult.NotFound
        val reader = runtime.notificationReader
        val identity = reader.identity(posted) ?: return ReplyResult.Unavailable
        if (identity != identityHash) return ReplyResult.ConversationChanged
        val action = reader.replyAction(posted.notification) ?: return ReplyResult.Unavailable
        val input = reader.freeFormInput(action) ?: return ReplyResult.Unavailable
        val intent = action.actionIntent ?: return ReplyResult.Unavailable
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // A fixed intent would drop the text, and one that opens a screen is not an inline reply.
            if (intent.isImmutable || intent.isActivity) return ReplyResult.Unavailable
            val locked = getSystemService(KeyguardManager::class.java).isDeviceLocked
            if (action.isAuthenticationRequired && locked) return ReplyResult.NeedsUnlock
        }
        val filled = Intent().addFlags(Intent.FLAG_RECEIVER_FOREGROUND)
        RemoteInput.addResultsToIntent(action.remoteInputs, filled, Bundle().apply { putCharSequence(input.resultKey, text) })
        RemoteInput.setResultsSource(filled, RemoteInput.SOURCE_FREE_FORM_INPUT)
        return listening(key) { ack ->
            try {
                reserve()
                // Writing the reservation took a moment, and the app may have reused the notification for another chat.
                val now = live(key) ?: return@listening ReplyResult.NotFound
                val same = reader.identity(now) == identityHash && reader.replyAction(now.notification)?.actionIntent == intent
                if (!same) return@listening ReplyResult.ConversationChanged
                check()
                intent.send(this@NotificationBridgeService, 0, filled)
                ReplyResult.Sent(ack.await())
            } catch (_: PendingIntent.CanceledException) {
                ReplyResult.Failed
            }
        }
    }

    override suspend fun act(target: ActionTarget, reserve: () -> Unit, check: () -> Unit): ActionResult {
        val intent = when (val found = button(target)) {
            is Button.Usable -> found.intent
            is Button.Refused -> return found.why
        }
        return listening(target.notificationKey) { ack ->
            reserve()
            // Writing the mark took a moment. In that time the app may have changed the notification, or the person protected the app.
            val now = button(target)
            if (now is Button.Refused) return@listening now.why
            if ((now as Button.Usable).intent != intent) return@listening ActionResult.Changed
            check()
            try {
                intent.send()
            } catch (_: PendingIntent.CanceledException) {
                return@listening ActionResult.Failed
            } catch (_: RuntimeException) {
                return@listening ActionResult.Unknown
            }
            ActionResult.Sent(ack.await())
        }
    }

    private sealed interface Button {
        class Usable(val intent: PendingIntent) : Button
        class Refused(val why: ActionResult) : Button
    }

    /** The button of [target] as it is right now. */
    private fun button(target: ActionTarget): Button {
        val reader = runtime.notificationReader
        if (runtime.guard.isBlocked(target.packageName)) return Button.Refused(ActionResult.Blocked)
        val posted = live(target.notificationKey) ?: return Button.Refused(ActionResult.Changed)
        // Android can fail to unpack the content of a notification, and then it is not the one that was listed.
        val same = posted.packageName == target.packageName && runCatching { reader.contentHash(posted) }.getOrNull() == target.contentHash
        val action = posted.notification.actions.orEmpty().getOrNull(target.index)
        val intent = action?.let(reader::pressIntent)
        if (!same || intent == null) return Button.Refused(ActionResult.Changed)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && action.isAuthenticationRequired) {
            if (getSystemService(KeyguardManager::class.java).isDeviceLocked) return Button.Refused(ActionResult.NeedsUnlock)
        }
        return Button.Usable(intent)
    }

    /** Listens for the reaction of the app from before the send, because some apps update the notification at once. */
    private suspend fun <T> listening(key: String, send: suspend (Deferred<ReplyAck>) -> T): T = coroutineScope {
        val ack = async(start = CoroutineStart.UNDISPATCHED) {
            withTimeoutOrNull(ACK_TIMEOUT_MS) { changes.first { it.first == key }.second } ?: ReplyAck.NONE
        }
        try {
            send(ack)
        } finally {
            ack.cancel()
        }
    }

    private fun live(key: String): StatusBarNotification? = current().firstOrNull { it.key == key }

    override fun liveKeys(): Set<String> = current().mapTo(HashSet()) { it.key }

    private fun current(): List<StatusBarNotification> =
        runCatching { activeNotifications?.toList() }.getOrNull().orEmpty()

    private companion object {
        const val ACK_TIMEOUT_MS = 2000L
    }
}

