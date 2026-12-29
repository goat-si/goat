package si.goat.mobile.features.settings.provideraccounts

import java.net.URI
import java.util.Locale
import org.json.JSONObject
import si.goat.mobile.features.threads.ProviderAccountSeed
import si.goat.mobile.features.threads.normalizeProviderAccent
import si.goat.mobile.features.threads.maskProviderLabel
import si.goat.mobile.features.threads.providerAccountLooks
import si.goat.mobile.features.threads.providerInstanceDisplayName

/** `ProviderAuthPhase` (`crates/goat2-contracts/src/provider.rs:24-35`). */
enum class ProviderAuthPhase(val wire: String) {
    IDLE("idle"),
    STARTING("starting"),
    WAITING("waiting"),
    VERIFYING("verifying"),
    SUCCEEDED("succeeded"),
    FAILED("failed"),
    CANCELLED("cancelled"),
    ;

    val isActive: Boolean
        get() = this == STARTING || this == WAITING || this == VERIFYING

    companion object {
        fun fromWire(raw: String?): ProviderAuthPhase? =
            entries.firstOrNull { it.wire.equals(raw?.trim(), ignoreCase = true) }
    }
}

/** `ProviderAuthMethod` (`crates/goat2-contracts/src/provider.rs:84-99`). */
data class ProviderAuthMethod(
    val id: String,
    val name: String,
    val type: String = "agent",
    val description: String? = null,
    val accountEmail: String? = null,
    val canRemove: Boolean = false,
)

/** `ProviderCredentialField` (`crates/goat2-contracts/src/provider.rs:272-277`). */
data class ProviderCredentialField(
    val name: String,
    val label: String,
    val secret: Boolean,
)

/** `ProviderAuthInteraction` (`crates/goat2-contracts/src/provider.rs:216-269`). */
sealed interface ProviderAuthInteraction {
    val id: String

    data class Browser(
        override val id: String,
        val url: String,
        val requiresConsent: Boolean,
        val acceptsCallback: Boolean = false,
    ) : ProviderAuthInteraction

    data class DeviceCode(
        override val id: String,
        val url: String,
        val userCode: String,
    ) : ProviderAuthInteraction

    data class Terminal(
        override val id: String,
        val output: String,
        val outputOffset: Long? = null,
        val acceptsCallback: Boolean = false,
    ) : ProviderAuthInteraction

    data class Credentials(
        override val id: String,
        val fields: List<ProviderCredentialField>,
    ) : ProviderAuthInteraction
}

/**
 * `ProviderAuthResponse` (`crates/goat2-contracts/src/provider.rs:106-156`).
 * Secret-carrying variants redact values in [toString].
 */
sealed interface ProviderAuthResponse {
    data class Browser(val action: String = ACTION_ACCEPT) : ProviderAuthResponse {
        companion object {
            const val ACTION_ACCEPT: String = "accept"
            const val ACTION_DECLINE: String = "decline"
        }
    }

    class Terminal(
        val data: String,
        val cols: Int? = null,
        val rows: Int? = null,
    ) : ProviderAuthResponse {
        override fun toString(): String = "Terminal(data=<redacted>, cols=$cols, rows=$rows)"
        override fun equals(other: Any?): Boolean =
            other is Terminal && data == other.data && cols == other.cols && rows == other.rows
        override fun hashCode(): Int = (data.hashCode() * 31 + (cols ?: 0)) * 31 + (rows ?: 0)
    }

    class Credentials(
        val values: Map<String, String>,
    ) : ProviderAuthResponse {
        override fun toString(): String = "Credentials(keys=${values.keys.sorted()})"
        override fun equals(other: Any?): Boolean = other is Credentials && values == other.values
        override fun hashCode(): Int = values.hashCode()
    }
}

/** `ProviderAuthState` (`crates/goat2-contracts/src/provider.rs:301-345`). */
data class ProviderAuthState(
    val instanceId: String,
    val phase: ProviderAuthPhase,
    val flowId: String? = null,
    val authorizationUrl: String? = null,
    val expiresAt: String? = null,
    val message: String? = null,
    val methods: List<ProviderAuthMethod>? = null,
    val interaction: ProviderAuthInteraction? = null,
    val loopbackRelay: String? = null,
) {
    val isActive: Boolean get() = phase.isActive

    val signInUrl: String?
        get() = when (val current = interaction) {
            is ProviderAuthInteraction.Browser -> current.url
            is ProviderAuthInteraction.DeviceCode -> current.url
            else -> authorizationUrl
        }

    val acceptsCallback: Boolean
        get() = when (val current = interaction) {
            is ProviderAuthInteraction.Browser -> current.acceptsCallback
            is ProviderAuthInteraction.Terminal -> current.acceptsCallback
            null -> signInUrl != null
            else -> false
        }

    companion object {
        fun idle(instanceId: String): ProviderAuthState =
            ProviderAuthState(instanceId = instanceId, phase = ProviderAuthPhase.IDLE)
    }
}

