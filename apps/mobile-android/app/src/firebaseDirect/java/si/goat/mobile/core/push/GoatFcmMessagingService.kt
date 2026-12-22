package si.goat.mobile.core.push

import android.content.Intent
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/**
 * The messaging service of builds that link the Firebase SDK (-PgoatEnableFirebaseMessaging=true). The manifest names
 * this class; builds without the SDK compile the stub of the same name from src/firebaseStub.
 */
class GoatFcmMessagingService : FirebaseMessagingService() {
    private val ingress by lazy { GoatFcmPushIngressHandler(this) }

    /**
     * The relay sends notification messages, which the SDK would draw itself while the app is in the background, past
     * the alert switch, the private lock-screen version, the reply actions and the later dismiss.
     */
    override fun handleIntent(intent: Intent) {
        GoatFcmPushIngressHandler.keepOnlyData(intent)
        super.handleIntent(intent)
    }

    override fun onMessageReceived(message: RemoteMessage) = ingress.onMessage(message.data, message.messageId)

    override fun onNewToken(token: String) = ingress.onNewToken(token)
}
