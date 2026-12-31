package si.goat.mobile.features.liveview.remotebrowser

import java.net.URI
import java.util.Locale
import kotlin.math.floor
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

enum class RemoteBrowserSurface { BROWSER, DESKTOP }

enum class RemoteBrowserController { YOU, AGENT, ANOTHER_VIEWER, NONE }

/** "you", "agent", "anotherViewer" / "another-viewer"; anything else is none. */
fun normalizeRemoteBrowserController(raw: String?): RemoteBrowserController = when (raw) {
    "you" -> RemoteBrowserController.YOU
    "agent" -> RemoteBrowserController.AGENT
    "anotherViewer", "another-viewer" -> RemoteBrowserController.ANOTHER_VIEWER
    else -> RemoteBrowserController.NONE
}

enum class RemoteBrowserLiveAccess { OFF, VIEW, CONTROL }

data class RemoteBrowserControlState(
    val threadId: String,
    val surface: RemoteBrowserSurface,
    val tabId: String? = null,
    val controller: RemoteBrowserController = RemoteBrowserController.NONE,
    val canOperate: Boolean = false,
    val generation: Long = 0,
    val viewportWidth: Int? = null,
    val viewportHeight: Int? = null,
)

data class RemoteBrowserCursor(
    val fx: Double,
    val fy: Double,
    val phase: String? = null,
)

/**
 * BrowserPreviewRouteScreen.tsx:522-527. Hidden and yielded cursors stay off, and a cursor
 * outside the unit square is not drawn while the person is interacting or the frame is curtained.
 */
fun shouldDrawRemoteBrowserCursor(
    cursor: RemoteBrowserCursor?,
    interacting: Boolean,
    unavailableReason: String?,
): Boolean {
    if (cursor == null || interacting || unavailableReason != null) return false
    if (cursor.phase == "hidden" || cursor.phase == "yielded") return false
    return cursor.fx.isFinite() && cursor.fy.isFinite() &&
        cursor.fx in 0.0..1.0 && cursor.fy in 0.0..1.0
}

sealed interface RemoteBrowserFrame {
    class Image(
        val seq: Long,
        val width: Int,
        val height: Int,
        val viewportWidth: Int? = null,
        val viewportHeight: Int? = null,
        val mime: String = "image/jpeg",
        val bytes: ByteArray,
        val capturedAtMs: Long? = null,
        val cursor: RemoteBrowserCursor? = null,
        /** Tells the pictures of one stream from those of the next. */
        val stream: Long = 0L,
    ) : RemoteBrowserFrame {
        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is Image) return false
            return seq == other.seq && stream == other.stream &&
                width == other.width &&
                height == other.height &&
                viewportWidth == other.viewportWidth &&
                viewportHeight == other.viewportHeight &&
                mime == other.mime &&
                capturedAtMs == other.capturedAtMs &&
                cursor == other.cursor &&
                bytes.contentEquals(other.bytes)
        }

        override fun hashCode(): Int {
            var result = seq.hashCode()
            result = 31 * result + width
            result = 31 * result + height
            result = 31 * result + (viewportWidth ?: 0)
            result = 31 * result + (viewportHeight ?: 0)
            result = 31 * result + mime.hashCode()
            result = 31 * result + bytes.contentHashCode()
            result = 31 * result + (capturedAtMs?.hashCode() ?: 0)
            result = 31 * result + (cursor?.hashCode() ?: 0)
            return result
        }
    }

    data class Unavailable(val reason: String) : RemoteBrowserFrame
}

enum class RemoteBrowserTabOwner { AGENT, PERSON, OTHER }

data class RemoteBrowserTab(
    val tabId: String,
    val owner: RemoteBrowserTabOwner,
    val url: String? = null,
)

data class RemoteBrowserTabSelection(
    val tabs: List<RemoteBrowserTab>,
    val selectedTabId: String?,
)

/**
 * selectGoat2BrowserTabs (liveViewStatus.ts). Owners that are not ready keep the previous id
 * and expose no tabs. Ready owners sort agent tabs first, then tab id.
 */
fun selectRemoteBrowserTabs(
    tabs: List<RemoteBrowserTab>,
    ownersReady: Boolean,
    previousSelected: String?,
): RemoteBrowserTabSelection {
    if (!ownersReady) return RemoteBrowserTabSelection(emptyList(), previousSelected)
    val sorted = tabs.sortedWith(
        compareBy<RemoteBrowserTab> { if (it.owner == RemoteBrowserTabOwner.AGENT) 0 else 1 }
            .thenBy { it.tabId },
    )
    val selected = previousSelected?.takeIf { id -> sorted.any { it.tabId == id } } ?: sorted.firstOrNull()?.tabId
    return RemoteBrowserTabSelection(sorted, selected)
}

