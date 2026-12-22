package si.goat.mobile.features.devtools.mcpapp

import java.net.URI
import java.security.MessageDigest
import kotlin.math.roundToInt
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener

/** RN `GOAT_MCP_APP_RECEIVE_GLOBAL` (`packages/contracts/src/legacyT3Names.ts:184`). */
const val GOAT_MCP_APP_RECEIVE_GLOBAL = "__goatMcpAppReceive"

/** RN `LEGACY_MCP_APP_RECEIVE_GLOBAL` (`packages/contracts/src/legacyT3Names.ts:183`). */
const val LEGACY_MCP_APP_RECEIVE_GLOBAL = "__t3McpAppReceive"

/** Native Android JS interface name replacing RN's `window.ReactNativeWebView`. */
const val MCP_APP_ANDROID_BRIDGE_NAME = "__goatMcpAppAndroidBridge"

/** RN `MAX_DOWNLOAD_BYTES` (`McpAppWebView.tsx:187`): 25 MiB cap for files saved from an MCP app. */
const val MCP_APP_MAX_DOWNLOAD_BYTES = 25 * 1024 * 1024

/** RN inline & shared height constants (`packages/goat2-client/src/shared/mcpApp.ts:27-29`, `mcpAppSizing.ts:3`, `McpAppWebView.tsx:73`). */
const val MCP_APP_MIN_HEIGHT_DP = 80
const val MCP_APP_DEFAULT_HEIGHT_DP = 320
const val MCP_APP_MAX_HEIGHT_DP = 2000
const val MCP_APP_INLINE_MAX_HEIGHT_DP = 420
const val MCP_APP_INLINE_BOTTOM_MARGIN_DP = 8

fun mcpAppUnableToLoadText(server: String, strings: McpAppStrings): String =
    strings.unableToLoad(server)

fun mcpAppClosedText(server: String, strings: McpAppStrings): String =
    strings.closed(server)

fun mcpAppOpenFullscreenText(server: String, strings: McpAppStrings): String =
    strings.openFullscreen(server)

fun mcpAppNavigatedAwayText(server: String, strings: McpAppStrings): String =
    strings.navigatedAway(server)

fun mcpAppWebViewLabel(server: String, strings: McpAppStrings): String =
    strings.webViewLabel(server)

/** RN `clampMcpAppHeight` (`packages/goat2-client/src/shared/mcpApp.ts:179-182`). */
fun clampMcpAppHeight(height: Double): Int {
    if (!height.isFinite()) return MCP_APP_DEFAULT_HEIGHT_DP
    return height.coerceIn(
        MCP_APP_MIN_HEIGHT_DP.toDouble(),
        MCP_APP_MAX_HEIGHT_DP.toDouble(),
    ).roundToInt()
}

/** RN `mcpAppInlineHeight` (`features/threads/mcpAppSizing.ts:5-8`). */
fun mcpAppInlineHeight(height: Double?): Int? {
    if (height == null || !height.isFinite()) return null
    return minOf(MCP_APP_INLINE_MAX_HEIGHT_DP, clampMcpAppHeight(height))
}

/** Confirmation prompt displayed for an MCP app action (`McpAppWebView.tsx:173-185`). */
data class McpAppConfirmPrompt(
    val title: String,
    val message: String,
    val action: String,
    val cancelLabel: String,
)

/** Exact RN confirmation dialog copy (`McpAppWebView.tsx:494-498,523,534,606`). */
object McpAppConfirmCopy {
    fun openLink(server: String, url: String, strings: McpAppStrings): McpAppConfirmPrompt = McpAppConfirmPrompt(
        title = strings.confirmOpenLinkTitle(server),
        message = url,
        action = strings.open(),
        cancelLabel = strings.cancel(),
    )

    fun sendMessage(server: String, text: String, strings: McpAppStrings): McpAppConfirmPrompt = McpAppConfirmPrompt(
        title = strings.confirmSendMessageTitle(server),
        message = text,
        action = strings.send(),
        cancelLabel = strings.cancel(),
    )

