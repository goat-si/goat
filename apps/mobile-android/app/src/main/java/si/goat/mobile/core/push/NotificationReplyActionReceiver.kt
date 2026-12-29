package si.goat.mobile.core.push

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.BuildConfig
import si.goat.mobile.app.MainActivity
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.awaitLiveCoreClient
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.threads.asAsked
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

/**
 * `PAR-14`: Builds `RemoteInput` inline quick-reply and Quick-Approve/Deny notification actions
 * for thread-ask / decision / bot-reply alerts without leaking sensitive text onto the lock screen.
 */
object NotificationQuickActionBuilder {
    private const val MAX_ID_LEN: Int = 256

    internal fun validOpaqueId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_ID_LEN) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() }) return null
        return trimmed
    }

    /**
     * The buttons of an alert. [actions] are those [PhoneAlertPresentation] allows for what is on screen. Of these stay
     * the ones [requestKind] takes: Approve and Deny for an approval, Reply for a question that takes words of one's own.
     * A bot reply without a request takes Reply unless its thread waits for a secret.
     */
    internal fun buildActions(
        context: Context,
        environmentId: String,
        threadId: String,
        requestId: String?,
        alertKind: String,
        actions: List<PhoneAlertAction>,
        notificationTag: String?,
        notificationId: Int = 0,
        event: String? = null,
        requestKind: NotificationRequestKind? = notificationRequestKind(context, environmentId, requestId),
    ): List<Notification.Action> {
        val env = validOpaqueId(environmentId) ?: return emptyList()
        val tid = validOpaqueId(threadId) ?: return emptyList()
        val req = requestId?.let(::validOpaqueId)
        val kind = alertKind.trim().lowercase()
        // The event is part of it, so the buttons of a newer alert do not take over an older one that is being answered.
        val keyBase = "${notificationTag ?: "$env/$tid"}/$kind/${event.orEmpty()}"
        return actions.mapNotNull { action ->
            val (name, suffix, label) = when (action) {
                PhoneAlertAction.REPLY -> Triple(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY, "reply", R.string.b33_notification_reply)
                PhoneAlertAction.APPROVE -> Triple(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE, "approve", R.string.b33_notification_approve)
                PhoneAlertAction.DENY -> Triple(NotificationReplyActionReceiver.ACTION_QUICK_DENY, "deny", R.string.b33_notification_deny)
            }
            val isReply = action == PhoneAlertAction.REPLY
            val takesIt = when {
                !isReply -> req != null && requestKind == NotificationRequestKind.APPROVAL
                // A request id that is there but unusable is an unknown request, not a chat message.
                requestId != null -> req != null && requestKind == NotificationRequestKind.QUESTION
                else -> kind == "bot_reply" && !threadAwaitsPrivateInput(notificationClient(context), env, tid)
            }
            if (!takesIt) return@mapNotNull null
            // Android writes the typed text into the reply intent, so only that one can change.
            val mutability = when {
                !isReply -> PendingIntent.FLAG_IMMUTABLE
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> PendingIntent.FLAG_MUTABLE
                else -> 0
            }
            val pending = PendingIntent.getBroadcast(
                context,
                notificationPendingIntentRequestCode("$keyBase:$suffix", tid, req),
                buildReceiverIntent(context, name, env, tid, req, requestKind.takeIf { req != null }, kind, notificationTag, notificationId, event),
                mutability or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val text = context.getString(label)
            val builder = Notification.Action.Builder(null, text, pending)
            if (isReply) {
                builder.addRemoteInput(RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).setLabel(text).build())
                    .setAllowGeneratedReplies(false)
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) builder.setAuthenticationRequired(true)
            builder.build()
        }
    }

    private fun buildReceiverIntent(
        context: Context,
        action: String,
        environmentId: String,
        threadId: String,
        requestId: String?,
        requestKind: NotificationRequestKind?,
        alertKind: String,
        notificationTag: String?,
        notificationId: Int,
        event: String?,
    ): Intent = Intent(action, null, context, NotificationReplyActionReceiver::class.java).apply {
        `package` = context.packageName
        putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, environmentId)
        putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, threadId)
        putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, alertKind)
        putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_ID, notificationId)
        requestId?.let { putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, it) }
        requestKind?.let { putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, it.wire) }
        notificationTag?.let { putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, it) }
        event?.let { putExtra(NotificationReplyActionReceiver.EXTRA_EVENT, it) }
    }
}

