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
import org.json.JSONObject
import si.goat.mobile.MainActivity
import si.goat.mobile.R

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
    private data class Posted(val host: String, val thread: String, val ask: Boolean, val request: String?)
    private val posted = mutableMapOf<String, Posted>()

    @Synchronized private fun dismiss(host: String, frame: JSONObject) {
        val thread = frame.id("threadId") ?: return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val request = frame.id("requestId")
        val last = frame.optInt("threadOpenAsks", -1) == 0
        posted.entries.removeAll { (key, row) ->
            val remove = host == row.host && thread == row.thread && when (frame.opt("reason")) {
                "thread_read" -> !row.ask
                "request_resolved" -> row.ask && (last || (request != null && request == row.request))
                else -> false
            }
            if (remove) manager.cancel(key, 0)
            remove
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
        if (HostScopedThreadId.DELIMITER in thread || HostScopedThreadId.DELIMITER in environmentId) return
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
            Uri.parse("goat2://threads").buildUpon().appendPath(env).appendPath(HostScopedThreadId.format(env, thread ?: return))
        }.appendQueryParameter("eventId", event).build()
        val intent = Intent(Intent.ACTION_VIEW, uri, context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        intent.putExtra("environmentId", env).putExtra("kind", if (legacy) "goat-bot-attention" else kind)
        thread?.let { intent.putExtra("threadId", it) }
        bot?.let { intent.putExtra("botId", it) }
        (frame.id("requestId") ?: frame.optJSONObject("request")?.id("requestId"))?.let { intent.putExtra("requestId", it) }
        if (legacy) {
            intent.putExtra("taskId", frame.id("taskId"))
            intent.putExtra("generation", frame.optLong("generation"))
        }
        val tap = PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        fun builder(): Notification.Builder {
            val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, channel) else Notification.Builder(context)
            return b.setSmallIcon(R.drawable.ic_goat_bots).setContentTitle("GOAT").setContentText(generic)
        }
        val notification = builder().setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(builder().build())
            .setContentIntent(tap).setAutoCancel(true)
        if (privacy == NotificationPrivacyMode.FULL) {
            val name = thread?.let { threadName(env, it) }?.trim()?.replace(Regex("\\s+"), " ")?.take(36)
            notification.setContentTitle(if (name.isNullOrEmpty()) generic else "$name · $generic")
            notification.setContentText(if (legacy) "" else alertPreviewLine(frame.opt("preview") as? String).orEmpty())
        }
        try {
            manager.notify(key, 0, notification.build())
            if (thread != null) posted[key] = Posted(env, thread, kind == "needs_you", frame.id("requestId"))
            seen.add(key)
            if (seen.size > 256) {
                val oldest = seen.first()
                seen.remove(oldest)
                posted.remove(oldest)
            }
        } catch (_: SecurityException) {
            // Permission can be revoked between check and notify.
        }
    }
}
