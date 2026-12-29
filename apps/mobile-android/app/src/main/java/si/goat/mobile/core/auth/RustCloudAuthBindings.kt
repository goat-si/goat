package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.ffi.MobileCoreStandInSeam
import si.goat.mobile.core.rpc.optNullableString
import si.goat.mobile.features.library.projects.sanitizeAccountError
import java.net.URI
import java.net.URLDecoder
import java.security.MessageDigest

/**
 * Zero-reflection, R8-safe 1:1 binding for Rust `CloudAuthManagerHandle`
 * (`crates/goat2-client-ffi/src/cloud_auth_ffi.rs`), wired directly through
 * [DirectCloudAuthUniFfi] with a headless-JVM-only fallback when native `.so` is absent.
 */

enum class FfiCloudSessionState { SIGNED_OUT, AUTHENTICATED, REFRESH_REQUIRED, REVOKED }

data class FfiCloudSessionMeta(val accountId: String, val state: FfiCloudSessionState, val expiresAtMs: Long?)

data class FfiCloudAuthConfig(
    val vaultNamespace: String = DEFAULT_VAULT_NAMESPACE,
    val allowLoopbackHttp: Boolean = false,
    val refreshSkewMs: Long = 60_000L,
    val maxDpopNonceOrigins: Int = 64,
    val stateDirPath: String? = null,
) {
    companion object {
        const val DEFAULT_VAULT_NAMESPACE: String = "goat.mobile.android"
    }
}

data class FfiRefreshTicket(val sessionGeneration: Long, val refreshEpoch: Long)

sealed interface FfiRefreshStartOutcome {
    data class FreshTokenAvailable(val expiresAtMs: Long) : FfiRefreshStartOutcome
    data class Proceed(val sessionGeneration: Long, val refreshEpoch: Long) : FfiRefreshStartOutcome
    data class InFlight(val refreshEpoch: Long) : FfiRefreshStartOutcome
}

/** Opaque redacted credential carrier matching Rust `FfiCloudTokensInput` (never a data class). */
class FfiCloudTokensInput(
    val accountId: String,
    internal val accessToken: String,
    internal val refreshToken: String?,
    val expiresAtMs: Long,
    val dpopThumbprint: String?,
) {
    override fun toString(): String =
        "FfiCloudTokensInput(accountId=$accountId, accessToken=[REDACTED], refreshToken=[REDACTED])"
}

/** Opaque redacted RFC 9449 DPoP proof carrier matching Rust `FfiDpopProofResult`. */
class FfiDpopProofResult(
    private val proofJwt: String,
    private val jwkThumbprint: String,
    private val htm: String,
    private val htu: String,
    private val jti: String,
    private val issuedAtSecs: Long,
    private val nonceUsed: String?,
) {
    fun proofJwt(): String = proofJwt
    fun jwkThumbprint(): String = jwkThumbprint
    fun htm(): String = htm
    fun htu(): String = htu
    fun jti(): String = jti
    fun issuedAtSecs(): Long = issuedAtSecs
    fun nonceUsed(): String? = nonceUsed
    override fun toString(): String = "FfiDpopProofResult(htm=$htm, htu=$htu, jkt=$jwkThumbprint, proofJwt=[REDACTED])"
}

/** Opaque redacted OAuth callback payload matching Rust `FfiOAuthCallbackResult`. */
class FfiOAuthCallbackResult(private val code: String, private val state: String) {
    fun code(): String = code
    fun state(): String = state
    override fun toString(): String = "FfiOAuthCallbackResult(code=[REDACTED], state=[REDACTED])"
}

sealed class FfiCloudAuthException(message: String) : Exception(message) {
    class SignedOut : FfiCloudAuthException("no active cloud session")
    class InvalidCallback(reason: String = "invalid OAuth callback URL", val providerError: String? = null) : FfiCloudAuthException(reason)
    class DpopFailed(reason: String = "DPoP proof minting failed") : FfiCloudAuthException(reason)
    class OriginRejected(reason: String = "origin rejected by security policy") : FfiCloudAuthException(reason)
    class InvalidInput(reason: String = "invalid cloud auth input") : FfiCloudAuthException(reason)
    class Conflict(reason: String = "cloud auth state conflict") : FfiCloudAuthException(reason)
    class SecretStoreFailed(reason: String = "platform secret store operation failed") : FfiCloudAuthException(reason)
    class DpopSignerFailed(reason: String = "platform DPoP signer operation failed") : FfiCloudAuthException(reason)
}

