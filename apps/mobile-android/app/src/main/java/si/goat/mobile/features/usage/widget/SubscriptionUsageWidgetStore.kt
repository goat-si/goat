package si.goat.mobile.features.usage.widget

import android.app.AlarmManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences

const val WIDGET_PREFS_NAME: String = "si.goat.mobile.subscription_usage_widget"
const val ACTION_SUBSCRIPTION_USAGE_WIDGET_EXPIRE: String =
    "si.goat.mobile.action.SUBSCRIPTION_USAGE_WIDGET_EXPIRE"

private const val KEY_SNAPSHOT_JSON = "snapshot_json"
private const val KEY_EXPIRY_DEADLINES = "expiry_deadlines"
private const val EXPIRY_ALARM_REQUEST_CODE = 0x5653

/**
 * Local SharedPreferences + AlarmManager store backing the Android home-screen Subscription Usage
 * widget. Keeps snapshot JSON and sorted expiry deadlines in app-private storage and schedules
 * non-wakeup [AlarmManager.RTC] refreshes only while at least one widget instance is installed.
 */
object SubscriptionUsageWidgetStore {

    fun loadSnapshot(context: Context): SubscriptionUsageWidgetSnapshot? {
        val raw = prefs(context).getString(KEY_SNAPSHOT_JSON, null) ?: return null
        return SubscriptionUsageWidgetSnapshot.fromJson(raw)
    }

    fun saveSnapshot(
        context: Context,
        snapshot: SubscriptionUsageWidgetSnapshot,
        expiryDeadlines: List<Long> = extractDeadlines(snapshot),
    ) {
        val sanitized = snapshot.copy(url = sanitizeWidgetDeepLink(snapshot.url))
        val sortedDeadlines = expiryDeadlines.filter { it > 0L }.distinct().sorted()
        prefs(context).edit()
            .putString(KEY_SNAPSHOT_JSON, sanitized.toJson())
            .putString(KEY_EXPIRY_DEADLINES, encodeDeadlines(sortedDeadlines))
            .apply()
    }

    fun loadExpiryDeadlines(context: Context): List<Long> {
        val raw = prefs(context).getString(KEY_EXPIRY_DEADLINES, null)
        if (!raw.isNullOrBlank()) {
            return decodeDeadlines(raw)
        }
        val snapshot = loadSnapshot(context) ?: return emptyList()
        return extractDeadlines(snapshot)
    }

    fun hasInstalledWidgets(context: Context): Boolean {
        val manager = runCatching { AppWidgetManager.getInstance(context) }.getOrNull() ?: return false
        val component = ComponentName(context, SubscriptionUsageWidgetProvider::class.java)
        val ids = runCatching { manager.getAppWidgetIds(component) }.getOrNull() ?: return false
        return ids.isNotEmpty()
    }

    fun publishSnapshot(
        context: Context,
        snapshot: SubscriptionUsageWidgetSnapshot,
        nowEpochMs: Long = System.currentTimeMillis(),
    ) {
        val sanitized = snapshot.copy(url = sanitizeWidgetDeepLink(snapshot.url))
        val futureDeadlines = extractDeadlines(sanitized).filter { it > nowEpochMs }
        saveSnapshot(context, sanitized, futureDeadlines)

        if (hasInstalledWidgets(context) && futureDeadlines.isNotEmpty()) {
            scheduleEarliestExpiry(context, futureDeadlines.first())
        } else {
            cancelScheduledExpiry(context)
        }

        SubscriptionUsageWidgetProvider.requestUpdate(context, nowEpochMs)
    }

    fun rescheduleRemainingExpiries(
        context: Context,
        nowEpochMs: Long = System.currentTimeMillis(),
    ): Long? {
        val remaining = loadExpiryDeadlines(context)
            .filter { it > nowEpochMs }
            .distinct()
            .sorted()
        prefs(context).edit()
            .putString(KEY_EXPIRY_DEADLINES, encodeDeadlines(remaining))
            .apply()

        if (!hasInstalledWidgets(context) || remaining.isEmpty()) {
            cancelScheduledExpiry(context)
            return null
        }

        val nextDeadline = remaining.first()
        scheduleEarliestExpiry(context, nextDeadline)
        return nextDeadline
    }

    fun cancelScheduledExpiry(context: Context) {
        val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val existing = expiryPendingIntent(context, create = false) ?: return
        alarmManager.cancel(existing)
        existing.cancel()
    }

    fun clear(context: Context) {
        cancelScheduledExpiry(context)
        prefs(context).edit().clear().apply()
    }

    internal fun scheduleEarliestExpiry(context: Context, deadlineEpochMs: Long) {
        val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as? AlarmManager ?: return
        val pendingIntent = expiryPendingIntent(context, create = true) ?: return
        alarmManager.set(AlarmManager.RTC, deadlineEpochMs, pendingIntent)
    }

    internal fun expiryPendingIntent(context: Context, create: Boolean): PendingIntent? {
        val intent = Intent(context, SubscriptionUsageExpiryReceiver::class.java).apply {
            action = ACTION_SUBSCRIPTION_USAGE_WIDGET_EXPIRE
        }
        val flags = PendingIntent.FLAG_IMMUTABLE or
            if (create) PendingIntent.FLAG_UPDATE_CURRENT else PendingIntent.FLAG_NO_CREATE
        return PendingIntent.getBroadcast(context, EXPIRY_ALARM_REQUEST_CODE, intent, flags)
    }

    private fun extractDeadlines(snapshot: SubscriptionUsageWidgetSnapshot): List<Long> =
        snapshot.providers
            .orEmpty()
            .map { it.expiresAt }
            .filter { it > 0L }
            .distinct()
            .sorted()

    private fun encodeDeadlines(deadlines: List<Long>): String =
        deadlines.joinToString(",")

    private fun decodeDeadlines(raw: String): List<Long> =
        raw.split(',')
            .mapNotNull { it.trim().toLongOrNull() }
            .filter { it > 0L }
            .distinct()
            .sorted()

    private fun prefs(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences(WIDGET_PREFS_NAME, Context.MODE_PRIVATE)
}
