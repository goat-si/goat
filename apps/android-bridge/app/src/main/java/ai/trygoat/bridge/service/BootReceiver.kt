package ai.trygoat.bridge.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Connects again after a restart of the phone or an update of the app. A pause or revocation made before stays. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            DeviceBridgeForegroundService.start(context)
        }
    }
}

