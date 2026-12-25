package ai.trygoat.bridge.diag

import android.content.ComponentName
import android.content.Context
import android.provider.Settings
import ai.trygoat.bridge.access.DeviceControlAccessibilityService

/** Why screen control is not there. A host can tell a person who has to switch it on from a service that Android dropped. */
enum class AccessibilityDisconnect(val wire: String) {
    TURNED_OFF("turned_off"),
    UNBOUND("service_unbound"),
    DESTROYED("service_destroyed"),
    NOT_CONNECTED_YET("not_connected_yet"),
    ;

    companion object {
        /** [last] is how the service left, if it was there since the app started. */
        fun of(connected: Boolean, enabled: Boolean, last: AccessibilityDisconnect?): AccessibilityDisconnect? = when {
            connected -> null
            !enabled -> TURNED_OFF
            else -> last ?: NOT_CONNECTED_YET
        }

        fun isEnabled(context: Context): Boolean {
            val own = ComponentName(context, DeviceControlAccessibilityService::class.java)
            return Settings.Secure.getString(context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty()
                .split(':')
                .any { ComponentName.unflattenFromString(it) == own }
        }
    }
}

/** Why notifications can not be read: the person has not allowed it, or Android has not connected the listener. */
enum class NotificationDisconnect(val wire: String) {
    ACCESS_OFF("notification_access_off"),
    LISTENER_UNBOUND("notification_listener_unbound"),
    ;

    companion object {
        fun of(connected: Boolean, allowed: Boolean): NotificationDisconnect? = when {
            connected -> null
            allowed -> LISTENER_UNBOUND
            else -> ACCESS_OFF
        }
    }
}