/** `ServerProviderEntry` projection for Settings > Provider accounts. */
data class ProviderAccountRecord(
    val instanceId: String,
    val driver: String,
    val displayName: String,
    val enabled: Boolean,
    val installed: Boolean,
    val authStatus: String,
    val authType: String? = null,
    val email: String? = null,
    val canAuthenticate: Boolean = false,
    val canLogout: Boolean? = null,
    val documentationUrl: String? = null,
    val status: String = "ready",
    val freshness: String? = null,
    val authSourceInstanceId: String? = null,
    val authFlow: ProviderAuthState? = null,
    /** False when the computer listed this provider without a probe, so its sign-in state is unknown. */
    val probed: Boolean = true,
    val version: String? = null,
    val message: String? = null,
    /** Where the credentials come from (goat2-contracts probe.rs ProviderAuthSource), null when the computer does not say. */
    val authSource: String? = null,
    val planTier: String? = null,
    val authLabel: String? = null,
    /** Tells two accounts with one email apart. */
    val accountKey: String? = null,
    /** An address of its own that requests go to instead of the provider's. */
    val endpoint: String? = null,
    /** The name as the computer sent it, null when it sent none; [displayName] fills that in. An edit writes this one back. */
    val wireDisplayName: String? = null,
    val accountName: String? = null,
    val wireAccentColor: String? = null,
    /** The dot shown for the account: the computer's colour, one picked on this phone, or an automatic one. */
    val accentColor: String? = null,
    val hasSiblings: Boolean = false,
    /** Aside only: whether the host lets Aside's goat2 MCP server act as the running GOAT thread. */
    val shareActiveThreadMcp: Boolean = false,
) {
    val effectiveAuthState: ProviderAuthState
        get() = authFlow ?: ProviderAuthState.idle(instanceId)

    val isSignedIn: Boolean
        get() = authStatus.equals("authenticated", ignoreCase = true) ||
            effectiveAuthState.phase == ProviderAuthPhase.SUCCEEDED

    val canUseAuth: Boolean
        get() = enabled && installed && !status.equals("disabled", ignoreCase = true) &&
            (freshness == null || freshness == "live" || freshness == "curated_fallback" || !authStatus.equals("authenticated", ignoreCase = true)) &&
            (authSourceInstanceId == null || authSourceInstanceId == instanceId)

    val allowsLogout: Boolean
        get() = canLogout ?: canAuthenticate
}

data class ProviderEnvironmentSnapshot(
    val environmentId: String,
    val label: String,
    val connected: Boolean,
    val canManageProviders: Boolean,
    val canRefreshProviders: Boolean,
    val providers: List<ProviderAccountRecord>,
)

/** Fills in each account's dot and whether its driver has another account. [picked] answers the colour chosen on this phone. */
internal fun List<ProviderAccountRecord>.withAccountLooks(picked: (instanceId: String) -> String?): List<ProviderAccountRecord> {
    val looks = providerAccountLooks(map { ProviderAccountSeed(it.instanceId, it.driver, it.enabled, it.wireAccentColor, picked(it.instanceId)) })
    return map { record -> looks[record.instanceId]?.let { record.copy(accentColor = it.accent, hasSiblings = it.hasSiblings) } ?: record }
}

/** Wire JSON codec and URL/ANSI sanitizers for `HostFrame::Providers` and `provider_auth_*` RPCs. */
object ProviderAuthWireCodec {
    private const val MAX_TERMINAL_DATA_LEN = 4096
    private const val MAX_CALLBACK_URL_LEN = 16_384
    private const val MAX_CREDENTIAL_FIELDS = 16
    private const val MAX_CREDENTIAL_VALUE_LEN = 16_384

