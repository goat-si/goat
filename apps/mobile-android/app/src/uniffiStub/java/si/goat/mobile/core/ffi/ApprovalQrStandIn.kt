package si.goat.mobile.core.ffi

import java.net.URLDecoder
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.util.Locale

/** Stands in for links/approval_qr.rs on a JVM without the Rust library. SharedRuleVectorsTest holds it to the vectors of the core. */
internal object ApprovalQrStandIn {
    private class Refusal(val scan: RustApprovalScan) : Exception()

    private const val SCHEME = "goat2-approve:"
    private const val MAX_SAFE_INTEGER = 9007199254740991L
    private val webOrigins = setOf("https://app.trygoat.ai", "https://nightly.app.trygoat.ai")
    private val forbiddenKeys = setOf(
        "token", "jwt", "assertion", "secret", "psk", "roomkey", "verifycode", "code", "numbermatch", "oauthtoken", "privatekey",
        "signseed", "seed", "password", "passcode", "otp", "pin",
    )
    private val base64Url22 = Regex("[A-Za-z0-9_-]{22}")
    private val base64Url43 = Regex("[A-Za-z0-9_-]{43}")
    private val base64Url12To64 = Regex("[A-Za-z0-9_-]{12,64}")
    private val safeId = Regex("[A-Za-z0-9._-]{1,128}")
    private val expiry = Regex("[1-9][0-9]*")
    private val percentEscape = Regex("%(?![0-9A-Fa-f]{2})")
    private val loopbackOrigin = Regex("""https?://(?:localhost|127\.0\.0\.1|\[::1\])(?::([1-9][0-9]{0,4}))?""")
    private val outsideLink = Regex("^goat2[a-z0-9+.-]*://+(?:[^/?#]*/--/)?(?:approve|mesh-join|web-login)", RegexOption.IGNORE_CASE)

    private fun isSpace(ch: Char) = ch.isWhitespace() || ch == '\uFEFF'
    private fun hasSpaceOrControl(text: String) = text.any { isSpace(it) || it.code <= 0x1F || it.code == 0x7F }
    private fun invalid(reason: String) = Refusal(RustApprovalScan.Invalid(reason))
    private fun afterScheme(text: String) =
        if (text.lowercase(Locale.ROOT).startsWith(SCHEME)) text.substring(SCHEME.length) else null

    fun isBlockedLink(raw: String): Boolean = raw.trim(::isSpace).let { afterScheme(it) != null || outsideLink.containsMatchIn(it) }

    fun originRefusal(origin: String, allowLoopback: Boolean): String? {
        if (origin.isEmpty()) return "Origin must be a non-empty string"
        if (hasSpaceOrControl(origin)) return "Origin must not contain whitespace or control characters"
        if (origin.any { it in "@?#\\" }) return "Origin must not contain userinfo, query, fragment, or backslash"
        if (origin in webOrigins) return null
        val local = if (allowLoopback) loopbackOrigin.matchEntire(origin) else null
        if (local == null) return "Origin \"$origin\" is not in the allowed HTTPS origin allowlist"
        return if ((local.groupValues[1].toIntOrNull() ?: 1) <= 65535) null else "Loopback origin port must be within 1..=65535"
    }

    fun scan(raw: String, nowSec: Long): RustApprovalScan {
        val text = raw.trim(::isSpace)
        val rest = afterScheme(text) ?: return if (isBlockedLink(text)) {
            RustApprovalScan.Invalid("External deep-link approval URLs are not allowed; scan the in-app QR code")
        } else {
            RustApprovalScan.NotApproval
        }
        return try { read(text, rest, nowSec) } catch (refusal: Refusal) { refusal.scan }
    }

