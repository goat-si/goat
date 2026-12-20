package si.goat.mobile.features.settings.notifications

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings

/**
 * Android system notification settings intent helper (RN GoatBotLocalNotificationsSettings.tsx:92-100).
 */
object SettingsNotificationsPlatform {
    fun buildSystemNotificationSettingsIntent(packageName: String): Intent =
        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
            putExtra(Settings.EXTRA_APP_PACKAGE, packageName)
        }

    fun buildAppDetailsSettingsIntent(packageName: String): Intent =
        Intent(
            Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
            Uri.fromParts("package", packageName, null),
        )

    fun openSystemNotificationSettings(context: Context): Boolean {
        val intents = listOf(
            buildSystemNotificationSettingsIntent(context.packageName),
            buildAppDetailsSettingsIntent(context.packageName),
        )
        for (intent in intents) {
            if (context !is Activity) {
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            try {
                context.startActivity(intent)
                return true
            } catch (_: ActivityNotFoundException) {
                // Fall through to app details settings.
            }
        }
        return false
    }
}
