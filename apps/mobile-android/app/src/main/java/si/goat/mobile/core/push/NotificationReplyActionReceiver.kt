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
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.core.auth.NotificationPrivacyMode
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
     * Builds inline notification actions for [alertKind]:
     * - an approval: `[Approve, Deny]`
     * - a question that takes words of one's own, or a bot reply without a request in a thread that waits for no secret: `[Reply (RemoteInput)]`
     * - everything else, a secret or an unknown request above all: empty list, so a tap opens the request in the app.
     */
    fun buildActions(
        context: Context,
        environmentId: String,
        threadId: String,
        requestId: String?,
        alertKind: String,
        notificationTag: String?,
        notificationId: Int = 0,
        requestKind: NotificationRequestKind? = notificationRequestKind(context, environmentId, requestId),
    ): List<Notification.Action> {
        val env = validOpaqueId(environmentId) ?: return emptyList()
        val tid = validOpaqueId(threadId) ?: return emptyList()
        val req = requestId?.let(::validOpaqueId)
        val kind = alertKind.trim().lowercase()
        if (kind != "needs_you" && kind != "bot_reply") return emptyList()

        val keyBase = "${notificationTag ?: "$env/$tid"}/$kind"
        val actions = ArrayList<Notification.Action>(2)
        // A request id that is there but unusable is an unknown request, not a chat message.
        val takesReply = if (requestId == null) kind == "bot_reply" && !threadAwaitsPrivateInput(notificationClient(context), env, tid) else req != null && requestKind == NotificationRequestKind.QUESTION
        if (takesReply) actions.add(replyAction(context, env, tid, req, kind, notificationTag, notificationId, keyBase))

        if (req != null && requestKind == NotificationRequestKind.APPROVAL) {
            for ((actionName, suffix, label) in listOf(
                Triple(NotificationReplyActionReceiver.ACTION_QUICK_APPROVE, "approve", R.string.b33_notification_approve),
                Triple(NotificationReplyActionReceiver.ACTION_QUICK_DENY, "deny", R.string.b33_notification_deny),
            )) {
                val intent = buildReceiverIntent(
                    context, actionName, env, tid, req, NotificationRequestKind.APPROVAL, kind, notificationTag, notificationId,
                )
                val pi = PendingIntent.getBroadcast(
                    context,
                    notificationPendingIntentRequestCode("$keyBase:$suffix", tid, req),
                    intent,
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                val builder = Notification.Action.Builder(null, context.getString(label), pi)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) builder.setAuthenticationRequired(true)
                actions.add(builder.build())
            }
        }

        return actions
    }

    private fun replyAction(
        context: Context, env: String, tid: String, req: String?, kind: String, notificationTag: String?, notificationId: Int, keyBase: String,
    ): Notification.Action {
        val replyIntent = buildReceiverIntent(
            context = context,
            action = NotificationReplyActionReceiver.ACTION_DIRECT_REPLY,
            environmentId = env,
            threadId = tid,
            requestId = req,
            requestKind = NotificationRequestKind.QUESTION.takeIf { req != null },
            alertKind = kind,
            notificationTag = notificationTag,
            notificationId = notificationId,
        )
        val label = context.getString(R.string.b33_notification_reply)
        val replyFlags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }
        val replyPendingIntent = PendingIntent.getBroadcast(
            context,
            notificationPendingIntentRequestCode("$keyBase:reply", tid, req),
            replyIntent,
            replyFlags,
        )
        val remoteInput = RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT)
            .setLabel(label)
            .build()
        val replyBuilder = Notification.Action.Builder(
            null,
            label,
            replyPendingIntent,
        ).addRemoteInput(remoteInput)
            .setAllowGeneratedReplies(false)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            replyBuilder.setAuthenticationRequired(true)
        }
        return replyBuilder.build()
    }

    /**
     * Posts a thread-ask/decision notification with the buttons its request takes ([buildActions]),
     * a lock-screen safe public version, and a synchronized launcher badge count.
     */
    fun postActionableAlert(
        context: Context,
        environmentId: String,
        threadId: String,
        requestId: String?,
        eventId: String,
        alertKind: String,
        title: String,
        body: String,
        privacy: NotificationPrivacyMode = NotificationPrivacyMode.SAFE_GENERIC,
        badgeCount: Int = 1,
        requestKind: NotificationRequestKind? = notificationRequestKind(context, environmentId, requestId),
    ): Boolean {
        val env = validOpaqueId(environmentId) ?: return false
        val tid = validOpaqueId(threadId) ?: return false
        val ev = validOpaqueId(eventId) ?: return false
        val req = requestId?.let(::validOpaqueId)
        val kind = alertKind.trim().lowercase()
        val (channel, genericRes) = when (kind) {
            "needs_you" -> PhoneAlertPoster.CHANNEL_NEEDS_YOU to R.string.notifications_generic_needs_attention
            "bot_reply" -> PhoneAlertPoster.CHANNEL_BOT_REPLIES to R.string.notifications_generic_bot_reply
            else -> PhoneAlertPoster.CHANNEL_TURN_UPDATES to R.string.notifications_generic_turn_finished
        }
        val manager = context.getSystemService(NotificationManager::class.java) ?: return false
        if (!manager.areNotificationsEnabled()) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return false
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            PhoneAlertPoster.ensureNotificationChannels(context)
            val configured = manager.getNotificationChannel(channel) ?: return false
            if (configured.importance == NotificationManager.IMPORTANCE_NONE) return false
        }

        val tag = "${Uri.encode(env)}/${Uri.encode(ev)}"
        val rawTid = RustWave2WireAndFindAdapter.unwrapThreadId(tid, env)
        val tapUri = Uri.parse("${BuildConfig.APP_SCHEME}://threads").buildUpon()
            .appendPath(env)
            .appendPath(rawTid)
            .appendQueryParameter("eventId", ev)
            .build()
        val tapIntent = Intent(Intent.ACTION_VIEW, tapUri, context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            .putExtra("environmentId", env)
            .putExtra("threadId", rawTid)
            .putExtra("kind", kind)
            .apply { req?.let { putExtra("requestId", it) } }
        val tapPi = PendingIntent.getActivity(
            context,
            notificationPendingIntentRequestCode(tag, rawTid, req),
            tapIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

        val genericText = context.getString(genericRes)
        @Suppress("DEPRECATION")
        fun newBuilder(): Notification.Builder =
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, channel)
            } else {
                Notification.Builder(context)
            }.setSmallIcon(R.drawable.ic_goat_bots)
                .setContentTitle("GOAT")
                .setContentText(genericText)

        val clampedBadge = NotificationBadgeSynchronizer.sync(context, badgeCount)
        val builder = newBuilder()
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(newBuilder().build())
            .setContentIntent(tapPi)
            .setAutoCancel(true)
            .setNumber(clampedBadge)
            .addExtras(
                Bundle().apply {
                    putString("goat.host", env)
                    putString("goat.thread", rawTid)
                    req?.let { putString("goat.request", it) }
                    putBoolean("goat.ask", kind == "needs_you")
                },
            )
        if (privacy == NotificationPrivacyMode.FULL) {
            builder.setContentTitle(title.ifBlank { "GOAT" })
            builder.setContentText(body)
        }
        val actions = buildActions(
            context = context,
            environmentId = env,
            threadId = rawTid,
            requestId = requestId,
            alertKind = kind,
            notificationTag = tag,
            notificationId = 0,
            requestKind = requestKind,
        )
        for (action in actions) {
            builder.addAction(action)
        }
        return try {
            manager.notify(tag, 0, builder.build())
            true
        } catch (_: SecurityException) {
            false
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
    ): Intent = Intent(action, null, context, NotificationReplyActionReceiver::class.java).apply {
        `package` = context.packageName
        putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, environmentId)
        putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, threadId)
        putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, alertKind)
        putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_ID, notificationId)
        requestId?.let { putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, it) }
        requestKind?.let { putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, it.wire) }
        notificationTag?.let { putExtra(NotificationReplyActionReceiver.EXTRA_NOTIFICATION_TAG, it) }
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
                context, envId, threadId, requestId, notificationTag, notificationId, R.string.b33_notification_answer_in_app,
            )
            return
        }
        if (client == null) {
            postFailureRecoveryNotification(context, envId, threadId, requestId, notificationTag, notificationId)
            return
        }
        val rawThreadId = RustWave2WireAndFindAdapter.unwrapThreadId(threadId, envId)
        val scopedThreadId = HostScopedThreadId.format(envId, rawThreadId)

        val work: suspend () -> Unit = {
            val result = withTimeoutOrNull(DISPATCH_TIMEOUT_MS) {
                runCatching {
                    dispatchAction(
                        client = client,
                        action = action,
                        envId = envId,
                        rawThreadId = rawThreadId,
                        scopedThreadId = scopedThreadId,
                        requestId = requestId,
                        replyText = replyText,
                    )
                }.getOrElse { CoreActionResult.Unavailable("Could not send response.") }
            }
            if (result == CoreActionResult.Accepted || result is CoreActionResult.QueuedOffline) {
                cancelHandledNotification(context, notificationTag, notificationId)
                val affectsNeedsYouBadge = alertKind == "needs_you" || requestId != null
                if (affectsNeedsYouBadge) {
                    val liveCount = client.workspace.value.needsYouCount
                    val currentStored = NotificationBadgeSynchronizer.currentCount(context)
                    if (liveCount in 0 until currentStored) {
                        NotificationBadgeSynchronizer.sync(context, liveCount)
                    } else {
                        NotificationBadgeSynchronizer.decrement(context)
                    }
                }
            } else {
                // Clear SystemUI's RemoteInput spinner cleanly on rejection, timeout, or transport failure.
                postFailureRecoveryNotification(context, envId, rawThreadId, requestId, notificationTag, notificationId)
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
                inboxClient.respondInboxApproval(
                    InboxRequestRef(itemId = req, requestId = req, threadId = rawThreadId, environmentId = envId, machineId = envId),
                    if (approve) "accept" else "decline",
                )
            } else {
                client.respondToInlineApproval(scopedThreadId, req, approve = approve)
            }
        }
        ACTION_DIRECT_REPLY -> {
            val cleanReply = replyText ?: return CoreActionResult.Rejected("Reply text is empty.")
            if (requestId != null) {
                client.answerInlineAsk(scopedThreadId, requestId, cleanReply)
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

    private fun cancelHandledNotification(context: Context, tag: String?, id: Int) {
        if (tag.isNullOrBlank() && id == 0) return
        runCatching {
            val manager = context.getSystemService(NotificationManager::class.java)
            manager?.cancel(tag, id)
        }
    }

    private fun postFailureRecoveryNotification(
        context: Context,
        envId: String,
        rawThreadId: String,
        requestId: String?,
        tag: String?,
        id: Int,
        text: Int = R.string.b33_notification_failed,
    ) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (tag.isNullOrBlank() && id == 0) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            runCatching { manager.cancel(tag, id) }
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
        runCatching { manager.notify(tag, id, notification) }
            .onFailure { runCatching { manager.cancel(tag, id) } }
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

        private const val MAX_DIRECT_REPLY_CHARS: Int = 16_384
        private const val DISPATCH_TIMEOUT_MS: Long = 10_000L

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
