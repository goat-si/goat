package si.goat.mobile.features.pairing.flow

import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder
import si.goat.mobile.core.transport.PenChannel

/**
 * RN `classifyPairingInput` (features/connection/pairingClipboard.ts) and the pairing URL helpers of
 * features/connection/pairing.ts, for QR scans, pasted text and the Advanced fields.
 */
sealed interface ClassifiedPairingInput {
    data object Empty : ClassifiedPairingInput

    data class PenLink(val payload: String, val scheme: String, val channelMismatch: PenChannelMismatch?) : ClassifiedPairingInput

    data class HubLink(val pairingUrl: String, val host: String, val code: String) : ClassifiedPairingInput

    data class SasCode(val code: String) : ClassifiedPairingInput

    /**
     * A `goat2-approve:` QR (mesh join or temporary web login). RN parses it here
     * (`classifyApproveQrPayload`); on Android the approval sheet's owner parses it ([QrApprovalLauncher]).
     */
    data class ApprovalQr(val raw: String) : ClassifiedPairingInput

    data class ApproveQrExpired(val web: Boolean) : ClassifiedPairingInput

    data object ApproveQrInvalid : ClassifiedPairingInput

    data class Unrecognized(val reason: UnrecognizedReason) : ClassifiedPairingInput
}

enum class UnrecognizedReason { NOT_GOAT_QR, MISSING_PEN_PARAM, NON_PAIRING_URL }

/** RN `PenChannelMismatch`. */
data class PenChannelMismatch(val expected: PenChannel, val scanned: PenChannel, val scannedScheme: String)

object PairingInput {
    /** RN `PEN_PAIRING_QR_SCHEMES` (connection/penRelays.ts:10, pen-protocol PAIR_LINK_SCHEMES + legacy). */
    val PEN_SCHEMES = setOf("goat2", "goat2-dev", "goat2-preview", "goat", "goat-dev", "goat-preview")

    /** RN `HUB_WRAPPER_PROTOCOLS` without the colon. */
    private val HUB_WRAPPER_SCHEMES = setOf(
        "goat2", "goat2-dev", "goat2-preview", "goat", "goat-dev", "goat-preview", "t3code", "t3code-dev", "t3code-preview",
    )

    private const val APPROVE_SCHEME = "goat2-approve:"
    private val EXTERNAL_APPROVAL_DEEP_LINK = Regex("^goat2[a-z0-9+.-]*://+(?:[^/?#]*/--/)?(?:approve|mesh-join|web-login)", RegexOption.IGNORE_CASE)
    private val PEN_LINK = Regex("^([a-z0-9-]+)://pair\\?pen=[A-Za-z0-9_-]+$")
    private val BARE_SAS_CODE = Regex("^\\d{3} ?\\d{3}$")
    private val BARE_WRAPPED_PEN_LINK = Regex(
        "^[\"'“”‘’<(\\[\\s]*([a-z0-9-]+)://pair\\?pen=([A-Za-z0-9_\\r\\n-]+)[\"'“”‘’>)\\],.;!\\s]*$",
        RegexOption.IGNORE_CASE,
    )
    private val EMBEDDED_PEN_LINK = Regex("\\b([a-z0-9-]+)://pair\\?pen=([A-Za-z0-9_-]+)", RegexOption.IGNORE_CASE)
    private val EMBEDDED_APP_HUB_LINK = Regex("\\b([a-z0-9-]+)://pair\\?[^\\s\"'“”‘’<>)\\]]+", RegexOption.IGNORE_CASE)
    private val EMBEDDED_HTTP_URL = Regex("\\bhttps?://[^\\s\"'“”‘’<>)\\]]+", RegexOption.IGNORE_CASE)
    private val LEADING_DELIMITERS = Regex("^[\"'“”‘’<(\\[]+")
    private val TRAILING_DELIMITERS = Regex("[\"'“”‘’>)\\],.;!]+$")

    /** RN `isPenPairingQrPayload` (connection/penRelays.ts:17). */
    fun isPenPairingQrPayload(input: String): Boolean {
        val match = PEN_LINK.find(input.trim()) ?: return false
        return match.groupValues[1] in PEN_SCHEMES
    }

    /** RN `penChannelForScheme`. */
    fun penChannelForScheme(scheme: String): PenChannel? {
        val normalized = scheme.lowercase()
        if (normalized !in PEN_SCHEMES) return null
        return if (normalized == "goat2-dev" || normalized == "goat-dev") PenChannel.DEV else PenChannel.RELEASE
    }