    fun saveFile(server: String, fileNames: List<String>, strings: McpAppStrings): McpAppConfirmPrompt = McpAppConfirmPrompt(
        title = strings.confirmSaveFileTitle(server),
        message = fileNames.joinToString(", "),
        action = strings.save(),
        cancelLabel = strings.cancel(),
    )

    fun callTool(
        server: String,
        toolName: String,
        toolTitle: String?,
        formattedArguments: String,
        strings: McpAppStrings,
    ): McpAppConfirmPrompt = McpAppConfirmPrompt(
        title = strings.confirmCallToolTitle(server, toolTitle?.takeIf { it.isNotBlank() } ?: toolName),
        message = formattedArguments,
        action = strings.allow(),
        cancelLabel = strings.cancel(),
    )
}

/** Relayed event emitted by the outer document's secret-authenticated bridge (`McpAppWebView.tsx:758-775`). */
sealed interface McpAppRelayEvent {
    data class FrameMessage(
        val messageJson: String,
        val userActivated: Boolean,
    ) : McpAppRelayEvent

    data object NavigatedAway : McpAppRelayEvent
}

private val HTTPS_FRAME_DOMAIN_PATTERN =
    Regex("^https://(\\*\\.)?([a-z0-9-]+(?:\\.[a-z0-9-]+)*)(?::(\\d{1,5}))?$", RegexOption.IGNORE_CASE)

private val HTTP_SCHEME_PREFIX = Regex("^https?://", RegexOption.IGNORE_CASE)

private data class ParsedHttpUrl(
    val scheme: String,
    val host: String,
    val effectivePort: Int,
    val normalizedHrefWithoutFragment: String,
)

private fun withoutFragment(url: String): String {
    val hashIndex = url.indexOf('#')
    return if (hashIndex >= 0) url.substring(0, hashIndex) else url
}

private fun hasControlChar(value: String): Boolean {
    for (index in value.indices) {
        val code = value[index].code
        if (code <= 0x1F || code == 0x7F) return true
    }
    return false
}

private fun parseHttpUrl(raw: String): ParsedHttpUrl? {
    if (raw.isEmpty() || raw.trim() != raw || hasControlChar(raw)) return null
    if (!HTTP_SCHEME_PREFIX.containsMatchIn(raw)) return null
    val uri = try {
        URI(raw)
    } catch (_: Exception) {
        return null
    }
    val scheme = uri.scheme?.lowercase() ?: return null
    if (scheme != "http" && scheme != "https") return null
    if (uri.rawUserInfo != null || uri.rawAuthority.orEmpty().contains('@')) return null
    val host = uri.host?.lowercase()?.takeIf {
        it.isNotEmpty() && !it.startsWith('.') && !it.endsWith('.')
    } ?: return null
    val rawPort = uri.port
    if (rawPort != -1 && rawPort !in 1..65535) return null
    val defaultPort = if (scheme == "https") 443 else 80
    val effectivePort = if (rawPort == -1) defaultPort else rawPort
    val portSegment = if (effectivePort == defaultPort) "" else ":$effectivePort"
    val pathSegment = uri.rawPath?.takeIf { it.isNotEmpty() } ?: "/"
    val querySegment = uri.rawQuery?.let { "?$it" }.orEmpty()
    val normalizedHref = "$scheme://$host$portSegment$pathSegment$querySegment"
    return ParsedHttpUrl(
        scheme = scheme,
        host = host,
        effectivePort = effectivePort,
        normalizedHrefWithoutFragment = normalizedHref,
    )
}