/** BrowserPreviewRouteScreen.tsx:570. Titles are positional so page titles never leave the host. */
fun remoteBrowserTabTitle(browserLabel: String, index: Int): String = "$browserLabel ${index + 1}"

data class NormalizedPoint(val x: Double, val y: Double)

data class ViewportPoint(val x: Int, val y: Int)

data class FittedRect(
    val left: Double,
    val top: Double,
    val width: Double,
    val height: Double,
)

/**
 * liveViewCoords.ts containImageRect. Non-finite or non-positive layout is null.
 * Missing or non-positive media fills the layout (no letterbox).
 */
fun containFit(
    layoutWidth: Double,
    layoutHeight: Double,
    mediaWidth: Double?,
    mediaHeight: Double?,
): FittedRect? {
    if (!layoutWidth.isFinite() || !layoutHeight.isFinite() || layoutWidth <= 0.0 || layoutHeight <= 0.0) {
        return null
    }
    if (
        mediaWidth == null || mediaHeight == null ||
        !mediaWidth.isFinite() || !mediaHeight.isFinite() ||
        mediaWidth <= 0.0 || mediaHeight <= 0.0
    ) {
        return FittedRect(0.0, 0.0, layoutWidth, layoutHeight)
    }
    val containerAspect = layoutWidth / layoutHeight
    val mediaAspect = mediaWidth / mediaHeight
    return if (mediaAspect > containerAspect) {
        val renderedHeight = layoutWidth / mediaAspect
        FittedRect(0.0, (layoutHeight - renderedHeight) / 2.0, layoutWidth, renderedHeight)
    } else {
        val renderedWidth = layoutHeight * mediaAspect
        FittedRect((layoutWidth - renderedWidth) / 2.0, 0.0, renderedWidth, layoutHeight)
    }
}

/** Letterboxed touches clamp into the fitted rect. A non-finite touch is ignored. */
fun mapRemoteBrowserTouch(
    layoutWidth: Double,
    layoutHeight: Double,
    mediaWidth: Double?,
    mediaHeight: Double?,
    touchX: Double,
    touchY: Double,
): NormalizedPoint? {
    if (!touchX.isFinite() || !touchY.isFinite()) return null
    val rect = containFit(layoutWidth, layoutHeight, mediaWidth, mediaHeight) ?: return null
    if (rect.width <= 0.0 || rect.height <= 0.0) return null
    val fx = ((touchX - rect.left) / rect.width).coerceIn(0.0, 1.0)
    val fy = ((touchY - rect.top) / rect.height).coerceIn(0.0, 1.0)
    if (!fx.isFinite() || !fy.isFinite()) return null
    return NormalizedPoint(fx, fy)
}

/** JS Math.round is floor(value + 0.5), including negatives. Half away from zero is wrong here. */
fun toViewportPoint(point: NormalizedPoint, viewportWidth: Int, viewportHeight: Int): ViewportPoint? {
    if (viewportWidth <= 0 || viewportHeight <= 0) return null
    if (!point.x.isFinite() || !point.y.isFinite()) return null
    return ViewportPoint(
        jsRound(point.x * viewportWidth),
        jsRound(point.y * viewportHeight),
    )
}

/** Control viewport wins, then the frame viewport, then the frame pixel size. Both axes must be > 0. */
fun resolveRemoteBrowserViewport(
    control: RemoteBrowserControlState?,
    frame: RemoteBrowserFrame.Image?,
): Pair<Int, Int>? {
    positivePair(control?.viewportWidth, control?.viewportHeight)?.let { return it }
    positivePair(frame?.viewportWidth, frame?.viewportHeight)?.let { return it }
    return positivePair(frame?.width, frame?.height)
}

const val REMOTE_BROWSER_TAP_SLOP_PX = 8.0

/** preview-stream.browser.ts:317,465-466. Both axes use viewportWidth / fitted width. */
fun panToWheelDelta(
    previousX: Double,
    previousY: Double,
    currentX: Double,
    currentY: Double,
    fitted: FittedRect,
    viewportWidth: Int,
): Pair<Double, Double> {
    val scale = viewportWidth.toDouble() / fitted.width
    return (previousX - currentX) * scale to (previousY - currentY) * scale
}