/**
 * Unexported `BroadcastReceiver` (`PAR-14`) handling Android notification `RemoteInput` direct
 * replies and Quick-Approve / Quick-Deny actions directly in the background without launching
 * `MainActivity`.
 */
class NotificationReplyActionReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action !in SUPPORTED_ACTIONS) return

        val envId = NotificationQuickActionBuilder.validOpaqueId(intent.getStringExtra(EXTRA_ENVIRONMENT_ID)) ?: return
        val threadId = NotificationQuickActionBuilder.validOpaqueId(intent.getStringExtra(EXTRA_THREAD_ID)) ?: return
        val rawRequestId = intent.getStringExtra(EXTRA_REQUEST_ID)
        val requestId = rawRequestId?.let(NotificationQuickActionBuilder::validOpaqueId)
        val alertKind = intent.getStringExtra(EXTRA_ALERT_KIND)?.trim()?.lowercase().orEmpty()
        val notificationTag = intent.getStringExtra(EXTRA_NOTIFICATION_TAG)?.takeIf { it.isNotBlank() }
        val notificationId = intent.getIntExtra(EXTRA_NOTIFICATION_ID, 0)
        val event = intent.getStringExtra(EXTRA_EVENT)

        val replyText: String? = if (action == ACTION_DIRECT_REPLY) {
            val rawReply = extractRemoteInputText(intent)
            sanitizeReplyText(rawReply) ?: return
        } else {
            if (requestId == null) return
            null
        }

        val client = notificationClient(context)
        // Also for a notification that an older version of the app left in the shade: it carries no kind, so its text goes nowhere.
        val requestKind = NotificationRequestKind.fromWire(intent.getStringExtra(EXTRA_REQUEST_KIND))
        // A request id that is there but unusable names a request nobody can check, so it is not a chat message either.
        if ((rawRequestId != null && requestId == null) || !takesAnswer(client, action, envId, threadId, requestId, requestKind, alertKind)) {
            postFailureRecoveryNotification(
                context, envId, threadId, requestId, notificationTag, notificationId, event, R.string.b33_notification_answer_in_app,
            )
            return
        }
        if (client == null) {
            postFailureRecoveryNotification(context, envId, threadId, requestId, notificationTag, notificationId, event)
            return
        }
        val rawThreadId = RustWave2WireAndFindAdapter.unwrapThreadId(threadId, envId)
        val scopedThreadId = HostScopedThreadId.format(envId, rawThreadId)

        val work: suspend () -> Unit = {
            var activeClient: GoatCoreClient = client
            val result = withTimeoutOrNull(DISPATCH_TIMEOUT_MS) {
                runCatching {
                    val live = client.awaitLiveCoreClient()
                    val resolved = if (client is CutoverGatedGoatCoreClient) {
                        live ?: client.awaitResolvedClient()
                            ?: return@withTimeoutOrNull CoreActionResult.Unavailable("Could not send response.")
                    } else {
                        client
                    }
                    activeClient = resolved
                    if (!takesAnswer(resolved, action, envId, threadId, requestId, requestKind, alertKind)) {
                        return@withTimeoutOrNull CoreActionResult.Rejected("Answer in app.")
                    }
                    val answer = suspend {
                        dispatchAction(
                            client = resolved,
                            action = action,
                            envId = envId,
                            rawThreadId = rawThreadId,
                            scopedThreadId = scopedThreadId,
                            requestId = requestId,
                            replyText = replyText,
                        )
                    }
                    live?.withConnectionForAnswer(envId, CONNECT_TIMEOUT_MS, answer) ?: answer()
                }.getOrElse { CoreActionResult.Unavailable("Could not send response.") }
            }
            if (result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline) {
                cancelHandledNotification(context, notificationTag, notificationId, event)
                val affectsNeedsYouBadge = alertKind == "needs_you" || requestId != null
                if (affectsNeedsYouBadge) {
                    val liveCount = activeClient.workspace.value.needsYouCount
                    val currentStored = NotificationBadgeSynchronizer.currentCount(context)
                    if (liveCount in 0 until currentStored) {
                        NotificationBadgeSynchronizer.sync(context, liveCount)
                    } else {
                        NotificationBadgeSynchronizer.decrement(context)
                    }
                }
            } else {
                // Clear SystemUI's RemoteInput spinner cleanly on rejection, timeout, or transport failure.
                postFailureRecoveryNotification(context, envId, rawThreadId, requestId, notificationTag, notificationId, event)
            }
        }

        if (runSynchronouslyForTests) {
            runBlocking { work() }
            return
        }

        val pendingResult = goAsync()
        receiverScope.launch {
            try {
                work()
            } finally {
                runCatching { pendingResult.finish() }
            }
        }
    }

    /** Whether the button fits the request, as the notification was made and as the inbox lists it now. */
    private fun takesAnswer(
        client: GoatCoreClient?, action: String, envId: String, threadId: String, requestId: String?, kind: NotificationRequestKind?, alertKind: String,
    ): Boolean {
        if (requestId == null) return action == ACTION_DIRECT_REPLY && alertKind == "bot_reply" && !threadAwaitsPrivateInput(client, envId, threadId)
        val needed = if (action == ACTION_DIRECT_REPLY) NotificationRequestKind.QUESTION else NotificationRequestKind.APPROVAL
        val listed = listedNotificationRequest(client, envId, requestId)
        return kind == needed && (listed == null || listed.notificationRequestKind() == needed)
    }

    private suspend fun dispatchAction(
        client: GoatCoreClient,
        action: String,
        envId: String,
        rawThreadId: String,
        scopedThreadId: String,
        requestId: String?,
        replyText: String?,
    ): CoreActionResult = when (action) {
        ACTION_QUICK_APPROVE, ACTION_QUICK_DENY -> {
            val approve = action == ACTION_QUICK_APPROVE
            val req = requestId ?: return CoreActionResult.Rejected("Missing requestId.")
            val inboxClient = client as? InboxQueueClient
            if (inboxClient != null) {
                val listedItemId = listedNotificationRequest(client, envId, req)?.id ?: req
                inboxClient.respondInboxApproval(
                    InboxRequestRef(itemId = listedItemId, requestId = req, threadId = rawThreadId, environmentId = envId, machineId = envId),
                    if (approve) "accept" else "decline",
                )
            } else {
                client.respondToInlineApproval(scopedThreadId, req, approve = approve)
            }
        }
        ACTION_DIRECT_REPLY -> {
            val cleanReply = replyText ?: return CoreActionResult.Rejected("Reply text is empty.")
            if (requestId != null) {
                // Only a question gets here, never a decision (takesAnswer).
                val question = listedNotificationRequest(client, envId, requestId)?.questions?.singleOrNull()
                client.answerQuestionInWords(scopedThreadId, requestId, cleanReply, question?.asAsked())
            } else {
                client.sendMessage(scopedThreadId, cleanReply)
            }
        }
        else -> CoreActionResult.Rejected("Unsupported notification action.")
    }

    private fun extractRemoteInputText(intent: Intent): String? {
        val frameworkBundle = RemoteInput.getResultsFromIntent(intent)
        val fromFramework = frameworkBundle?.getCharSequence(KEY_DIRECT_REPLY_TEXT)?.toString()
        if (!fromFramework.isNullOrEmpty()) return fromFramework
        val compatBundle = androidx.core.app.RemoteInput.getResultsFromIntent(intent)
        return compatBundle?.getCharSequence(KEY_DIRECT_REPLY_TEXT)?.toString()
    }

    private fun sanitizeReplyText(raw: String?): String? {
        if (raw.isNullOrEmpty()) return null
        val sb = StringBuilder(raw.length)
        for (ch in raw) {
            if (ch == '\u0000') continue
            if (ch.isISOControl() && ch != '\n' && ch != '\t' && ch != '\r') continue
            sb.append(ch)
        }
        val cleaned = sb.toString().replace("\r\n", "\n").replace('\r', '\n').trim()
        if (cleaned.isEmpty()) return null
        return cleaned.take(MAX_DIRECT_REPLY_CHARS)
    }

    private fun cancelHandledNotification(context: Context, tag: String?, id: Int, event: String?) {
        if (tag.isNullOrBlank() && id == 0) return
        runCatching {
            PhoneAlertGroups.cancelAnswered(context, tag, id, event)
        }
    }

    private fun postFailureRecoveryNotification(
        context: Context,
        envId: String,
        rawThreadId: String,
        requestId: String?,
        tag: String?,
        id: Int,
        event: String?,
        text: Int = R.string.b33_notification_failed,
    ) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (tag.isNullOrBlank() && id == 0) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            cancelHandledNotification(context, tag, id, event)
            return
        }
        val tapUri = Uri.parse("${BuildConfig.APP_SCHEME}://threads").buildUpon()
            .appendPath(envId)
            .appendPath(rawThreadId)
            .build()
        val tapIntent = Intent(Intent.ACTION_VIEW, tapUri, context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            .putExtra("environmentId", envId)
            .putExtra("threadId", rawThreadId)
            .apply { requestId?.let { putExtra("requestId", it) } }
        val tapPi = PendingIntent.getActivity(
            context,
            notificationPendingIntentRequestCode("${tag ?: "$envId/$rawThreadId"}:retry", rawThreadId, requestId),
            tapIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            PhoneAlertPoster.ensureNotificationChannels(context)
        }
        val failureText = context.getString(text)
        @Suppress("DEPRECATION")
        fun newBuilder(): Notification.Builder =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, PhoneAlertPoster.CHANNEL_NEEDS_YOU)
            } else {
                Notification.Builder(context)
            }.setSmallIcon(R.drawable.ic_goat_bots)
                .setContentTitle("GOAT")
                .setContentText(failureText)
        val notification = newBuilder()
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(newBuilder().build())
            .setContentIntent(tapPi)
            .setAutoCancel(true)
            .build()
        runCatching { if (tag == null) manager.notify(null, id, notification) else PhoneAlertGroups.postFailure(context, tag, id, event, notification) }
            .onFailure { cancelHandledNotification(context, tag, id, event) }
    }

    companion object {
        const val ACTION_DIRECT_REPLY: String = "si.goat.mobile.action.NOTIFICATION_DIRECT_REPLY"
        const val ACTION_QUICK_APPROVE: String = "si.goat.mobile.action.NOTIFICATION_QUICK_APPROVE"
        const val ACTION_QUICK_DENY: String = "si.goat.mobile.action.NOTIFICATION_QUICK_DENY"

        const val KEY_DIRECT_REPLY_TEXT: String = "goat_direct_reply_text"

        const val EXTRA_ENVIRONMENT_ID: String = "goat.extra.environment_id"
        const val EXTRA_THREAD_ID: String = "goat.extra.thread_id"
        const val EXTRA_REQUEST_ID: String = "goat.extra.request_id"
        const val EXTRA_REQUEST_KIND: String = "goat.extra.request_kind"
        const val EXTRA_NOTIFICATION_TAG: String = "goat.extra.notification_tag"
        const val EXTRA_NOTIFICATION_ID: String = "goat.extra.notification_id"
        const val EXTRA_ALERT_KIND: String = "goat.extra.alert_kind"
        const val EXTRA_EVENT: String = "goat.extra.event"

        private const val MAX_DIRECT_REPLY_CHARS: Int = 16_384
        private const val DISPATCH_TIMEOUT_MS: Long = 10_000L
        /** The part of it for a connection that is not open: the app closes it in the background (BackgroundSocketClose). */
        private const val CONNECT_TIMEOUT_MS: Long = 7_000L

        private val SUPPORTED_ACTIONS: Set<String> = setOf(
            ACTION_DIRECT_REPLY,
            ACTION_QUICK_APPROVE,
            ACTION_QUICK_DENY,
        )

        private val receiverScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        @Volatile
        internal var clientOverrideForTests: (() -> GoatCoreClient?)? = null

        @Volatile
        internal var runSynchronouslyForTests: Boolean = false

        internal fun clearTestOverrides() {
            clientOverrideForTests = null
            runSynchronouslyForTests = false
        }
    }
}