    /** RN `classifyPairingInput(raw, { currentChannel })`. */
    fun classify(raw: String, currentChannel: PenChannel?): ClassifiedPairingInput {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return ClassifiedPairingInput.Empty

        // 0. In-app approval QR codes and blocked external approval deep links.
        val colon = trimmed.indexOf(':')
        if (colon > 0 && trimmed.substring(0, colon + 1).lowercase() == APPROVE_SCHEME) {
            return ClassifiedPairingInput.ApprovalQr(trimmed)
        }
        if (EXTERNAL_APPROVAL_DEEP_LINK.containsMatchIn(trimmed)) return ClassifiedPairingInput.ApproveQrInvalid

        // 1. Bare 6-digit SAS verification code.
        if (BARE_SAS_CODE.matches(trimmed)) return ClassifiedPairingInput.SasCode(trimmed.replace(Regex("\\s+"), ""))

        // 2. Bare Pen link, optionally quoted or line-broken.
        BARE_WRAPPED_PEN_LINK.find(trimmed)?.let { match ->
            val token = match.groupValues[2].replace(Regex("[\\r\\n]+"), "")
            penClassification(match.groupValues[1], token, currentChannel)?.let { return it }
        }

        // 3. Pen link inside copied prose.
        EMBEDDED_PEN_LINK.find(trimmed)?.let { match ->
            return penClassification(match.groupValues[1], match.groupValues[2], currentChannel)
                ?: ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR)
        }

        // 4. GOAT 1 hub pairing link, direct or embedded.
        classifyHubUrl(trimmed)?.let { return it }
        EMBEDDED_APP_HUB_LINK.find(trimmed)?.let { match -> classifyHubUrl(match.value)?.let { return it } }
        EMBEDDED_HTTP_URL.find(trimmed)?.let { match ->
            return classifyHubUrl(match.value) ?: ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NON_PAIRING_URL)
        }

        // 5. A GOAT `pair` link without its payload, or another web link.
        val parsed = LiteUrl.parse(stripOuterDelimiters(trimmed))
        if (parsed != null) {
            if ((parsed.scheme in PEN_SCHEMES || parsed.scheme in HUB_WRAPPER_SCHEMES) && parsed.host.lowercase() == "pair") {
                return ClassifiedPairingInput.Unrecognized(UnrecognizedReason.MISSING_PEN_PARAM)
            }
            if (parsed.scheme == "http" || parsed.scheme == "https") {
                return ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NON_PAIRING_URL)
            }
        }
        return ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR)
    }

    /** RN `parsePairingUrl` (pairing.ts:69-95). */
    fun parsePairingUrl(url: String): HostAndCode {
        val trimmed = url.trim()
        if (trimmed.isEmpty()) return HostAndCode("", "")
        val parsed = LiteUrl.parse(trimmed) ?: return HostAndCode(trimmed, "")
        readHostedPairingRequest(parsed)?.let { (host, token) -> return HostAndCode(host.removeSuffix("/"), token) }
        val code = parsed.hashParam("token")?.takeIf { it.isNotEmpty() } ?: parsed.queryParam("token").orEmpty()
        return HostAndCode(parsed.origin(), code)
    }

    /** RN `buildPairingUrl` (pairing.ts:52-67). */
    fun buildPairingUrl(host: String, code: String): String {
        val h = host.trim()
        val c = code.trim()
        if (h.isEmpty()) return ""
        if (c.isEmpty()) return h
        val withScheme = if (h.contains("://")) h else "${if (isIpLiteral(h)) "http" else "https"}://$h"
        val parsed = LiteUrl.parse(withScheme) ?: return "$h#token=$c"
        val path = parsed.path.ifEmpty { if (parsed.special) "/" else "" }
        return "${parsed.scheme}:${parsed.authorityPart()}$path#token=" + URLEncoder.encode(c, Charsets.UTF_8.name())
    }

    /** RN `looksLikeGoat2Pairing` (pairing.ts:46-50): GOAT 2's six-digit code or Pen's direct listener ports. */
    fun looksLikeGoat2Pairing(host: String, code: String): Boolean {
        if (BARE_SAS_CODE.matches(code.trim())) return true
        val beforeQuery = host.trim().split('?', '#').first()
        val port = Regex(":(\\d+)/?$").find(beforeQuery)?.groupValues?.get(1)
        return port == "47021" || port == "47022"
    }

    private fun isIpLiteral(host: String): Boolean {
        val hostname = (LiteUrl.parse("http://$host")?.host ?: return false).removePrefix("[").removeSuffix("]")
        if (hostname.contains(':')) return true
        val octets = hostname.split('.')
        return octets.size == 4 && octets.all { it.matches(Regex("\\d{1,3}")) && it.toInt() <= 255 }
    }

    private fun penClassification(schemeRaw: String, token: String, currentChannel: PenChannel?): ClassifiedPairingInput.PenLink? {
        val scheme = schemeRaw.lowercase()
        val reconstructed = "$scheme://pair?pen=$token"
        if (!isPenPairingQrPayload(reconstructed)) return null
        val scanned = penChannelForScheme(scheme)
        val mismatch = if (currentChannel != null && scanned != null && scanned != currentChannel) {
            PenChannelMismatch(expected = currentChannel, scanned = scanned, scannedScheme = scheme)
        } else {
            null
        }
        return ClassifiedPairingInput.PenLink(reconstructed, scheme, mismatch)
    }

    private fun classifyHubUrl(candidate: String): ClassifiedPairingInput.HubLink? {
        val cleaned = stripOuterDelimiters(candidate)
        if (cleaned.isEmpty()) return null
        val parsed = LiteUrl.parse(cleaned) ?: return null
        if (parsed.scheme in HUB_WRAPPER_SCHEMES) {
            val wrapped = parsed.queryParam("pairingUrl")?.trim().orEmpty()
            return if (wrapped.isEmpty()) null else classifyHubUrl(wrapped)
        }
        if (parsed.scheme != "http" && parsed.scheme != "https") return null
        readHostedPairingRequest(parsed)?.let { (host, token) ->
            if (token.isNotBlank()) return ClassifiedPairingInput.HubLink(cleaned, host.removeSuffix("/"), token)
        }
        val (host, code) = parsePairingUrl(cleaned)
        return if (host.isNotEmpty() && code.isNotEmpty()) ClassifiedPairingInput.HubLink(cleaned, host, code) else null
    }

    /** RN `readHostedPairingRequest` (packages/shared/src/remote.ts:172-186): host and token, both required. */
    private fun readHostedPairingRequest(url: LiteUrl): kotlin.Pair<String, String>? {
        val host = url.queryParam("host")?.trim().orEmpty()
        val token = (url.hashParam("token")?.trim()?.takeIf { it.isNotEmpty() } ?: url.queryParam("token")?.trim()).orEmpty()
        return if (host.isEmpty() || token.isEmpty()) null else host to token
    }

    private fun stripOuterDelimiters(raw: String): String =
        raw.trim().replace(LEADING_DELIMITERS, "").replace(TRAILING_DELIMITERS, "").trim()
}

