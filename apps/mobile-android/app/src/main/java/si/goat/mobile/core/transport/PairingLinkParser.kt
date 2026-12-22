package si.goat.mobile.core.transport

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.b64UrlDecode
import si.goat.mobile.core.auth.b64UrlEncode
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.optNullableString
import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets

/** Decoded GOAT 2 Pen pairing QR payload (v1 relay-only or v2 relay + direct LAN/Tailscale hints). */
data class DecodedPenPairQr(
    val version: Int,
    val nodeId: String,
    val serverNoisePubB64: String,
    val inviteSecretB64: String,
    val expiresAtSeconds: Long,
    val relays: List<String>,
    val direct: List<String>,
)

/** Parsed pairing payload accepted by [LiveGoatCoreClientPairing.submitPairingLink]. */
sealed interface ParsedPairingPayload {
    data class PenQr(val qr: DecodedPenPairQr) : ParsedPairingPayload
    data class PenTokenLink(val scheme: String, val token: String, val routeHint: ConnectionRouteKind) : ParsedPairingPayload
    data class DirectHostUrl(val hostOrigin: String, val token: String, val routeKind: ConnectionRouteKind) : ParsedPairingPayload
    data class ManualCode(val code: String) : ParsedPairingPayload
}

sealed interface PairingParseResult {
    data class Valid(val payload: ParsedPairingPayload) : PairingParseResult
    /** [code] is the Rust parser's error code, or null when the input failed before or outside it. */
    data class Invalid(val reason: String, val code: String? = null) : PairingParseResult
}

/**
 * An error the Rust Pen service named with a code (goat2-client-ffi `PenServiceError::Failed`). [detail] is a constant
 * text without addresses or keys, and may already start with [code].
 */
class PenBridgeException(val code: String, val detail: String) :
    IllegalStateException(if (detail.startsWith(code)) detail else "$code: $detail")

/**
 * Pairing link & Pen QR v1/v2 parser delegating to canonical Rust `parse_pairing_link_json`
 * (`R-17C` via [DirectCloudAuthUniFfi]). Fails closed whenever Rust rejects an input; the compact
 * JVM fallback runs ONLY on headless JVM tests when native `.so` is absent (`uniffiStub`).
 */
object PairingLinkParser {
    private const val HEAD_BYTES = 86
    private const val QR_MIN_BYTES = 88
    private const val QR_V1_MAX_BYTES = 216
    private const val QR_V2_MAX_BYTES = 293
    private const val QR_SKEW_SECONDS = 60L
    private const val BASE32_ALPHABET = "abcdefghijklmnopqrstuvwxyz234567"
    private val HOST_REGEX = Regex("^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$")
    private val RELAY_REGEX = Regex("^(https|wss)://([^/?#@:]+)(?::([0-9]{1,5}))?/?$", RegexOption.IGNORE_CASE)
    private val MANUAL_CODE_REGEX = Regex("^[A-Za-z0-9_-]{6,64}$")

    val ACCEPTED_APP_SCHEMES: Set<String> = setOf(
        "goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev",
        "goat", "goat-dev", "goat-preview", "t3code", "t3code-dev", "t3code-preview",
    )

    @Volatile
    internal var directParsePairingLinkJson: (String, String?) -> String? = DirectCloudAuthUniFfi::parsePairingLinkJson

    @Volatile
    internal var directRustAvailableProbe: () -> Boolean = { DirectCloudAuthUniFfi.defaultCloudAuthConfig() != null }

    internal fun resetForTests() {
        directParsePairingLinkJson = DirectCloudAuthUniFfi::parsePairingLinkJson
        directRustAvailableProbe = { DirectCloudAuthUniFfi.defaultCloudAuthConfig() != null }
    }

