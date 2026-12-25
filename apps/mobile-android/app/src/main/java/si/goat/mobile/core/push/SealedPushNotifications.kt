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

/** An alert's place among the pushes of one key, kept on its notification. */
internal data class SealedPushMark(val kid: String?, val sequence: Long?, val collapseToken: String?) {
    fun putInto(extras: Bundle) {
        extras.putString(KID, kid)
        extras.putLong(SEQUENCE, sequence ?: 0)
        extras.putString(TOKEN, collapseToken)
    }

    companion object {
        private const val KID = "goat.seal.kid"
        private const val SEQUENCE = "goat.seal.seq"
        private const val TOKEN = "goat.seal"

        fun of(data: Map<String, String>) = SealedPushMark(data["goat_seal_kid"], data["goat_seal_seq"]?.toLongOrNull(), data["goat_seal_c"])

        fun from(extras: Bundle) = SealedPushMark(extras.getString(KID), extras.getLong(SEQUENCE).takeIf { it > 0 }, extras.getString(TOKEN))
    }
}

/** What a sealed push does to the notification shade, besides the alerts [PhoneAlertPoster] posts. */
internal object SealedPushNotifications {
    /** The fallback: no thread, no kind, nothing to open but the app. */
    fun postNeutral(context: Context, mark: SealedPushMark) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (!PhoneAlertPreferences(context).enabled || !manager.areNotificationsEnabled()) return
        PhoneAlertPoster.ensureNotificationChannels(context)
        val tag = "goat.sealed/" + (mark.collapseToken ?: "unknown")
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
            .setContentText(context.phoneAlertWord("hidden_unopened"))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .addExtras(Bundle().apply(mark::putInto))
            .build()
        try {
            manager.notify(tag, 0, notification)
        } catch (_: SecurityException) {
            // The permission was taken back.
        }
    }

    /**
     * Cancels what a clear covers, however it was delivered: sealed, readable or over the socket. A clear can arrive
     * after an alert that was sent later, and leaves that one alone. Alerts name the computer by the id this phone keeps it
     * under ([pairedAs]) or by its own; the payload has its own.
     */
    fun clear(context: Context, cleared: SealedPushPayload, clear: SealedPushMark, pairedAs: String) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        for (active in manager.activeNotifications) {
            val extras = active.notification.extras
            val host = extras.getString("goat.host")?.let { if (it == pairedAs) cleared.environmentId else it }
            val thread = extras.getString("goat.thread")
            val alert = SealedPushMark.from(extras)
            val covered = if (host != null && thread != null) {
                SealedPushKeys.clearCovers(cleared.structuralKey, SealedPushKeys.of(host, thread, extras.getString("goat.request")))
            } else {
                alert.collapseToken != null && alert.collapseToken == clear.collapseToken
            }
            val later = if (alert.kid == clear.kid && alert.sequence != null && clear.sequence != null) {
                alert.sequence > clear.sequence
            } else {
                active.notification.`when` > cleared.tsMs
            }
            if (covered && !later) manager.cancel(active.tag, active.id)
        }
        PhoneAlertGroups.refresh(context)
    }
}
