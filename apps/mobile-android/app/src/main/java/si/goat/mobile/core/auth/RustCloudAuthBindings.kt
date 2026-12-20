package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.features.library.projects.sanitizeAccountError
import java.net.URI
import java.net.URLDecoder
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64

/**
 * Zero-reflection, R8-safe 1:1 binding for Rust `CloudAuthManagerHandle`
 * (`crates/goat2-client-ffi/src/cloud_auth_ffi.rs`).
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

/** 1:1 mirror of Rust `CloudAuthManagerHandle` UniFFI exports. */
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
    private const val MAX_TOKEN_BYTES = 16_384
    private const val MAX_DPOP_NONCE_BYTES = 512
    private const val MIN_OAUTH_STATE_LEN = 16
    private const val RUST_DEFAULT_VAULT_NAMESPACE = "goat.cloud.default"
    private val VAULT_NAMESPACE_REGEX = Regex("^[A-Za-z0-9._-]{1,128}$")
    private val ALLOWED_HTTP_METHODS = setOf("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS")
    private val ALLOWED_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev")

    @Volatile
    private var factoryOverride: ((RustSecretStoreBridge, RustDpopSignerBridge, FfiCloudAuthConfig) -> RustCloudAuthManagerBinding)? = null

    internal fun setFactoryOverrideForTests(
        factory: ((RustSecretStoreBridge, RustDpopSignerBridge, FfiCloudAuthConfig) -> RustCloudAuthManagerBinding)?,
    ) { factoryOverride = factory }

    internal fun resetForTests() { factoryOverride = null }

    fun open(
        secretStore: RustSecretStoreBridge,
        dpopSigner: RustDpopSignerBridge,
        config: FfiCloudAuthConfig = FfiCloudAuthConfig(),
    ): RustCloudAuthManagerBinding {
        validateConfig(config)
        factoryOverride?.let { return it(secretStore, dpopSigner, config) }
        // BETA7_DIRECT_UNIFFI_BIND:
        //   val handle = expo.modules.goatpenrs.core.CloudAuthManagerHandle(secretStore, dpopSigner, config)
        //   return DirectCloudAuthManagerBinding(handle)
        return InProcessCloudAuthManager(secretStore, dpopSigner, config)
    }

    internal fun validateConfig(config: FfiCloudAuthConfig) {
        if (!VAULT_NAMESPACE_REGEX.matches(config.vaultNamespace) || config.maxDpopNonceOrigins !in 1..256) {
            throw FfiCloudAuthException.InvalidInput()
        }
    }

    internal fun vaultTokensKey(vaultNamespace: String): String =
        if (vaultNamespace == RUST_DEFAULT_VAULT_NAMESPACE) MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY
        else "${MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY}.$vaultNamespace"

    /** Rust-parity OAuth callback verifier (`crates/goat2-client-core/src/cloud_auth/validator.rs`). */
    fun verifyOAuthCallbackStrict(
        callbackUrl: String,
        expectedRedirectUri: String,
        expectedState: String,
    ): FfiOAuthCallbackResult {
        if (!isAllowedRedirectUri(expectedRedirectUri) || expectedState.length < MIN_OAUTH_STATE_LEN || hasControlChar(expectedState)) {
            throw FfiCloudAuthException.InvalidCallback("Invalid OAuth session parameters.")
        }
        val parsed = runCatching { URI(callbackUrl) }.getOrNull()
            ?: throw FfiCloudAuthException.InvalidCallback("Malformed OAuth callback URL.")
        val expected = runCatching { URI(expectedRedirectUri) }.getOrNull()
            ?: throw FfiCloudAuthException.InvalidCallback("Invalid OAuth redirect URI.")
        if (!parsed.scheme.equals(expected.scheme, ignoreCase = true) || !parsed.host.equals(expected.host, ignoreCase = true) ||
            parsed.path != expected.path || parsed.rawUserInfo != null || parsed.port != -1 || parsed.rawFragment != null
        ) {
            throw FfiCloudAuthException.InvalidCallback("OAuth callback did not match the allowlisted app redirect URI.")
        }
        var returnedState: String? = null
        var seenError = false
        var errorParam: String? = null
        var handoff: String? = null
        var code: String? = null
        var handoffCode: String? = null
        for (pair in parsed.rawQuery.orEmpty().split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val key = decodeQueryPart(if (eq >= 0) pair.substring(0, eq) else pair)
            val value = decodeQueryPart(if (eq >= 0) pair.substring(eq + 1) else "")
            when (key) {
                "state" -> if (returnedState != null) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth state parameter.") else returnedState = value
                "error" -> if (seenError) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth error parameter.") else { seenError = true; if (value.isNotEmpty()) errorParam = value }
                "handoff" -> if (handoff != null) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth handoff parameter.") else handoff = value
                "code" -> if (code != null) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth code parameter.") else code = value
                "handoff_code" -> if (handoffCode != null) throw FfiCloudAuthException.InvalidCallback("Duplicate OAuth handoff_code parameter.") else handoffCode = value
            }
        }
        val state = returnedState ?: throw FfiCloudAuthException.InvalidCallback("OAuth state mismatch. Please try signing in again.")
        if (!constantTimeEqual(state, expectedState)) throw FfiCloudAuthException.InvalidCallback("OAuth state mismatch. Please try signing in again.")
        if (errorParam != null) {
            throw FfiCloudAuthException.InvalidCallback("OAuth authorization was denied.", providerError = sanitizeAccountError(IllegalStateException(errorParam)))
        }
        val rawCode = (handoff ?: code ?: handoffCode)?.trim().orEmpty()
        if (rawCode.isEmpty() || rawCode.length > MAX_TOKEN_BYTES || hasControlChar(rawCode)) {
            throw FfiCloudAuthException.InvalidCallback("OAuth callback did not include an authorization code.")
        }
        return FfiOAuthCallbackResult(code = rawCode, state = state)
    }

    internal fun isAllowedRedirectUri(raw: String): Boolean {
        val uri = runCatching { URI(raw) }.getOrNull() ?: return false
        return uri.scheme?.lowercase() in ALLOWED_SCHEMES && uri.rawUserInfo == null && uri.port == -1 &&
            uri.host?.lowercase() == "oauth" && uri.path == "/callback" && uri.rawQuery == null && uri.rawFragment == null
    }

    internal fun constantTimeEqual(a: String, b: String): Boolean =
        a.isNotEmpty() && b.isNotEmpty() && MessageDigest.isEqual(a.toByteArray(Charsets.UTF_8), b.toByteArray(Charsets.UTF_8))

    private fun decodeQueryPart(raw: String): String = runCatching { URLDecoder.decode(raw, "UTF-8") }.getOrDefault(raw)
    private fun hasControlChar(value: String): Boolean = value.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }
    private fun isPrintableAscii(value: String): Boolean = value.all { it.code in 0x21..0x7E }

    private fun normalizeDpopHtu(raw: String, allowLoopbackHttp: Boolean): Pair<String, String> {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || hasControlChar(trimmed)) throw FfiCloudAuthException.OriginRejected()
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: throw FfiCloudAuthException.OriginRejected()
        if (uri.rawUserInfo != null) throw FfiCloudAuthException.OriginRejected()
        val scheme = uri.scheme?.lowercase() ?: throw FfiCloudAuthException.OriginRejected()
        val host = uri.host?.lowercase() ?: throw FfiCloudAuthException.OriginRejected()
        val isLoopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]" || host == "::1"
        if (scheme != "https" && !(allowLoopbackHttp && scheme == "http" && isLoopback)) throw FfiCloudAuthException.OriginRejected()
        val portSuffix = if (uri.port != -1 && !(scheme == "https" && uri.port == 443) && !(scheme == "http" && uri.port == 80)) ":${uri.port}" else ""
        val origin = "$scheme://$host$portSuffix"
        return "$origin${uri.rawPath.orEmpty().ifEmpty { "/" }}" to origin
    }

    private fun computeJwkThumbprint(jwk: FfiDpopPublicJwk): String {
        if (jwk.kty != "EC" || jwk.crv != "P-256") throw FfiCloudAuthException.DpopFailed()
        if (!isCanonicalB64Url32NonZero(jwk.x) || !isCanonicalB64Url32NonZero(jwk.y)) {
            throw FfiCloudAuthException.DpopFailed()
        }
        return b64UrlEncode(sha256("""{"crv":"P-256","kty":"EC","x":"${jwk.x}","y":"${jwk.y}"}""".toByteArray(Charsets.UTF_8)))
    }

    private fun isCanonicalB64Url32NonZero(raw: String): Boolean {
        if (raw.contains('=')) return false
        val decoded = runCatching { Base64.getUrlDecoder().decode(raw) }.getOrNull() ?: return false
        return decoded.size == 32 && decoded.any { it != 0.toByte() } && b64UrlEncode(decoded) == raw
    }

    private class InProcessCloudAuthManager(
        private val secretStore: RustSecretStoreBridge,
        private val dpopSigner: RustDpopSignerBridge,
        private val config: FfiCloudAuthConfig,
    ) : RustCloudAuthManagerBinding {
        private val lock = Any()
        private val random = SecureRandom()
        private val vaultKey = vaultTokensKey(config.vaultNamespace)
        private var sessionGeneration = 0L
        private var refreshEpoch = 0L
        private var inFlightRefresh: FfiRefreshTicket? = null
        private var revokedLatched = false
        private var revokedAccountId: String? = null
        private var wipeFailed = false
        private var tokens: FfiCloudTokensInput? = null
        private val nonces = LinkedHashMap<String, String>(16, 0.75f, true)

        override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? = synchronized(lock) {
            if (wipeFailed || revokedLatched) throw FfiCloudAuthException.Conflict()
            val raw = runCatching { secretStore.getSecret(vaultKey) }.getOrElse { throw FfiCloudAuthException.SecretStoreFailed() }
            if (raw.isNullOrBlank()) {
                if (tokens != null || inFlightRefresh != null) { sessionGeneration += 1L; tokens = null; inFlightRefresh = null; nonces.clear() }
                return null
            }
            val parsed = decodeTokens(raw) ?: throw FfiCloudAuthException.Conflict()
            validateTokens(parsed)
            sessionGeneration += 1L; inFlightRefresh = null; nonces.clear(); tokens = parsed
            toMeta(parsed, nowMs)
        }

        override fun signIn(tokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = synchronized(lock) {
            validateTokens(tokens)
            runCatching { secretStore.setSecret(vaultKey, encodeTokens(tokens)) }.getOrElse { throw FfiCloudAuthException.SecretStoreFailed() }
            sessionGeneration += 1L; inFlightRefresh = null; revokedLatched = false; revokedAccountId = null; wipeFailed = false; nonces.clear(); this.tokens = tokens
            toMeta(tokens, nowMs)
        }

        override fun sessionMeta(nowMs: Long): FfiCloudSessionMeta? = synchronized(lock) {
            tokens?.let { toMeta(it, nowMs) } ?: revokedAccountId?.let { FfiCloudSessionMeta(it, FfiCloudSessionState.REVOKED, null) }
        }

        override fun sessionState(nowMs: Long): FfiCloudSessionState = synchronized(lock) {
            if (revokedLatched) FfiCloudSessionState.REVOKED else sessionMeta(nowMs)?.state ?: FfiCloudSessionState.SIGNED_OUT
        }

        override fun verifyOAuthCallback(callbackUrl: String, expectedRedirectUri: String, expectedState: String): FfiOAuthCallbackResult =
            verifyOAuthCallbackStrict(callbackUrl, expectedRedirectUri, expectedState)

        override fun beginRefresh(nowMs: Long, force: Boolean): FfiRefreshStartOutcome = synchronized(lock) {
            val current = tokens ?: throw FfiCloudAuthException.SignedOut()
            if (!force && nowMs + config.refreshSkewMs < current.expiresAtMs) return FfiRefreshStartOutcome.FreshTokenAvailable(current.expiresAtMs)
            inFlightRefresh?.let { return FfiRefreshStartOutcome.InFlight(it.refreshEpoch) }
            refreshEpoch += 1L
            FfiRefreshTicket(sessionGeneration, refreshEpoch).also { inFlightRefresh = it }
                .let { FfiRefreshStartOutcome.Proceed(it.sessionGeneration, it.refreshEpoch) }
        }

        override fun commitRefresh(ticket: FfiRefreshTicket, newTokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = synchronized(lock) {
            val active = tokens ?: throw FfiCloudAuthException.Conflict()
            if (inFlightRefresh != ticket || ticket.sessionGeneration != sessionGeneration || newTokens.accountId != active.accountId) {
                throw FfiCloudAuthException.Conflict()
            }
            validateTokens(newTokens)
            runCatching { secretStore.setSecret(vaultKey, encodeTokens(newTokens)) }.getOrElse { throw FfiCloudAuthException.SecretStoreFailed() }
            sessionGeneration += 1L; inFlightRefresh = null; tokens = newTokens
            toMeta(newTokens, nowMs)
        }

        override fun abortRefresh(ticket: FfiRefreshTicket): Boolean = synchronized(lock) {
            if (inFlightRefresh == ticket && ticket.sessionGeneration == sessionGeneration) { inFlightRefresh = null; true } else false
        }

        override fun recordDpopNonce(targetUrl: String, nonce: String): String = synchronized(lock) {
            if (nonce.isEmpty() || nonce.length > MAX_DPOP_NONCE_BYTES || !isPrintableAscii(nonce)) throw FfiCloudAuthException.DpopFailed()
            val (_, origin) = normalizeDpopHtu(targetUrl, config.allowLoopbackHttp)
            nonces[origin] = nonce
            val maxOrigins = config.maxDpopNonceOrigins.coerceAtLeast(1)
            val iter = nonces.entries.iterator()
            while (nonces.size > maxOrigins && iter.hasNext()) { iter.next(); iter.remove() }
            origin
        }

        override fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String?, issuedAtSecs: Long, bindAccessToken: Boolean): FfiDpopProofResult {
            if (issuedAtSecs <= 0L) throw FfiCloudAuthException.DpopFailed()
            val htm = httpMethod.trim().uppercase()
            if (htm !in ALLOWED_HTTP_METHODS) throw FfiCloudAuthException.DpopFailed()
            val (htu, origin) = normalizeDpopHtu(targetUrl, config.allowLoopbackHttp)
            val (effectiveNonce, accessToken, expectedJkt, observedGen) = synchronized(lock) {
                val tok = if (bindAccessToken) tokens?.accessToken ?: throw FfiCloudAuthException.SignedOut() else null
                val jkt = if (bindAccessToken) tokens?.dpopThumbprint else null
                Quad(nonce ?: nonces[origin], tok, jkt, sessionGeneration)
            }
            if (effectiveNonce != null && (effectiveNonce.isEmpty() || effectiveNonce.length > MAX_DPOP_NONCE_BYTES || !isPrintableAscii(effectiveNonce))) {
                throw FfiCloudAuthException.DpopFailed()
            }
            val jwk = runCatching { dpopSigner.publicKeyJwk() }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() }
            val jkt = computeJwkThumbprint(jwk)
            if (expectedJkt != null && expectedJkt != jkt) throw FfiCloudAuthException.DpopFailed()
            val jti = generateUuidV4()
            val headerJson = JSONObject().put("typ", "dpop+jwt").put("alg", "ES256")
                .put("jwk", JSONObject().put("kty", jwk.kty).put("crv", jwk.crv).put("x", jwk.x).put("y", jwk.y)).toString()
            val payloadJson = JSONObject().put("htm", htm).put("htu", htu).put("jti", jti).put("iat", issuedAtSecs).apply {
                accessToken?.let { put("ath", b64UrlEncode(sha256(it.toByteArray(Charsets.UTF_8)))) }
                effectiveNonce?.let { put("nonce", it) }
            }.toString()
            val signingInput = "${b64UrlEncode(headerJson.toByteArray(Charsets.UTF_8))}.${b64UrlEncode(payloadJson.toByteArray(Charsets.UTF_8))}"
            val sig = runCatching { dpopSigner.signEs256(signingInput.toByteArray(Charsets.UTF_8)) }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() }
            if (sig.size != 64 || sig.copyOfRange(0, 32).all { it == 0.toByte() } || sig.copyOfRange(32, 64).all { it == 0.toByte() }) {
                throw FfiCloudAuthException.DpopFailed()
            }
            synchronized(lock) { if (bindAccessToken && sessionGeneration != observedGen) throw FfiCloudAuthException.Conflict() }
            return FfiDpopProofResult("$signingInput.${b64UrlEncode(sig)}", jkt, htm, htu, jti, issuedAtSecs, effectiveNonce)
        }

        override fun publicKeyThumbprint(): String =
            computeJwkThumbprint(runCatching { dpopSigner.publicKeyJwk() }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() })

        override fun signOut() = teardown(revoked = false)
        override fun markRevoked() = teardown(revoked = true)

        private fun teardown(revoked: Boolean) = synchronized(lock) {
            val priorAccountId = tokens?.accountId ?: revokedAccountId
            sessionGeneration += 1L; inFlightRefresh = null; tokens = null; nonces.clear()
            revokedLatched = revoked
            revokedAccountId = if (revoked) priorAccountId else null
            runCatching { secretStore.deleteSecret(vaultKey) }.onFailure { wipeFailed = true; throw FfiCloudAuthException.SecretStoreFailed() }
            wipeFailed = false
        }

        private fun toMeta(t: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = FfiCloudSessionMeta(
            accountId = t.accountId,
            state = if (t.expiresAtMs > 0L && nowMs + config.refreshSkewMs >= t.expiresAtMs) FfiCloudSessionState.REFRESH_REQUIRED else FfiCloudSessionState.AUTHENTICATED,
            expiresAtMs = t.expiresAtMs.takeIf { it > 0L },
        )

        private fun validateTokens(t: FfiCloudTokensInput) {
            if (t.accountId.isEmpty() || t.accountId.length > 256 || t.accountId.trim() != t.accountId || hasControlChar(t.accountId)) {
                throw FfiCloudAuthException.InvalidInput()
            }
            if (t.accessToken.isEmpty() || t.accessToken.length > MAX_TOKEN_BYTES || !isPrintableAscii(t.accessToken) || t.expiresAtMs <= 0L) {
                throw FfiCloudAuthException.InvalidInput()
            }
            t.refreshToken?.let { if (it.isEmpty() || it.length > MAX_TOKEN_BYTES || !isPrintableAscii(it)) throw FfiCloudAuthException.InvalidInput() }
            t.dpopThumbprint?.let { if (!isCanonicalB64Url32NonZero(it)) throw FfiCloudAuthException.InvalidInput() }
        }

        private fun encodeTokens(t: FfiCloudTokensInput): String = JSONObject().put("v", 1).put("accountId", t.accountId)
            .put("accessToken", t.accessToken).put("expiresAtMs", t.expiresAtMs).apply {
                t.refreshToken?.let { put("refreshToken", it) }
                t.dpopThumbprint?.let { put("dpopThumbprint", it) }
            }.toString()

        private fun decodeTokens(raw: String): FfiCloudTokensInput? = runCatching {
            val o = JSONObject(raw)
            if (o.optInt("v", 0) != 1) return null
            FfiCloudTokensInput(
                o.getString("accountId"), o.getString("accessToken"),
                o.optString("refreshToken", "").ifEmpty { null }, o.optLong("expiresAtMs", 0L),
                o.optString("dpopThumbprint", "").ifEmpty { null },
            )
        }.getOrNull()

        private fun generateUuidV4(): String {
            val b = ByteArray(16).also(random::nextBytes)
            b[6] = ((b[6].toInt() and 0x0F) or 0x40).toByte()
            b[8] = ((b[8].toInt() and 0x3F) or 0x80).toByte()
            val hex = "0123456789abcdef"
            return buildString(36) {
                for (i in b.indices) {
                    if (i == 4 || i == 6 || i == 8 || i == 10) append('-')
                    val v = b[i].toInt() and 0xFF
                    append(hex[v ushr 4]); append(hex[v and 0x0F])
                }
            }
        }

        private data class Quad<A, B, C, D>(val a: A, val b: B, val c: C, val d: D)
    }
}