    fun parse(
        rawInput: String,
        compiledRelays: List<String> = PenChannel.DEFAULT_RELEASE_RELAYS,
        nowEpochSeconds: Long = System.currentTimeMillis() / 1000L,
    ): PairingParseResult {
        val optionsJson = JSONObject()
            .put("compiledRelays", JSONArray(compiledRelays))
            .put("nowUnixSeconds", nowEpochSeconds)
            .toString()
        val parsedJson = try {
            directParsePairingLinkJson(rawInput, optionsJson)
        } catch (rejected: PenBridgeException) {
            return PairingParseResult.Invalid("Invalid or unsupported pairing link.", rejected.code)
        }
        parsedJson?.let { return decodeRustParsedJson(it) }
        if (directRustAvailableProbe()) {
            return PairingParseResult.Invalid("Invalid or unsupported pairing link.")
        }
        return parseJvmFallback(rawInput, compiledRelays, nowEpochSeconds)
    }

    internal fun decodeRustParsedJson(rawJson: String): PairingParseResult {
        val o = runCatching { JSONObject(rawJson) }.getOrNull()
            ?: return PairingParseResult.Invalid("Malformed pairing parser output.")
        if (o.optInt("schemaVersion", 0) != 1) return PairingParseResult.Invalid("Unsupported pairing parser schema.")
        val routeKind = when (o.optNullableString("routeKind")?.trim().orEmpty()) {
            "tailscale_direct" -> ConnectionRouteKind.TAILSCALE
            "direct_lan" -> ConnectionRouteKind.DIRECT_LAN
            else -> ConnectionRouteKind.PEN_RELAY
        }
        return when (o.optNullableString("kind")?.trim().orEmpty()) {
            "pen_qr" -> {
                val qr = o.optJSONObject("penQr") ?: return PairingParseResult.Invalid("Missing Pen QR payload.")
                val version = qr.optInt("version", 0)
                val nodeId = qr.optNullableString("nodeId")?.trim().orEmpty()
                val pub = qr.optNullableString("serverNoisePubB64")?.trim().orEmpty()
                val sec = qr.optNullableString("secretB64")?.trim().orEmpty()
                if ((version != 1 && version != 2) || nodeId.isEmpty() || pub.isEmpty() || sec.isEmpty()) {
                    return PairingParseResult.Invalid("Incomplete Pen QR payload.")
                }
                PairingParseResult.Valid(
                    ParsedPairingPayload.PenQr(
                        DecodedPenPairQr(
                            version = version,
                            nodeId = nodeId,
                            serverNoisePubB64 = pub,
                            inviteSecretB64 = sec,
                            expiresAtSeconds = qr.optLong("expiresAtUnixSeconds", 0L),
                            relays = LiveGoatCoreClientProjections.parseStringList(qr.optJSONArray("relays")),
                            direct = LiveGoatCoreClientProjections.parseStringList(qr.optJSONArray("direct")),
                        ),
                    ),
                )
            }
            "pen_token_link" -> {
                val scheme = o.optNullableString("scheme")?.trim().orEmpty()
                val token = o.optNullableString("token")?.trim().orEmpty()
                if (scheme.isEmpty() || token.isEmpty()) PairingParseResult.Invalid("Incomplete Pen token link.")
                else PairingParseResult.Valid(ParsedPairingPayload.PenTokenLink(scheme, token, routeKind))
            }
            "direct_host_url" -> {
                val origin = o.optNullableString("hostOrigin")?.trim().orEmpty()
                if (origin.isEmpty()) PairingParseResult.Invalid("Missing direct host origin.")
                else PairingParseResult.Valid(ParsedPairingPayload.DirectHostUrl(origin, o.optNullableString("token")?.trim().orEmpty(), routeKind))
            }
            "manual_code" -> {
                val code = o.optNullableString("code")?.trim().orEmpty()
                if (code.isEmpty()) PairingParseResult.Invalid("Missing manual pairing code.")
                else PairingParseResult.Valid(ParsedPairingPayload.ManualCode(code))
            }
            else -> PairingParseResult.Invalid("Unsupported pairing payload kind.")
        }
    }

    fun normalizeRelayOrigin(url: String): String? {
        val m = RELAY_REGEX.matchEntire(url.trim()) ?: return null
        val host = m.groupValues[2].lowercase(); val port = m.groupValues[3]
        if (port.isNotEmpty() && port != "443") return null
        return if (HOST_REGEX.matches(host)) "wss://$host" else null
    }

