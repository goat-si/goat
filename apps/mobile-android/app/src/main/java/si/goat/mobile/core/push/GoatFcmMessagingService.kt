package si.goat.mobile.core.push

import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.IBinder
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.navigation.GoatDeepLink

/**
 * Android messaging service registered for `com.google.firebase.MESSAGING_EVENT` (`P0-16` / `S4-01`).
 *
 * Handles incoming FCM token refreshes, push doorbell notifications, and silent `kind: "dismiss"`
 * cancellation payloads without requiring a hard compile-time Firebase dependency in `:app`.
 */
class GoatFcmMessagingService : Service() {

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val extras = intent?.extras
        if (extras != null) {
            val newToken = extras.getString("token")?.trim()
                ?: extras.getString("fcm_token")?.trim()
            if (!newToken.isNullOrEmpty()) {
                GoatPushMessageHandler.onNewToken(applicationContext, newToken)
            } else {
                GoatPushMessageHandler.onPushBundle(applicationContext, extras)
            }
        }
        stopSelfResult(startId)
        return START_NOT_STICKY
    }

    /** Entry point invoked by Firebase Messaging when a new FCM registration token is issued. */
    fun onNewToken(token: String) {
        GoatPushMessageHandler.onNewToken(applicationContext, token)
    }
}

/**
 * Central push token persistence, runtime Firebase token fetching, doorbell alert dispatch,
 * silent dismissal, and launcher tap deep-link extraction (`P0-16` / `S4-01` / `S4-07`).
 */
object GoatPushMessageHandler {
    private const val PREFS_NAME = "goat_fcm_push_state"
    private const val KEY_FCM_TOKEN = "fcm_token"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    internal var tokenProvider: FirebaseTokenProvider = PlatformFirebaseTokenProvider

    @Volatile
    internal var isAppInForeground: () -> Boolean = ::defaultIsAppInForeground

    internal fun resetTokenProviderForTests() {
        tokenProvider = PlatformFirebaseTokenProvider
    }

    internal fun resetForegroundCheckForTests() {
        isAppInForeground = ::defaultIsAppInForeground
    }

    private fun defaultIsAppInForeground(): Boolean = runCatching {
        ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
    }.getOrDefault(false)