enum class RemoteBrowserMouseButton { NONE, LEFT, MIDDLE, RIGHT }

sealed interface RemoteBrowserInput {
    data class Mouse(
        val action: Action,
        val x: Int,
        val y: Int,
        val button: RemoteBrowserMouseButton,
        val buttons: Int,
        val clickCount: Int,
        val modifiers: Int = 0,
    ) : RemoteBrowserInput {
        enum class Action { MOVE, DOWN, UP }
    }

    data class Wheel(
        val x: Int,
        val y: Int,
        val deltaX: Double,
        val deltaY: Double,
    ) : RemoteBrowserInput

    data class Text(val text: String) : RemoteBrowserInput

    data object HistoryBack : RemoteBrowserInput
    data object HistoryForward : RemoteBrowserInput
    data object Reload : RemoteBrowserInput
}

/** Phone live view tap: left down (buttons 1) then left up (buttons 0), click count 1. */
fun remoteBrowserTapEvents(point: ViewportPoint): List<RemoteBrowserInput.Mouse> = listOf(
    RemoteBrowserInput.Mouse(
        action = RemoteBrowserInput.Mouse.Action.DOWN,
        x = point.x,
        y = point.y,
        button = RemoteBrowserMouseButton.LEFT,
        buttons = 1,
        clickCount = 1,
    ),
    RemoteBrowserInput.Mouse(
        action = RemoteBrowserInput.Mouse.Action.UP,
        x = point.x,
        y = point.y,
        button = RemoteBrowserMouseButton.LEFT,
        buttons = 0,
        clickCount = 1,
    ),
)

enum class RemoteBrowserAddressError(val message: Wave11FText?) {
    EMPTY(null),
    UNSUPPORTED(Wave11FText.Res(R.string.w11f_remote_address_unsupported)),
    TOO_LONG(Wave11FText.Res(R.string.w11f_remote_address_too_long)),
}

sealed interface RemoteBrowserAddressResult {
    data class Ok(val url: String) : RemoteBrowserAddressResult
    data class Rejected(val error: RemoteBrowserAddressError) : RemoteBrowserAddressResult
}

const val REMOTE_BROWSER_MAX_URL_CODE_POINTS = 8192

/**
 * parseLiveViewAddress + normalizePreviewUrl (liveViewAddress.ts, packages/shared/src/preview.ts).
 * No search fallback. The phone refuses anything that is not an http(s) page.
 */
fun parseRemoteBrowserAddress(input: String): RemoteBrowserAddressResult {
    val trimmed = input.trim()
    if (trimmed.isEmpty()) return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.EMPTY)
    val protocol = leadingScheme(trimmed)
    if (protocol != null && protocol in NON_WEB_SCHEMES) {
        return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.UNSUPPORTED)
    }
    val hasExplicit = SCHEME_WITH_AUTHORITY.containsMatchIn(trimmed)
    val useHttp = LOOPBACK_PREFIX.containsMatchIn(trimmed)
    val candidate = if (hasExplicit) trimmed else (if (useHttp) "http://" else "https://") + trimmed
    val parsed = runCatching { URI(candidate) }.getOrNull()
        ?: return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.UNSUPPORTED)
    val chosen = if (!hasExplicit && !useHttp && parsed.host?.let(::isLoopbackName) == true) {
        runCatching { URI("http://$trimmed") }.getOrNull()
            ?: return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.UNSUPPORTED)
    } else {
        parsed
    }
    return finishAddress(chosen)
}

const val REMOTE_BROWSER_PRIVACY_REASON = "private"

