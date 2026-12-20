package si.goat.mobile.core.transport

import java.io.ByteArrayOutputStream
import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import si.goat.mobile.core.auth.ConnectionRouteKind

/**
 * Decoded GOAT 2 Pen pairing QR payload (v1 relay-only or v2 relay + direct LAN/Tailscale hints),
 * matching `packages/pen-protocol/src/client/pairing.ts` (`decodePairQr`) byte-for-byte.
 */
data class DecodedPenPairQr(
    val version: Int,
    val nodeId: String,
    val serverNoisePubB64: String,
    val inviteSecretB64: String,
    val expiresAtSeconds: Long,
    val relays: List<String>,
    val direct: List<String>,
)

/**
 * Parsed pairing payload accepted by [LiveGoatCoreClient.submitPairingLink]:
 * - [PenQr]: real GOAT 2 binary Pen QR link (`goat2://pair?pen=<base64url>`).
 * - [PenTokenLink]: Pen token / deep-link pairing URI (`goat2-native://pair?pen=...&route=...`).
 * - [DirectHostUrl]: direct HTTPS or private-LAN HTTP hub URL with `#token=` / `?token=`.
 * - [ManualCode]: 6+ alphanumeric/dash/underscore manual pairing code.
 */
sealed interface ParsedPairingPayload {
    data class PenQr(val qr: DecodedPenPairQr) : ParsedPairingPayload

    data class PenTokenLink(
        val scheme: String,
        val token: String,
        val routeHint: ConnectionRouteKind,
    ) : ParsedPairingPayload

    data class DirectHostUrl(
        val hostOrigin: String,
        val token: String,
        val routeKind: ConnectionRouteKind,
    ) : ParsedPairingPayload

    data class ManualCode(val code: String) : ParsedPairingPayload
}

sealed interface PairingParseResult {
    data class Valid(val payload: ParsedPairingPayload) : PairingParseResult
    data class Invalid(val reason: String) : PairingParseResult
}

/**
 * Strict, pure-JVM pairing link & Pen QR v1/v2 parser mirroring:
 * - `packages/pen-protocol/src/client/pairing.ts` (`decodePairQr`, relay & direct IP validation)
 * - `apps/mobile/src/features/connection/pairing.ts` (`extractPairingUrlFromQrPayload`, `parsePairingUrl`)
 *
 * Guards against scheme smuggling (`file:`, `javascript:`, `data:`), userinfo smuggling,
 * public plaintext `http://`, control characters, and expired/malformed binary QR payloads.
 */
object PairingLinkParser {
    private const val HEAD_BYTES = 86
    private const val QR_MIN_BYTES = 88
    private const val QR_V1_MAX_BYTES = 216
    private const val QR_V2_MAX_BYTES = 293
    private const val QR_MAX_DIRECT = 4
    private const val QR_SKEW_SECONDS = 60L
    private const val BASE32_ALPHABET = "abcdefghijklmnopqrstuvwxyz234567"

    private val HOST_REGEX =
        Regex("^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$")
    private val MANUAL_CODE_REGEX = Regex("^[A-Za-z0-9_-]{6,64}$")

    val ACCEPTED_APP_SCHEMES: Set<String> = setOf(
        "goat2",
        "goat2-dev",
        "goat2-preview",
        "goat2-native",
        "goat2-native-dev",
        "goat",
        "goat-dev",
        "goat-preview",
        "t3code",
        "t3code-dev",
        "t3code-preview",
    )

    fun parse(
        rawInput: String,
        compiledRelays: List<String> = PenChannel.DEFAULT_RELEASE_RELAYS,
        nowEpochSeconds: Long = System.currentTimeMillis() / 1000L,
    ): PairingParseResult {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) {
            return PairingParseResult.Invalid("Enter a GOAT 2 pairing link, QR code, or manual code.")
        }
        if (containsForbiddenControlOrBackslash(trimmed)) {
            return PairingParseResult.Invalid("Pairing payload contains invalid control characters.")
        }

        if (!trimmed.contains("://")) {
            return if (MANUAL_CODE_REGEX.matches(trimmed)) {
                PairingParseResult.Valid(ParsedPairingPayload.ManualCode(trimmed))
            } else {
                PairingParseResult.Invalid(
                    "Invalid pairing payload. Scan a GOAT 2 QR code or enter a valid pairing link/code.",
                )
            }
        }

