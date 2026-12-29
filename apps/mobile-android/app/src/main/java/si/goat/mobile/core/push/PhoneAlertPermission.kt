package si.goat.mobile.core.push

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import si.goat.mobile.R
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.bots.string

/** Prepare a channel before the first Android 13 notification permission prompt. */
internal fun prepareAlertPermission(context: Context, automatic: Boolean): Boolean {
    if (Build.VERSION.SDK_INT < 33 ||
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return false
    val prefs = PhoneAlertPreferences(context)
    if (automatic && (!prefs.enabled || prefs.prompted)) return false
    val manager = context.getSystemService(NotificationManager::class.java) ?: return false
    val channel = NotificationChannel("needs_you", context.getString(R.string.notifications_generic_needs_attention),
        NotificationManager.IMPORTANCE_HIGH)
    manager.createNotificationChannel(channel)
    if (manager.getNotificationChannel(channel.id) == null) return false
    prefs.prompted = true
    return true
}

/** Keeps the first notification question back while a screen shows something it would cut off. UI thread only. */
internal object PhoneAlertQuestion {
    private val holders = MutableStateFlow(0)

    /** Every hold ends with one [release]. */
    fun hold() { holders.value += 1 }
    fun release() { holders.value -= 1 }
    suspend fun awaitRelease() { holders.first { it == 0 } }
}

@Composable
internal fun RequestPairedPhonePermission(client: GoatCoreClient) {
    if (Build.VERSION.SDK_INT < 33 || client is PreviewGoatCoreClient) return
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        // The OS is authoritative. Settings reads the grant again when it resumes.
    }
    LaunchedEffect(client, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            client.workspace.first { it.connectionState is CoreConnectionState.Connected }
            PhoneAlertQuestion.awaitRelease()
            if (prepareAlertPermission(context, automatic = true)) launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}

/** A deliberate Settings test is the sole local alert allowed while this app is visible. */
internal fun postSettingsTest(context: Context): Boolean {
    if (!PhoneAlertPreferences(context).enabled) return false
    val manager = context.getSystemService(NotificationManager::class.java) ?: return false
    if (!manager.areNotificationsEnabled() || (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED)) return false
    return try {
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel("needs_you", context.getString(R.string.notifications_generic_needs_attention),
                NotificationManager.IMPORTANCE_HIGH)
            manager.createNotificationChannel(channel)
            val configured = manager.getNotificationChannel(channel.id) ?: return false
            if (configured.importance == NotificationManager.IMPORTANCE_NONE) return false
            android.app.Notification.Builder(context, channel.id)
        } else android.app.Notification.Builder(context)
        manager.notify("goat-settings-test", 0, builder.setSmallIcon(R.drawable.ic_goat_bots)
            .setContentTitle("GOAT test notification")
            .setContentText("Alerts from your computers will look like this.")
            .setAutoCancel(true).build())
        true
    } catch (_: SecurityException) {
        false
    }
}

/** Device-local switch shared by Settings and both local alert feeds. */
internal class PhoneAlertPreferences(context: Context) {
    private val preferences = context.applicationContext.getSharedPreferences("phone_alerts", Context.MODE_PRIVATE)
    var prompted: Boolean
        get() = preferences.getBoolean("prompted", false)
        set(value) { preferences.edit().putBoolean("prompted", value).apply() }
    var enabled: Boolean
        get() = preferences.getBoolean("local_alerts_on", true)
        set(value) { preferences.edit().putBoolean("local_alerts_on", value).apply() }
}