/** describeLiveViewUnavailable (liveViewStatus.ts:103-184), including desktop live-access copy. */
fun describeRemoteBrowserUnavailable(reason: String, surface: RemoteBrowserSurface): Wave11FText = when (reason) {
    "private" -> Wave11FText.Res(R.string.w11f_remote_unavailable_private)
    "paused", "person_in_control" -> Wave11FText.Res(R.string.w11f_remote_unavailable_person_in_control)
    "stopped" -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.DESKTOP) {
            R.string.w11f_remote_computer_use_stopped
        } else {
            R.string.w11f_remote_unavailable_stopped
        },
    )
    REMOTE_BROWSER_FINISHED_REASON -> Wave11FText.Res(R.string.b26_live_finished)
    "windowGone" -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.BROWSER) {
            R.string.w11f_remote_unavailable_tab_closed
        } else {
            R.string.w11f_remote_unavailable_window_closed
        },
    )
    "windowUnknown" -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.BROWSER) {
            R.string.w11f_remote_unavailable_waiting_tab
        } else {
            R.string.w11f_remote_unavailable_waiting_window
        },
    )
    "screenRecordingNotGranted" -> Wave11FText.Res(R.string.w11f_remote_unavailable_screen_recording)
    "appNotApproved" -> Wave11FText.Res(R.string.w11f_remote_unavailable_app_not_approved)
    "host_unsupported", "unsupported" -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.BROWSER) {
            R.string.w11f_remote_unavailable_browser_not_enabled
        } else {
            R.string.w11f_remote_unavailable_not_supported
        },
    )
    "remote_unsupported" -> Wave11FText.Res(R.string.w11f_remote_unavailable_remote_unsupported)
    "permission_denied", "not_authorized" -> Wave11FText.Res(R.string.w11f_remote_unavailable_permission_denied)
    "live_access_off" -> requireNotNull(remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.OFF, surface))
    "live_access_view_only" -> requireNotNull(remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.VIEW, surface))
    "live_access_revoked" -> Wave11FText.Res(R.string.w11f_remote_live_access_revoked)
    "disconnected" -> Wave11FText.Res(R.string.w11f_remote_unavailable_disconnected)
    else -> Wave11FText.Res(R.string.w11f_remote_unavailable_load_failed)
}

/** remoteLiveAccess.logic.ts liveAccessOffMessage / liveAccessViewOnlyMessage. */
fun remoteBrowserLiveAccessMessage(
    access: RemoteBrowserLiveAccess,
    surface: RemoteBrowserSurface,
): Wave11FText? = when (access) {
    RemoteBrowserLiveAccess.OFF -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.DESKTOP) {
            R.string.w11f_remote_live_access_off_desktop
        } else {
            R.string.w11f_remote_live_access_off_browser
        },
    )
    RemoteBrowserLiveAccess.VIEW -> Wave11FText.Res(
        if (surface == RemoteBrowserSurface.DESKTOP) {
            R.string.w11f_remote_live_access_view_only_desktop
        } else {
            R.string.w11f_remote_live_access_view_only_browser
        },
    )
    RemoteBrowserLiveAccess.CONTROL -> null
}

/** BrowserPreviewRouteScreen.tsx:345-355. "live_access" without the trailing underscore does not block. */
fun remoteBrowserReasonBlocksTakeControl(reason: String?): Boolean {
    if (reason == null) return false
    return reason == "disconnected" ||
        reason == "host_unsupported" ||
        reason == "remote_unsupported" ||
        reason == "permission_denied" ||
        reason == "stopped" ||
        reason == REMOTE_BROWSER_FINISHED_REASON ||
        reason == "windowGone" ||
        reason.startsWith("live_access_")
}

val REMOTE_BROWSER_STOPPED_STATUS: Wave11FText =
    Wave11FText.Res(R.string.w11f_remote_browser_control_stopped)

val REMOTE_BROWSER_RESUME_ON_DESKTOP: Wave11FText =
    Wave11FText.Res(R.string.w11f_remote_resume_on_desktop)

fun remoteBrowserStopDisclosure(remoteMachineName: String?): Wave11FText =
    if (remoteMachineName.isNullOrBlank()) {
        Wave11FText.Res(R.string.w11f_remote_stop_disclosure_local)
    } else {
        Wave11FText.Res(R.string.w11f_remote_stop_disclosure_machine, remoteMachineName)
    }

val REMOTE_BROWSER_RELEASE_RETRY_DELAYS_MS: List<Long> = listOf(250L, 500L, 1000L, 2000L, 4000L, 5000L)

/** Attempt 0 is 250 ms. Attempts past the table stay at 5 s. liveViewControlQueue.ts. */
fun remoteBrowserReleaseRetryDelayMs(attempt: Int): Long {
    if (attempt < 0) return REMOTE_BROWSER_RELEASE_RETRY_DELAYS_MS.first()
    return REMOTE_BROWSER_RELEASE_RETRY_DELAYS_MS.getOrElse(attempt) { 5_000L }
}

data class RemoteBrowserOpenResult(
    val control: RemoteBrowserControlState,
    val openedTabId: String? = null,
)

interface RemoteBrowserClient {
    suspend fun takeControl(
        threadId: String,
        surface: RemoteBrowserSurface,
        tabId: String?,
    ): RemoteBrowserControlState

    suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?)

    suspend fun sendInput(
        threadId: String,
        surface: RemoteBrowserSurface,
        tabId: String?,
        generation: Long,
        input: RemoteBrowserInput,
    )

    /** Presses and releases [key] on the page. The preview's demo pages react to no keys. */
    suspend fun pressKey(
        threadId: String,
        surface: RemoteBrowserSurface,
        tabId: String?,
        generation: Long,
        key: RemoteBrowserKey,
    ) = Unit

    suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult

    /** Opens [url] in a tab of its own, also when the thread has none yet. Needs no control of another tab. */
    suspend fun openNewTab(threadId: String, url: String): RemoteBrowserOpenResult = openAddress(threadId, null, url)

    suspend fun closeTab(threadId: String, tabId: String) = Unit

    suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String)
}

/** A failure the app words itself, as [text] in the person's language. [message] is for logs. */
class LiveViewProblemException(val text: Wave11FText, message: String) : IllegalStateException(message)

/**
 * Structured transport session closure error (RN liveViewControlQueue.ts:68-84).
 * Retry loops stop immediately for closed sessions instead of retrying on a dead connection.
 */
class RemoteBrowserSessionClosedException(
    message: String = "Session disconnected.",
    val code: String = "disconnected",
) : IllegalStateException(message)

/** Strictly checks structured transport closure; never infers disconnect from free-text strings. */
fun isRemoteBrowserSessionClosedError(error: Throwable): Boolean {
    var current: Throwable? = error
    while (current != null) {
        if (current is RemoteBrowserSessionClosedException) return true
        current = current.cause
    }
    return false
}

private val NON_WEB_SCHEMES = setOf(
    "about:",
    "blob:",
    "chrome:",
    "data:",
    "file:",
    "ftp:",
    "javascript:",
    "mailto:",
    "sms:",
    "ssh:",
    "tel:",
    "view-source:",
    "ws:",
    "wss:",
)

private val SCHEME_WITH_AUTHORITY = Regex("""^[a-z][a-z0-9+.\-]*://""", RegexOption.IGNORE_CASE)
private val LOOPBACK_PREFIX = Regex(
    """^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|/|$)""",
    RegexOption.IGNORE_CASE,
)
private val LEADING_SCHEME = Regex("""^([A-Za-z][A-Za-z0-9+.\-]*):""")

private fun leadingScheme(raw: String): String? {
    val name = LEADING_SCHEME.find(raw)?.groupValues?.getOrNull(1) ?: return null
    return name.lowercase(Locale.ROOT) + ":"
}

private fun isLoopbackName(host: String): Boolean {
    val bare = host.trim().lowercase(Locale.ROOT).removePrefix("[").removeSuffix("]").trimEnd('.')
    return bare == "localhost" || bare == "127.0.0.1" || bare == "0.0.0.0" || bare == "::1" ||
        bare.endsWith(".localhost")
}

private fun finishAddress(uri: URI): RemoteBrowserAddressResult {
    val formatted = formatParsedUrl(uri)
        ?: return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.UNSUPPORTED)
    if (formatted.codePointCount(0, formatted.length) > REMOTE_BROWSER_MAX_URL_CODE_POINTS) {
        return RemoteBrowserAddressResult.Rejected(RemoteBrowserAddressError.TOO_LONG)
    }
    return RemoteBrowserAddressResult.Ok(formatted)
}

private fun formatParsedUrl(uri: URI): String? {
    val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return null
    if (scheme != "http" && scheme != "https") return null
    val hostRaw = uri.host?.takeIf { it.isNotBlank() } ?: return null
    val host = formatHost(hostRaw.lowercase(Locale.ROOT))
    val path = uri.rawPath?.takeIf { it.isNotEmpty() } ?: "/"
    val normalizedPath = if (path.startsWith("/")) path else "/$path"
    return buildString {
        append(scheme).append("://").append(host)
        val defaultPort = if (scheme == "http") 80 else 443
        if (uri.port != -1 && uri.port != defaultPort) append(':').append(uri.port)
        append(normalizedPath)
        uri.rawQuery?.let { append('?').append(it) }
        uri.rawFragment?.let { append('#').append(it) }
    }
}

private fun formatHost(host: String): String {
    if (host.startsWith("[")) return host
    return if (host.contains(':')) "[$host]" else host
}

private fun positivePair(width: Int?, height: Int?): Pair<Int, Int>? =
    if (width != null && height != null && width > 0 && height > 0) width to height else null

private fun jsRound(value: Double): Int = floor(value + 0.5).toInt()