        return parseUri(
            rawUri = trimmed,
            compiledRelays = compiledRelays,
            nowEpochSeconds = nowEpochSeconds,
            allowNestedUnwrap = true,
        )
    }

    private fun parseUri(
        rawUri: String,
        compiledRelays: List<String>,
        nowEpochSeconds: Long,
        allowNestedUnwrap: Boolean,
    ): PairingParseResult {
        if (containsForbiddenControlOrBackslash(rawUri)) {
            return PairingParseResult.Invalid("Pairing URL contains forbidden characters.")
        }

        val uri = try {
            URI(rawUri)
        } catch (_: Exception) {
            return PairingParseResult.Invalid("Malformed pairing URL.")
        }

        val scheme = uri.scheme?.lowercase().orEmpty()
        if (scheme.isEmpty()) {
            return PairingParseResult.Invalid("Pairing URL is missing a scheme.")
        }
        if (!uri.rawUserInfo.isNullOrEmpty()) {
            return PairingParseResult.Invalid("Pairing URL must not contain user credentials.")
        }

        val queryParams = parseQueryParams(uri.rawQuery)
        val fragmentParams = parseQueryParams(uri.rawFragment)

        if (scheme in ACCEPTED_APP_SCHEMES) {
            val host = uri.host?.lowercase().orEmpty()
            val path = uri.path.orEmpty().trim('/')
            val isPairRoute = host == "pair" || (host.isEmpty() && path == "pair")
            if (!isPairRoute) {
                return PairingParseResult.Invalid("Unsupported GOAT link path; expected 'pair'.")
            }

            // Depth-1 unwrap for `goat2://pair?url=<encoded-target>` (re-validated strictly).
            val wrappedUrl = queryParams["url"]?.trim()
            if (!wrappedUrl.isNullOrEmpty()) {
                if (!allowNestedUnwrap) {
                    return PairingParseResult.Invalid("Nested pairing URL redirects are not allowed.")
                }
                return parseUri(
                    rawUri = wrappedUrl,
                    compiledRelays = compiledRelays,
                    nowEpochSeconds = nowEpochSeconds,
                    allowNestedUnwrap = false,
                )
            }

            val penParam = queryParams["pen"]?.trim()
            if (!penParam.isNullOrEmpty()) {
                // Attempt binary Pen QR v1/v2 decode first; if it is a shorter symbolic Pen token,
                // preserve as PenTokenLink so dev/test deep links also resolve cleanly.
                val decoded = decodeBinaryPenQr(penParam, compiledRelays, nowEpochSeconds)
                if (decoded != null) {
                    return decoded
                }
                val routeHint = classifyRouteParam(queryParams["route"])
                return PairingParseResult.Valid(
                    ParsedPairingPayload.PenTokenLink(
                        scheme = scheme,
                        token = penParam,
                        routeHint = routeHint,
                    ),
                )
            }

            val tokenParam = (fragmentParams["token"] ?: queryParams["token"] ?: queryParams["code"])?.trim()
            if (!tokenParam.isNullOrEmpty()) {
                return PairingParseResult.Valid(
                    ParsedPairingPayload.PenTokenLink(
                        scheme = scheme,
                        token = tokenParam,
                        routeHint = classifyRouteParam(queryParams["route"]),
                    ),
                )
            }

            return PairingParseResult.Invalid("Pairing link is missing a 'pen', 'url', or 'token' parameter.")
        }

        if (scheme == "https" || scheme == "http") {
            val host = uri.host?.lowercase().orEmpty()
            if (host.isEmpty()) {
                return PairingParseResult.Invalid("Host pairing URL is missing a hostname.")
            }
            val isPrivateOrTailscale = isPrivateOrTailscaleHost(host)
            if (scheme == "http" && !isPrivateOrTailscale) {
                return PairingParseResult.Invalid(
                    "Plaintext HTTP pairing is only allowed for private LAN or Tailscale addresses.",
                )
            }
            val token = (fragmentParams["token"] ?: queryParams["token"]).orEmpty().trim()
            val portPart = if (uri.port > 0) ":${uri.port}" else ""
            val origin = "$scheme://$host$portPart"
            val route = when {
                host.startsWith("100.") || host.endsWith(".ts.net") -> ConnectionRouteKind.TAILSCALE
                isPrivateOrTailscale -> ConnectionRouteKind.DIRECT_LAN
                else -> ConnectionRouteKind.PEN_RELAY
            }
            return PairingParseResult.Valid(
                ParsedPairingPayload.DirectHostUrl(
                    hostOrigin = origin,
                    token = token,
                    routeKind = route,
                ),
            )
        }

        return PairingParseResult.Invalid("Unsupported pairing URL scheme '$scheme:'.")
    }

    /**
     * Decodes a base64url-encoded binary GOAT 2 Pen QR payload (v1 or v2).
     * Returns `null` only when [penParam] is clearly not a binary QR envelope (too short or
     * non-base64url); returns [PairingParseResult.Invalid] if it looks like a binary QR with an
     * invalid/expired/disallowed structure.
     */
    private fun decodeBinaryPenQr(
        penParam: String,
        compiledRelays: List<String>,
        nowEpochSeconds: Long,
    ): PairingParseResult? {
        if (!Regex("^[A-Za-z0-9_-]+$").matches(penParam)) return null
        val bytes = decodeBase64Url(penParam) ?: return null
        if (bytes.size < QR_MIN_BYTES) return null
        if (bytes.size > QR_V2_MAX_BYTES) {
            return PairingParseResult.Invalid("Pairing QR exceeds maximum 293-byte v2 payload size.")
        }

        val version = bytes[0].toInt() and 0xFF
        if (version != 1 && version != 2) {
            return PairingParseResult.Invalid("Unsupported pairing QR version ($version).")
        }
        if (version == 1 && bytes.size > QR_V1_MAX_BYTES) {
            return PairingParseResult.Invalid("Version 1 pairing QR exceeds 216 bytes.")
        }

        val nodeId = base32Encode(bytes.copyOfRange(1, 17))
        val serverNoisePub = bytes.copyOfRange(17, 49)
        if (serverNoisePub.all { it == 0.toByte() }) {
            return PairingParseResult.Invalid("Pairing QR server public key is zero.")
        }
        val secret = bytes.copyOfRange(49, 81)
        val expiresAt = (
            ((bytes[81].toLong() and 0xFF) shl 24) or
                ((bytes[82].toLong() and 0xFF) shl 16) or
                ((bytes[83].toLong() and 0xFF) shl 8) or
                (bytes[84].toLong() and 0xFF)
            )
        val relayCount = bytes[85].toInt() and 0xFF
        if (relayCount > 2 || (version == 1 && relayCount < 1)) {
            return PairingParseResult.Invalid("Pairing QR has invalid relay count ($relayCount).")
        }

        val allowedOrigins = compiledRelays.mapNotNull(::normalizeRelayOrigin).toSet()
        val relays = mutableListOf<String>()
        var offset = HEAD_BYTES
        for (i in 0 until relayCount) {
            if (offset >= bytes.size) {
                return PairingParseResult.Invalid("Pairing QR ended inside relay list.")
            }
            val len = bytes[offset].toInt() and 0xFF
            offset += 1
            if (len < 1 || len > 64 || offset + len > bytes.size) {
                return PairingParseResult.Invalid("Pairing QR relay URL has invalid length.")
            }
            val rawSlice = bytes.copyOfRange(offset, offset + len)
            offset += len
            if (rawSlice.any { (it.toInt() and 0xFF) !in 0x21..0x7E }) {
                return PairingParseResult.Invalid("Pairing QR relay URL contains non-ASCII characters.")
            }
            val origin = normalizeRelayOrigin(String(rawSlice, StandardCharsets.US_ASCII))
                ?: return PairingParseResult.Invalid("Pairing QR relay URL must be wss/https on port 443.")
            if (origin in relays) {
                return PairingParseResult.Invalid("Pairing QR lists duplicate relay origin.")
            }
            // Fail closed: empty allowlist rejects every relay (matches packages/pen-protocol pairing.ts:329).
            if (origin !in allowedOrigins) {
                return PairingParseResult.Invalid("Pairing QR relay '$origin' is not on the allowlist.")
            }
            relays.add(origin)
        }

        val direct = mutableListOf<String>()
        if (version == 2) {
            if (offset >= bytes.size) {
                return PairingParseResult.Invalid("Pairing QR v2 ended before direct address count.")
            }
            val directCount = bytes[offset].toInt() and 0xFF
            offset += 1
            if (directCount > QR_MAX_DIRECT) {
                return PairingParseResult.Invalid("Pairing QR names more than $QR_MAX_DIRECT direct addresses.")
            }
            for (i in 0 until directCount) {
                if (offset >= bytes.size) {
                    return PairingParseResult.Invalid("Pairing QR ended inside direct address.")
                }
                val family = bytes[offset].toInt() and 0xFF
                offset += 1
                val ipLen = when (family) {
                    4 -> 4
                    6 -> 16
                    else -> return PairingParseResult.Invalid("Invalid direct address family ($family).")
                }
                if (offset + ipLen + 2 > bytes.size) {
                    return PairingParseResult.Invalid("Pairing QR ended inside direct address bytes.")
                }
                val ip = bytes.copyOfRange(offset, offset + ipLen)
                val port = ((bytes[offset + ipLen].toInt() and 0xFF) shl 8) or
                    (bytes[offset + ipLen + 1].toInt() and 0xFF)
                offset += ipLen + 2
                if (!isDirectIpBytesAllowed(ip) || port == 0) {
                    return PairingParseResult.Invalid("Pairing QR direct address is not a valid private/Tailscale endpoint.")
                }
                val formatted = formatDirectEndpoint(ip, port)
                if (formatted in direct) {
                    return PairingParseResult.Invalid("Pairing QR lists duplicate direct address.")
                }
                direct.add(formatted)
            }
        }

        if (offset != bytes.size) {
            return PairingParseResult.Invalid("Pairing QR contains unexpected trailing bytes.")
        }
        if (nowEpochSeconds > expiresAt + QR_SKEW_SECONDS) {
            return PairingParseResult.Invalid("Pairing QR has expired. Generate a fresh code on your Mac.")
        }

        return PairingParseResult.Valid(
            ParsedPairingPayload.PenQr(
                DecodedPenPairQr(
                    version = version,
                    nodeId = nodeId,
                    serverNoisePubB64 = encodeBase64Url(serverNoisePub),
                    inviteSecretB64 = encodeBase64Url(secret),
                    expiresAtSeconds = expiresAt,
                    relays = relays,
                    direct = direct,
                ),
            ),
        )
    }

    fun normalizeRelayOrigin(url: String): String? {
        val match = Regex("^(https|wss)://([^/?#@:]+)(?::([0-9]{1,5}))?/?$", RegexOption.IGNORE_CASE)
            .matchEntire(url.trim())
            ?: return null
        val host = match.groupValues[2].lowercase()
        val port = match.groupValues[3]
        if (port.isNotEmpty() && port != "443") return null
        return if (HOST_REGEX.matches(host)) "wss://$host" else null
    }

    private fun parseQueryParams(raw: String?): Map<String, String> {
        if (raw.isNullOrBlank()) return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (pair in raw.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val key = decodeComponent(if (eq >= 0) pair.substring(0, eq) else pair)
            val value = if (eq >= 0) decodeComponent(pair.substring(eq + 1)) else ""
            if (key.isNotEmpty() && !out.containsKey(key)) {
                out[key] = value
            }
        }
        return out
    }

    private fun decodeComponent(value: String): String =
        try {
            URLDecoder.decode(value.replace("+", "%2B"), StandardCharsets.UTF_8.name())
        } catch (_: Exception) {
            value
        }

    private fun containsForbiddenControlOrBackslash(text: String): Boolean =
        text.any { ch -> ch == '\\' || ch.code < 0x20 || ch.code == 0x7F }

    private fun classifyRouteParam(route: String?): ConnectionRouteKind =
        when (route?.trim()?.lowercase()) {
            "tailscale", "ts" -> ConnectionRouteKind.TAILSCALE
            "lan", "direct", "direct_lan" -> ConnectionRouteKind.DIRECT_LAN
            else -> ConnectionRouteKind.PEN_RELAY
        }

    private fun isPrivateOrTailscaleHost(host: String): Boolean {
        val clean = host.removePrefix("[").removeSuffix("]").lowercase()
        if (clean == "localhost" || clean == "127.0.0.1" || clean == "::1" || clean.endsWith(".local") || clean.endsWith(".ts.net")) {
            return true
        }
        val ipv4 = clean.split('.')
        if (ipv4.size == 4) {
            val octets = ipv4.map { it.toIntOrNull() ?: return false }
            if (octets.any { it !in 0..255 }) return false
            val a = octets[0]
            val b = octets[1]
            return a == 10 || (a == 172 && (b and 0xF0) == 16) || (a == 192 && b == 168) || (a == 100 && (b and 0xC0) == 64)
        }
        return clean.contains(':') && (clean.startsWith("fc") || clean.startsWith("fd"))
    }

    /** Pure-Kotlin RFC 4648 unpadded base64url encoder (safe on minSdk 24 without API 26 java.util.Base64). */
    fun encodeBase64Url(bytes: ByteArray): String {
        val alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
        val sb = StringBuilder((bytes.size * 4 + 2) / 3)
        var i = 0
        while (i < bytes.size) {
            val b0 = bytes[i++].toInt() and 0xFF
            val has1 = i < bytes.size
            val b1 = if (has1) bytes[i++].toInt() and 0xFF else 0
            val has2 = i < bytes.size
            val b2 = if (has2) bytes[i++].toInt() and 0xFF else 0
            sb.append(alphabet[(b0 ushr 2) and 0x3F])
            sb.append(alphabet[((b0 and 0x03) shl 4) or ((b1 ushr 4) and 0x0F)])
            if (has1) sb.append(alphabet[((b1 and 0x0F) shl 2) or ((b2 ushr 6) and 0x03)])
            if (has2) sb.append(alphabet[b2 and 0x3F])
        }
        return sb.toString()
    }

    /** Pure-Kotlin RFC 4648 unpadded base64url decoder (safe on minSdk 24). */
    fun decodeBase64Url(input: String): ByteArray? {
        if (input.isEmpty() || input.length % 4 == 1) return null
        val out = ByteArrayOutputStream((input.length * 3) / 4)
        var buffer = 0
        var bits = 0
        for (ch in input) {
            val v = when (ch) {
                in 'A'..'Z' -> ch.code - 'A'.code
                in 'a'..'z' -> ch.code - 'a'.code + 26
                in '0'..'9' -> ch.code - '0'.code + 52
                '-' -> 62
                '_' -> 63
                else -> return null
            }
            buffer = (buffer shl 6) or v
            bits += 6
            if (bits >= 8) {
                bits -= 8
                out.write((buffer ushr bits) and 0xFF)
            }
        }
        return out.toByteArray()
    }

    private fun isDirectIpBytesAllowed(ip: ByteArray): Boolean {
        if (ip.size == 16) {
            return ((ip[0].toInt() and 0xFE) == 0xFC)
        }
        if (ip.size != 4) return false
        val a = ip[0].toInt() and 0xFF
        val b = ip[1].toInt() and 0xFF
        return a == 10 ||
            (a == 172 && (b and 0xF0) == 16) ||
            (a == 192 && b == 168) ||
            (a == 100 && (b and 0xC0) == 64)
    }

    private fun formatDirectEndpoint(ip: ByteArray, port: Int): String {
        if (ip.size == 4) {
            return "${ip[0].toInt() and 0xFF}.${ip[1].toInt() and 0xFF}.${ip[2].toInt() and 0xFF}.${ip[3].toInt() and 0xFF}:$port"
        }
        val groups = IntArray(8) { i ->
            ((ip[i * 2].toInt() and 0xFF) shl 8) or (ip[i * 2 + 1].toInt() and 0xFF)
        }
        var bestStart = -1
        var bestLen = 1
        var i = 0
        while (i < 8) {
            if (groups[i] != 0) {
                i++
                continue
            }
            var j = i
            while (j < 8 && groups[j] == 0) j++
            if (j - i > bestLen) {
                bestStart = i
                bestLen = j - i
            }
            i = j
        }
        val v6 = if (bestStart < 0) {
            groups.joinToString(":") { it.toString(16) }
        } else {
            val left = groups.slice(0 until bestStart).joinToString(":") { it.toString(16) }
            val right = groups.slice((bestStart + bestLen) until 8).joinToString(":") { it.toString(16) }
            "$left::$right"
        }
        return "[$v6]:$port"
    }

    private fun base32Encode(bytes: ByteArray): String {
        val sb = StringBuilder()
        var bits = 0
        var value = 0
        for (b in bytes) {
            value = (value shl 8) or (b.toInt() and 0xFF)
            bits += 8
            while (bits >= 5) {
                bits -= 5
                sb.append(BASE32_ALPHABET[(value ushr bits) and 0x1F])
            }
            value = value and ((1 shl bits) - 1)
        }
        if (bits > 0) {
            sb.append(BASE32_ALPHABET[(value shl (5 - bits)) and 0x1F])
        }
        return sb.toString()
    }
}