/** 1:1 contract of Rust `CloudAuthManagerHandle` UniFFI exports. */
interface RustCloudAuthManagerBinding {
    fun restoreSession(nowMs: Long): FfiCloudSessionMeta?
    fun signIn(tokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta
    fun sessionMeta(nowMs: Long): FfiCloudSessionMeta?
    fun sessionState(nowMs: Long): FfiCloudSessionState
    fun verifyOAuthCallback(callbackUrl: String, expectedRedirectUri: String, expectedState: String): FfiOAuthCallbackResult
    fun beginRefresh(nowMs: Long, force: Boolean): FfiRefreshStartOutcome
    fun commitRefresh(ticket: FfiRefreshTicket, newTokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta
    fun abortRefresh(ticket: FfiRefreshTicket): Boolean
    fun recordDpopNonce(targetUrl: String, nonce: String): String
    fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String?, issuedAtSecs: Long, bindAccessToken: Boolean): FfiDpopProofResult
    fun publicKeyThumbprint(): String
    fun signOut()
    fun markRevoked()
}

object RustCloudAuthManagerAdapter {
    internal const val MAX_TOKEN_BYTES = 16_384
    private const val MIN_OAUTH_STATE_LEN = 16
    private const val RUST_DEFAULT_VAULT_NAMESPACE = "goat.cloud.default"
    private val VAULT_NAMESPACE_REGEX = Regex("^[A-Za-z0-9._-]{1,128}$")
    internal val ALLOWED_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev")

    @Volatile
    private var factoryOverride: ((RustSecretStoreBridge, RustDpopSignerBridge, FfiCloudAuthConfig) -> RustCloudAuthManagerBinding)? = null

    @Volatile
    internal var directOpener: (RustSecretStoreBridge, RustDpopSignerBridge, FfiCloudAuthConfig) -> RustCloudAuthManagerBinding? =
        DirectCloudAuthUniFfi::openCloudAuthManager

    @Volatile
    internal var directDefaultConfigProvider: () -> FfiCloudAuthConfig? =
        DirectCloudAuthUniFfi::defaultCloudAuthConfig

    internal fun setFactoryOverrideForTests(
        factory: ((RustSecretStoreBridge, RustDpopSignerBridge, FfiCloudAuthConfig) -> RustCloudAuthManagerBinding)?,
    ) { factoryOverride = factory }

    internal fun resetForTests() {
        factoryOverride = null
        directOpener = DirectCloudAuthUniFfi::openCloudAuthManager
        directDefaultConfigProvider = DirectCloudAuthUniFfi::defaultCloudAuthConfig
    }

    /** Returns canonical Rust default config when native FFI is available, else JVM defaults. */
    fun defaultConfig(): FfiCloudAuthConfig = directDefaultConfigProvider() ?: FfiCloudAuthConfig()

    /**
     * Opens the authoritative Rust `CloudAuthManagerHandle` via [DirectCloudAuthUniFfi].
     * Rust [FfiCloudAuthException] errors propagate immediately without fallback; the compact
     * the stand-in is used ONLY when native `.so` is absent on headless JVM tests.
     */
    fun open(
        secretStore: RustSecretStoreBridge,
        dpopSigner: RustDpopSignerBridge,
        config: FfiCloudAuthConfig = FfiCloudAuthConfig(),
    ): RustCloudAuthManagerBinding {
        validateConfig(config)
        factoryOverride?.let { return it(secretStore, dpopSigner, config) }
        directOpener(secretStore, dpopSigner, config)?.let { return it }
        return MobileCoreStandInSeam.openCloudAuth(secretStore, dpopSigner, config)
    }

