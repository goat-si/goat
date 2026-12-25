package si.goat.mobile.features.threads.detail

import android.graphics.Bitmap
import androidx.annotation.StringRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.ScreenRunMeta
import si.goat.mobile.core.rpc.ScreenStepActivity
import si.goat.mobile.core.rpc.ScreenStepSurface
import si.goat.mobile.core.rpc.ScreenRunParser
import si.goat.mobile.core.rpc.TurnItemDetailMeta
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.decodeWave11FRemoteTarget
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.media.decodeBoundedBitmap
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Real site and app icons of screen steps (RN `BrowserAppIcon`, iOS `WorkLogSurfaceIconLoader`). The host names an icon by
 * the SHA-256 of its PNG, so one decoded image serves every machine. A failure is remembered per machine for a short while.
 */
internal class WorkLogSurfaceIconLoader(private val nowMs: () -> Long = System::currentTimeMillis) {
    private data class Request(val environmentId: String, val iconHash: String)

    private val lock = Any()
    private val images = object : LinkedHashMap<String, Bitmap>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Bitmap>): Boolean = size > MAX_IMAGES
    }
    private val failedAt = HashMap<Request, Long>()
    private val inFlight = ConcurrentHashMap<Request, Mutex>()

    fun cached(iconHash: String?): Bitmap? = iconHash?.let { synchronized(lock) { images[it] } }

    /** Rows that name the same icon wait for one download. A cancelled row hands over to the next one waiting. */
    suspend fun load(host: GoatRichContentHost, environmentId: String, iconHash: String): Bitmap? {
        val request = Request(environmentId, iconHash)
        return inFlight.getOrPut(request) { Mutex() }.withLock {
            cached(iconHash)?.let { return@withLock it }
            if (recentlyFailed(request)) return@withLock null
            val image = download(host, environmentId, iconHash)
            synchronized(lock) { if (image != null) images[iconHash] = image else failedAt[request] = nowMs() }
            inFlight.remove(request)
            image
        }
    }

    private fun recentlyFailed(request: Request): Boolean = synchronized(lock) {
        failedAt.values.removeAll { nowMs() - it >= RETRY_DELAY_MS }
        request in failedAt
    }

    private suspend fun download(host: GoatRichContentHost, environmentId: String, iconHash: String): Bitmap? = try {
        val url = (host as? LiveViewHostRpc)?.surfaceIconUrl(environmentId, iconHash) as? CoreValueResult.Success
        val payload = url?.let { host.loadThreadImage(environmentId, null, it.value) } as? HostCallResult.Success
        payload?.value?.bytes?.takeIf { it.size <= MAX_BYTES && sha256(it) == iconHash }?.let { decodeBoundedBitmap(it, MAX_PIXELS) }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }

    private fun sha256(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    companion object {
        val Shared = WorkLogSurfaceIconLoader()
        private const val MAX_IMAGES = 128
        private const val MAX_BYTES = 512 * 1024
        private const val MAX_PIXELS = 64
        private const val RETRY_DELAY_MS = 30_000L
    }
}

/** What the host said about a tool call beyond the feed row. Only a change to this item redraws the row. */
@Composable
internal fun rememberToolDetail(itemId: String): TurnItemDetailMeta? {
    var detail by remember(itemId) { mutableStateOf(TurnItemRichMetadataStore.itemDetail(itemId)) }
    LaunchedEffect(itemId) {
        TurnItemRichMetadataStore.revisionFlow.collect { detail = TurnItemRichMetadataStore.itemDetail(itemId) }
    }
    return detail
}

/**
 * The step's real icon once it has loaded, and the glyph of its surface (or [glyph]) until then and when there is none.
 * A [failed] step keeps the glyph, because its red tint is how the row shows the failure.
 */
@Composable
internal fun WorkLogSurfaceIcon(run: ScreenRunMeta, glyph: ThreadWorkGlyph, color: Color, failed: Boolean, loader: WorkLogSurfaceIconLoader = WorkLogSurfaceIconLoader.Shared) {
    val iconHash = run.primaryTarget?.iconHash?.takeUnless { failed }
    val scope = LocalRichContentScope.current
    var image by remember(iconHash) { mutableStateOf(loader.cached(iconHash)) }
    LaunchedEffect(iconHash, scope?.host, scope?.environmentId) {
        if (image == null && iconHash != null && scope != null) image = loader.load(scope.host, scope.environmentId, iconHash)
    }
    val icon = image
    if (icon != null) {
        Image(
            bitmap = remember(icon) { icon.asImageBitmap() },
            contentDescription = null,
            contentScale = ContentScale.Fit,
            modifier = Modifier.size(16.dp).clip(RoundedCornerShape(3.dp)),
        )
        return
    }
    val surface = when (run.surface) {
        ScreenStepSurface.BROWSER -> Icons.Outlined.Public
        ScreenStepSurface.APP, ScreenStepSurface.DESKTOP -> Icons.Outlined.Computer
        ScreenStepSurface.PHONE -> Icons.Outlined.Smartphone
        null -> null
    }
    if (surface == null) ThreadWorkGlyphView(glyph, color) else Icon(surface, null, tint = color, modifier = Modifier.size(14.dp))
}

