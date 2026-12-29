package si.goat.mobile.core.push

import android.app.NotificationManager
import android.content.Context
import java.security.MessageDigest
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.rpc.PhonePushTargetRecord

/**
 * Push registration state exposed to UI and [PhoneAlertPoster]. Never holds the raw FCM token.
 */
data class PushRegistrationState(
    val registered: Boolean = false,
    val registeredEnvironments: Set<String> = emptySet(),
    val tokenFingerprint: String? = null,
    val badgeCount: Int = 0,
)

/**
 * Synchronizes Android notification badge counts with live host `needsYouCount` and inline
 * notification action completions (`PAR-14`).
 */
object NotificationBadgeSynchronizer {
    private const val PREFS_NAME = "goat_notification_badge_state"
    private const val KEY_BADGE_COUNT = "badge_count"
    const val MAX_BADGE_COUNT: Int = 999

    @Synchronized
    fun sync(context: Context, rawCount: Int): Int {
        val clamped = rawCount.coerceIn(0, MAX_BADGE_COUNT)
        val appCtx = context.applicationContext
        appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_BADGE_COUNT, clamped)
            .apply()
        if (clamped == 0) {
            runCatching {
                val manager = appCtx.getSystemService(NotificationManager::class.java)
                manager?.activeNotifications?.forEach { active ->
                    if (active.notification.extras.getBoolean("goat.badge_summary", false)) {
                        manager.cancel(active.tag, active.id)
                    }
                }
            }
        }
        return clamped
    }

    @Synchronized
    fun decrement(context: Context): Int {
        val next = (currentCount(context) - 1).coerceAtLeast(0)
        return sync(context, next)
    }

    fun currentCount(context: Context): Int =
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getInt(KEY_BADGE_COUNT, 0)
            .coerceIn(0, MAX_BADGE_COUNT)

    internal fun resetForTests(context: Context) {
        context.applicationContext
            .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .clear()
            .apply()
    }
}

/**
 * Optional client seam for active-thread presence reporting (`set_client_presence.activeThreadIds`)
 * so leaving a thread clears its active status and re-enables alerts for it.
 */
interface ClientPresenceClient {
    fun setActiveThreadPresence(environmentId: String, rawThreadId: String)

    fun clearActiveThreadPresence(environmentId: String? = null, rawThreadId: String? = null)

    /**
     * [screen] shows the thread, until it says [leaveThread]. Two screens can show one thread for a moment: the old page still slides
     * out while the next one is open already. Only the last one to leave ends the thread's subscription.
     */
    fun enterThread(environmentId: String, rawThreadId: String, screen: Any) = setActiveThreadPresence(environmentId, rawThreadId)

    fun leaveThread(environmentId: String, rawThreadId: String, screen: Any) = clearActiveThreadPresence(environmentId, rawThreadId)

    /** Asks for the thread's live updates anew, whoever shows it. */
    fun resubscribeThread(environmentId: String, rawThreadId: String) {
        clearActiveThreadPresence(environmentId, rawThreadId)
        setActiveThreadPresence(environmentId, rawThreadId)
    }
}

/**
 * Optional client seam for FCM push registration/unregistration on [LiveGoatCoreClient] and
 * [CutoverGatedGoatCoreClient].
 */
interface PushRegistrationClient {
    val pushRegistrationState: StateFlow<PushRegistrationState>

    suspend fun registerFcmPushToken(
        token: String,
        environmentId: String? = null,
    ): CoreActionResult

    suspend fun unregisterFcmPushToken(
        environmentId: String? = null,
    ): CoreActionResult
}

internal interface LivePushGateway {
    suspend fun register(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
    ): Boolean

    suspend fun unregister(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
    ): Boolean
}

/**
 * Canonical Pen push gateway backed by Rust `PenPairingService` (`PUT /v1/push/devices/{deviceId}`
 * and `DELETE /v1/push/devices/{deviceId}` with Ed25519 request proofs and relay origin policy).
 */
internal class PenRelayPushGateway(
    private val bridge: NativeClientBridge,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) : LivePushGateway {
    override suspend fun register(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
    ): Boolean = withContext(ioDispatcher) {
        bridge.registerPushDevice(
            noiseKeyB64 = noiseKeyB64,
            baseUrl = baseUrl,
            accountId = accountId,
            deviceId = deviceId,
            platform = platform,
            pushToken = pushToken,
            environment = environment,
            entitlement = entitlement,
        )
    }

    override suspend fun unregister(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
    ): Boolean = withContext(ioDispatcher) {
        bridge.unregisterPushDevice(
            noiseKeyB64 = noiseKeyB64,
            baseUrl = baseUrl,
            accountId = accountId,
            deviceId = deviceId,
            entitlement = entitlement,
        )
        true
    }
}