    /** Pure-Kotlin RFC 4648 unpadded base64url encoder (safe on minSdk 24 without JDK 8 Base64). */
    fun encodeBase64Url(bytes: ByteArray): String = b64UrlEncode(bytes)

    /** Pure-Kotlin RFC 4648 unpadded base64url decoder (safe on minSdk 24). */
    fun decodeBase64Url(input: String): ByteArray? = if (input.isEmpty()) null else b64UrlDecode(input)

    // ---- Headless-JVM-only fallback (used ONLY when native .so is absent in uniffiStub tests) ----

    private fun parseJvmFallback(rawInput: String, compiledRelays: List<String>, nowEpochSeconds: Long): PairingParseResult {
        val trimmed = rawInput.trim()
        if (trimmed.isEmpty()) return PairingParseResult.Invalid("Enter a GOAT 2 pairing link, QR code, or manual code.")
        if (hasForbiddenChars(trimmed)) return PairingParseResult.Invalid("Pairing payload contains invalid control characters.")
        if (!trimmed.contains("://")) {
            return if (MANUAL_CODE_REGEX.matches(trimmed)) PairingParseResult.Valid(ParsedPairingPayload.ManualCode(trimmed))
            else PairingParseResult.Invalid("Invalid pairing payload.")
        }
        return parseUriFallback(trimmed, compiledRelays, nowEpochSeconds, allowNested = true)
    }

    private fun parseUriFallback(rawUri: String, compiledRelays: List<String>, nowSec: Long, allowNested: Boolean): PairingParseResult {
        if (hasForbiddenChars(rawUri)) return PairingParseResult.Invalid("Pairing URL contains forbidden characters.")
        val uri = runCatching { URI(rawUri) }.getOrNull() ?: return PairingParseResult.Invalid("Malformed pairing URL.")
        val scheme = uri.scheme?.lowercase().orEmpty()
        if (scheme.isEmpty() || !uri.rawUserInfo.isNullOrEmpty()) return PairingParseResult.Invalid("Invalid pairing URL credentials or scheme.")
        val qp = parseParams(uri.rawQuery); val fp = parseParams(uri.rawFragment)
        if (scheme in ACCEPTED_APP_SCHEMES) {
            val host = uri.host?.lowercase().orEmpty(); val path = uri.path.orEmpty().trim('/')
            if (host != "pair" && !(host.isEmpty() && path == "pair")) return PairingParseResult.Invalid("Unsupported GOAT link path; expected 'pair'.")
            qp["url"]?.trim()?.takeIf { it.isNotEmpty() }?.let { nested ->
                return if (!allowNested) PairingParseResult.Invalid("Nested pairing URL redirects are not allowed.")
                else parseUriFallback(nested, compiledRelays, nowSec, allowNested = false)
            }
            qp["pen"]?.trim()?.takeIf { it.isNotEmpty() }?.let { pen ->
                decodeBinaryQrFallback(pen, compiledRelays, nowSec)?.let { return it }
                return PairingParseResult.Valid(ParsedPairingPayload.PenTokenLink(scheme, pen, classifyRoute(qp["route"])))
            }
            val tok = (fp["token"] ?: qp["token"] ?: qp["code"])?.trim().orEmpty()
            return if (tok.isNotEmpty()) PairingParseResult.Valid(ParsedPairingPayload.PenTokenLink(scheme, tok, classifyRoute(qp["route"])))
            else PairingParseResult.Invalid("Pairing link is missing a 'pen', 'url', or 'token' parameter.")
        }
        if (scheme == "https" || scheme == "http") {
            val host = uri.host?.lowercase().orEmpty()
            if (host.isEmpty()) return PairingParseResult.Invalid("Host pairing URL is missing a hostname.")
            val priv = isPrivateOrTailscale(host)
            if (scheme == "http" && !priv) return PairingParseResult.Invalid("Plaintext HTTP pairing is only allowed for private LAN or Tailscale addresses.")
            val port = if (uri.port > 0) ":${uri.port}" else ""
            val route = when { host.startsWith("100.") || host.endsWith(".ts.net") -> ConnectionRouteKind.TAILSCALE; priv -> ConnectionRouteKind.DIRECT_LAN; else -> ConnectionRouteKind.PEN_RELAY }
            return PairingParseResult.Valid(ParsedPairingPayload.DirectHostUrl("$scheme://$host$port", (fp["token"] ?: qp["token"]).orEmpty().trim(), route))
        }
        return PairingParseResult.Invalid("Unsupported pairing URL scheme '$scheme:'.")
    }

