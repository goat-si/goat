package si.goat.mobile.core.transport

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.b64UrlDecode
import si.goat.mobile.core.auth.b64UrlEncode
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.ffi.MobileCoreStandInSeam
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.optNullableString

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
    private val HOST_REGEX = Regex("^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$")
    private val RELAY_REGEX = Regex("^(https|wss)://([^/?#@:]+)(?::([0-9]{1,5}))?/?$", RegexOption.IGNORE_CASE)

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
        return MobileCoreStandInSeam.parsePairingLink(rawInput, compiledRelays, nowEpochSeconds)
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

}
