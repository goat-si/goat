package si.goat.mobile.core.push

import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.withPairedMachine

/**
 * The one entry for FCM traffic. GoatFcmMessagingService exists twice under the same name, so the manifest entry holds
 * for every build: src/firebaseDirect extends the SDK's FirebaseMessagingService and src/firebaseStub is a plain
 * service for builds without the SDK. Both only forward here.
 */
class GoatFcmPushIngressHandler(context: Context) {
    private val app = context.applicationContext ?: context

    fun onNewToken(token: String) = GoatPushMessageHandler.onNewToken(app, token)

    /** [messageId] names an alert whose payload has no event id, so FCM delivering it twice posts it once. */
    fun onMessage(data: Map<String, String>, messageId: String? = null) {
        if (data.isNotEmpty()) GoatPushMessageHandler.onPushData(app, data, messageId)
    }

    fun onServiceExtras(extras: Bundle) {
        val token = extras.getString("token")?.trim() ?: extras.getString("fcm_token")?.trim()
        if (!token.isNullOrEmpty()) onNewToken(token) else GoatPushMessageHandler.onPushBundle(app, extras)
    }

    companion object {
        /** Drops the display fields FCM adds for a notification message, which leaves the data for [onMessage]. */
        fun keepOnlyData(intent: Intent) {
            val display = intent.extras?.keySet()?.filter { it.startsWith("gcm.n.") || it.startsWith("gcm.notification.") }
            display?.forEach(intent::removeExtra)
        }
    }
}

/** Central push token persistence, doorbell alert dispatch, silent dismissal, and launcher deep-link extraction. */
object GoatPushMessageHandler {
    private const val PREFS_NAME = "goat_fcm_push_state"
    private const val KEY_FCM_TOKEN = "fcm_token"
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    internal var tokenProvider: FirebaseTokenProvider = PlatformFirebaseTokenProvider

    @Volatile
    internal var isAppInForeground: () -> Boolean = ::defaultIsAppInForeground

    internal fun resetTokenProviderForTests() { tokenProvider = PlatformFirebaseTokenProvider }
    internal fun resetForegroundCheckForTests() { isAppInForeground = ::defaultIsAppInForeground }

    private fun defaultIsAppInForeground(): Boolean = runCatching {
        ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
    }.getOrDefault(false)

    fun readPersistedToken(context: Context): String? = context.applicationContext
        .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        .getString(KEY_FCM_TOKEN, null)?.trim()?.takeIf { it.isNotEmpty() }

    fun savePersistedToken(context: Context, token: String) {
        val clean = token.trim().ifEmpty { return }
        context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit().putString(KEY_FCM_TOKEN, clean).apply()
    }

    fun onNewToken(context: Context, token: String, clientOverride: PushRegistrationClient? = null) {
        val clean = token.trim().ifEmpty { return }
        savePersistedToken(context, clean)
        val client = clientOverride
            ?: (context.applicationContext as? GoatNativeApplication)?.coreClient as? PushRegistrationClient
            ?: return
        scope.launch { runCatching { client.registerFcmPushToken(clean) } }
    }

    fun syncTokenForClient(context: Context, client: PushRegistrationClient, environmentId: String? = null) {
        readPersistedToken(context)?.let { token ->
            scope.launch { runCatching { client.registerFcmPushToken(token, environmentId) } }
        }
        if (!PlatformFirebaseTokenProvider.IS_FIREBASE_COMPILED) GoatCoreLog.i("Push is off: this build has no Firebase configuration.")
        tokenProvider.fetchToken { liveToken ->
            if (!liveToken.isNullOrBlank()) {
                savePersistedToken(context, liveToken)
                scope.launch { runCatching { client.registerFcmPushToken(liveToken, environmentId) } }
            }
        }
    }

    fun onPushBundle(context: Context, extras: Bundle) = onPushData(context, bundleToMap(extras))

    fun onPushData(context: Context, data: Map<String, String>, fallbackEventId: String? = null) {
        if (SealedPushEnvelope.isPresent(data)) SealedPushReceiver.onData(context, data, isAppInForeground)
        else onReadable(context, data, fallbackEventId)
    }

    /** [sealed] has the words of a sealed push and [mark] is its place among its key's pushes. */
    internal fun onReadable(
        context: Context, rawData: Map<String, String>, fallbackEventId: String? = null, sealed: SealedPushPayload? = null, mark: SealedPushMark? = null,
    ) {
        val data = rawData.withPairedMachine((context.applicationContext as? GoatNativeApplication)?.coreClient)
        val resolved = GoatDeepLink.resolvePushNotification(data) ?: return
        if (resolved.isSilentDismiss) {
            PhoneAlertPoster.dismissFromPushData(context, data)
            return
        }
        val deepLinkUrl = resolved.deepLinkUrl ?: return
        val envId = resolved.environmentId ?: "fcm"
        val frame = JSONObject()
            .put("type", "phone_alert")
            .put("viaPush", false)
            .put("eventId", resolved.eventId ?: fallbackEventId ?: "fcm-${System.currentTimeMillis()}")
            .put("kind", resolved.alertKind)
            .put("resolvedDeepLink", deepLinkUrl)
            .apply {
                if (resolved.environmentId == null) put("syntheticEnv", true)
                resolved.threadId?.let { put("threadId", it) }
                resolved.botId?.let { put("botId", it) }
                resolved.requestId?.let { put("requestId", it) }
                resolved.artifactId?.let { put("artifactId", it) }
                resolved.projectId?.let { put("projectId", it) }
                resolved.repository?.let { put("repository", it) }
                resolved.prNumber?.let { put("prNumber", it) }
                resolved.version?.let { put("version", it) }
                resolved.machineLabel?.let { put("machineLabel", it) }
                resolved.explicitUrl?.let { put("deepLink", it) }
                resolved.preview?.let { put("preview", it) }
                sealed?.let { put("title", it.title).put("subtitle", it.subtitle).put("detail", it.detail).put("bodyCut", it.bodyCut) }
            }
        // Straight from the saved choice: a push can start the app, and the client has not read it yet then.
        val privacy = (context.applicationContext as? GoatNativeApplication)?.preferencesStore?.load()?.notificationPrivacy
            ?: NotificationPrivacyMode.SAFE_GENERIC
        PhoneAlertPoster(context = context.applicationContext, foreground = isAppInForeground, mark = mark)
            .onFrame(envId, frame.toString(), privacy)
    }

    fun extractDeepLinkFromPushExtras(extras: Bundle?): String? =
        extras?.let(::bundleToMap)?.let(GoatDeepLink::buildNotificationDeepLinkUrl)

    private fun bundleToMap(extras: Bundle): Map<String, String> = LinkedHashMap<String, String>().apply {
        for (key in extras.keySet()) {
            @Suppress("DEPRECATION")
            // Any app can start the activity with an extra of a class this app does not have. Android reads it only here, and throws.
            val value = extras.getString(key) ?: runCatching { extras.get(key)?.toString() }.getOrNull() ?: continue
            put(key, value)
        }
    }
}