    private fun decodeBinaryQrFallback(pen: String, compiledRelays: List<String>, nowSec: Long): PairingParseResult? {
        val bytes = decodeBase64Url(pen) ?: return null
        if (bytes.size < QR_MIN_BYTES) return null
        if (bytes.size > QR_V2_MAX_BYTES) return PairingParseResult.Invalid("Pairing QR exceeds max size.")
        val ver = bytes[0].toInt() and 0xFF
        if ((ver != 1 && ver != 2) || (ver == 1 && bytes.size > QR_V1_MAX_BYTES)) return PairingParseResult.Invalid("Unsupported pairing QR version.")
        val nodeId = base32(bytes.copyOfRange(1, 17)); val pub = bytes.copyOfRange(17, 49); val sec = bytes.copyOfRange(49, 81)
        if (pub.all { it == 0.toByte() }) return PairingParseResult.Invalid("Zero server public key.")
        val exp = ((bytes[81].toLong() and 0xFF) shl 24) or ((bytes[82].toLong() and 0xFF) shl 16) or ((bytes[83].toLong() and 0xFF) shl 8) or (bytes[84].toLong() and 0xFF)
        val relayCount = bytes[85].toInt() and 0xFF
        if (relayCount > 2 || (ver == 1 && relayCount < 1)) return PairingParseResult.Invalid("Invalid relay count.")
        val allowed = compiledRelays.mapNotNull(::normalizeRelayOrigin).toSet()
        val relays = mutableListOf<String>(); var off = HEAD_BYTES
        repeat(relayCount) {
            if (off >= bytes.size) return PairingParseResult.Invalid("Truncated relay list.")
            val len = bytes[off++].toInt() and 0xFF
            if (len !in 1..64 || off + len > bytes.size) return PairingParseResult.Invalid("Invalid relay URL length.")
            val slice = bytes.copyOfRange(off, off + len); off += len
            if (slice.any { (it.toInt() and 0xFF) !in 0x21..0x7E }) return PairingParseResult.Invalid("Non-ASCII relay URL.")
            val origin = normalizeRelayOrigin(String(slice, StandardCharsets.US_ASCII)) ?: return PairingParseResult.Invalid("Invalid relay URL.")
            if (origin in relays || origin !in allowed) return PairingParseResult.Invalid("Disallowed or duplicate relay origin.")
            relays.add(origin)
        }
        val direct = mutableListOf<String>()
        if (ver == 2) {
            if (off >= bytes.size) return PairingParseResult.Invalid("Truncated direct list.")
            val dCount = bytes[off++].toInt() and 0xFF
            if (dCount > 4) return PairingParseResult.Invalid("Too many direct addresses.")
            repeat(dCount) {
                if (off >= bytes.size) return PairingParseResult.Invalid("Truncated direct address.")
                val ipLen = when (bytes[off++].toInt() and 0xFF) { 4 -> 4; 6 -> 16; else -> return PairingParseResult.Invalid("Invalid direct family.") }
                if (off + ipLen + 2 > bytes.size) return PairingParseResult.Invalid("Truncated direct bytes.")
                val ip = bytes.copyOfRange(off, off + ipLen)
                val port = ((bytes[off + ipLen].toInt() and 0xFF) shl 8) or (bytes[off + ipLen + 1].toInt() and 0xFF)
                off += ipLen + 2
                if (!isAllowedDirectIp(ip) || port == 0) return PairingParseResult.Invalid("Invalid direct endpoint.")
                val ep = formatEndpoint(ip, port)
                if (ep in direct) return PairingParseResult.Invalid("Duplicate direct address.")
                direct.add(ep)
            }
        }
        if (off != bytes.size) return PairingParseResult.Invalid("Unexpected trailing bytes.")
        if (nowSec > exp + QR_SKEW_SECONDS) return PairingParseResult.Invalid("Pairing QR has expired.")
        return PairingParseResult.Valid(ParsedPairingPayload.PenQr(DecodedPenPairQr(ver, nodeId, encodeBase64Url(pub), encodeBase64Url(sec), exp, relays, direct)))
    }