    fun readPersistedToken(context: Context): String? =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_FCM_TOKEN, null)
            ?.trim()
            ?.takeIf { it.isNotEmpty() }

    fun savePersistedToken(context: Context, token: String) {
        val clean = token.trim()
        if (clean.isEmpty()) return
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_FCM_TOKEN, clean)
            .apply()
    }

    fun onNewToken(
        context: Context,
        token: String,
        clientOverride: PushRegistrationClient? = null,
    ) {
        val clean = token.trim()
        if (clean.isEmpty()) return
        savePersistedToken(context, clean)
        val client = clientOverride
            ?: (context.applicationContext as? GoatNativeApplication)?.coreClient as? PushRegistrationClient
            ?: return
        scope.launch {
            runCatching { client.registerFcmPushToken(clean) }
        }
    }

    /**
     * Fetches the current FCM token at boot/host-connect time via compile-time [tokenProvider]
     * (falling back to the last token persisted by [onNewToken]) and registers it with [client].
     */
    fun syncTokenForClient(
        context: Context,
        client: PushRegistrationClient,
        environmentId: String? = null,
    ) {
        val persisted = readPersistedToken(context)
        if (!persisted.isNullOrBlank()) {
            scope.launch {
                runCatching { client.registerFcmPushToken(persisted, environmentId) }
            }
        }
        tokenProvider.fetchToken { liveToken ->
            if (!liveToken.isNullOrBlank()) {
                savePersistedToken(context, liveToken)
                scope.launch {
                    runCatching { client.registerFcmPushToken(liveToken, environmentId) }
                }
            }
        }
    }

    fun onPushBundle(context: Context, extras: Bundle) {
        val map = LinkedHashMap<String, String>()
        for (key in extras.keySet()) {
            val value = extras.getString(key) ?: extras.get(key)?.toString() ?: continue
            map[key] = value
        }
        onPushData(context, map)
    }

    fun onPushData(context: Context, data: Map<String, String>) {
        if (GoatDeepLink.isSilentNotificationDismiss(data)) {
            PhoneAlertPoster.dismissFromPushData(context, data)
            return
        }
        val payload = GoatDeepLink.flattenNotificationPayload(data)
        val kind = payload["kind"]?.trim()?.lowercase().orEmpty()
        if (kind == "settings_test") return
        val deepLinkUrl = GoatDeepLink.buildNotificationDeepLinkUrl(payload) ?: return
        val realEnvId = listOf("environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id")
            .firstNotNullOfOrNull { key -> payload[key]?.trim()?.takeIf { it.isNotEmpty() } }
        val envId = realEnvId ?: "fcm"
        val threadId = listOf("threadId", "thread_id", "taskId", "task_id")
            .firstNotNullOfOrNull { key -> payload[key]?.trim()?.takeIf { it.isNotEmpty() } }
        val eventId = listOf("eventId", "event_id", "google.message_id")
            .firstNotNullOfOrNull { key -> payload[key]?.trim()?.takeIf { it.isNotEmpty() } }
            ?: "fcm-${System.currentTimeMillis()}"
        val alertKind = when (kind) {
            "bot_reply", "goat-bot-attention" -> "bot_reply"
            "needs_you", "decision", "handoff" -> kind
            "pr", "pull_request", "pull-request" -> "pr"
            "artifact" -> "artifact"
            "turn_completed", "turn_failed" -> kind
            else -> "needs_you"
        }
        val frame = JSONObject()
            .put("type", "phone_alert")
            .put("viaPush", false)
            .put("eventId", eventId)
            .put("kind", alertKind)
            .put("resolvedDeepLink", deepLinkUrl)
            .apply {
                if (realEnvId == null) put("syntheticEnv", true)
                threadId?.let { put("threadId", it) }
                listOf("botId", "bot_id").firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("botId", it) }
                listOf("requestId", "request_id", "decisionId", "decision_id", "handoffId", "handoff_id")
                    .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("requestId", it) }
                listOf("artifactId", "artifact_id").firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("artifactId", it) }
                listOf("projectId", "project_id").firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("projectId", it) }
                listOf("repository", "repo").firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("repository", it) }
                listOf("prNumber", "pr_number", "pullRequestNumber", "number")
                    .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("prNumber", it) }
                listOf("version", "artifactVersion").firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("version", it) }
                listOf("machineLabel", "machine_label", "environmentName")
                    .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("machineLabel", it) }
                listOf("url", "deepLink", "deep_link", "link")
                    .firstNotNullOfOrNull { payload[it]?.trim()?.takeIf(String::isNotEmpty) }
                    ?.let { put("deepLink", it) }
                payload["preview"]?.trim()?.takeIf { it.isNotEmpty() }?.let { put("preview", it) }
            }
        val privacy = (context.applicationContext as? GoatNativeApplication)
            ?.coreClient?.preferences?.value?.notificationPrivacy
            ?: NotificationPrivacyMode.SAFE_GENERIC
        PhoneAlertPoster(context = context.applicationContext, foreground = isAppInForeground, pushRegistered = { false })
            .onFrame(envId, frame.toString(), privacy)
    }

    /**
     * Converts FCM notification launcher extras into a canonical deep-link URL (`BuildConfig.APP_SCHEME`)
     * for [si.goat.mobile.app.MainActivity], or returns `null` when extras do not describe a push tap.
     */
    fun extractDeepLinkFromPushExtras(extras: Bundle?): String? {
        if (extras == null) return null
        val map = LinkedHashMap<String, String>()
        for (key in extras.keySet()) {
            @Suppress("DEPRECATION")
            val value = extras.getString(key) ?: extras.get(key)?.toString() ?: continue
            map[key] = value
        }
        return GoatDeepLink.buildNotificationDeepLinkUrl(map)
    }
}
