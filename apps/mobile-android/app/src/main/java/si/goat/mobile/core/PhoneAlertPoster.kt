package si.goat.mobile.core

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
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
import si.goat.mobile.MainActivity
import si.goat.mobile.R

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
    private val threadName: (String, String) -> String? = { _, _ -> null },
) {
    private val seen = LinkedHashSet<String>()
    // Android retains delivered alerts across process death. Reconcile against the OS, independently
    // of the bounded event deduplication window. The private extras carry only opaque routing IDs.
    @Synchronized private fun dismiss(host: String, frame: JSONObject) {
        val thread = frame.id("threadId") ?: return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val request = frame.id("requestId")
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

    fun onFrame(environmentId: String, raw: String, privacy: NotificationPrivacyMode) {
        if (!raw.contains("phone_alert") && !raw.contains("notification_dismissed")) return
        val frame = runCatching { JSONObject(raw) }.getOrNull() ?: return
        if (frame.opt("type") == "notification_dismissed") return dismiss(environmentId, frame)
        if (frame.opt("type") != "phone_alert") return
        val viaPush = frame.opt("viaPush") as? Boolean ?: return
        if (viaPush && pushRegistered()) return
        val thread = frame.id("threadId") ?: return
        post(environmentId, frame, thread, frame.optString("kind"), privacy, legacy = false)
    }

    /** Legacy attention is supplied by a subscribed bot feed. Never forward the embedded request. */
    fun onAttention(environmentId: String, raw: String, privacy: NotificationPrivacyMode) {
        val event = runCatching { JSONObject(raw) }.getOrNull() ?: return
        val kind = when (event.opt("kind")) {
            "finished" -> "turn_completed"
            "failed" -> "turn_failed"
            "sign_in", "approval", "question" -> "needs_you"
            else -> return
        }
        if (event.id("botId") == null || event.id("taskId") == null || event.opt("generation") !is Number) return
        post(environmentId, event, event.optJSONObject("request")?.id("threadId"), kind, privacy, legacy = true)
    }

    @Synchronized
    private fun post(
        env: String, frame: JSONObject, thread: String?, kind: String, privacy: NotificationPrivacyMode, legacy: Boolean,
    ) {
        if (!PhoneAlertPreferences(context).enabled || !env.validId() || foreground()) return
        val event = frame.id("eventId") ?: return
        val key = Uri.encode(env) + "/" + Uri.encode(event)
        if (key in seen) return
        val (channel, resource) = when (kind) {
            "bot_reply" -> "bot_replies" to R.string.notifications_generic_bot_reply
            "needs_you" -> "needs_you" to R.string.notifications_generic_needs_attention
            "turn_completed" -> "turn_updates" to R.string.notifications_generic_turn_finished
            "turn_failed" -> "turn_updates" to R.string.notifications_generic_turn_failed
            else -> return
        }
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (!manager.areNotificationsEnabled()) return
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val generic = context.getString(resource)
        if (Build.VERSION.SDK_INT >= 26) {
            val importance = if (channel == "needs_you") NotificationManager.IMPORTANCE_HIGH else NotificationManager.IMPORTANCE_DEFAULT
            val name = if (channel == "turn_updates") context.getString(R.string.notifications_title) else generic
            manager.createNotificationChannel(NotificationChannel(channel, name, importance))
            val configuredChannel = manager.getNotificationChannel(channel) ?: return
            if (configuredChannel.importance == NotificationManager.IMPORTANCE_NONE) return
        }
        val bot = frame.id("botId")
        val uri = if (legacy && bot != null) {
            Uri.parse("goat2://bot").buildUpon().appendQueryParameter("botId", bot).appendQueryParameter("rosterEnvironmentId", env)
        } else {
            Uri.parse("goat2://threads").buildUpon().appendPath(env).appendPath(HostScopedThreadId(env, thread ?: return).compositeId)
        }.appendQueryParameter("eventId", event).build()
        val intent = Intent(Intent.ACTION_VIEW, uri, context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        intent.putExtra("environmentId", env).putExtra("kind", if (legacy) "goat-bot-attention" else kind)
        thread?.let { intent.putExtra("threadId", it) }
        bot?.let { intent.putExtra("botId", it) }
        val request = frame.id("requestId") ?: if (legacy) frame.optJSONObject("request")?.id("requestId") else null
        request?.let { intent.putExtra("requestId", it) }
        if (legacy) {
            intent.putExtra("taskId", frame.id("taskId"))
            intent.putExtra("generation", frame.optLong("generation"))
        }
        val requestCode = notificationPendingIntentRequestCode(key, thread, request)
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
                putBoolean("goat.ask", kind == "needs_you")
            })
        if (privacy == NotificationPrivacyMode.FULL) {
            val name = if (legacy) frame.opt("botName") as? String else thread?.let { threadName(env, it) }
            notification.setContentTitle(alertHeading(context.resources.configuration.locales[0].language, kind,
                name, if (legacy) frame.optString("kind") else null))
            notification.setContentText(if (legacy) "" else alertPreviewLine(frame.opt("preview") as? String).orEmpty())
        }
        try {
            manager.notify(key, 0, notification.build())
            seen.add(key)
            if (seen.size > 256) seen.remove(seen.first())
        } catch (_: SecurityException) {
            // Permission can be revoked between check and notify.
        }
    }
}
