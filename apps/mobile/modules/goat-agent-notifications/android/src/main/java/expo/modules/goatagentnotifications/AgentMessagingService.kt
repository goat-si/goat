package expo.modules.goatagentnotifications

import com.google.firebase.messaging.RemoteMessage
import expo.modules.notifications.service.ExpoFirebaseMessagingService
import si.goat.mobile.agentnotifications.AgentNotifications

/** Thin Expo FCM adapter forwarding agent_activity pushes to :goat-agent-notifications-core. */
class AgentMessagingService : ExpoFirebaseMessagingService() {
  override fun onMessageReceived(remoteMessage: RemoteMessage) {
    if (!AgentNotifications.handleRemoteMessage(this, remoteMessage.data)) {
      super.onMessageReceived(remoteMessage)
    }
  }
}
