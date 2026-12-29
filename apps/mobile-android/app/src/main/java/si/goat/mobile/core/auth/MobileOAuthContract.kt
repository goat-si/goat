package si.goat.mobile.core.auth

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.BuildConfig
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.sanitizeAccountError
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * Optional client seam allowing [si.goat.mobile.app.MainActivity] to deliver custom-scheme OAuth
 * callbacks (`goat2*://oauth/callback`) through [CutoverGatedGoatCoreClient] to [LiveGoatCoreClient].
 */
interface OAuthCallbackClient {
    suspend fun handleOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot>
}

internal data class CloudHttpResponse(
    val status: Int,
    val body: String,
    val contentType: String = "application/json",
)

internal interface CloudAuthHttpTransport {
    suspend fun postJson(url: String, bodyJson: String, bearerToken: String? = null): CloudHttpResponse
    suspend fun getJson(url: String, bearerToken: String? = null): CloudHttpResponse
}

internal class UrlConnectionCloudAuthHttpTransport(
    private val allowLoopbackHttp: Boolean = false,
) : CloudAuthHttpTransport {
    override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse =
        execute("POST", url, bodyJson, bearerToken)

    override suspend fun getJson(url: String, bearerToken: String?): CloudHttpResponse =
        execute("GET", url, null, bearerToken)

    private suspend fun execute(
        method: String,
        url: String,
        bodyJson: String?,
        bearerToken: String?,
    ): CloudHttpResponse = withContext(Dispatchers.IO) {
        MobileOAuthContract.validateHttpsOrLoopbackUrl(url, allowLoopbackHttp)
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 15_000
            readTimeout = 15_000
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            if (!bearerToken.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $bearerToken")
            if (bodyJson != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
            }
        }
        try {
            if (bodyJson != null) conn.outputStream.use { it.write(bodyJson.toByteArray(Charsets.UTF_8)) }
            val status = conn.responseCode
            val stream = if (status in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.use { BufferedReader(InputStreamReader(it, Charsets.UTF_8)).readText() }.orEmpty()
            CloudHttpResponse(status = status, body = body, contentType = conn.contentType.orEmpty())
        } finally {
            conn.disconnect()
        }
    }
}

internal data class PkceSession(
    val codeVerifier: String,
    val codeChallenge: String,
    val codeChallengeMethod: String = "S256",
    val state: String,
)

internal sealed interface OAuthCallbackResult {
    data class Ok(val code: String, val state: String) : OAuthCallbackResult
    data class Error(val message: String) : OAuthCallbackResult
}

/**
 * Canonical mobile OAuth & PKCE contract mirroring RN `apps/mobile/src/features/cloud/mobileOAuth.ts`
 * and delegating callback verification directly to [RustCloudAuthManagerAdapter] (`CloudAuthManagerHandle`).
 */
internal object MobileOAuthContract {
    const val DEFAULT_LOGIN_URL: String = "https://auth.trygoat.ai"
    const val CLOUD_TOKENS_SECRET_KEY: String = "goat.cloud.session.tokens.v1"
    const val CLOUD_META_SECRET_KEY: String = "goat.cloud.session.meta.v1"
    const val PENDING_OAUTH_FLOW_SECRET_KEY: String = "goat.cloud.oauth.pending_flow.v1"
    const val PENDING_OAUTH_FLOW_TTL_MS: Long = 15L * 60_000L
    const val OAUTH_CALLBACK_HOST: String = "oauth"
    const val OAUTH_CALLBACK_PATH: String = "/callback"
    val ALLOWED_OAUTH_SCHEMES: Set<String> = setOf("goat2", "goat2-dev", "goat2-preview")

    fun defaultRedirectUri(): String {
        val rnScheme = BuildConfig.RN_APP_SCHEME.trim().lowercase()
        val scheme = when {
            rnScheme in ALLOWED_OAUTH_SCHEMES -> rnScheme
            BuildConfig.GOAT_APP_CHANNEL.equals("dev", ignoreCase = true) ||
                BuildConfig.GOAT_APP_CHANNEL.equals("devCutover", ignoreCase = true) -> "goat2-dev"
            BuildConfig.GOAT_APP_CHANNEL.equals("preview", ignoreCase = true) -> "goat2-preview"
            else -> "goat2"
        }
        return "$scheme://$OAUTH_CALLBACK_HOST$OAUTH_CALLBACK_PATH"
    }

    fun isAllowedRedirectUri(raw: String): Boolean = RustCloudAuthManagerAdapter.isAllowedRedirectUri(raw)

    /**
     * Canonicalizes benign redirect artifacts (bare empty `#` fragment, exact `/callback/` trailing
     * slash, case-insensitive scheme/host) while strictly rejecting non-empty fragments and extra paths.
     */
    fun canonicalizeCallbackUrl(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase() ?: return null
        val host = uri.host?.lowercase() ?: return null
        val path = uri.path ?: return null
        if (scheme !in RustCloudAuthManagerAdapter.ALLOWED_SCHEMES) return null
        if (uri.rawUserInfo != null || uri.port != -1) return null
        if (host != OAUTH_CALLBACK_HOST) return null
        if (path != OAUTH_CALLBACK_PATH && path != "$OAUTH_CALLBACK_PATH/") return null
        if (!uri.rawFragment.isNullOrEmpty()) return null
        val querySuffix = uri.rawQuery?.let { "?$it" }.orEmpty()
        return "$scheme://$host$OAUTH_CALLBACK_PATH$querySuffix"
    }

    /** True when [raw] targets an allowlisted GOAT OAuth callback URI (with or without query params). */
    fun isOAuthCallbackUrl(raw: String): Boolean {
        val canonical = canonicalizeCallbackUrl(raw) ?: return false
        val scheme = runCatching { URI(canonical).scheme?.lowercase() }.getOrNull()
        return scheme in ALLOWED_OAUTH_SCHEMES
    }

    fun sanitizeLoginBaseUrl(raw: String?, allowLoopbackHttp: Boolean = false): String {
        val candidate = (raw ?: DEFAULT_LOGIN_URL).trim().trimEnd('/')
        validateHttpsOrLoopbackUrl(candidate, allowLoopbackHttp)
        return candidate
    }

    fun validateHttpsOrLoopbackUrl(raw: String, allowLoopbackHttp: Boolean = false) {
        val uri = runCatching { URI(raw) }.getOrNull()
            ?: throw IllegalArgumentException("Invalid login service URL.")
        val scheme = uri.scheme?.lowercase().orEmpty()
        val host = uri.host?.lowercase().orEmpty()
        val isLoopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]" || host == "::1"
        if (scheme != "https" && !(allowLoopbackHttp && scheme == "http" && isLoopback)) {
            throw IllegalArgumentException("Login service must use HTTPS.")
        }
        if (!uri.rawUserInfo.isNullOrEmpty()) {
            throw IllegalArgumentException("Login service URL must not embed credentials.")
        }
    }

    fun createPkceSession(random: SecureRandom = SecureRandom()): PkceSession {
        val codeVerifier = ApprovalCodec.encode(ByteArray(32).also(random::nextBytes))
        val state = ApprovalCodec.encode(ByteArray(24).also(random::nextBytes))
        val challenge = ApprovalCodec.encode(
            MessageDigest.getInstance("SHA-256").digest(codeVerifier.toByteArray(Charsets.UTF_8)),
        )
        return PkceSession(codeVerifier = codeVerifier, codeChallenge = challenge, state = state)
    }

    fun buildDirectPkceOAuthUrl(
        loginUrl: String?,
        provider: String,
        redirectUri: String,
        pkce: PkceSession,
        userCode: String? = null,
        allowLoopbackHttp: Boolean = false,
    ): String {
        val base = sanitizeLoginBaseUrl(loginUrl, allowLoopbackHttp)
        require(isAllowedRedirectUri(redirectUri)) { "Redirect URI is not in the GOAT mobile allowlist." }
        val cleanProvider = if (provider == "github") "github" else "google"
        val enc = { v: String -> URLEncoder.encode(v, "UTF-8") }
        val params = buildList {
            add("callback=${enc(redirectUri)}")
            add("code_challenge=${enc(pkce.codeChallenge)}")
            add("code_challenge_method=${enc(pkce.codeChallengeMethod)}")
            add("state=${enc(pkce.state)}")
            if (!userCode.isNullOrBlank()) add("code=${enc(userCode.trim())}")
            if (cleanProvider == "google") add("prompt=select_account")
        }
        return "$base/v1/oauth/$cleanProvider/start?${params.joinToString("&")}"
    }

    fun constantTimeEqual(a: String, b: String): Boolean =
        RustCloudAuthManagerAdapter.constantTimeEqual(a, b)

    fun parseOAuthCallback(
        callbackUrl: String,
        expectedRedirectUri: String,
        expectedState: String,
    ): OAuthCallbackResult = try {
        val verified = RustCloudAuthManagerAdapter.verifyOAuthCallbackStrict(
            callbackUrl = callbackUrl,
            expectedRedirectUri = expectedRedirectUri,
            expectedState = expectedState,
        )
        OAuthCallbackResult.Ok(code = verified.code(), state = verified.state())
    } catch (err: FfiCloudAuthException.InvalidCallback) {
        val msg = err.providerError ?: err.message.orEmpty().ifBlank { "Invalid OAuth callback URL." }
        OAuthCallbackResult.Error(msg)
    }

    fun isHtmlContentType(contentType: String): Boolean {
        val lower = contentType.lowercase()
        return lower.contains("text/html") || lower.contains("application/xhtml+xml")
    }
}