/**
 * "github.com · Clicking" (RN `formatScreenCellInlineRow`). A finished step keeps the host's own summary, which says more,
 * unless the host sent none and the row would show the tool's internal name.
 */
@Composable
internal fun screenStepLabel(run: ScreenRunMeta, hostLabel: String): String {
    val hasSummary = !ScreenRunParser.isScreenTool(hostLabel)
    if (!run.running && hasSummary) return hostLabel
    val target = run.primaryTarget?.label
    val activity = if (run.running) run.activity?.let { stringResource(it.labelRes) } else null
    return when {
        target != null && activity != null -> stringResource(R.string.b22_tools_step_label, target, activity)
        else -> target ?: activity ?: run.title ?: if (hasSummary) hostLabel else stringResource(R.string.b22_tools_step_generic)
    }
}

/** Names the open thread for its live screens, asked when one opens. Null outside a thread page. */
internal val LocalLiveViewThread = staticCompositionLocalOf<(() -> GoatThreadRef)?> { null }

/**
 * The thread with the computer that relays it. That computer streams the live screen, so for a thread behind a Hub the bare
 * [ref] of the page reaches nothing. [opened] is the route as it was opened: it names the relay when a link or a push did. The
 * connection says it for a thread list row, which names none, and when the named relay is not connected.
 */
internal fun liveViewThreadRef(opened: GoatThreadRef, ref: GoatThreadRef, runtime: LiveGoatCoreClientRuntime?): GoatThreadRef {
    val named = decodeWave11FRemoteTarget(opened.threadId, opened.environmentId)
    val namedRelay = named.transportEnvironmentId?.takeIf { named.remoteNodeId != null && it != named.remoteNodeId }
    if (namedRelay != null && (runtime == null || runtime.isConnected(namedRelay) || !runtime.isConnected(ref.environmentId))) return opened
    val (relay, machine) = runtime?.resolveTransportAndMachine(ref.environmentId) ?: return ref
    val node = machine?.optString("nodeId").orEmpty()
    return if (relay.isNullOrBlank() || node.isEmpty()) ref else GoatThreadRef(relay, encodeRemoteMachineThreadId(node, ref.threadId))
}

/**
 * Opens the live screen of a running step (RN `thread-work-log.tsx:1119-1146`): the browser for a site, the desktop for
 * everything else on the machine, and the device preview for a phone. Null when the step has ended or no such screen is
 * registered, so the row never shows a control that does nothing.
 */
@Composable
internal fun screenStepLiveView(run: ScreenRunMeta): (() -> Unit)? {
    if (!run.running) return null
    val scope = LocalRichContentScope.current
    val threadId = scope?.threadId
    if (scope == null || threadId.isNullOrBlank()) return null
    val navigator = LocalGoatNavigator.current
    val ref = GoatThreadRef(scope.environmentId, threadId)
    val liveViewThread = LocalLiveViewThread.current ?: { ref }
    fun route(): GoatRoute = when (run.surface) {
        // A relay passes on no device previews, so this one stays with the thread's own computer.
        ScreenStepSurface.PHONE -> GoatRoute.ThreadDevicePreview(ref)
        ScreenStepSurface.BROWSER -> GoatRoute.ThreadBrowserPreview(liveViewThread(), surface = RemoteBrowserSurface.BROWSER)
        else -> GoatRoute.ThreadBrowserPreview(liveViewThread(), surface = RemoteBrowserSurface.DESKTOP)
    }
    val name = if (run.surface == ScreenStepSurface.PHONE) GoatRouteName.ThreadDevicePreview else GoatRouteName.ThreadBrowserPreview
    return if (navigator.canOpen(name)) ({ navigator.navigate(route()) }) else null
}

@get:StringRes
private val ScreenStepActivity.labelRes: Int
    get() = when (this) {
        ScreenStepActivity.CLAIMING_CONTROL -> R.string.b22_tools_step_claiming_control
        ScreenStepActivity.CLICKING -> R.string.b22_tools_step_clicking
        ScreenStepActivity.FILLING -> R.string.b22_tools_step_filling
        ScreenStepActivity.FOCUSING -> R.string.b22_tools_step_focusing
        ScreenStepActivity.NAVIGATING -> R.string.b22_tools_step_navigating
        ScreenStepActivity.OBSERVING -> R.string.b22_tools_step_observing
        ScreenStepActivity.OPENING_APP -> R.string.b22_tools_step_opening_app
        ScreenStepActivity.PRESSING_KEY -> R.string.b22_tools_step_pressing_key
        ScreenStepActivity.READING -> R.string.b22_tools_step_reading
        ScreenStepActivity.RELOADING -> R.string.b22_tools_step_reloading
        ScreenStepActivity.SCROLLING -> R.string.b22_tools_step_scrolling
        ScreenStepActivity.SWIPING -> R.string.b22_tools_step_swiping
        ScreenStepActivity.TAPPING -> R.string.b22_tools_step_tapping
        ScreenStepActivity.TYPING -> R.string.b22_tools_step_typing
        ScreenStepActivity.WAITING -> R.string.b22_tools_step_waiting
    }