    internal fun validateConfig(config: FfiCloudAuthConfig) {
        if (!VAULT_NAMESPACE_REGEX.matches(config.vaultNamespace) || config.vaultNamespace.contains("..") || config.maxDpopNonceOrigins !in 1..256) {
            throw FfiCloudAuthException.InvalidInput()
        }
    }

    internal fun vaultTokensKey(vaultNamespace: String): String =
        if (vaultNamespace == RUST_DEFAULT_VAULT_NAMESPACE) MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY
        else "${MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY}.$vaultNamespace"

    /** Strict OAuth callback verifier (parity with Rust `cloud_auth/validator.rs`). */
    fun verifyOAuthCallbackStrict(callbackUrl: String, expectedRedirectUri: String, expectedState: String): FfiOAuthCallbackResult {
        if (!isAllowedRedirectUri(expectedRedirectUri) || expectedState.length < MIN_OAUTH_STATE_LEN || hasCtrl(expectedState)) {
            throw FfiCloudAuthException.InvalidCallback("Invalid OAuth session parameters.")
        }
        val parsed = runCatching { URI(callbackUrl.trim()) }.getOrNull() ?: throw FfiCloudAuthException.InvalidCallback("Malformed OAuth callback URL.")
        val expected = runCatching { URI(expectedRedirectUri) }.getOrNull() ?: throw FfiCloudAuthException.InvalidCallback("Invalid OAuth redirect URI.")
        if (!parsed.rawFragment.isNullOrEmpty()) {
            throw FfiCloudAuthException.InvalidCallback("OAuth callback included an unexpected URL fragment.")
        }
        val normalizedPath = if (parsed.path == "/callback/") "/callback" else parsed.path
        if (!parsed.scheme.equals(expected.scheme, true) || !parsed.host.equals(expected.host, true) ||
            normalizedPath != expected.path || parsed.rawUserInfo != null || parsed.port != -1
        ) throw FfiCloudAuthException.InvalidCallback("OAuth callback did not match the allowlisted app redirect URI.")

        val seen = HashMap<String, String>()
        for (pair in parsed.rawQuery.orEmpty().split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val key = decodePart(if (eq >= 0) pair.substring(0, eq) else pair)
            val value = decodePart(if (eq >= 0) pair.substring(eq + 1) else "")
            if (key in setOf("state", "error", "handoff", "code", "handoff_code")) {
                if (seen.put(key, value) != null) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth $key parameter.")
            }
        }
        val state = seen["state"] ?: throw FfiCloudAuthException.InvalidCallback("OAuth state mismatch. Please try signing in again.")
        if (!constantTimeEqual(state, expectedState)) throw FfiCloudAuthException.InvalidCallback("OAuth state mismatch. Please try signing in again.")
        seen["error"]?.takeIf { it.isNotEmpty() }?.let {
            throw FfiCloudAuthException.InvalidCallback("OAuth authorization was denied.", sanitizeAccountError(IllegalStateException(it)))
        }
        val rawCode = (seen["handoff"] ?: seen["code"] ?: seen["handoff_code"])?.trim().orEmpty()
        if (rawCode.isEmpty() || rawCode.length > MAX_TOKEN_BYTES || hasCtrl(rawCode)) {
            throw FfiCloudAuthException.InvalidCallback("OAuth callback did not include an authorization code.")
        }
        return FfiOAuthCallbackResult(rawCode, state)
    }

    internal fun isAllowedRedirectUri(raw: String): Boolean {
        val u = runCatching { URI(raw) }.getOrNull() ?: return false
        return u.scheme?.lowercase() in ALLOWED_SCHEMES && u.rawUserInfo == null && u.port == -1 &&
            u.host?.lowercase() == "oauth" && u.path == "/callback" && u.rawQuery == null && u.rawFragment == null
    }

    internal fun constantTimeEqual(a: String, b: String): Boolean =
        a.isNotEmpty() && b.isNotEmpty() && MessageDigest.isEqual(a.toByteArray(Charsets.UTF_8), b.toByteArray(Charsets.UTF_8))

    private fun decodePart(raw: String): String = runCatching { URLDecoder.decode(raw, "UTF-8") }.getOrDefault(raw)
    internal fun hasCtrl(s: String): Boolean = s.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }
}
