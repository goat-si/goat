package si.goat.mobile.features.richcontent.livehtml

import java.net.URI
import java.security.SecureRandom
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2LiveHtmlRenderMode
import si.goat.mobile.features.richcontent.Wave2NavigationDecision

const val LIVE_VISUAL_BASE_URL: String = "about:blank"
val LIVE_VISUAL_ORIGIN_WHITELIST: List<String> = listOf("about:blank")
const val LIVE_VISUAL_PATCH_THROTTLE_MS: Long = 135L
const val LIVE_VISUAL_HEIGHT_STEP_PX: Int = 64
const val LIVE_VISUAL_HEIGHT_DEBOUNCE_MS: Long = 250L
const val LIVE_VISUAL_MIN_HEIGHT: Int = 80
const val LIVE_VISUAL_MAX_HEIGHT: Int = 20_000
const val LIVE_VISUAL_DEFAULT_HEIGHT: Int = 220
const val LIVE_VISUAL_TOUCH_RECENCY_MS: Long = 1500L
const val WIDGET_STREAM_MAX_BYTES: Int = 256 * 1024
const val HTML_RENDER_MAX_FRAGMENT_BYTES: Int = 4 * 1024 * 1024
const val LIVE_VISUAL_MAX_CRASH_RECOVERIES: Int = 3
const val LIVE_VISUAL_ANDROID_BRIDGE_NAME: String = "GoatLiveVisualBridge"

const val LIVE_VISUAL_CSP: String =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; " +
        "img-src data: blob:; font-src data:; connect-src blob: data:; " +
        "worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"

const val LIVE_VISUAL_STATIC_SVG_CSP: String =
    "default-src 'none'; style-src 'unsafe-inline'; script-src 'none'; " +
        "img-src data: blob:; font-src data:; connect-src 'none'; " +
        "worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"

private const val BRIDGE_SECRET_HEX_LENGTH = 32
private val BRIDGE_SECRET_RANDOM = SecureRandom()
private val SANDBOX_BLOCKED_EGRESS_SCHEMES = listOf("http:", "https:", "ws:", "wss:")
private val CONTROL_AND_SPACE_REGEX = Regex("""[\u0000-\u0020]+""")
private val HTTP_SCHEME_REGEX = Regex("""^https?://""", RegexOption.IGNORE_CASE)
private val CONTROL_CHAR_REGEX = Regex("""[\u0000-\u001F\u007F]""")

private val CHART_RUNTIME_SIGNAL_REGEX = Regex(
    """\b(?:new\s+(?:window\.)?Chart\s*\(|Chart\.register\b|Chart\.defaults\b|GoatViz\b)|(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)""",
    RegexOption.IGNORE_CASE,
)

private val EXTERNAL_CHART_SCRIPT_REGEX = Regex(
    """<script\b[^>]*\bsrc\s*=\s*(?:"[^"]*(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^"]*"|'[^']*(?:cdn\.jsdelivr\.net/npm/chart\.js|cdnjs\.cloudflare\.com/ajax/libs/Chart\.js|unpkg\.com/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^']*')[^>]*>\s*</script>""",
    RegexOption.IGNORE_CASE,
)

enum class LiveVisualErrorKind {
    RUNTIME,
    PROMISE,
    SCRIPT,
}

data class LiveVisualRuntimeError(
    val kind: LiveVisualErrorKind,
    val message: String,
    val line: Int? = null,
)

/** Canonical `goat` bridge messages emitted by the sandboxed WebView bootstrap runtime. */
sealed interface LiveVisualBridgeMessage {
    data class Ready(val height: Int) : LiveVisualBridgeMessage
    data class Size(val height: Int, val isFinal: Boolean) : LiveVisualBridgeMessage
    data class Overflow(val x: Boolean, val y: Boolean) : LiveVisualBridgeMessage
    data class Error(
        val kind: LiveVisualErrorKind,
        val message: String,
        val line: Int? = null,
    ) : LiveVisualBridgeMessage

    data class OpenLink(val href: String) : LiveVisualBridgeMessage
    data class FollowUp(val prompt: String, val title: String? = null) : LiveVisualBridgeMessage
}

data class LiveVisualPatchPayload(
    val html: String,
    val isFinal: Boolean,
    val seq: Int,
    val runtimeJs: String? = null,
)

/** Generates a cryptographically random 128-bit lowercase hex bridge secret (32 hex chars). */
fun generateBridgeSecret(): String {
    val bytes = ByteArray(16)
    BRIDGE_SECRET_RANDOM.nextBytes(bytes)
    val hex = StringBuilder(BRIDGE_SECRET_HEX_LENGTH)
    for (byte in bytes) {
        val unsigned = byte.toInt() and 0xFF
        hex.append("0123456789abcdef"[unsigned ushr 4])
        hex.append("0123456789abcdef"[unsigned and 0x0F])
    }
    return hex.toString()
}

