package si.goat.mobile.core.auth

import java.net.URI
import org.json.JSONObject
import si.goat.mobile.core.rpc.optNullableString
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter.MAX_TOKEN_BYTES
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter.hasCtrl
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter.vaultTokensKey
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter.verifyOAuthCallbackStrict

internal object StandInCloudAuth {
    private const val MAX_DPOP_NONCE_BYTES = 512
    private val ALLOWED_HTTP_METHODS = setOf("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS")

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
    class JvmTestCloudAuthFallback(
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