data class HostAndCode(val host: String, val code: String)

/** The parts of a WHATWG URL the pairing helpers read. Null when the text is not an absolute URL. */
internal class LiteUrl private constructor(
    val scheme: String,
    val userInfo: String?,
    val host: String,
    val port: Int,
    val path: String,
    val query: String?,
    val fragment: String?,
    val special: Boolean,
    private val opaque: String?,
) {
    fun queryParam(name: String): String? = params(query)[name]

    fun hashParam(name: String): String? = params(fragment)[name]

    fun authorityPart(): String = when {
        opaque != null -> opaque
        else -> "//" + (userInfo?.let { "$it@" } ?: "") + host + (if (port >= 0 && port != defaultPort()) ":$port" else "")
    }

    /** RN `parsed.hash = ""; parsed.search = ""; parsed.pathname = "/"`, then the trailing slash removed. */
    fun origin(): String = ("$scheme:" + authorityPart() + if (opaque == null) "/" else "").removeSuffix("/")

    private fun defaultPort(): Int = when (scheme) {
        "http", "ws" -> 80
        "https", "wss" -> 443
        else -> -1
    }

    companion object {
        private val SPECIAL = setOf("http", "https", "ws", "wss", "ftp", "file")
        private val SCHEME = Regex("^([a-zA-Z][a-zA-Z0-9+.-]*):")

        fun parse(text: String): LiteUrl? {
            val match = SCHEME.find(text) ?: return null
            val scheme = match.groupValues[1].lowercase()
            val uri = runCatching { URI(text.replace(" ", "%20")) }.getOrNull() ?: return null
            val special = scheme in SPECIAL
            if (uri.isOpaque) {
                if (special) return null
                val ssp = uri.rawSchemeSpecificPart
                val query = ssp.substringAfter('?', "").takeIf { ssp.contains('?') }
                return LiteUrl(scheme, null, "", -1, "", query, uri.rawFragment, false, ssp.substringBefore('?'))
            }
            val host = uri.host ?: uri.rawAuthority?.substringAfterLast('@')?.substringBefore(':')
            if (special && host.isNullOrEmpty()) return null
            return LiteUrl(
                scheme = scheme,
                userInfo = uri.rawUserInfo,
                host = (host ?: "").lowercase(),
                port = uri.port,
                path = uri.rawPath.orEmpty(),
                query = uri.rawQuery,
                fragment = uri.rawFragment,
                special = special,
                opaque = null,
            )
        }

        private fun params(raw: String?): Map<String, String> {
            if (raw.isNullOrEmpty()) return emptyMap()
            val out = LinkedHashMap<String, String>()
            raw.split('&').forEach { pair ->
                if (pair.isEmpty()) return@forEach
                val key = decode(pair.substringBefore('='))
                if (key !in out) out[key] = decode(pair.substringAfter('=', ""))
            }
            return out
        }

        private fun decode(text: String): String = runCatching { URLDecoder.decode(text, Charsets.UTF_8.name()) }.getOrDefault(text)
    }
}
