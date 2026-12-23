package si.goat.mobile.features.pairing.flow

import android.Manifest
import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.features.pairing.pairing.NotificationStatus

/** Android pieces of the pairing page that RN gets from Expo modules (camera, clipboard, notifications, Linking). */
internal object PairingPlatform {
    fun cameraAvailable(context: Context): Boolean =
        context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)

    fun cameraGranted(context: Context): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    /** RN `canAskAgain` after a refusal: Android asks again only while it would show a rationale. */
    fun cameraCanAskAgain(context: Context): Boolean {
        val activity = context.findActivity() ?: return false
        return ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.CAMERA)
    }

    /** RN `deriveCameraPermissionState` (connectionsNewRouteHelpers.ts:29-37). */
    fun cameraPermissionState(context: Context, askedAndRefused: Boolean): CameraPermissionState = when {
        cameraGranted(context) -> CameraPermissionState.GRANTED
        askedAndRefused && !cameraCanAskAgain(context) -> CameraPermissionState.DENIED
        else -> CameraPermissionState.UNDETERMINED
    }

    /** RN `readNotificationStatus` (lib/useNotificationPermissionStatus.ts). */
    fun notificationStatus(context: Context): NotificationStatus = when {
        NotificationManagerCompat.from(context).areNotificationsEnabled() -> NotificationStatus.ENABLED
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED ->
            NotificationStatus.UNDETERMINED
        else -> NotificationStatus.DISABLED
    }

    /**
     * Whether to ask Android's question about notifications again. After a refusal for good only the settings can turn them on. A
     * question that was swiped away looks the same to an app, so the settings open for it too.
     */
    fun canAskForNotifications(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return false
        if (!PhoneAlertPreferences(context).prompted) return true
        val activity = context.findActivity() ?: return false
        return ActivityCompat.shouldShowRequestPermissionRationale(activity, Manifest.permission.POST_NOTIFICATIONS)
    }

    /** RN `readClipboardTextSafely`: the clipboard's text, empty when it holds none. */
    fun readClipboard(context: Context): ClipboardRead = runCatching {
        val manager = context.getSystemService(ClipboardManager::class.java) ?: return ClipboardRead.Failed
        val clip = manager.primaryClip
        val text = if (clip != null && clip.itemCount > 0) clip.getItemAt(0).coerceToText(context)?.toString().orEmpty() else ""
        ClipboardRead.Text(text)
    }.getOrDefault(ClipboardRead.Failed)

    /** RN `clearConsumedPairingLink`: clears the clipboard only while it still holds [text]. */
    fun clearClipboardIfText(context: Context, text: String) {
        runCatching {
            val manager = context.getSystemService(ClipboardManager::class.java) ?: return
            val clip = manager.primaryClip ?: return
            if (clip.itemCount > 0 && clip.getItemAt(0).coerceToText(context)?.toString() == text && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                manager.clearPrimaryClip()
            }
        }
    }

    /** RN `Linking.openSettings()`: this app's system settings page. */
    fun openAppSettings(context: Context) {
        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        runCatching { context.startActivity(intent) }
    }

    /**
     * RN `subscribePenNetworkPath`: reports path changes after the first answer (which only describes the
     * current network). Returns the unsubscribe call.
     */
    fun subscribeNetworkPath(context: Context, onChange: (satisfied: Boolean) -> Unit): () -> Unit {
        val manager = context.getSystemService(ConnectivityManager::class.java) ?: return {}
        var first = true
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                if (first) first = false else onChange(true)
            }

            override fun onLost(network: Network) {
                first = false
                onChange(false)
            }
        }
        return runCatching {
            manager.registerDefaultNetworkCallback(callback)
            val unsubscribe: () -> Unit = { runCatching { manager.unregisterNetworkCallback(callback) } }
            unsubscribe
        }.getOrDefault {}
    }

    private fun Context.findActivity(): Activity? {
        var current: Context? = this
        while (current is ContextWrapper) {
            if (current is Activity) return current
            current = current.baseContext
        }
        return null
    }
}