    fun parseProvidersFrame(root: JSONObject): List<ProviderAccountRecord>? {
        val arr = root.optJSONArray("providers") ?: return null
        val seenIds = HashSet<String>(arr.length())
        val out = ArrayList<ProviderAccountRecord>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: return null
            val instanceId = obj.optCleanString("instanceId") ?: return null
            val driver = obj.optCleanString("driver") ?: return null
            if (!seenIds.add(instanceId)) return null
            val authFlowObj = obj.optJSONObject("authFlow")
            val authFlow = if (authFlowObj != null) {
                val parsed = parseAuthState(authFlowObj) ?: return null
                if (parsed.instanceId != instanceId) return null
                parsed
            } else {
                null
            }
            val probe = obj.optJSONObject("probe")
            val probeAuth = probe?.optJSONObject("auth")
            val setup = obj.optJSONObject("setup")
            val manifest = obj.optJSONObject("capabilityManifest")
            val wireDisplayName = obj.optCleanString("displayName")
            val accountName = maskProviderLabel(obj.optCleanString("accountName"))
            val displayName = providerInstanceDisplayName(driver, instanceId, wireDisplayName, accountName)
            val enabled = if (obj.has("enabled") && !obj.isNull("enabled")) obj.optBoolean("enabled", true) else true
            val installed = probe?.optBoolean("installed", true) ?: true
            val probeStatus = probe?.optCleanString("status") ?: "ready"
            val authStatus = probeAuth?.optCleanString("status") ?: "unauthenticated"
            val authType = probeAuth?.optCleanString("type")
            val email = probeAuth?.optCleanString("email")
            val canLogout = if (probeAuth != null && probeAuth.has("canLogout") && !probeAuth.isNull("canLogout")) {
                probeAuth.optBoolean("canLogout")
            } else {
                null
            }
            val canAuthenticate = setup?.optBoolean("canAuthenticate", false) ?: false
            val docsUrl = parseSafeHttpUrl(setup?.optCleanString("documentationUrl"))
            val freshness = manifest?.optCleanString("catalogFreshness") ?: probe?.optCleanString("catalogFreshness")
            val authSourceInstanceId = obj.optCleanString("authSourceInstanceId")
            out.add(
                ProviderAccountRecord(
                    instanceId = instanceId,
                    driver = driver,
                    displayName = displayName,
                    enabled = enabled,
                    installed = installed,
                    authStatus = authStatus,
                    authType = authType,
                    email = email,
                    canAuthenticate = canAuthenticate,
                    canLogout = canLogout,
                    documentationUrl = docsUrl,
                    status = probeStatus,
                    freshness = freshness,
                    authSourceInstanceId = authSourceInstanceId,
                    authFlow = authFlow,
                    probed = probe != null,
                    version = probe?.optCleanString("installedVersion") ?: probe?.optCleanString("version"),
                    message = probe?.optCleanString("message"),
                    authSource = probeAuth?.optCleanString("source"),
                    planTier = probeAuth?.optCleanString("planTier"),
                    authLabel = probeAuth?.optCleanString("label"),
                    accountKey = probeAuth?.optCleanString("workspaceId") ?: probeAuth?.optCleanString("profileId"),
                    endpoint = probeAuth?.optCleanString("endpoint"),
                    wireDisplayName = wireDisplayName,
                    accountName = accountName,
                    wireAccentColor = normalizeProviderAccent(obj.optCleanString("accentColor")),
                    shareActiveThreadMcp = driver == "aside" && obj.optBoolean("shareActiveThreadMcp", false),
                ),
            )
        }
        return out
    }

    fun parseAuthStateCommandResult(rawJson: String): ProviderAuthState? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val authObj = root.optJSONObject("authState")
            ?: root.optJSONObject("value")?.optJSONObject("authState")
            ?: root.takeIf { it.has("instanceId") && it.has("phase") }
            ?: return null
        return parseAuthState(authObj)
    }

    fun parseAuthState(obj: JSONObject): ProviderAuthState? {
        val instanceId = obj.optCleanString("instanceId") ?: return null
        val phase = ProviderAuthPhase.fromWire(obj.optCleanString("phase")) ?: return null
        val methodsArr = obj.optJSONArray("methods")
        val methods = methodsArr?.let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val m = arr.optJSONObject(i) ?: continue
                    val id = m.optCleanString("id") ?: continue
                    val name = m.optCleanString("name") ?: id
                    add(
                        ProviderAuthMethod(
                            id = id,
                            name = name,
                            type = m.optCleanString("type") ?: "agent",
                            description = m.optCleanString("description"),
                            accountEmail = m.optCleanString("accountEmail"),
                            canRemove = m.optBoolean("canRemove", false),
                        ),
                    )
                }
            }
        }
        val interaction = obj.optJSONObject("interaction")?.let(::parseInteraction)
        return ProviderAuthState(
            instanceId = instanceId,
            phase = phase,
            flowId = obj.optCleanString("flowId"),
            authorizationUrl = parseSafeHttpUrl(obj.optCleanString("authorizationUrl")),
            expiresAt = obj.optCleanString("expiresAt"),
            message = obj.optCleanString("message"),
            methods = methods,
            interaction = interaction,
            loopbackRelay = obj.optCleanString("loopbackRelay"),
        )
    }

    private fun parseInteraction(obj: JSONObject): ProviderAuthInteraction? {
        val id = obj.optCleanString("id") ?: return null
        return when (obj.optCleanString("type")) {
            "browser" -> {
                val url = parseSafeHttpUrl(obj.optCleanString("url")) ?: return null
                ProviderAuthInteraction.Browser(
                    id = id,
                    url = url,
                    requiresConsent = obj.optBoolean("requiresConsent", false),
                    acceptsCallback = obj.optBoolean("acceptsCallback", false),
                )
            }
            "deviceCode" -> {
                val url = parseSafeHttpUrl(obj.optCleanString("url")) ?: return null
                val userCode = obj.optCleanString("userCode") ?: return null
                ProviderAuthInteraction.DeviceCode(id = id, url = url, userCode = userCode)
            }
            "terminal" -> {
                val output = if (obj.isNull("output")) "" else obj.optString("output", "")
                val offset = if (obj.has("outputOffset") && !obj.isNull("outputOffset")) obj.optLong("outputOffset") else null
                ProviderAuthInteraction.Terminal(
                    id = id,
                    output = output,
                    outputOffset = offset,
                    acceptsCallback = obj.optBoolean("acceptsCallback", false),
                )
            }
            "credentials" -> {
                val fieldsArr = obj.optJSONArray("fields") ?: return null
                val fields = buildList(fieldsArr.length()) {
                    for (i in 0 until fieldsArr.length()) {
                        val f = fieldsArr.optJSONObject(i) ?: continue
                        val name = f.optCleanString("name") ?: continue
                        val label = f.optCleanString("label") ?: name
                        add(ProviderCredentialField(name = name, label = label, secret = f.optBoolean("secret", false)))
                    }
                }
                ProviderAuthInteraction.Credentials(id = id, fields = fields)
            }
            else -> null
        }
    }

    fun encodeAuthResponse(response: ProviderAuthResponse): JSONObject? {
        return when (response) {
            is ProviderAuthResponse.Browser -> {
                val action = response.action.trim().lowercase(Locale.US)
                if (action != ProviderAuthResponse.Browser.ACTION_ACCEPT && action != ProviderAuthResponse.Browser.ACTION_DECLINE) {
                    null
                } else {
                    JSONObject().put("type", "browser").put("action", action)
                }
            }
            is ProviderAuthResponse.Terminal -> {
                if (response.data.length > MAX_TERMINAL_DATA_LEN) {
                    null
                } else {
                    JSONObject().put("type", "terminal").put("data", response.data).apply {
                        val c = response.cols
                        val r = response.rows
                        if (c != null && r != null && c in 1..500 && r in 1..200) {
                            put("size", JSONObject().put("cols", c).put("rows", r))
                        }
                    }
                }
            }
            is ProviderAuthResponse.Credentials -> {
                if (response.values.size > MAX_CREDENTIAL_FIELDS) {
                    null
                } else {
                    val valuesObj = JSONObject()
                    for ((k, v) in response.values) {
                        val key = k.trim()
                        if (key.isEmpty() || key.length > 128 || v.length > MAX_CREDENTIAL_VALUE_LEN) return null
                        valuesObj.put(key, v)
                    }
                    JSONObject().put("type", "credentials").put("values", valuesObj)
                }
            }
        }
    }

    fun validateCallbackUrl(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.length > MAX_CALLBACK_URL_LEN) return null
        if (trimmed.any { it.isISOControl() }) return null
        return trimmed
    }

    fun parseSafeHttpUrl(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_CALLBACK_URL_LEN || trimmed.any { it.isISOControl() }) return null
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.US)
        if (scheme != "http" && scheme != "https") return null
        if (uri.host.isNullOrBlank()) return null
        return trimmed
    }

    /** Linear-time ANSI CSI escape stripper for terminal sign-in output (no catastrophic regex). */
    fun stripAnsi(raw: String): String {
        if (!raw.contains('\u001B')) return raw
        val out = StringBuilder(raw.length)
        var i = 0
        while (i < raw.length) {
            if (raw[i] == '\u001B' && i + 1 < raw.length && raw[i + 1] == '[') {
                i += 2
                while (i < raw.length) {
                    val ch = raw[i++]
                    if (ch in '@'..'~') break
                }
            } else {
                out.append(raw[i++])
            }
        }
        return out.toString()
    }

    private fun JSONObject.optCleanString(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key, "").trim().takeIf { it.isNotEmpty() }
}
