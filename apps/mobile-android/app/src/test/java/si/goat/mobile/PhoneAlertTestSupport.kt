package si.goat.mobile

import android.app.NotificationManager
import android.service.notification.StatusBarNotification
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.core.push.PhoneAlertGroups

/** The alerts in the shade without the summaries of their stacks. */
internal fun NotificationManager.phoneAlerts(): List<StatusBarNotification> =
    activeNotifications.filterNot { PhoneAlertGroups.isSummary(it.notification) }

/** The computer and event an alert was posted for, as "env/event". Its tag names the conversation. */
internal val StatusBarNotification.alertEvent: String
    get() = notification.extras.getString("goat.host") + "/" + shadowOf(notification.contentIntent).savedIntent.data?.getQueryParameter("eventId")

internal fun NotificationManager.alertOf(event: String): StatusBarNotification = phoneAlerts().single { it.alertEvent.endsWith("/$event") }