    private fun parseParams(raw: String?): Map<String, String> {
        if (raw.isNullOrBlank()) return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (pair in raw.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val k = decodeComp(if (eq >= 0) pair.substring(0, eq) else pair)
            val v = if (eq >= 0) decodeComp(pair.substring(eq + 1)) else ""
            if (k.isNotEmpty() && k !in out) out[k] = v
        }
        return out
    }

    private fun decodeComp(v: String) = runCatching { URLDecoder.decode(v.replace("+", "%2B"), "UTF-8") }.getOrDefault(v)
    private fun hasForbiddenChars(s: String) = s.any { it == '\\' || it.code < 0x20 || it.code == 0x7F }
    private fun classifyRoute(r: String?) = when (r?.trim()?.lowercase()) { "tailscale", "ts" -> ConnectionRouteKind.TAILSCALE; "lan", "direct", "direct_lan" -> ConnectionRouteKind.DIRECT_LAN; else -> ConnectionRouteKind.PEN_RELAY }

    private fun isPrivateOrTailscale(host: String): Boolean {
        val c = host.removePrefix("[").removeSuffix("]").lowercase()
        if (c == "localhost" || c == "127.0.0.1" || c == "::1" || c.endsWith(".local") || c.endsWith(".ts.net")) return true
        val parts = c.split('.')
        if (parts.size == 4) {
            val o = parts.map { it.toIntOrNull() ?: return false }
            if (o.any { it !in 0..255 }) return false
            return o[0] == 10 || (o[0] == 172 && (o[1] and 0xF0) == 16) || (o[0] == 192 && o[1] == 168) || (o[0] == 100 && (o[1] and 0xC0) == 64)
        }
        return c.contains(':') && (c.startsWith("fc") || c.startsWith("fd"))
    }

    private fun isAllowedDirectIp(ip: ByteArray): Boolean = when (ip.size) {
        16 -> (ip[0].toInt() and 0xFE) == 0xFC
        4 -> {
            val a = ip[0].toInt() and 0xFF; val b = ip[1].toInt() and 0xFF
            a == 10 || (a == 172 && (b and 0xF0) == 16) || (a == 192 && b == 168) || (a == 100 && (b and 0xC0) == 64)
        }
        else -> false
    }

    private fun formatEndpoint(ip: ByteArray, port: Int): String = if (ip.size == 4) {
        "${ip[0].toInt() and 0xFF}.${ip[1].toInt() and 0xFF}.${ip[2].toInt() and 0xFF}.${ip[3].toInt() and 0xFF}:$port"
    } else {
        val g = IntArray(8) { i -> ((ip[i * 2].toInt() and 0xFF) shl 8) or (ip[i * 2 + 1].toInt() and 0xFF) }
        "[${g.joinToString(":") { it.toString(16) }}]:$port"
    }

    private fun base32(bytes: ByteArray): String {
        val sb = StringBuilder(); var bits = 0; var value = 0
        for (b in bytes) {
            value = (value shl 8) or (b.toInt() and 0xFF); bits += 8
            while (bits >= 5) { bits -= 5; sb.append(BASE32_ALPHABET[(value ushr bits) and 0x1F]) }
            value = value and ((1 shl bits) - 1)
        }
        if (bits > 0) sb.append(BASE32_ALPHABET[(value shl (5 - bits)) and 0x1F])
        return sb.toString()
    }
}