private fun matchesHttpsFrameDomain(
    target: ParsedHttpUrl,
    frameDomains: List<String>,
): Boolean {
    if (target.scheme != "https" || frameDomains.isEmpty()) return false
    val targetPort = target.effectivePort.toString()
    for (domain in frameDomains) {
        val match = HTTPS_FRAME_DOMAIN_PATTERN.matchEntire(domain) ?: continue
        val wildcard = match.groupValues[1].isNotEmpty()
        val host = match.groupValues[2].lowercase()
        val port = match.groupValues[3].ifEmpty { "443" }
        if (targetPort != port) continue
        val matched = if (wildcard) {
            target.host.length > host.length + 1 && target.host.endsWith(".$host")
        } else {
            target.host == host
        }
        if (matched) {
            return true
        }
    }
    return false
}

/**
 * Fail-closed navigation gate for the MCP app WebView (`McpAppWebView.tsx:120-144`).
 * Allows only `about:blank`, the exact minted MCP app URL (ignoring `#fragment`), and
 * CSP-declared `https:` `frameDomains`. RN allows those on Android whether or not the request is
 * reported as the top frame (`isTopFrame === false || platformOs === "android"`, McpAppWebView.tsx:136-140),
 * since Android reports nested iframe loads that way; the outer document's iframe sandbox still applies.
 */
fun shouldAllowMcpAppNavigation(
    url: String,
    appUri: String,
    frameDomains: List<String> = emptyList(),
): Boolean {
    if (url.isEmpty()) return false
    if (withoutFragment(url) == "about:blank") return true
    val initial = parseHttpUrl(appUri) ?: return false
    val target = parseHttpUrl(url) ?: return false
    if (target.normalizedHrefWithoutFragment == initial.normalizedHrefWithoutFragment) {
        return true
    }
    if (matchesHttpsFrameDomain(target, frameDomains)) {
        return true
    }
    return false
}

/** Checks whether two HTTP(S) URLs match after normalizing host case, default ports, and stripping `#fragment`. */
fun isSameMcpAppHttpUrlIgnoringFragment(first: String, second: String): Boolean {
    val parsedFirst = parseHttpUrl(first) ?: return false
    val parsedSecond = parseHttpUrl(second) ?: return false
    return parsedFirst.normalizedHrefWithoutFragment == parsedSecond.normalizedHrefWithoutFragment
}

/**
 * Fail-closed allowlist for `McpAppBridge.openLink` (`openExternalUrl.ts:66-83`).
 * Permits only clean `http://` and `https://` URLs with a non-empty host and no credentials.
 */
fun isAllowedMcpAppExternalUrl(url: String): Boolean = parseHttpUrl(url) != null

/** Escapes an HTML attribute value (`McpAppWebView.tsx:151-152`). */
fun escapeHtmlAttribute(value: String): String = buildString(value.length) {
    for (ch in value) {
        when (ch) {
            '&' -> append("&amp;")
            '"' -> append("&quot;")
            '<' -> append("&lt;")
            '>' -> append("&gt;")
            else -> append(ch)
        }
    }
}

/**
 * Quotes a Kotlin string as a JSON/JS string literal safe inside an inline `<script>` block
 * (escapes `<`, `>`, line separators, control characters, quotes, and backslashes).
 */
fun quoteJsStringForInlineScript(value: String): String = buildString(value.length + 2) {
    append('"')
    for (ch in value) {
        when (ch) {
            '\\' -> append("\\\\")
            '"' -> append("\\\"")
            '\b' -> append("\\b")
            '\t' -> append("\\t")
            '\n' -> append("\\n")
            '\u000C' -> append("\\f")
            '\r' -> append("\\r")
            '<' -> append("\\u003c")
            '>' -> append("\\u003e")
            '\u2028' -> append("\\u2028")
            '\u2029' -> append("\\u2029")
            else -> if (ch.code < 0x20) {
                append("\\u")
                append(ch.code.toString(16).padStart(4, '0'))
            } else {
                append(ch)
            }
        }
    }
    append('"')
}

/**
 * Builds the outer HTML shell that hosts the sandboxed MCP app iframe and authenticates relayed
 * messages with a per-document secret (`McpAppWebView.tsx:150-162`).
 */