internal class LiveFcmPushController(
    private val gateway: LivePushGateway,
    private val connectedEnvironments: () -> List<String>,
    private val pushTargetForEnvironment: (String) -> PhonePushTargetRecord?,
    private val noiseKeyForEnvironment: (String) -> String?,
    private val deviceIdForEnvironment: (String) -> String,
    private val entitlementProvider: () -> String,
    private val onStateChanged: (PushRegistrationState) -> Unit,
    private val pushEnvironment: String = if (BuildConfig.DEBUG) "sandbox" else "production",
    /** Called with the environment, account and device id of each registration the relay accepted. */
    private val onRegistered: (String, String, String) -> Unit = { _, _, _ -> },
) : PushRegistrationClient {

    private data class RegisteredTarget(
        val baseUrl: String,
        val accountId: String,
        val deviceId: String,
    )

    private val lock = Any()
    private val coordinator = RustDiagnosticsAndNotificationBridge.createNotificationCoordinator()
    private val registeredTargetsByEnv = LinkedHashMap<String, RegisteredTarget>()
    private var currentFingerprint: String? = null
    private val _state = MutableStateFlow(PushRegistrationState())
    override val pushRegistrationState: StateFlow<PushRegistrationState> = _state.asStateFlow()

    override suspend fun registerFcmPushToken(
        token: String,
        environmentId: String?,
    ): CoreActionResult {
        val cleanToken = token.trim()
        if (cleanToken.isEmpty() || cleanToken.length > 512 || cleanToken.any { it.isISOControl() || it.isWhitespace() }) {
            return CoreActionResult.Rejected("Invalid FCM push token.")
        }
        val fingerprint = sha256Hex("android\n$cleanToken\n$pushEnvironment")
        useToken(fingerprint)
        val targets = resolveTargets(environmentId)
        if (targets.isEmpty()) {
            return CoreActionResult.Unavailable("No paired host is connected.")
        }
        val entitlement = entitlementProvider()
        var anyPushTargetAdvertised = false
        var anySuccess = false
        for (envId in targets) {
            val pushTarget = pushTargetForEnvironment(envId)
            val noiseKey = noiseKeyForEnvironment(envId)?.takeIf { it.isNotBlank() }
            if (pushTarget != null) anyPushTargetAdvertised = true
            if (pushTarget == null || noiseKey == null) {
                clearEnvironment(envId)
                continue
            }
            val deviceId = deviceIdForEnvironment(envId).ifBlank { "android-phone" }
            val effectiveEntitlement = entitlement.ifBlank { pushTarget.entitlement.orEmpty() }
            val ok = runCatching {
                gateway.register(
                    noiseKeyB64 = noiseKey,
                    baseUrl = pushTarget.baseUrl,
                    accountId = pushTarget.accountId,
                    deviceId = deviceId,
                    platform = "android",
                    pushToken = cleanToken,
                    environment = pushEnvironment,
                    entitlement = effectiveEntitlement,
                )
            }.getOrDefault(false)
            // Nobody knows what a relay that did not confirm still has, so its alerts take the connection.
            if (!ok) clearEnvironment(envId)
            if (ok && confirm(envId, RegisteredTarget(pushTarget.baseUrl, pushTarget.accountId, deviceId), fingerprint)) {
                anySuccess = true
                onRegistered(envId, pushTarget.accountId, deviceId)
                runCatching {
                    coordinator.registerPushToken(
                        RustRegisterPushInput(
                            deviceId = deviceId,
                            bundleId = BuildConfig.APPLICATION_ID,
                            platform = RustPushPlatform.FCM,
                            pushToken = cleanToken,
                            apsEnvironment = null,
                            appVersion = BuildConfig.VERSION_NAME,
                            notificationsEnabled = true,
                            updatedAtMs = System.currentTimeMillis(),
                        ),
                    )
                    RustDiagnosticsAndNotificationBridge.sharedDiagnostics.record(
                        timestampMs = System.currentTimeMillis(),
                        severity = RustDiagnosticSeverity.INFO,
                        component = "push",
                        message = "Registered FCM push token for environment $envId",
                        fields = mapOf("environmentId" to envId, "fingerprint" to fingerprint.take(12)),
                    )
                }
            }
        }
        if (!anyPushTargetAdvertised) {
            return CoreActionResult.Unavailable("Connected host has not advertised a push relay target.")
        }
        if (!anySuccess) {
            return CoreActionResult.Unavailable("Could not register push notifications with the push relay.")
        }
        onStateChanged(_state.value)
        return CoreActionResult.Accepted
    }

    /** What a relay confirmed for another token is worth nothing any more. */
    private fun useToken(fingerprint: String) = synchronized(lock) {
        if (currentFingerprint == fingerprint) return@synchronized
        currentFingerprint = fingerprint
        registeredTargetsByEnv.clear()
        _state.update { it.copy(registered = false, registeredEnvironments = emptySet(), tokenFingerprint = null) }
    }

    /** False when the phone got another token while the relay answered. */
    private fun confirm(envId: String, target: RegisteredTarget, fingerprint: String): Boolean = synchronized(lock) {
        if (currentFingerprint != fingerprint) return@synchronized false
        registeredTargetsByEnv[envId] = target
        _state.update {
            it.copy(registered = true, registeredEnvironments = it.registeredEnvironments + envId, tokenFingerprint = fingerprint)
        }
        true
    }

    override suspend fun unregisterFcmPushToken(
        environmentId: String?,
    ): CoreActionResult {
        val currentEnvs = _state.value.registeredEnvironments
        val targets = when {
            !environmentId.isNullOrBlank() -> listOf(environmentId.trim())
            currentEnvs.isNotEmpty() -> currentEnvs.toList()
            else -> connectedEnvironments()
        }
        val entitlement = entitlementProvider()
        for (envId in targets) {
            val saved = synchronized(lock) { registeredTargetsByEnv.remove(envId) }
            val target = saved ?: pushTargetForEnvironment(envId)?.let {
                RegisteredTarget(it.baseUrl, it.accountId, deviceIdForEnvironment(envId).ifBlank { "android-phone" })
            } ?: continue
            val noiseKey = noiseKeyForEnvironment(envId)?.takeIf { it.isNotBlank() } ?: continue
            runCatching {
                gateway.unregister(
                    noiseKeyB64 = noiseKey,
                    baseUrl = target.baseUrl,
                    accountId = target.accountId,
                    deviceId = target.deviceId,
                    entitlement = entitlement,
                )
            }
            runCatching { coordinator.unregisterPushToken(target.deviceId, BuildConfig.APPLICATION_ID) }
        }
        _state.update { current ->
            val remaining = if (!environmentId.isNullOrBlank()) {
                current.registeredEnvironments - environmentId.trim()
            } else {
                emptySet()
            }
            PushRegistrationState(
                registered = remaining.isNotEmpty(),
                registeredEnvironments = remaining,
                tokenFingerprint = if (remaining.isEmpty()) null else current.tokenFingerprint,
            )
        }
        onStateChanged(_state.value)
        return CoreActionResult.Accepted
    }

    fun syncBadgeCount(count: Int) {
        val clamped = count.coerceIn(0, NotificationBadgeSynchronizer.MAX_BADGE_COUNT)
        if (_state.value.badgeCount == clamped) return
        _state.update { it.copy(badgeCount = clamped) }
        onStateChanged(_state.value)
    }

    fun clearEnvironment(environmentId: String) {
        synchronized(lock) { registeredTargetsByEnv.remove(environmentId) }
        _state.update { current ->
            if (environmentId !in current.registeredEnvironments) return@update current
            val remaining = current.registeredEnvironments - environmentId
            PushRegistrationState(
                registered = remaining.isNotEmpty(),
                registeredEnvironments = remaining,
                tokenFingerprint = if (remaining.isEmpty()) null else current.tokenFingerprint,
            )
        }
    }

    private fun resolveTargets(environmentId: String?): List<String> {
        val connected = connectedEnvironments()
        if (environmentId.isNullOrBlank()) return connected
        val trimmed = environmentId.trim()
        return if (trimmed in connected) listOf(trimmed) else emptyList()
    }

    private fun sha256Hex(input: String): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(input.toByteArray(Charsets.UTF_8))
        return digest.joinToString("") { "%02x".format(it.toInt() and 0xFF) }
    }
}

/**
 * Compile-time abstraction for fetching the live FCM registration token without runtime
 * reflection (`Class.forName` / `java.lang.reflect.Proxy`), keeping `:app` 100% R8-safe.
 */
fun interface FirebaseTokenProvider {
    fun fetchToken(onResult: (String?) -> Unit)
}
