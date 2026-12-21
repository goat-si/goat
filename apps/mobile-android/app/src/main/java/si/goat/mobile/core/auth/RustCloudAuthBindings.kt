package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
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
    private const val MAX_TOKEN_BYTES = 16_384
    private const val MAX_DPOP_NONCE_BYTES = 512
    private const val MIN_OAUTH_STATE_LEN = 16
    private const val RUST_DEFAULT_VAULT_NAMESPACE = "goat.cloud.default"
    private val VAULT_NAMESPACE_REGEX = Regex("^[A-Za-z0-9._-]{1,128}$")
    private val ALLOWED_HTTP_METHODS = setOf("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS")
    private val ALLOWED_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev")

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
     * [JvmTestCloudAuthFallback] is used ONLY when native `.so` is absent on headless JVM tests.
     */
    fun open(
        secretStore: RustSecretStoreBridge,
        dpopSigner: RustDpopSignerBridge,
        config: FfiCloudAuthConfig = FfiCloudAuthConfig(),
    ): RustCloudAuthManagerBinding {
        validateConfig(config)
        factoryOverride?.let { return it(secretStore, dpopSigner, config) }
        directOpener(secretStore, dpopSigner, config)?.let { return it }
        return JvmTestCloudAuthFallback(secretStore, dpopSigner, config)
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
        val parsed = runCatching { URI(callbackUrl) }.getOrNull() ?: throw FfiCloudAuthException.InvalidCallback("Malformed OAuth callback URL.")
        val expected = runCatching { URI(expectedRedirectUri) }.getOrNull() ?: throw FfiCloudAuthException.InvalidCallback("Invalid OAuth redirect URI.")
        if (!parsed.scheme.equals(expected.scheme, true) || !parsed.host.equals(expected.host, true) ||
            parsed.path != expected.path || parsed.rawUserInfo != null || parsed.port != -1 || parsed.rawFragment != null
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
    private fun hasCtrl(s: String): Boolean = s.any { it.isISOControl() || it == '\u2028' || it == '\u2029' }
    private fun isPrintable(s: String): Boolean = s.all { it.code in 0x21..0x7E }

    private fun isCanonicalB64Url32(raw: String): Boolean {
        if (raw.contains('=')) return false
        val dec = b64UrlDecode(raw) ?: return false
        return dec.size == 32 && dec.any { it != 0.toByte() } && b64UrlEncode(dec) == raw
    }

    private fun thumbprint(jwk: FfiDpopPublicJwk): String {
        if (jwk.kty != "EC" || jwk.crv != "P-256" || !isCanonicalB64Url32(jwk.x) || !isCanonicalB64Url32(jwk.y)) {
            throw FfiCloudAuthException.DpopFailed()
        }
        return b64UrlEncode(sha256("""{"crv":"P-256","kty":"EC","x":"${jwk.x}","y":"${jwk.y}"}""".toByteArray(Charsets.UTF_8)))
    }

    private fun normalizeHtu(raw: String, allowLoopback: Boolean): Pair<String, String> {
        val t = raw.trim()
        val u = if (t.isEmpty() || hasCtrl(t)) null else runCatching { URI(t) }.getOrNull()
        val scheme = u?.scheme?.lowercase() ?: throw FfiCloudAuthException.OriginRejected()
        val host = u.host?.lowercase() ?: throw FfiCloudAuthException.OriginRejected()
        val loopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]" || host == "::1"
        if (u.rawUserInfo != null || (scheme != "https" && !(allowLoopback && scheme == "http" && loopback))) {
            throw FfiCloudAuthException.OriginRejected()
        }
        val port = if (u.port != -1 && !(scheme == "https" && u.port == 443) && !(scheme == "http" && u.port == 80)) ":${u.port}" else ""
        val origin = "$scheme://$host$port"
        return "$origin${u.rawPath.orEmpty().ifEmpty { "/" }}" to origin
    }

    /** Headless-JVM-only fallback used exclusively when native `.so` is absent (`uniffiStub`). */
    private class JvmTestCloudAuthFallback(
        private val store: RustSecretStoreBridge,
        private val signer: RustDpopSignerBridge,
        private val cfg: FfiCloudAuthConfig,
    ) : RustCloudAuthManagerBinding {
        private val lock = Any()
        private val vaultKey = vaultTokensKey(cfg.vaultNamespace)
        private var gen = 0L; private var epoch = 0L; private var inFlight: FfiRefreshTicket? = null
        private var revoked = false; private var revokedAcct: String? = null; private var wipeFailed = false
        private var tokens: FfiCloudTokensInput? = null
        private val nonces = LinkedHashMap<String, String>(16, 0.75f, true)

        override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? = synchronized(lock) {
            if (wipeFailed || revoked) throw FfiCloudAuthException.Conflict()
            val raw = runCatching { store.getSecret(vaultKey) }.getOrElse { throw FfiCloudAuthException.SecretStoreFailed() }
            if (raw.isNullOrBlank()) {
                if (tokens != null || inFlight != null) { gen++; tokens = null; inFlight = null; nonces.clear() }
                return null
            }
            val parsed = runCatching {
                val o = JSONObject(raw)
                if (o.optInt("v", 0) != 1) return@runCatching null
                FfiCloudTokensInput(o.getString("accountId"), o.getString("accessToken"), o.optNullableString("refreshToken"), o.optLong("expiresAtMs", 0L), o.optNullableString("dpopThumbprint"))
            }.getOrNull() ?: throw FfiCloudAuthException.Conflict()
            validate(parsed); gen++; inFlight = null; nonces.clear(); tokens = parsed
            meta(parsed, nowMs)
        }

        override fun signIn(tokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = synchronized(lock) {
            validate(tokens)
            persist(tokens)
            gen++; inFlight = null; revoked = false; revokedAcct = null; wipeFailed = false; nonces.clear(); this.tokens = tokens
            meta(tokens, nowMs)
        }

        override fun sessionMeta(nowMs: Long): FfiCloudSessionMeta? = synchronized(lock) {
            tokens?.let { meta(it, nowMs) } ?: revokedAcct?.let { FfiCloudSessionMeta(it, FfiCloudSessionState.REVOKED, null) }
        }

        override fun sessionState(nowMs: Long): FfiCloudSessionState = synchronized(lock) {
            if (revoked) FfiCloudSessionState.REVOKED else sessionMeta(nowMs)?.state ?: FfiCloudSessionState.SIGNED_OUT
        }

        override fun verifyOAuthCallback(callbackUrl: String, expectedRedirectUri: String, expectedState: String) =
            verifyOAuthCallbackStrict(callbackUrl, expectedRedirectUri, expectedState)

        override fun beginRefresh(nowMs: Long, force: Boolean): FfiRefreshStartOutcome = synchronized(lock) {
            val cur = tokens ?: throw FfiCloudAuthException.SignedOut()
            if (!force && nowMs + cfg.refreshSkewMs < cur.expiresAtMs) return FfiRefreshStartOutcome.FreshTokenAvailable(cur.expiresAtMs)
            inFlight?.let { return FfiRefreshStartOutcome.InFlight(it.refreshEpoch) }
            val ticket = FfiRefreshTicket(gen, ++epoch).also { inFlight = it }
            FfiRefreshStartOutcome.Proceed(ticket.sessionGeneration, ticket.refreshEpoch)
        }

        override fun commitRefresh(ticket: FfiRefreshTicket, newTokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = synchronized(lock) {
            val active = tokens ?: throw FfiCloudAuthException.Conflict()
            if (inFlight != ticket || ticket.sessionGeneration != gen || newTokens.accountId != active.accountId) throw FfiCloudAuthException.Conflict()
            validate(newTokens); persist(newTokens); gen++; inFlight = null; tokens = newTokens
            meta(newTokens, nowMs)
        }

        override fun abortRefresh(ticket: FfiRefreshTicket): Boolean = synchronized(lock) {
            (inFlight == ticket && ticket.sessionGeneration == gen).also { if (it) inFlight = null }
        }

        override fun recordDpopNonce(targetUrl: String, nonce: String): String = synchronized(lock) {
            if (nonce.isEmpty() || nonce.length > MAX_DPOP_NONCE_BYTES || !isPrintable(nonce)) throw FfiCloudAuthException.DpopFailed()
            val (_, origin) = normalizeHtu(targetUrl, cfg.allowLoopbackHttp)
            nonces[origin] = nonce
            while (nonces.size > cfg.maxDpopNonceOrigins.coerceAtLeast(1)) nonces.remove(nonces.keys.first())
            origin
        }

        override fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String?, issuedAtSecs: Long, bindAccessToken: Boolean): FfiDpopProofResult {
            val htm = httpMethod.trim().uppercase()
            if (issuedAtSecs <= 0L || htm !in ALLOWED_HTTP_METHODS) throw FfiCloudAuthException.DpopFailed()
            val (htu, origin) = normalizeHtu(targetUrl, cfg.allowLoopbackHttp)
            val snap = synchronized(lock) {
                val tok = if (bindAccessToken) tokens?.accessToken ?: throw FfiCloudAuthException.SignedOut() else null
                arrayOf<Any?>(nonce ?: nonces[origin], tok, if (bindAccessToken) tokens?.dpopThumbprint else null, gen)
            }
            val effNonce = snap[0] as String?; val accessTok = snap[1] as String?; val expJkt = snap[2] as String?; val obsGen = snap[3] as Long
            if (effNonce != null && (effNonce.isEmpty() || effNonce.length > MAX_DPOP_NONCE_BYTES || !isPrintable(effNonce))) throw FfiCloudAuthException.DpopFailed()
            val jwk = runCatching { signer.publicKeyJwk() }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() }
            val jkt = thumbprint(jwk)
            if (expJkt != null && expJkt != jkt) throw FfiCloudAuthException.DpopFailed()
            val jti = java.util.UUID.randomUUID().toString()
            val hdr = JSONObject().put("typ", "dpop+jwt").put("alg", "ES256").put("jwk", JSONObject().put("kty", jwk.kty).put("crv", jwk.crv).put("x", jwk.x).put("y", jwk.y)).toString()
            val pay = JSONObject().put("htm", htm).put("htu", htu).put("jti", jti).put("iat", issuedAtSecs).apply {
                accessTok?.let { put("ath", b64UrlEncode(sha256(it.toByteArray(Charsets.UTF_8)))) }
                effNonce?.let { put("nonce", it) }
            }.toString()
            val input = "${b64UrlEncode(hdr.toByteArray(Charsets.UTF_8))}.${b64UrlEncode(pay.toByteArray(Charsets.UTF_8))}"
            val sig = runCatching { signer.signEs256(input.toByteArray(Charsets.UTF_8)) }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() }
            if (sig.size != 64 || sig.copyOfRange(0, 32).all { it == 0.toByte() } || sig.copyOfRange(32, 64).all { it == 0.toByte() }) throw FfiCloudAuthException.DpopFailed()
            synchronized(lock) { if (bindAccessToken && gen != obsGen) throw FfiCloudAuthException.Conflict() }
            return FfiDpopProofResult("$input.${b64UrlEncode(sig)}", jkt, htm, htu, jti, issuedAtSecs, effNonce)
        }

        override fun publicKeyThumbprint(): String = thumbprint(runCatching { signer.publicKeyJwk() }.getOrElse { throw FfiCloudAuthException.DpopSignerFailed() })
        override fun signOut() = teardown(false)
        override fun markRevoked() = teardown(true)

        private fun teardown(isRevoked: Boolean) = synchronized(lock) {
            val prev = tokens?.accountId ?: revokedAcct
            gen++; inFlight = null; tokens = null; nonces.clear(); revoked = isRevoked; revokedAcct = if (isRevoked) prev else null
            runCatching { store.deleteSecret(vaultKey) }.onFailure { wipeFailed = true; throw FfiCloudAuthException.SecretStoreFailed() }
            wipeFailed = false
        }

        private fun meta(t: FfiCloudTokensInput, nowMs: Long) = FfiCloudSessionMeta(
            t.accountId,
            if (t.expiresAtMs > 0L && nowMs + cfg.refreshSkewMs >= t.expiresAtMs) FfiCloudSessionState.REFRESH_REQUIRED else FfiCloudSessionState.AUTHENTICATED,
            t.expiresAtMs.takeIf { it > 0L },
        )

        private fun validate(t: FfiCloudTokensInput) {
            if (t.accountId.isEmpty() || t.accountId.length > 256 || t.accountId.trim() != t.accountId || hasCtrl(t.accountId) ||
                t.accessToken.isEmpty() || t.accessToken.length > MAX_TOKEN_BYTES || !isPrintable(t.accessToken) || t.expiresAtMs <= 0L ||
                (t.refreshToken != null && (t.refreshToken.isEmpty() || t.refreshToken.length > MAX_TOKEN_BYTES || !isPrintable(t.refreshToken))) ||
                (t.dpopThumbprint != null && !isCanonicalB64Url32(t.dpopThumbprint))
            ) throw FfiCloudAuthException.InvalidInput()
        }

        private fun persist(t: FfiCloudTokensInput) {
            val raw = JSONObject().put("v", 1).put("accountId", t.accountId).put("accessToken", t.accessToken).put("expiresAtMs", t.expiresAtMs).apply {
                t.refreshToken?.let { put("refreshToken", it) }; t.dpopThumbprint?.let { put("dpopThumbprint", it) }
            }.toString()
            runCatching { store.setSecret(vaultKey, raw) }.getOrElse { throw FfiCloudAuthException.SecretStoreFailed() }
        }
    }
}
