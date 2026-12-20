package si.goat.mobile.core.push

import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.IBinder
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.app.GoatNativeApplication
import java.lang.reflect.Proxy
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.auth.NotificationPrivacyMode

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
     * Fetches the current FCM token at boot/host-connect time (reflectively querying
     * `FirebaseMessaging.getInstance().token` when the Firebase SDK is present, falling back to
     * the last token persisted by [onNewToken]) and registers it with [client].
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
        fetchFirebaseTokenReflectively { liveToken ->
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
        val kind = data["kind"]?.trim()?.lowercase().orEmpty()
        if (kind == "dismiss") {
            PhoneAlertPoster.dismissFromPushData(context, data)
            return
        }
        val envId = data["environmentId"]?.trim().orEmpty()
        val threadId = data["threadId"]?.trim().orEmpty()
        val eventId = data["eventId"]?.trim().orEmpty()
            .ifEmpty { data["google.message_id"]?.trim().orEmpty() }
            .ifEmpty { "fcm-${System.currentTimeMillis()}" }
        if (envId.isEmpty() || threadId.isEmpty()) return
        val alertKind = when (kind) {
            "bot_reply", "needs_you", "turn_completed", "turn_failed" -> kind
            else -> "needs_you"
        }
        val frame = JSONObject()
            .put("type", "phone_alert")
            .put("viaPush", false)
            .put("eventId", eventId)
            .put("threadId", threadId)
            .put("kind", alertKind)
            .apply {
                data["botId"]?.trim()?.takeIf { it.isNotEmpty() }?.let { put("botId", it) }
                data["requestId"]?.trim()?.takeIf { it.isNotEmpty() }?.let { put("requestId", it) }
                data["preview"]?.trim()?.takeIf { it.isNotEmpty() }?.let { put("preview", it) }
            }
        val privacy = (context.applicationContext as? GoatNativeApplication)
            ?.coreClient?.preferences?.value?.notificationPrivacy
            ?: NotificationPrivacyMode.SAFE_GENERIC
        PhoneAlertPoster(context = context.applicationContext, foreground = { false }, pushRegistered = { false })
            .onFrame(envId, frame.toString(), privacy)
    }

    /**
     * Converts FCM notification launcher extras into a canonical deep-link URL (`BuildConfig.APP_SCHEME`)
     * for [si.goat.mobile.app.MainActivity], or returns `null` when extras do not describe a push tap.
     */
    fun extractDeepLinkFromPushExtras(extras: Bundle?): String? {
        if (extras == null) return null
        val kind = extras.getString("kind")?.trim()?.lowercase().orEmpty()
        if (kind == "dismiss") return null
        val envId = extras.getString("environmentId")?.trim().orEmpty()
        val botId = extras.getString("botId")?.trim().orEmpty()
        val threadId = extras.getString("threadId")?.trim().orEmpty()
        if (envId.isEmpty()) return null
        if ((kind == "bot_reply" || kind == "goat-bot-attention") && botId.isNotEmpty()) {
            return android.net.Uri.parse("${BuildConfig.APP_SCHEME}://bot").buildUpon()
                .appendQueryParameter("botId", botId)
                .appendQueryParameter("rosterEnvironmentId", envId)
                .build()
                .toString()
        }
        if (threadId.isNotEmpty()) {
            val rawTid = when {
                threadId.startsWith("::$") -> HostScopedThreadId.parse(threadId, envId)
                    .takeIf { it.environmentId == envId }?.threadId ?: threadId
                threadId.startsWith("$envId::") -> threadId.removePrefix("$envId::").ifEmpty { threadId }
                else -> threadId
            }
            return android.net.Uri.parse("${BuildConfig.APP_SCHEME}://threads").buildUpon()
                .appendPath(envId)
                .appendPath(rawTid)
                .build()
                .toString()
        }
        return null
    }

    private fun fetchFirebaseTokenReflectively(onResult: (String?) -> Unit) {
        runCatching {
            val fmClass = Class.forName("com.google.firebase.messaging.FirebaseMessaging")
            val instance = fmClass.getMethod("getInstance").invoke(null) ?: return
            val task = fmClass.getMethod("getToken").invoke(instance) ?: return
            val listenerClass = Class.forName("com.google.android.gms.tasks.OnCompleteListener")
            val proxy = Proxy.newProxyInstance(listenerClass.classLoader, arrayOf(listenerClass)) { _, method, args ->
                if (method.name == "onComplete" && args != null && args.isNotEmpty()) {
                    val completed = args[0]
                    val ok = runCatching {
                        completed.javaClass.getMethod("isSuccessful").invoke(completed) as? Boolean == true
                    }.getOrDefault(false)
                    if (ok) {
                        val token = runCatching {
                            completed.javaClass.getMethod("getResult").invoke(completed) as? String
                        }.getOrNull()
                        onResult(token)
                    }
                }
                null
            }
            task.javaClass.getMethod("addOnCompleteListener", listenerClass).invoke(task, proxy)
        }
    }
}