/** Constant-time string comparison for per-instance bridge secret validation. */
fun timingSafeEqualString(left: String, right: String): Boolean {
    if (left.length != right.length) return false
    var diff = 0
    for (index in left.indices) {
        diff = diff or (left[index].code xor right[index].code)
    }
    return diff == 0
}

/**
 * Returns true if [rawUrl] targets an external network scheme (`http:`, `https:`, `ws:`, `wss:`,
 * or protocol-relative `//`) that must be blocked inside zero-exfil sandboxes.
 * Mirrors `@goat2/client` `isBlockedSandboxEgressUrl`.
 */
fun isBlockedSandboxEgressUrl(rawUrl: String): Boolean {
    val normalized = rawUrl.replace(CONTROL_AND_SPACE_REGEX, "").lowercase()
    if (normalized.isEmpty()) return false
    if (normalized.startsWith("//")) return true
    return SANDBOX_BLOCKED_EGRESS_SCHEMES.any { scheme -> normalized.startsWith(scheme) }
}

/** Mirrors RN `isRecentNativeTouch`: true only within [LIVE_VISUAL_TOUCH_RECENCY_MS] after touch end. */
fun isRecentNativeTouch(lastTouchEndAtMs: Long, nowMs: Long = System.currentTimeMillis()): Boolean =
    lastTouchEndAtMs > 0L && nowMs >= lastTouchEndAtMs && (nowMs - lastTouchEndAtMs) <= LIVE_VISUAL_TOUCH_RECENCY_MS

/**
 * Fail-closed WebView navigation policy routing through Rust Wave-2 `rich_navigation_decision_json`
 * when bound, with a fail-closed pure-Kotlin fallback when unbound.
 */
fun evaluateLiveVisualNavigationDecision(
    url: String,
    isMainFrame: Boolean,
    isUserLinkActivated: Boolean = false,
    mode: Wave2LiveHtmlRenderMode = Wave2LiveHtmlRenderMode.LIVE_HTML,
    sourceUrl: String? = null,
    allowedFrameDomains: List<String> = emptyList(),
): Wave2NavigationDecision {
    RustWave2RichContentAdapter.navigationDecisionOrNull(
        url = url,
        isMainFrame = isMainFrame,
        isUserLinkActivated = isUserLinkActivated,
        mode = mode,
        sourceUrl = sourceUrl,
        allowedFrameDomains = allowedFrameDomains,
    )?.let { return it }

    if (url.isEmpty() || CONTROL_CHAR_REGEX.containsMatchIn(url)) return Wave2NavigationDecision.Block
    if (!isBlockedSandboxEgressUrl(url) && url.substringBefore('#').equals(LIVE_VISUAL_BASE_URL, ignoreCase = true)) {
        return Wave2NavigationDecision.Allow
    }
    if (isMainFrame && isUserLinkActivated && isSafeExternalHttpsUrl(url)) {
        return Wave2NavigationDecision.OpenExternal(url)
    }
    return Wave2NavigationDecision.Block
}

/** Matches Rust `live_html::is_safe_external_https_url`: clean `https://`, non-empty host, no userinfo. */
private fun isSafeExternalHttpsUrl(url: String): Boolean {
    if (url.isEmpty() || CONTROL_CHAR_REGEX.containsMatchIn(url)) return false
    val parsed = runCatching { URI(url) }.getOrNull() ?: return false
    return parsed.scheme.equals("https", ignoreCase = true) &&
        !parsed.host.isNullOrEmpty() &&
        parsed.rawUserInfo == null
}

/**
 * Blocks all top-level and subframe navigation away from `about:blank`.
 * Mirrors RN `shouldAllowLiveVisualNavigation`.
 */
fun shouldAllowLiveVisualNavigation(url: String, isTopFrame: Boolean = true): Boolean =
    evaluateLiveVisualNavigationDecision(
        url = url,
        isMainFrame = isTopFrame,
        isUserLinkActivated = false,
    ) == Wave2NavigationDecision.Allow

/** Validates an external `http(s)://` link target before launching `Intent.ACTION_VIEW`. */
fun isAllowedExternalHttpUrl(url: String): Boolean {
    if (url.isEmpty() || CONTROL_CHAR_REGEX.containsMatchIn(url)) return false
    return HTTP_SCHEME_REGEX.containsMatchIn(url)
}

/**
 * Validates the per-instance 128-bit [expectedSecret] on every bridge message and parses
 * canonical `goat` bridge messages only. Mirrors RN `parseLiveVisualBridgeMessage`.
 */
