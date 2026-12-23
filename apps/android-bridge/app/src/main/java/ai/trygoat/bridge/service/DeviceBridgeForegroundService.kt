package ai.trygoat.bridge.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.BridgeRuntime
import ai.trygoat.bridge.R
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.net.LinkState
import ai.trygoat.bridge.ui.MainActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Keeps the link alive and shows it in the notification shade, with buttons to pause and to revoke. */
class DeviceBridgeForegroundService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val runtime: BridgeRuntime get() = (application as BridgeApplication).runtime
    private var watching = false
    private val listener = BridgeControlState.Listener { _, _, _ -> scope.launch { refresh() } }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val runtime = runtime
        when (intent?.action) {
            ACTION_PAUSE -> runtime.control.pause(Origin.PERSON)
            ACTION_RESUME -> runtime.control.resume(Origin.PERSON)
            ACTION_REVOKE -> runtime.control.revoke(Origin.PERSON)
        }
        val shown = runCatching {
            val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
            } else {
                0
            }
            ServiceCompat.startForeground(this, NOTIFICATION_ID, notification(), type)
        }.isSuccess
        // Android can refuse a restart from the background. The next start comes from the app, a boot or a bound service.
        if (!shown || !runtime.isReadyToConnect) {
            stopSelf()
            return START_NOT_STICKY
        }
        runtime.connect()
        watch()
        return START_STICKY
    }

    override fun onDestroy() {
        runtime.control.removeListener(listener)
        runtime.disconnect()
        scope.cancel()
        super.onDestroy()
    }

    private fun watch() {
        if (watching) return
        watching = true
        runtime.control.addListener(listener)
        scope.launch { runtime.link.state.collect { refresh() } }
    }

    private fun refresh() {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification())
    }

    private fun notification() = NotificationCompat.Builder(this, channel())
        .setSmallIcon(R.drawable.ic_link)
        .setContentTitle(getString(title()))
        .setContentIntent(
            PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE),
        )
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setCategory(NotificationCompat.CATEGORY_SERVICE)
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        .apply {
            if (runtime.control.snapshot().paused) addAction(0, getString(R.string.resume), action(ACTION_RESUME))
            else addAction(0, getString(R.string.pause), action(ACTION_PAUSE))
        }
        .addAction(0, getString(R.string.revoke_all), action(ACTION_REVOKE))
        .build()

    private fun title(): Int = when {
        runtime.control.snapshot().paused -> R.string.state_paused
        runtime.link.state.value == LinkState.CONNECTED -> R.string.state_connected
        runtime.link.state.value == LinkState.OFFLINE -> R.string.state_offline
        else -> R.string.state_connecting
    }

    private fun action(name: String): PendingIntent = PendingIntent.getService(
        this,
        name.hashCode(),
        Intent(this, javaClass).setAction(name),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun channel(): String {
        val channel = NotificationChannel(CHANNEL, getString(R.string.channel_link), NotificationManager.IMPORTANCE_LOW)
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        return CHANNEL
    }

    companion object {
        private const val CHANNEL = "link"
        private const val NOTIFICATION_ID = 1
        const val ACTION_PAUSE = "ai.trygoat.bridge.PAUSE"
        const val ACTION_RESUME = "ai.trygoat.bridge.RESUME"
        const val ACTION_REVOKE = "ai.trygoat.bridge.REVOKE"

        /** Does nothing until a computer is paired. */
        fun start(context: Context) {
            val runtime = (context.applicationContext as BridgeApplication).runtime
            if (!runtime.isReadyToConnect) return
            // Android 12 and later refuse this from the background when the app has no exemption yet.
            runCatching {
                ContextCompat.startForegroundService(context, Intent(context, DeviceBridgeForegroundService::class.java))
            }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, DeviceBridgeForegroundService::class.java))
        }
    }
}

