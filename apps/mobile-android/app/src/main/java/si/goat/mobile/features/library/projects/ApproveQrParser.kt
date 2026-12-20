package si.goat.mobile.features.library.projects

import java.util.Locale

sealed interface ApproveQrPayload {
    val expSec: Long

    data class MeshJoin(
        val joinChallenge: String,
        val pubKeyHash: String,
        val meshId: String,
        val approverNodeId: String,
        val requestId: String,
        override val expSec: Long,
    ) : ApproveQrPayload

    data class TempWeb(
        val session: String,
        val nonce: String,
        val pubKeyHash: String,
        val origin: String,
        override val expSec: Long,
    ) : ApproveQrPayload
}

sealed interface ApproveQrClassification {
    data class Valid(val payload: ApproveQrPayload) : ApproveQrClassification
    data class Expired(val reason: String) : ApproveQrClassification
    data class Invalid(val reason: String) : ApproveQrClassification
}

/**
 * In-app QR approval parser. packages/shared/src/qrApproval.ts:8-16,55-72,330-421,431-760.
 * [classify] takes seconds, not milliseconds. A non-approval string returns null.
 */
object ApproveQrParser {
    const val SCHEME = "goat2-approve:"
    const val MESH_PATH = "mesh/v1"
    const val WEB_PATH = "web/v1"
    const val MESH_MAX_PARSE_TTL_SEC = 125L
    const val WEB_MAX_PARSE_TTL_SEC = 65L
    const val EXTERNAL_REASON =
        "External deep-link approval URLs are not allowed; scan the in-app QR code"
    val ALLOWED_WEB_ORIGINS = setOf(
        "https://app.trygoat.ai",
        "https://nightly.app.trygoat.ai",
    )

    private val meshKeys = linkedSetOf("c", "p", "m", "a", "r", "e")
    private val webKeys = linkedSetOf("s", "n", "p", "o", "e")
    private val forbiddenKeys = setOf(
        "token", "jwt", "assertion", "secret", "psk", "roomkey", "verifycode", "code",
        "numbermatch", "oauthtoken", "privatekey", "signseed", "seed", "password",
        "passcode", "otp", "pin",
    )
    private val base64Url22 = Regex("^[A-Za-z0-9_-]{22}$")
    private val base64Url43 = Regex("^[A-Za-z0-9_-]{43}$")
    private val base64Url12To64 = Regex("^[A-Za-z0-9_-]{12,64}$")
    private val safeId = Regex("^[A-Za-z0-9._-]{1,128}$")
    private val unsignedInt = Regex("^(?:0|[1-9][0-9]*)$")
    private val loopbackOrigin = Regex(
        """^https?://(?:localhost|127\.0\.0\.1|\[::1\])(?::([1-9][0-9]{0,4}))?$""",
    )
    private val externalApproval = Regex(
        "^goat2[a-z0-9+.-]*://+(?:[^/?#]*/--/)?(?:approve|mesh-join|web-login)",
        RegexOption.IGNORE_CASE,
    )
    private const val MAX_SAFE_INTEGER = 9007199254740991L

