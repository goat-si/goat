package si.goat.mobile.core.push

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import si.goat.mobile.R
import si.goat.mobile.app.MainActivity

/** What a sealed push does to the notification shade, besides the alerts [PhoneAlertPoster] posts. */
internal object SealedPushNotifications {
    private const val SEAL_TOKEN = "goat.seal"

    /** The fallback: no thread, no kind, nothing to open but the app. */
    fun postNeutral(context: Context, collapseToken: String?) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (!PhoneAlertPreferences(context).enabled || !manager.areNotificationsEnabled()) return
        PhoneAlertPoster.ensureNotificationChannels(context)
        val tag = "goat.sealed/" + (collapseToken ?: "unknown")
        val tap = PendingIntent.getActivity(
            context,
            notificationPendingIntentRequestCode(tag, null, null),
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        // It may be an ask, so it rings like one.
        @Suppress("DEPRECATION")
        val builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, PhoneAlertPoster.CHANNEL_NEEDS_YOU) else Notification.Builder(context)
        val notification = builder.setSmallIcon(R.drawable.ic_goat_bots)
            .setContentTitle("GOAT")
            .setContentText(context.getString(R.string.notifications_generic_sealed))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .addExtras(Bundle().apply { putString(SEAL_TOKEN, collapseToken) })
            .build()
        try {
            manager.notify(tag, 0, notification)
        } catch (_: SecurityException) {
            // The permission was taken back.
        }
    }

    /** Cancels what a clear covers, however it was delivered: sealed, readable or over the socket. */
    fun clear(context: Context, cleared: SealedPushPayload, collapseToken: String) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        for (active in manager.activeNotifications) {
            val extras = active.notification.extras
            val host = extras.getString("goat.host")
            val thread = extras.getString("goat.thread")
            val covered = if (host != null && thread != null) {
                SealedPushKeys.clearCovers(cleared.structuralKey, SealedPushKeys.of(host, thread, extras.getString("goat.request")))
            } else {
                extras.getString(SEAL_TOKEN) == collapseToken
            }
            if (covered) manager.cancel(active.tag, active.id)
        }
    }
}
