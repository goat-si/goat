package si.goat.mobile.core.push

import android.app.Service
import android.content.Intent
import android.os.IBinder

/**
 * Stands in for the Firebase messaging service in builds without the SDK, so the manifest entry resolves. It accepts a
 * token or a push payload as intent extras and hands both to the same ingress as the real service.
 */
class GoatFcmMessagingService : Service() {
    private val ingress by lazy { GoatFcmPushIngressHandler(this) }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        intent?.extras?.let(ingress::onServiceExtras)
        stopSelfResult(startId)
        return START_NOT_STICKY
    }

    fun onNewToken(token: String) = ingress.onNewToken(token)
}