fun buildMcpAppOuterDocument(
    src: String,
    allow: String,
    secret: String,
    bridgeName: String = MCP_APP_ANDROID_BRIDGE_NAME,
): String {
    val safeAllow = escapeHtmlAttribute(allow)
    val safeSecret = quoteJsStringForInlineScript(secret)
    val safeSrc = quoteJsStringForInlineScript(src)
    return "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n" +
        "<style>html,body{margin:0;height:100%;background:transparent}iframe{border:0;display:block;width:100%;height:100%}</style></head>\n" +
        "<body><iframe id=\"app\" sandbox=\"allow-scripts allow-forms\" allow=\"$safeAllow\"></iframe>\n" +
        "<script>(function(){var frame=document.getElementById(\"app\"),secret=$safeSecret,loads=0,live=true;\n" +
        "var send=function(m){var u=navigator.userActivation;window.$bridgeName.postMessage(JSON.stringify({secret:secret,active:!!(u&&u.isActive)&&document.activeElement===frame,message:m}));};\n" +
        "frame.addEventListener(\"load\",function(){loads+=1;if(loads>1&&live){live=false;send({goat2:\"navigated\"});}});\n" +
        "window.addEventListener(\"message\",function(e){if(live&&e.source===frame.contentWindow)send(e.data);});\n" +
        "window.$LEGACY_MCP_APP_RECEIVE_GLOBAL=window.$GOAT_MCP_APP_RECEIVE_GLOBAL=function(m){live&&frame.contentWindow&&frame.contentWindow.postMessage(m,\"*\");};\n" +
        "frame.src=$safeSrc;})();</script></body></html>"
}

/**
 * Builds the JS expression evaluated in the outer document for `McpAppBridge.postToApp`
 * (`McpAppWebView.tsx:482-485`), parsing JSON-RPC payloads back into JS objects for `postMessage`.
 */
fun buildMcpAppReceiveScript(message: String): String {
    val quoted = quoteJsStringForInlineScript(message)
    return "(function(){var r=window.$GOAT_MCP_APP_RECEIVE_GLOBAL||window.$LEGACY_MCP_APP_RECEIVE_GLOBAL;" +
        "if(!r)return;var s=$quoted;try{r(JSON.parse(s));}catch(_){r(s);}})();"
}

/**
 * Parses and authenticates a JSON envelope posted from the WebView JS bridge (`McpAppWebView.tsx:758-775`).
 * Drops anything with a missing, malformed, or mismatched secret so nested frames cannot spoof messages.
 */
fun parseMcpAppRelayMessage(
    rawPayload: String?,
    expectedSecret: String,
): McpAppRelayEvent? {
    if (rawPayload.isNullOrBlank() || expectedSecret.isEmpty()) return null
    val tokener = JSONTokener(rawPayload)
    val parsed = try {
        val value = tokener.nextValue()
        if (tokener.nextClean() != '\u0000') return null
        value
    } catch (_: Exception) {
        return null
    }
    val envelope = parsed as? JSONObject ?: return null
    val receivedSecret = envelope.opt("secret") as? String ?: return null
    if (!MessageDigest.isEqual(receivedSecret.toByteArray(), expectedSecret.toByteArray())) {
        return null
    }
    if (!envelope.has("message")) return null
    val messageValue = envelope.opt("message")
    if (messageValue == null || messageValue === JSONObject.NULL) return null
    if (messageValue is JSONObject && messageValue.opt("goat2") == "navigated") {
        return McpAppRelayEvent.NavigatedAway
    }
    val userActivated = envelope.opt("active") as? Boolean == true
    val messageJson = when (messageValue) {
        is JSONObject -> messageValue.toString()
        is JSONArray -> messageValue.toString()
        is String -> JSONObject.quote(messageValue)
        is Number, is Boolean -> messageValue.toString()
        else -> return null
    }
    return McpAppRelayEvent.FrameMessage(
        messageJson = messageJson,
        userActivated = userActivated,
    )
}