    private fun read(raw: String, rest: String, nowSec: Long): RustApprovalScan {
        if (rest.startsWith("//")) throw invalid("QR URI must use opaque path without // authority")
        return when (val path = rest.substringBefore('?')) {
            "mesh/v1" -> params(raw, rest, listOf("c", "p", "m", "a", "r", "e")).let {
                RustApprovalScan.MeshJoin(
                    joinChallenge = take(it, "c", "joinChallenge", base64Url22),
                    pubKeyHash = take(it, "p", "newDevicePubKeyHash", base64Url43),
                    meshId = take(it, "m", "targetMeshId", safeId),
                    approverNodeId = take(it, "a", "approverNodeId", safeId),
                    requestId = take(it, "r", "requestId", base64Url12To64),
                    expSec = expiry(it, nowSec, true, "Mesh-join", 125L),
                )
            }
            "web/v1" -> params(raw, rest, listOf("s", "n", "p", "o", "e")).let {
                RustApprovalScan.TempWeb(
                    session = take(it, "s", "qrSessionId", base64Url12To64),
                    nonce = take(it, "n", "nonce", base64Url22),
                    pubKeyHash = take(it, "p", "webPubKeyHash", base64Url43),
                    origin = it.getValue("o").also { origin -> originRefusal(origin, false)?.let { reason -> throw invalid(reason) } },
                    expSec = expiry(it, nowSec, false, "Temporary web", 65L),
                )
            }
            else -> throw invalid("Unsupported approval QR target \"$path\"")
        }
    }

    /** The decoded query, which holds exactly [keys]. */
    private fun params(raw: String, rest: String, keys: List<String>): Map<String, String> {
        if (hasSpaceOrControl(raw)) throw invalid("QR URI must not contain whitespace or control characters")
        if ('#' in raw) throw invalid("QR URI must not contain a fragment")
        if ('?' !in rest) throw invalid("QR URI is missing query parameters")
        val query = rest.substringAfter('?')
        if (query.isEmpty()) throw invalid("QR URI query string is empty")
        val params = LinkedHashMap<String, String>()
        for (segment in query.split('&')) {
            if (segment.isEmpty()) throw invalid("QR URI contains an empty query segment")
            val equals = segment.indexOf('=')
            if (equals <= 0) throw invalid("QR URI contains a malformed query parameter")
            if ('+' in segment) throw invalid("QR URI must not contain unencoded '+' characters")
            val key = decode(segment.substring(0, equals))
            val value = decode(segment.substring(equals + 1))
            if (key.lowercase(Locale.ROOT).filter { it != '_' && it != '-' } in forbiddenKeys) {
                throw invalid("Forbidden secret or verification parameter \"$key\" is not allowed in QR")
            }
            if (params.put(key, value) != null) throw invalid("Duplicate query parameter \"$key\"")
        }
        params.keys.firstOrNull { it !in keys }?.let { throw invalid("Unexpected query parameter \"$it\"") }
        keys.firstOrNull { it !in params }?.let { throw invalid("Missing required query parameter \"$it\"") }
        return params
    }

    private fun decode(text: String): String {
        if (percentEscape.containsMatchIn(text)) throw invalid("QR URI contains invalid percent-encoding")
        val bytes = URLDecoder.decode(text, "ISO-8859-1").takeIf { '%' in text }?.toByteArray(Charsets.ISO_8859_1) ?: return text
        return try {
            Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString()
        } catch (_: CharacterCodingException) {
            throw invalid("QR URI contains invalid percent-encoding")
        }
    }

    private fun take(params: Map<String, String>, key: String, name: String, pattern: Regex): String =
        params.getValue(key).also { if (!pattern.matches(it)) throw invalid("Invalid $name ($key) format") }

    private fun expiry(params: Map<String, String>, nowSec: Long, isMeshJoin: Boolean, label: String, limit: Long): Long {
        val expSec = params.getValue("e").takeIf(expiry::matches)?.toLongOrNull()?.takeIf { it <= MAX_SAFE_INTEGER }
            ?: throw invalid("Invalid expiry (e) timestamp")
        if (nowSec >= expSec) throw Refusal(RustApprovalScan.Expired(isMeshJoin, expSec, "$label QR code has expired"))
        if (expSec - nowSec > limit) throw invalid("$label QR expiry exceeds maximum ${limit}s window")
        return expSec
    }
}