    fun classify(
        raw: String,
        nowSec: Long,
        allowLoopbackForTests: Boolean = false,
    ): ApproveQrClassification? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        val colon = trimmed.indexOf(':')
        val scheme = if (colon > 0) trimmed.substring(0, colon + 1).lowercase(Locale.ROOT) else ""
        if (scheme != SCHEME) {
            return if (isBlockedExternalApprovalDeepLink(trimmed)) {
                ApproveQrClassification.Invalid(EXTERNAL_REASON)
            } else {
                null
            }
        }
        if (nowSec < 0L) {
            return ApproveQrClassification.Invalid("nowMs must be a non-negative finite number")
        }
        val rest = trimmed.substring(colon + 1)
        if (rest.startsWith("//")) {
            return ApproveQrClassification.Invalid("QR URI must use opaque path without // authority")
        }
        val queryIdx = rest.indexOf('?')
        val path = if (queryIdx >= 0) rest.substring(0, queryIdx) else rest
        return when (path) {
            MESH_PATH -> meshClassification(trimmed, nowSec)
            WEB_PATH -> webClassification(trimmed, nowSec, allowLoopbackForTests)
            else -> ApproveQrClassification.Invalid("Unsupported approval QR target " + quote(path))
        }
    }

    fun validateTempWebOrigin(origin: String, allowLoopbackForTests: Boolean = false): Boolean {
        if (origin.isEmpty() || hasControl(origin)) return false
        if (origin.contains('@') || origin.contains('?') || origin.contains('#') || origin.contains('\\')) {
            return false
        }
        if (origin in ALLOWED_WEB_ORIGINS) return true
        if (!allowLoopbackForTests) return false
        val match = loopbackOrigin.matchEntire(origin) ?: return false
        val port = match.groupValues.getOrElse(1) { "" }
        if (port.isEmpty()) return true
        val number = port.toIntOrNull() ?: return false
        return number in 1..65535
    }

    fun isBlockedExternalApprovalDeepLink(url: String): Boolean {
        val trimmed = url.trim()
        if (trimmed.isEmpty()) return false
        if (trimmed.lowercase(Locale.ROOT).startsWith(SCHEME)) return true
        return externalApproval.containsMatchIn(trimmed)
    }

    private fun meshClassification(raw: String, nowSec: Long): ApproveQrClassification {
        val split = splitApproveUri(raw, MESH_PATH)
        if (!split.ok) return ApproveQrClassification.Invalid(split.reason)
        val keyError = keyError(split.params, meshKeys)
        if (keyError != null) return ApproveQrClassification.Invalid(keyError)
        val challenge = split.params["c"]
        val pub = split.params["p"]
        val meshId = split.params["m"]
        val approver = split.params["a"]
        val requestId = split.params["r"]
        if (challenge == null || !base64Url22.matches(challenge)) {
            return ApproveQrClassification.Invalid("Invalid joinChallenge (c) format")
        }
        if (pub == null || !base64Url43.matches(pub)) {
            return ApproveQrClassification.Invalid("Invalid newDevicePubKeyHash (p) format")
        }
        if (meshId == null || !safeId.matches(meshId)) {
            return ApproveQrClassification.Invalid("Invalid targetMeshId (m) format")
        }
        if (approver == null || !safeId.matches(approver)) {
            return ApproveQrClassification.Invalid("Invalid approverNodeId (a) format")
        }
        if (requestId == null || !base64Url12To64.matches(requestId)) {
            return ApproveQrClassification.Invalid("Invalid requestId (r) format")
        }
        val exp = parseExp(split.params["e"])
            ?: return ApproveQrClassification.Invalid("Invalid expiry (e) timestamp")
        if (nowSec >= exp) {
            return ApproveQrClassification.Expired("Mesh-join QR code has expired")
        }
        if (exp - nowSec > MESH_MAX_PARSE_TTL_SEC) {
            return ApproveQrClassification.Invalid(
                "Mesh-join QR expiry exceeds maximum " + MESH_MAX_PARSE_TTL_SEC + "s window",
            )
        }
        return ApproveQrClassification.Valid(
            ApproveQrPayload.MeshJoin(
                joinChallenge = challenge,
                pubKeyHash = pub,
                meshId = meshId,
                approverNodeId = approver,
                requestId = requestId,
                expSec = exp,
            ),
        )
    }

    private fun webClassification(
        raw: String,
        nowSec: Long,
        allowLoopbackForTests: Boolean,
    ): ApproveQrClassification {
        val split = splitApproveUri(raw, WEB_PATH)
        if (!split.ok) return ApproveQrClassification.Invalid(split.reason)
        val keyError = keyError(split.params, webKeys)
        if (keyError != null) return ApproveQrClassification.Invalid(keyError)
        val session = split.params["s"]
        val nonce = split.params["n"]
        val pub = split.params["p"]
        val origin = split.params["o"]
        if (session == null || !base64Url12To64.matches(session)) {
            return ApproveQrClassification.Invalid("Invalid qrSessionId (s) format")
        }
        if (nonce == null || !base64Url22.matches(nonce)) {
            return ApproveQrClassification.Invalid("Invalid nonce (n) format")
        }
        if (pub == null || !base64Url43.matches(pub)) {
            return ApproveQrClassification.Invalid("Invalid webPubKeyHash (p) format")
        }
        if (origin == null) return ApproveQrClassification.Invalid("Missing origin (o)")
        if (!validateTempWebOrigin(origin, allowLoopbackForTests)) {
            return ApproveQrClassification.Invalid("Origin " + quote(origin) + " is not in the allowed HTTPS origin allowlist")
        }
        val exp = parseExp(split.params["e"])
            ?: return ApproveQrClassification.Invalid("Invalid expiry (e) timestamp")
        if (nowSec >= exp) {
            return ApproveQrClassification.Expired("Temporary web QR code has expired")
        }
        if (exp - nowSec > WEB_MAX_PARSE_TTL_SEC) {
            return ApproveQrClassification.Invalid(
                "Temporary web QR expiry exceeds maximum " + WEB_MAX_PARSE_TTL_SEC + "s window",
            )
        }
        return ApproveQrClassification.Valid(
            ApproveQrPayload.TempWeb(
                session = session,
                nonce = nonce,
                pubKeyHash = pub,
                origin = origin,
                expSec = exp,
            ),
        )
    }

    private fun splitApproveUri(raw: String, expectedPath: String): QuerySplit {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return QuerySplit(false, "QR payload is empty")
        if (hasControl(trimmed)) {
            return QuerySplit(false, "QR URI must not contain whitespace or control characters")
        }
        if (trimmed.contains('#')) return QuerySplit(false, "QR URI must not contain a fragment")
        val colon = trimmed.indexOf(':')
        if (colon <= 0) return QuerySplit(false, "QR URI is missing scheme")
        val scheme = trimmed.substring(0, colon + 1).lowercase(Locale.ROOT)
        if (scheme != SCHEME) return QuerySplit(false, "QR URI scheme must be " + SCHEME)
        val rest = trimmed.substring(colon + 1)
        if (rest.startsWith("//")) {
            return QuerySplit(false, "QR URI must use opaque path without // authority")
        }
        val queryIdx = rest.indexOf('?')
        if (queryIdx < 0) return QuerySplit(false, "QR URI is missing query parameters")
        val path = rest.substring(0, queryIdx)
        if (path != expectedPath) {
            return QuerySplit(false, "Unexpected QR URI path " + quote(path))
        }
        val query = rest.substring(queryIdx + 1)
        if (query.isEmpty()) return QuerySplit(false, "QR URI query string is empty")
        val params = LinkedHashMap<String, String>()
        for (segment in query.split('&')) {
            if (segment.isEmpty()) return QuerySplit(false, "QR URI contains an empty query segment")
            val eq = segment.indexOf('=')
            if (eq <= 0) return QuerySplit(false, "QR URI contains a malformed query parameter")
            val rawKey = segment.substring(0, eq)
            val rawValue = segment.substring(eq + 1)
            if ('+' in rawKey || '+' in rawValue) {
                return QuerySplit(false, "QR URI must not contain unencoded '+' characters")
            }
            val key = try {
                PercentEncoding.decode(rawKey)
            } catch (error: IllegalArgumentException) {
                return QuerySplit(false, "QR URI contains invalid percent-encoding")
            }
            val value = try {
                PercentEncoding.decode(rawValue)
            } catch (error: IllegalArgumentException) {
                return QuerySplit(false, "QR URI contains invalid percent-encoding")
            }
            if (normalizeKey(key) in forbiddenKeys) {
                return QuerySplit(
                    false,
                    "Forbidden secret or verification parameter " + quote(key) + " is not allowed in QR",
                )
            }
            if (params.containsKey(key)) {
                return QuerySplit(false, "Duplicate query parameter " + quote(key))
            }
            params[key] = value
        }
        return QuerySplit(true, "", trimmed, params)
    }

    private fun keyError(params: Map<String, String>, allowed: Set<String>): String? {
        for (key in params.keys) {
            if (key !in allowed) return "Unexpected query parameter " + quote(key)
        }
        for (required in allowed) {
            if (required !in params) return "Missing required query parameter " + quote(required)
        }
        return null
    }

    private fun parseExp(raw: String?): Long? {
        if (raw == null || !unsignedInt.matches(raw)) return null
        val value = raw.toLongOrNull() ?: return null
        if (value <= 0L || value > MAX_SAFE_INTEGER) return null
        return value
    }

    private fun normalizeKey(key: String): String =
        buildString(key.length) {
            for (ch in key) {
                if (ch == '_' || ch == '-') continue
                append(ch.lowercaseChar())
            }
        }

    private fun hasControl(value: String): Boolean =
        value.any { ch -> ch.isWhitespace() || ch.code <= 0x1F || ch.code == 0x7F }

    private fun quote(value: String): String = '"' + value + '"'

    private data class QuerySplit(
        val ok: Boolean,
        val reason: String = "",
        val trimmed: String = "",
        val params: Map<String, String> = emptyMap(),
    )
}

internal object PercentEncoding {
    fun decode(raw: String): String {
        val bytes = ArrayList<Byte>(raw.length)
        var index = 0
        while (index < raw.length) {
            val ch = raw[index]
            if (ch == '%') {
                if (index + 2 >= raw.length) throw IllegalArgumentException("bad percent encoding")
                val value = raw.substring(index + 1, index + 3).toIntOrNull(16)
                    ?: throw IllegalArgumentException("bad percent encoding")
                bytes.add(value.toByte())
                index += 3
            } else {
                for (byte in ch.toString().toByteArray(Charsets.UTF_8)) bytes.add(byte)
                index += 1
            }
        }
        return bytes.toByteArray().toString(Charsets.UTF_8)
    }
}
