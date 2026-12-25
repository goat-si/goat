package si.goat.mobile.core.push

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationChannelGroup
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import java.security.MessageDigest
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.app.MainActivity
import si.goat.mobile.R
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.RustWave2WireAndFindAdapter

/** Deterministic, non-zero per-notification requestCode preventing Android PendingIntent collisions. */
internal fun notificationPendingIntentRequestCode(
    key: String,
    threadId: String?,
    requestId: String?,
): Int {
    val digest = MessageDigest.getInstance("SHA-256")
        .digest("$key\u0000${threadId.orEmpty()}\u0000${requestId.orEmpty()}".toByteArray(Charsets.UTF_8))
    val raw = ((digest[0].toInt() and 0xFF) shl 24) or
        ((digest[1].toInt() and 0xFF) shl 16) or
        ((digest[2].toInt() and 0xFF) shl 8) or
        (digest[3].toInt() and 0xFF)
    val positive = raw and 0x7FFF_FFFF
    return if (positive == 0) 1 else positive
}

/** Local delivery for host-admitted alerts. Only opaque identifiers go into the explicit tap intent. */
internal class PhoneAlertPoster(
    private val context: Context,
    private val foreground: () -> Boolean = {
        ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
    },
    private val pushRegistered: () -> Boolean = { false },
    /** Whether a computer sends its own phone alerts (PHONE_ALERTS_CAPABILITY), already held to its alert settings. */
    private val sendsPhoneAlerts: (String) -> Boolean = { false },
    /** Set for an alert that came as a sealed push. */
    private val mark: SealedPushMark? = null,
    private val threadName: (String, String) -> String? = { _, _ -> null },
) {
    private val coordinator = RustDiagnosticsAndNotificationBridge.createNotificationCoordinator(coalesceWindowMs = 0L)
    private val seen = LinkedHashSet<String>()
    private var lastDismissFallbackSeq = 0L
    private fun safeCoordinatorId(raw: String): String =
        raw.replace('/', '_').replace('\\', '_').let { if (it == "." || it == "..") "id_$it" else it }.take(256)

    // Android retains delivered alerts across process death. Reconcile against the OS, independently
    // of the bounded event deduplication window. The private extras carry only opaque routing IDs.
    @Synchronized private fun dismiss(host: String, frame: JSONObject) {
        val thread = frame.id("threadId") ?: return
        val request = frame.id("requestId")
        val explicitSeq = if (frame.has("sequence") && !frame.isNull("sequence")) frame.optLong("sequence", 0L) else 0L
        val seq = if (explicitSeq > 0L) {
            lastDismissFallbackSeq = maxOf(lastDismissFallbackSeq, explicitSeq)
            explicitSeq
        } else {
            maxOf(System.currentTimeMillis(), lastDismissFallbackSeq + 1L).also { lastDismissFallbackSeq = it }
        }
        val reason = frame.optString("reason", "")
        val dismissAction = runCatching {
            coordinator.evaluateDismiss(
                RustDismissDirective(
                    eventId = safeCoordinatorId(frame.id("eventId") ?: "dismiss-$host-$thread-$reason-${request.orEmpty()}-$seq"),
                    environmentId = safeCoordinatorId(host),
                    threadId = safeCoordinatorId(thread),
                    requestId = request?.let(::safeCoordinatorId),
                    sequence = seq,
                    badgeCount = null,
                ),
            )
        }.getOrNull()
        if (dismissAction == RustNotificationActionKind.IGNORE) return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val last = frame.optInt("threadOpenAsks", -1) == 0
        for (active in manager.activeNotifications) {
            val data = active.notification.extras
            if (data.getString("goat.host") != host || data.getString("goat.thread") != thread) continue
            val ask = data.getBoolean("goat.ask")
            val remove = when (frame.opt("reason")) {
                "thread_read" -> !ask
                "request_resolved" -> ask && (last || (request != null && request == data.getString("goat.request")))
                else -> false
            }
            if (remove) manager.cancel(active.tag, active.id)
        }
    }

    private fun String.validId() = length in 1..256 && none { it.isWhitespace() || it.isISOControl() }
    private fun JSONObject.id(key: String) = (opt(key) as? String)?.takeIf { it.validId() }
    private fun JSONObject.sequence(key: String) =
        (opt(key) as? Number)?.takeIf { it is Int || it is Long }?.toLong()?.takeIf { it in 0..MAX_SAFE_INTEGER }

    fun onFrame(environmentId: String, raw: String, privacy: NotificationPrivacyMode) {
        if (!raw.contains("phone_alert") && !raw.contains("notification_dismissed")) return
        val frame = runCatching { JSONObject(raw) }.getOrNull() ?: return
        if (frame.opt("type") == "notification_dismissed") return dismiss(environmentId, frame)
        if (frame.opt("type") != "phone_alert") return
        val viaPush = frame.opt("viaPush") as? Boolean ?: return
        if (viaPush && pushRegistered()) return
        val thread = frame.id("threadId")
        // A thread id that is there but unusable is a broken frame, not an alert without a thread (RN phoneAlerts.ts:86).
        if (thread == null && frame.has("threadId") && !frame.isNull("threadId")) return
        val kind = frame.optString("kind").trim().lowercase()
        val hasNonThreadTarget = frame.id("botId") != null ||
            frame.id("requestId") != null ||
            frame.id("artifactId") != null ||
            (frame.opt("resolvedDeepLink") as? String)?.isNotBlank() == true ||
            (frame.opt("deepLink") as? String)?.isNotBlank() == true ||
            (frame.opt("url") as? String)?.isNotBlank() == true ||
            kind in NON_THREAD_ALERT_KINDS
        if (thread == null && !hasNonThreadTarget) return
        post(environmentId, frame, thread, kind, privacy, legacy = false)
    }

    /**
     * An attention frame of a subscribed bot feed: up to a page of events, oldest first (attentionFeed.ts:101-122).
     * A subscription without a cursor replays the host's history, so the newest sequence seen per machine is kept
     * across restarts, and it moves on even for events that post nothing (attention.ts:101-107).
     *
     * The feed carries every event whatever the computer's bot alert mode, quiet hours or presence say. So it only
     * alerts for computers that do not send phone alerts, as in RN (goatBotLocalAlerts.ts:117-162).
     */
    @Synchronized
    fun onAttention(environmentId: String, raw: String, privacy: NotificationPrivacyMode) {
        val frame = runCatching { JSONObject(raw) }.getOrNull() ?: return
        // GOAT 1 hosts send a bare event.
        val events = frame.optJSONArray("events") ?: return onAttentionEvent(environmentId, frame, privacy)
        val cursors = context.getSharedPreferences(ATTENTION_CURSORS, Context.MODE_PRIVATE)
        val seenUpTo = cursors.getLong(environmentId, -1L)
        val fresh = (0 until events.length()).mapNotNull(events::optJSONObject)
            .filter { event -> event.sequence("sequence")?.let { it > seenUpTo } ?: !event.has("sequence") }
        val newest = (fresh.mapNotNull { it.sequence("sequence") } + listOfNotNull(frame.optJSONObject("gap")?.sequence("to"))).maxOrNull()
        // Saved first, so a restart in between cannot announce the same events again.
        if (newest != null && newest > seenUpTo) cursors.edit().putLong(environmentId, newest).apply()
        if (sendsPhoneAlerts(environmentId)) return
        fresh.forEach { onAttentionEvent(environmentId, it, privacy) }
    }

    /** GOAT 2 sends `"threadId"` (legacy v1 sent `"taskId"`). Never forward the embedded request. */
    private fun onAttentionEvent(environmentId: String, event: JSONObject, privacy: NotificationPrivacyMode) {
        val kind = when (event.opt("kind")) {
            "finished" -> "turn_completed"
            "failed" -> "turn_failed"
            "sign_in", "approval", "question" -> "needs_you"
            else -> return
        }
        val threadOrTask = event.id("threadId") ?: event.id("taskId") ?: return
        if (event.id("botId") == null || event.opt("generation") !is Number) return
        val resolvedThread = event.optJSONObject("request")?.id("threadId") ?: threadOrTask
        post(environmentId, event, resolvedThread, kind, privacy, legacy = true)
    }

    @Synchronized
    private fun post(
        env: String, frame: JSONObject, thread: String?, kind: String, privacy: NotificationPrivacyMode, legacy: Boolean,
    ) {
        if (!PhoneAlertPreferences(context).enabled || !env.validId() || foreground()) return
        val event = frame.id("eventId") ?: return
        val key = Uri.encode(env) + "/" + Uri.encode(event)
        if (key in seen) return
        val (channel, resource, category) = when (kind) {
            "bot_reply" -> Triple(CHANNEL_BOT_REPLIES, R.string.notifications_generic_bot_reply, RustNotificationCategory.BOT_REPLY)
            "needs_you", "decision", "handoff" -> Triple(CHANNEL_NEEDS_YOU, R.string.notifications_generic_needs_attention, RustNotificationCategory.NEEDS_APPROVAL)
            "turn_completed", "pr", "pull_request", "pull-request", "artifact" -> Triple(CHANNEL_TURN_UPDATES, R.string.notifications_generic_turn_finished, RustNotificationCategory.TURN_COMPLETED)
            "turn_failed" -> Triple(CHANNEL_TURN_UPDATES, R.string.notifications_generic_turn_failed, RustNotificationCategory.TURN_FAILED)
            else -> return
        }
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (!manager.areNotificationsEnabled()) return
        // The FCM service posts through its own poster, so an alert it already shows is only known to the tray.
        if (manager.activeNotifications.any { it.tag == key }) return markSeen(key)
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val generic = context.getString(resource)
        if (Build.VERSION.SDK_INT >= 26) {
            ensureNotificationChannels(context)
            val configuredChannel = manager.getNotificationChannel(channel) ?: return
            if (configuredChannel.importance == NotificationManager.IMPORTANCE_NONE) return
        }
        val bot = frame.id("botId")
        val request = frame.id("requestId") ?: if (legacy) frame.optJSONObject("request")?.id("requestId") else null
        val artifactId = frame.id("artifactId")
        val projectId = frame.id("projectId")
        val repository = (frame.opt("repository") as? String)?.trim()?.takeIf { it.isNotEmpty() && !it.contains("..") && it.none(Char::isISOControl) }
        val prNumber = (frame.opt("prNumber") as? String)?.trim()?.takeIf { it.toIntOrNull()?.let { n -> n > 0 } == true }
        val scheme = BuildConfig.APP_SCHEME
        val syntheticEnv = frame.optBoolean("syntheticEnv", false)
        val realEnv = if (syntheticEnv) null else env
        val normalizedThreadId = thread?.let { RustWave2WireAndFindAdapter.unwrapThreadId(it, realEnv ?: env) }
        val preResolved = (frame.opt("resolvedDeepLink") as? String)?.let(GoatDeepLink::validateNotificationExplicitUrl)
        val uri = when {
            preResolved != null -> Uri.parse(preResolved).buildUpon().appendQueryParameter("eventId", event).build()
            // A GOAT 1 event names only a task, which is no chat. Any other names the thread that has to be opened.
            (normalizedThreadId == null || legacy && frame.id("threadId") == null) && bot != null && kind !in setOf("artifact", "pr", "pull_request", "pull-request") ->
                Uri.parse("$scheme://bot").buildUpon()
                    .appendQueryParameter("botId", bot)
                    .apply { realEnv?.let { appendQueryParameter("rosterEnvironmentId", it) } }
                    .appendQueryParameter("eventId", event)
                    .build()
            else -> {
                val framePayload = buildMap {
                    realEnv?.let { put("environmentId", it) }
                    put("kind", kind)
                    thread?.let { put("threadId", it) }
                    bot?.let { put("botId", it) }
                    request?.let { put("requestId", it) }
                    artifactId?.let { put("artifactId", it) }
                    projectId?.let { put("projectId", it) }
                    repository?.let { put("repository", it) }
                    prNumber?.let { put("prNumber", it) }
                    (frame.opt("version") as? String)?.trim()?.takeIf { it.isNotEmpty() }?.let { put("version", it) }
                    (frame.opt("machineLabel") as? String)?.trim()?.takeIf { it.isNotEmpty() }?.let { put("machineLabel", it) }
                    (frame.opt("url") as? String)?.trim()?.takeIf { it.isNotEmpty() }?.let { put("url", it) }
                    (frame.opt("deepLink") as? String)?.trim()?.takeIf { it.isNotEmpty() }?.let { put("deepLink", it) }
                }
                val routed = GoatDeepLink.buildNotificationDeepLinkUrl(framePayload) ?: return
                Uri.parse(routed).buildUpon().appendQueryParameter("eventId", event).build()
            }
        }
        val rustPrivacy = if (privacy == NotificationPrivacyMode.FULL) RustNotificationPrivacyMode.FULL_PREVIEW else RustNotificationPrivacyMode.SAFE_GENERIC
        val decision = runCatching {
            coordinator.evaluateIncoming(
                RustIncomingNotification(
                    eventId = safeCoordinatorId(event),
                    source = RustNotificationSource.LOCAL_SOCKET,
                    category = category,
                    environmentId = safeCoordinatorId(env),
                    threadId = normalizedThreadId?.let(::safeCoordinatorId),
                    botId = bot?.let(::safeCoordinatorId),
                    requestId = request?.let(::safeCoordinatorId),
                    rawTitle = null,
                    rawSubtitle = null,
                    rawBody = frame.opt("preview") as? String,
                    badgeCount = null,
                ),
                rustPrivacy,
                System.currentTimeMillis(),
            )
        }.getOrNull()
        if (decision != null && decision.action != RustNotificationActionKind.DISPLAY) return
        val intent = Intent(Intent.ACTION_VIEW, uri, context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        intent.putExtra("environmentId", env).putExtra("kind", if (legacy) "goat-bot-attention" else kind)
        thread?.let { intent.putExtra("threadId", it) }
        bot?.let { intent.putExtra("botId", it) }
        request?.let { intent.putExtra("requestId", it) }
        artifactId?.let { intent.putExtra("artifactId", it) }
        projectId?.let { intent.putExtra("projectId", it) }
        repository?.let { intent.putExtra("repository", it) }
        prNumber?.let { intent.putExtra("prNumber", it) }
        if (legacy) {
            (frame.id("taskId") ?: frame.id("threadId"))?.let { intent.putExtra("taskId", it) }
            intent.putExtra("generation", frame.optLong("generation"))
        }
        val requestCode = notificationPendingIntentRequestCode(key, thread ?: bot ?: artifactId ?: kind, request)
        val tap = PendingIntent.getActivity(context, requestCode, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        fun builder(): Notification.Builder {
            val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, channel) else Notification.Builder(context)
            return b.setSmallIcon(R.drawable.ic_goat_bots).setContentTitle("GOAT").setContentText(generic)
        }
        val notification = builder().setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(builder().build())
            .setContentIntent(tap).setAutoCancel(true)
            .addExtras(android.os.Bundle().apply {
                putString("goat.host", env)
                putString("goat.thread", thread)
                putString("goat.request", request)
                putBoolean("goat.ask", kind in setOf("needs_you", "decision", "handoff"))
                mark?.putInto(this)
            })
        if (privacy == NotificationPrivacyMode.FULL) {
            val name = if (legacy) frame.opt("botName") as? String else thread?.let { threadName(env, it) }
            val headingKind = if (kind == "decision" || kind == "handoff") "needs_you" else kind
            notification.setContentTitle(alertHeading(context.resources.configuration.locales[0].language, headingKind,
                name, if (legacy) frame.optString("kind") else null))
            notification.setContentText(if (legacy) "" else alertPreviewLine(frame.opt("preview") as? String).orEmpty())
        }
        if (normalizedThreadId != null) {
            // Only "approval" says what the request is. "question" also covers decisions and kinds newer than this app (alerts.rs, found).
            val isApproval = legacy && frame.opt("kind") == "approval" && frame.optJSONObject("request")?.opt("kind") == "runtime"
            for (action in NotificationQuickActionBuilder.buildActions(
                context = context,
                environmentId = env,
                threadId = normalizedThreadId,
                // An id that is there but unusable still says that this is about a request.
                requestId = request ?: frame.opt("requestId")?.takeIf { it != JSONObject.NULL }?.toString(),
                alertKind = kind,
                notificationTag = key,
                notificationId = 0,
                requestKind = notificationRequestKind(context, env, request, NotificationRequestKind.APPROVAL.takeIf { isApproval }),
            )) {
                notification.addAction(action)
            }
        }
        try {
            manager.notify(key, 0, notification.build())
            markSeen(key)
        } catch (_: SecurityException) {
            // Permission can be revoked between check and notify.
        }
    }

    private fun markSeen(key: String) {
        seen.add(key)
        if (seen.size > 256) seen.remove(seen.first())
    }

    companion object {
        /** crates/goat2-contracts/src/notifications.rs:202 */
        const val PHONE_ALERTS_CAPABILITY: String = "phone_alerts/1"
        private const val ATTENTION_CURSORS = "goat_attention_cursors"
        private const val MAX_SAFE_INTEGER = 9_007_199_254_740_991L
        private val NON_THREAD_ALERT_KINDS = setOf("bot_reply", "needs_you", "decision", "handoff", "pr", "pull_request", "pull-request", "artifact")
        const val GROUP_BOTS: String = "goat_bots"
        const val CHANNEL_NEEDS_YOU: String = "needs_you"
        const val CHANNEL_BOT_REPLIES: String = "bot_replies"
        const val CHANNEL_TURN_UPDATES: String = "turn_updates"

        /**
         * Creates RN-parity Android notification channel group (`goat_bots`) and channels with
         * descriptions and vibration patterns (`S4-07`, `pushChannels.ts:8-102`).
         */
        fun ensureNotificationChannels(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            manager.createNotificationChannelGroup(NotificationChannelGroup(GROUP_BOTS, "GOAT Bots"))

            val needsYou = NotificationChannel(
                CHANNEL_NEEDS_YOU,
                context.getString(R.string.notifications_generic_needs_attention),
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "Approvals, questions, and decisions waiting for your response."
                enableVibration(true)
                vibrationPattern = longArrayOf(0L, 180L, 90L, 180L)
            }
            val botReplies = NotificationChannel(
                CHANNEL_BOT_REPLIES,
                context.getString(R.string.notifications_generic_bot_reply),
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                group = GROUP_BOTS
                description = "Replies and check-ins from GOAT Bots."
                enableVibration(true)
                vibrationPattern = longArrayOf(0L, 120L)
            }
            val turnUpdates = NotificationChannel(
                CHANNEL_TURN_UPDATES,
                context.getString(R.string.notifications_title),
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = "Completed and failed thread run updates."
                enableVibration(true)
                vibrationPattern = longArrayOf(0L, 100L)
            }
            manager.createNotificationChannels(listOf(needsYou, botReplies, turnUpdates))
        }

        /** Cancels active OS notifications matching a silent FCM `kind: "dismiss"` payload. */
        fun dismissFromPushData(context: Context, data: Map<String, String>) {
            val payload = GoatDeepLink.flattenNotificationPayload(data)
            val host = listOf("environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id")
                .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                .orEmpty()
            val thread = listOf("threadId", "thread_id", "taskId", "task_id")
                .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                .orEmpty()
            if (host.isEmpty() || thread.isEmpty()) return
            val requestId = listOf("requestId", "request_id")
                .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
            val frame = JSONObject()
                .put("type", "notification_dismissed")
                .put("threadId", thread)
                .put("reason", payload["reason"]?.trim().orEmpty().ifEmpty { "thread_read" })
                .apply {
                    requestId?.let { put("requestId", it) }
                    payload["threadOpenAsks"]?.toIntOrNull()?.let { put("threadOpenAsks", it) }
                    payload["sequence"]?.toLongOrNull()?.let { put("sequence", it) }
                }
            PhoneAlertPoster(context = context.applicationContext, foreground = { true })
                .onFrame(host, frame.toString(), NotificationPrivacyMode.SAFE_GENERIC)
        }
    }
}