fun parseLiveVisualBridgeMessage(
    raw: String,
    expectedSecret: String,
    defaultErrorMessage: String = "",
): LiveVisualBridgeMessage? {
    if (expectedSecret.length != BRIDGE_SECRET_HEX_LENGTH) return null
    val record = parseStrictJsonObject(raw) ?: return null
    val secret = record["secret"] as? String ?: return null
    if (!timingSafeEqualString(secret, expectedSecret)) return null

    return when (record["type"] as? String) {
        "goat/ready" -> {
            val height = (record["height"] as? Double)?.takeIf { it.isFinite() } ?: return null
            LiveVisualBridgeMessage.Ready(height = max(0, ceil(height).toInt()))
        }

        "goat/size" -> {
            val height = (record["height"] as? Double)?.takeIf { it.isFinite() } ?: return null
            LiveVisualBridgeMessage.Size(
                height = max(0, ceil(height).toInt()),
                isFinal = record["isFinal"] == true,
            )
        }

        "goat/overflow" -> {
            val x = record["x"] as? Boolean ?: return null
            val y = record["y"] as? Boolean ?: return null
            LiveVisualBridgeMessage.Overflow(x = x, y = y)
        }

        "goat/error" -> {
            val kind = when (record["kind"] as? String) {
                "promise" -> LiveVisualErrorKind.PROMISE
                "script" -> LiveVisualErrorKind.SCRIPT
                else -> LiveVisualErrorKind.RUNTIME
            }
            val rawMessage = (record["message"] as? String)?.trim().orEmpty()
            val message = if (rawMessage.isNotEmpty()) rawMessage.take(500) else defaultErrorMessage
            val line = (record["line"] as? Double)?.takeIf { it.isFinite() }?.toInt()
            LiveVisualBridgeMessage.Error(kind = kind, message = message, line = line)
        }

        "goat/open-link" -> {
            val href = record["href"] as? String ?: return null
            if (!isAllowedExternalHttpUrl(href)) return null
            LiveVisualBridgeMessage.OpenLink(href = href)
        }

        "goat/follow-up" -> {
            val prompt = (record["prompt"] as? String)?.trim() ?: return null
            if (prompt.isEmpty()) return null
            val title = (record["title"] as? String)?.trim()?.take(120)?.takeIf { it.isNotEmpty() }
            LiveVisualBridgeMessage.FollowUp(prompt = prompt.take(4000), title = title)
        }

        else -> null
    }
}

fun clampLiveVisualHeight(height: Double): Int {
    if (!height.isFinite() || height <= 0.0) return LIVE_VISUAL_MIN_HEIGHT
    return min(LIVE_VISUAL_MAX_HEIGHT, max(LIVE_VISUAL_MIN_HEIGHT, ceil(height).toInt()))
}

fun clampLiveVisualHeight(height: Int): Int = clampLiveVisualHeight(height.toDouble())

/**
 * Quantizes height monotonically in 64px steps during streaming to avoid feed reflow thrashing,
 * then snaps once to exact measured height on final. Mirrors RN `computeSteppedStreamHeight`.
 */
fun computeSteppedStreamHeight(currentHeight: Int, measuredHeight: Double, isFinal: Boolean): Int {
    val clamped = clampLiveVisualHeight(measuredHeight)
    if (isFinal) return clamped
    val stepped = ceil(clamped.toDouble() / LIVE_VISUAL_HEIGHT_STEP_PX.toDouble()).toInt() * LIVE_VISUAL_HEIGHT_STEP_PX
    return min(LIVE_VISUAL_MAX_HEIGHT, max(currentHeight, stepped))
}

fun computeSteppedStreamHeight(currentHeight: Int, measuredHeight: Int, isFinal: Boolean): Int =
    computeSteppedStreamHeight(currentHeight, measuredHeight.toDouble(), isFinal)

fun needsChartRuntime(html: String): Boolean =
    html.isNotEmpty() && CHART_RUNTIME_SIGNAL_REGEX.containsMatchIn(html)

fun rewriteExternalChartScripts(html: String): String =
    if (html.isEmpty()) html else html.replace(EXTERNAL_CHART_SCRIPT_REGEX, "")

fun buildLiveVisualVisibilityScript(visible: Boolean): String {
    val flag = if (visible) "true" else "false"
    return "(function(){if(typeof window.__goatVizVisibility===\"function\"){window.__goatVizVisibility($flag);}})();true;"
}

fun buildLiveVisualPatchScript(
    payload: LiveVisualPatchPayload,
    maxBytes: Int = WIDGET_STREAM_MAX_BYTES,
): String {
    // Only an unfinished visual is cut, its open tail is dropped anyway. A finished one is checked before it gets here.
    val effectiveCap = maxBytes.coerceAtLeast(WIDGET_STREAM_MAX_BYTES)
    val cappedHtml = if (!payload.isFinal && payload.html.length > effectiveCap) {
        payload.html.substring(0, effectiveCap)
    } else {
        payload.html
    }
    val patchBody = LinkedHashMap<String, Any?>(4).apply {
        put("html", cappedHtml)
        put("isFinal", payload.isFinal)
        put("seq", payload.seq)
        val runtimeJs = payload.runtimeJs
        if (!runtimeJs.isNullOrEmpty()) {
            put("runtimeJs", runtimeJs)
        }
    }
    val encoded = serializeScriptValue(patchBody)
    return "(function(){if(typeof window.__goatVizPatch===\"function\"){window.__goatVizPatch($encoded);}})();true;"
}
