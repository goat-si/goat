package si.goat.mobile.core

import java.security.MessageDigest
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.BuildConfig

/**
 * Push registration state exposed to UI and [PhoneAlertPoster]. Never holds the raw FCM token.
 */
data class PushRegistrationState(
    val registered: Boolean = false,
    val registeredEnvironments: Set<String> = emptySet(),
    val tokenFingerprint: String? = null,
)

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
        environmentId: String,
        pushToken: String,
        deviceId: String,
        environment: String,
    ): Boolean

    suspend fun unregister(
        environmentId: String,
        deviceId: String,
    ): Boolean
}

internal class PenHttpPushGateway(
    private val penHttp: LivePenHttp,
) : LivePushGateway {
    override suspend fun register(
        environmentId: String,
        pushToken: String,
        deviceId: String,
        environment: String,
    ): Boolean {
        val body = JSONObject()
            .put("platform", "android")
            .put("pushToken", pushToken)
            .put("deviceId", deviceId)
            .put("environment", environment)
            .toString()
            .toByteArray(Charsets.UTF_8)
        val (status, _) = penHttp.post(environmentId, "/api/push/register", "application/json", body)
        return status in 200..299
    }

    override suspend fun unregister(
        environmentId: String,
        deviceId: String,
    ): Boolean {
        val body = JSONObject()
            .put("platform", "android")
            .put("deviceId", deviceId)
            .toString()
            .toByteArray(Charsets.UTF_8)
        val (status, _) = penHttp.post(environmentId, "/api/push/unregister", "application/json", body)
        return status in 200..299
    }
}

internal class LiveFcmPushController(
    private val gateway: LivePushGateway,
    private val connectedEnvironments: () -> List<String>,
    private val deviceIdForEnvironment: (String) -> String,
    private val onStateChanged: (PushRegistrationState) -> Unit,
    private val pushEnvironment: String = if (BuildConfig.DEBUG) "sandbox" else "production",
) : PushRegistrationClient {

    private val _state = MutableStateFlow(PushRegistrationState())
    override val pushRegistrationState: StateFlow<PushRegistrationState> = _state.asStateFlow()

    override suspend fun registerFcmPushToken(
        token: String,
        environmentId: String?,
    ): CoreActionResult {
        val cleanToken = token.trim()
        if (cleanToken.isEmpty() || cleanToken.length > 4096 || cleanToken.any { it.isISOControl() || it.isWhitespace() }) {
            return CoreActionResult.Rejected("Invalid FCM push token.")
        }
        val targets = resolveTargets(environmentId)
        if (targets.isEmpty()) {
            return CoreActionResult.Unavailable("No paired host is connected.")
        }
        val fingerprint = sha256Hex("android\n$cleanToken\n$pushEnvironment")
        val newlyRegistered = LinkedHashSet<String>(_state.value.registeredEnvironments)
        var anySuccess = false
        for (envId in targets) {
            val deviceId = deviceIdForEnvironment(envId).ifBlank { "android-phone" }
            val ok = runCatching {
                gateway.register(envId, cleanToken, deviceId, pushEnvironment)
            }.getOrDefault(false)
            if (ok) {
                newlyRegistered.add(envId)
                anySuccess = true
            }
        }
        if (!anySuccess) {
            return CoreActionResult.Unavailable("Could not register push notifications with the connected host.")
        }
        _state.update {
            it.copy(
                registered = newlyRegistered.isNotEmpty(),
                registeredEnvironments = newlyRegistered.toSet(),
                tokenFingerprint = fingerprint,
            )
        }
        onStateChanged(_state.value)
        return CoreActionResult.Accepted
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
        for (envId in targets) {
            val deviceId = deviceIdForEnvironment(envId).ifBlank { "android-phone" }
            runCatching { gateway.unregister(envId, deviceId) }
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

    fun isRegisteredFor(environmentId: String): Boolean {
        val current = _state.value
        return current.registered && (environmentId in current.registeredEnvironments)
    }

    fun clearEnvironment(environmentId: String) {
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
