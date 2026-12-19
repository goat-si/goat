package si.goat.mobile.core

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import org.json.JSONObject
import si.goat.mobile.R

/** Posts only host-admitted socket alerts. Notification metadata never contains conversation content. */
internal class PhoneAlertPoster(private val context: Context) {
    private val seen = LinkedHashSet<String>()

    @Synchronized
    fun onFrame(environmentId: String, raw: String, privacy: NotificationPrivacyMode) {
        val frame = runCatching { JSONObject(raw) }.getOrNull() ?: return
        if (frame.optString("type") != "phone_alert") return
        val eventId = frame.optString("eventId")
        val threadId = frame.optString("threadId")
        fun validId(value: String) = value.isNotEmpty() && value.length <= 256 && value.none { it.isWhitespace() }
        if (!validId(eventId) || !validId(threadId) || frame.opt("viaPush") !is Boolean) return
        val body = when (frame.optString("kind")) {
            "bot_reply" -> R.string.notifications_generic_bot_reply
            "needs_you" -> R.string.notifications_generic_needs_attention
            "turn_completed" -> R.string.notifications_generic_turn_finished
            "turn_failed" -> R.string.notifications_generic_turn_failed
            else -> return
        }
        if (ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) return
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (!manager.areNotificationsEnabled()) return
        if (Build.VERSION.SDK_INT >= 33 && ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val key = "$environmentId\u0000$eventId"
        if (!seen.add(key)) return
        if (seen.size > 256) seen.remove(seen.first())
        val channel = "goat_local_alerts"
        if (Build.VERSION.SDK_INT >= 26) {
            manager.createNotificationChannel(NotificationChannel(channel, "GOAT", NotificationManager.IMPORTANCE_DEFAULT))
        }
        fun builder(): Notification.Builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, channel) else Notification.Builder(context)
        val generic = builder().setSmallIcon(R.mipmap.ic_launcher).setContentTitle("GOAT")
            .setContentText(context.getString(body)).build()
        val preview = if (privacy == NotificationPrivacyMode.FULL) alertPreviewLine(frame.optString("preview", "")) else null
        val notification = builder().setSmallIcon(R.mipmap.ic_launcher).setContentTitle("GOAT")
            .setContentText(preview ?: context.getString(body))
            .setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(generic).setAutoCancel(true).build()
        manager.notify(key.hashCode(), notification)
    }
}
