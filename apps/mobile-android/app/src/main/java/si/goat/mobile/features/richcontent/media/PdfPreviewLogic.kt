package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import android.graphics.pdf.PdfRenderer
import android.os.Build
import android.os.ParcelFileDescriptor
import androidx.annotation.RequiresApi
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.core.media.HostMediaPayload
import java.io.File
import java.net.URI
import java.net.URLDecoder
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.sqrt

internal const val PDF_CACHE_FOLDER = "rich-content-pdf"
internal const val PDF_RENDER_MAX_SIDE_PX = 2880
internal const val PDF_RENDER_MAX_SCALE = 2f
internal const val PDF_RENDER_MAX_PIXELS = 4_194_304 // 4 MP (~16 MB ARGB_8888)

internal const val PDF_MIN_ZOOM = 1f
internal const val PDF_DOUBLE_TAP_ZOOM = 2.5f
internal const val PDF_MAX_ZOOM = 4f

internal data class PdfRenderDimensions(
    val widthPx: Int,
    val heightPx: Int,
    val aspectRatio: Float,
)

/**
 * Pure page bitmap sizing math.
 *
 * Guarantees both rendered sides fit inside [maxWidthPx] x [maxHeightPx], never upscales past
 * [maxScale], never enforces a lower scale floor (preventing OOM on huge PDF pages such as
 * 20,000 x 20,000 pt), and strictly caps `widthPx * heightPx <= maxPixels`.
 */
internal fun computePdfPageRenderDimensions(
    pageWidthPt: Int,
    pageHeightPt: Int,
    maxWidthPx: Int = PDF_RENDER_MAX_SIDE_PX,
    maxHeightPx: Int = PDF_RENDER_MAX_SIDE_PX,
    maxPixels: Int = PDF_RENDER_MAX_PIXELS,
    maxScale: Float = PDF_RENDER_MAX_SCALE,
): PdfRenderDimensions {
    val safeW = pageWidthPt.coerceAtLeast(1).toDouble()
    val safeH = pageHeightPt.coerceAtLeast(1).toDouble()
    val capW = maxWidthPx.coerceAtLeast(1)
    val capH = maxHeightPx.coerceAtLeast(1)
    val capPixelsLong = maxPixels.coerceAtLeast(1).toLong()
    val capScale = if (maxScale.isFinite() && maxScale > 0f) maxScale.toDouble() else 1.0

    val sideScale = minOf(capW.toDouble() / safeW, capH.toDouble() / safeH, capScale)
    val pixelScale = sqrt(capPixelsLong.toDouble() / (safeW * safeH))
    val scale = minOf(sideScale, pixelScale)

    var targetW = floor(safeW * scale).toInt().coerceIn(1, capW)
    var targetH = floor(safeH * scale).toInt().coerceIn(1, capH)

    // If clamping the tiny side up to 1px pushed total pixels over budget, trim the long side.
    if (targetW.toLong() * targetH.toLong() > capPixelsLong) {
        if (targetW >= targetH) {
            targetW = (capPixelsLong / targetH).toInt().coerceIn(1, capW)
        } else {
            targetH = (capPixelsLong / targetW).toInt().coerceIn(1, capH)
        }
    }

    return PdfRenderDimensions(
        widthPx = targetW,
        heightPx = targetH,
        aspectRatio = (safeW / safeH).toFloat(),
    )
}

/**
 * Mirrors RN `pdfInitialPage` (`lib/pdfPreview.ts:12-15`): extracts 1-based `#page=<n>` from a PDF
 * URI fragment, returning `1` when absent or not a positive integer.
 */
internal fun pdfInitialPage(uri: String): Int {
    val fragment = uri.split('#', limit = 3).getOrNull(1) ?: return 1
    if (fragment.isEmpty()) return 1
    for (pair in fragment.split('&')) {
        if (pair.isEmpty()) continue
        val eqIdx = pair.indexOf('=')
        val rawKey = if (eqIdx >= 0) pair.substring(0, eqIdx) else pair
        val key = decodeQueryComponent(rawKey) ?: continue
        if (key == "page") {
            val rawValue = if (eqIdx >= 0) pair.substring(eqIdx + 1) else ""
            val decoded = decodeQueryComponent(rawValue)?.trim() ?: return 1
            val parsed = decoded.toIntOrNull() ?: return 1
            return if (parsed > 0) parsed else 1
        }
    }
    return 1
}

private fun decodeQueryComponent(value: String): String? =
    runCatching { URLDecoder.decode(value, Charsets.UTF_8.name()) }.getOrNull()

/** Converts a 1-based initial page number to a safe 0-based `LazyColumn` index. */
internal fun pdfInitialPageIndex(initialPage: Int, pageCount: Int): Int {
    if (pageCount <= 0) return 0
    return (initialPage - 1).coerceIn(0, pageCount - 1)
}

/** Resolved PDF preview arguments derived from a loaded [HostMediaPayload]. */
internal data class PdfPreviewArgs(
    val bytes: ByteArray?,
    val sourceUri: String?,
    val initialPage: Int,
)

/**
 * Builds the `PdfPagesBody` arguments from a [HostMediaPayload] (`sourceUrl` -> `sourceUri`,
 * `initialPage = pdfInitialPage(sourceUri)` matching RN `PdfPreview.android.tsx:55-60`).
 */
internal fun buildPdfPreviewArgs(
    payload: HostMediaPayload?,
    fallbackSourceUri: String? = null,
    explicitInitialPage: Int? = null,
): PdfPreviewArgs {
    val resolvedSourceUri = payload?.sourceUrl?.trim()?.takeIf { it.isNotEmpty() }
        ?: fallbackSourceUri?.trim()?.takeIf { it.isNotEmpty() }
    val resolvedInitialPage = explicitInitialPage?.takeIf { it > 0 }
        ?: resolvedSourceUri?.let(::pdfInitialPage)
        ?: 1
    return PdfPreviewArgs(
        bytes = payload?.bytes,
        sourceUri = resolvedSourceUri,
        initialPage = resolvedInitialPage,
    )
}

private fun hasControlChar(value: String): Boolean {
    for (ch in value) {
        val code = ch.code
        if (code <= 0x1F || code == 0x7F) return true
    }
    return false
}

/**
 * Mirrors RN `pdfLinkUrl` (`lib/pdfPreview.ts:17-24`) combined with the fail-closed
 * `isAllowedExternalUrl` allowlist (`lib/openExternalUrl.ts:43-65`): resolves [href] against
 * [sourceUri] when relative, allows only `http://` or `https://` with a non-empty host, rejects
 * embedded credentials and control characters, and normalizes the scheme to lowercase.
 */
internal fun pdfLinkUrl(href: String, sourceUri: String?): String? {
    val trimmed = href.trim()
    if (trimmed.isEmpty() || hasControlChar(trimmed)) return null

    val resolved: URI = try {
        val candidate = URI(trimmed)
        if (candidate.isAbsolute) {
            candidate
        } else {
            val base = sourceUri?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            if (hasControlChar(base)) return null
            URI(base).resolve(candidate)
        }
    } catch (_: Exception) {
        return null
    }

    if (resolved.isOpaque) return null
    val scheme = resolved.scheme?.lowercase() ?: return null
    if (scheme != "http" && scheme != "https") return null
    if (resolved.host.isNullOrEmpty()) return null
    if (resolved.rawUserInfo != null) return null

    val rawString = resolved.toString()
    if (hasControlChar(rawString)) return null
    val normalized = if (rawString.startsWith("$scheme://")) {
        rawString
    } else if (rawString.startsWith("$scheme://", ignoreCase = true)) {
        scheme + rawString.substring(scheme.length)
    } else {
        return null
    }
    return normalized
}

internal data class PdfPagePoint(val x: Float, val y: Float)

internal data class PdfPageRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float,
) {
    fun contains(x: Float, y: Float): Boolean =
        x >= left && x <= right && y >= top && y <= bottom
}

internal data class PdfPageLink(
    val uri: String,
    val bounds: List<PdfPageRect>,
)

/**
 * Maps a tap offset inside a `ContentScale.Fit` page image container to PDF page point coordinates
 * `(0..pageWidthPt, 0..pageHeightPt)`, or `null` if the tap landed in a letterbox/pillarbox margin.
 */
internal fun mapTapToPdfPagePoint(
    tapX: Float,
    tapY: Float,
    containerWidthPx: Float,
    containerHeightPx: Float,
    pageWidthPt: Int,
    pageHeightPt: Int,
): PdfPagePoint? {
    if (containerWidthPx <= 0f || containerHeightPx <= 0f || pageWidthPt <= 0 || pageHeightPt <= 0) {
        return null
    }
    val fitScale = minOf(containerWidthPx / pageWidthPt, containerHeightPx / pageHeightPt)
    if (fitScale <= 0f) return null
    val renderedW = pageWidthPt * fitScale
    val renderedH = pageHeightPt * fitScale
    val offsetLeft = (containerWidthPx - renderedW) / 2f
    val offsetTop = (containerHeightPx - renderedH) / 2f
    val relX = tapX - offsetLeft
    val relY = tapY - offsetTop
    if (relX < 0f || relX > renderedW || relY < 0f || relY > renderedH) {
        return null
    }
    return PdfPagePoint(x = relX / fitScale, y = relY / fitScale)
}

internal fun findPdfLinkAtPoint(point: PdfPagePoint, links: List<PdfPageLink>): PdfPageLink? =
    links.firstOrNull { link -> link.bounds.any { rect -> rect.contains(point.x, point.y) } }

internal fun isPdfZoomed(scale: Float): Boolean = scale > PDF_MIN_ZOOM + 0.01f

internal fun clampPdfZoom(scale: Float): Float =
    if (scale.isFinite()) scale.coerceIn(PDF_MIN_ZOOM, PDF_MAX_ZOOM) else PDF_MIN_ZOOM

internal fun togglePdfZoom(currentScale: Float): Float =
    if (isPdfZoomed(currentScale)) PDF_MIN_ZOOM else PDF_DOUBLE_TAP_ZOOM

internal fun clampPdfPanOffset(
    offsetX: Float,
    offsetY: Float,
    scale: Float,
    viewportWidthPx: Float,
    viewportHeightPx: Float,
): Pair<Float, Float> {
    if (!isPdfZoomed(scale) || viewportWidthPx <= 0f || viewportHeightPx <= 0f) {
        return 0f to 0f
    }
    val maxX = ((viewportWidthPx * (scale - 1f)) / 2f).coerceAtLeast(0f)
    val maxY = ((viewportHeightPx * (scale - 1f)) / 2f).coerceAtLeast(0f)
    return offsetX.coerceIn(-maxX, maxX) to offsetY.coerceIn(-maxY, maxY)
}

internal data class PdfPanUpdate(
    val offsetX: Float,
    val offsetY: Float,
    val shouldConsumeGesture: Boolean,
)

/**
 * Applies a single-finger pan delta while zoomed. Releases predominantly vertical drags when the
 * vertical pan boundary is already reached so the underlying `LazyColumn` continues scrolling pages.
 */
internal fun applyPdfPanDelta(
    currentOffsetX: Float,
    currentOffsetY: Float,
    deltaX: Float,
    deltaY: Float,
    scale: Float,
    viewportWidthPx: Float,
    viewportHeightPx: Float,
): PdfPanUpdate {
    val (nextX, nextY) = clampPdfPanOffset(
        offsetX = currentOffsetX + deltaX,
        offsetY = currentOffsetY + deltaY,
        scale = scale,
        viewportWidthPx = viewportWidthPx,
        viewportHeightPx = viewportHeightPx,
    )
    val consumedX = nextX - currentOffsetX
    val consumedY = nextY - currentOffsetY

    val predominantlyVertical = abs(deltaY) > abs(deltaX) * 1.5f
    if (predominantlyVertical && abs(consumedY) <= 0.01f) {
        return PdfPanUpdate(
            offsetX = currentOffsetX,
            offsetY = currentOffsetY,
            shouldConsumeGesture = false,
        )
    }

    val didPan = abs(consumedX) > 0.01f || abs(consumedY) > 0.01f
    return PdfPanUpdate(
        offsetX = nextX,
        offsetY = nextY,
        shouldConsumeGesture = didPan,
    )
}

// ---- Structured PDF renderer lifecycle & mutex-serialized rendering ----

internal interface PdfTempFile {
    fun writeBytes(bytes: ByteArray)
    fun delete()
}

internal interface PdfDescriptor : AutoCloseable

internal interface PdfPageResource : AutoCloseable {
    val width: Int
    val height: Int
    fun renderToBitmap(bitmap: Bitmap)
    fun extractLinks(): List<PdfPageLink>
}

internal interface PdfEngine : AutoCloseable {
    val pageCount: Int
    fun openPage(index: Int): PdfPageResource
}

/**
 * Active PDF renderer session whose page operations and close are serialized through a single
 * [Mutex], ensuring [PdfRenderer.close] never runs while a page is open and every underlying
 * resource (engine, file descriptor, cached temp file) is released at most once.
 */
internal class PdfSession(
    private val tempFile: PdfTempFile,
    private val descriptor: PdfDescriptor,
    private val engine: PdfEngine,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val fallbackLinksByPage: Map<Int, List<PdfPageLink>> = emptyMap(),
    private val useFallbackLinks: Boolean = false,
    /** The fallback link reader could not read the whole file (below API 35), so some links may be missing. */
    val linksIncomplete: Boolean = false,
) {
    val pageCount: Int = engine.pageCount
    private val mutex = Mutex()
    @Volatile
    private var closed: Boolean = false
    private val resourcesReleased = AtomicBoolean(false)

    suspend fun <T> withPage(pageIndex: Int, block: suspend (PdfPageResource) -> T): T? {
        return withContext(ioDispatcher) {
            mutex.withLock {
                if (closed) return@withLock null
                engine.openPage(pageIndex).use { rawPage ->
                    val effectivePage = if (useFallbackLinks) {
                        FallbackLinksPdfPageResource(rawPage, fallbackLinksByPage[pageIndex].orEmpty())
                    } else {
                        rawPage
                    }
                    block(effectivePage)
                }
            }
        }
    }

    suspend fun close() {
        closed = true
        withContext(NonCancellable + ioDispatcher) {
            mutex.withLock {
                releaseResourcesOnce()
            }
        }
    }

    private fun releaseResourcesOnce() {
        if (!resourcesReleased.compareAndSet(false, true)) return
        runCatching { engine.close() }
        runCatching { descriptor.close() }
        runCatching { tempFile.delete() }
    }
}

/**
 * Structured lifecycle coordinator for opening and cleaning up a [PdfSession].
 *
 * Every exit path (success, write/open failure, zero-page document, cancellation mid-open, bytes
 * replacement, render failure, or dismissal) closes the renderer and descriptor and deletes the
 * temp file exactly once.
 */
internal class PdfSessionHolder(
    private val createTempFile: () -> PdfTempFile,
    private val openDescriptor: (PdfTempFile) -> PdfDescriptor,
    private val openEngine: (PdfDescriptor) -> PdfEngine,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val extractFallbackLinks: ((ByteArray) -> PdfLinkScan)? = null,
) {
    suspend fun runWithSession(
        bytes: ByteArray,
        onOpened: suspend (PdfSession) -> Unit,
    ): Boolean {
        var file: PdfTempFile? = null
        var descriptor: PdfDescriptor? = null
        var engine: PdfEngine? = null
        var session: PdfSession? = null
        try {
            withContext(ioDispatcher) {
                ensureActive()
                val createdFile = createTempFile()
                file = createdFile
                createdFile.writeBytes(bytes)
                ensureActive()
                val createdDescriptor = openDescriptor(createdFile)
                descriptor = createdDescriptor
                ensureActive()
                val createdEngine = openEngine(createdDescriptor)
                engine = createdEngine
                ensureActive()
                if (createdEngine.pageCount > 0) {
                    val fallbackScan = if (extractFallbackLinks != null) {
                        runCatching { extractFallbackLinks.invoke(bytes) }.getOrDefault(PdfLinkScan(emptyMap(), complete = false))
                    } else {
                        PdfLinkScan(emptyMap(), complete = true)
                    }
                    ensureActive()
                    session = PdfSession(
                        tempFile = createdFile,
                        descriptor = createdDescriptor,
                        engine = createdEngine,
                        ioDispatcher = ioDispatcher,
                        fallbackLinksByPage = fallbackScan.linksByPage,
                        useFallbackLinks = extractFallbackLinks != null,
                        linksIncomplete = !fallbackScan.complete,
                    )
                }
            }
            currentCoroutineContext().ensureActive()
            val opened = session ?: return false
            onOpened(opened)
            return true
        } finally {
            withContext(NonCancellable + ioDispatcher) {
                val active = session
                if (active != null) {
                    active.close()
                } else {
                    engine?.let { runCatching { it.close() } }
                    descriptor?.let { runCatching { it.close() } }
                    file?.let { runCatching { it.delete() } }
                }
            }
        }
    }
}

// ---- Android platform PdfRenderer adapters ----

private class AndroidPdfTempFile(val file: File) : PdfTempFile {
    override fun writeBytes(bytes: ByteArray) {
        file.writeBytes(bytes)
    }

    override fun delete() {
        file.delete()
    }
}

private class AndroidPdfDescriptor(val pfd: ParcelFileDescriptor) : PdfDescriptor {
    override fun close() {
        pfd.close()
    }
}

private class AndroidPdfPageResource(private val page: PdfRenderer.Page) : PdfPageResource {
    override val width: Int get() = page.width
    override val height: Int get() = page.height

    override fun renderToBitmap(bitmap: Bitmap) {
        page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
    }

    override fun extractLinks(): List<PdfPageLink> {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return emptyList()
        }
        return extractLinksApi35(page)
    }

    override fun close() {
        page.close()
    }
}

@RequiresApi(Build.VERSION_CODES.VANILLA_ICE_CREAM)
private fun extractLinksApi35(page: PdfRenderer.Page): List<PdfPageLink> {
    return runCatching {
        page.linkContents.mapNotNull { link ->
            val href = link.uri.toString().takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val rects = link.bounds.map { rect ->
                PdfPageRect(rect.left, rect.top, rect.right, rect.bottom)
            }
            if (rects.isEmpty()) null else PdfPageLink(uri = href, bounds = rects)
        }
    }.getOrDefault(emptyList())
}

private class FallbackLinksPdfPageResource(
    private val delegate: PdfPageResource,
    private val fallbackLinks: List<PdfPageLink>,
) : PdfPageResource {
    override val width: Int get() = delegate.width
    override val height: Int get() = delegate.height
    override fun renderToBitmap(bitmap: Bitmap) = delegate.renderToBitmap(bitmap)
    override fun extractLinks(): List<PdfPageLink> = fallbackLinks
    override fun close() = delegate.close()
}

private class AndroidPdfEngine(private val renderer: PdfRenderer) : PdfEngine {
    override val pageCount: Int get() = renderer.pageCount
    override fun openPage(index: Int): PdfPageResource = AndroidPdfPageResource(renderer.openPage(index))
    override fun close() {
        renderer.close()
    }
}

internal fun createAndroidPdfSessionHolder(
    cacheDir: File,
    ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
): PdfSessionHolder = PdfSessionHolder(
    createTempFile = {
        val folder = File(cacheDir, PDF_CACHE_FOLDER).apply { mkdirs() }
        AndroidPdfTempFile(File(folder, "${UUID.randomUUID()}.pdf"))
    },
    openDescriptor = { tempFile ->
        val androidFile = (tempFile as AndroidPdfTempFile).file
        AndroidPdfDescriptor(ParcelFileDescriptor.open(androidFile, ParcelFileDescriptor.MODE_READ_ONLY))
    },
    openEngine = { descriptor ->
        val androidPfd = (descriptor as AndroidPdfDescriptor).pfd
        AndroidPdfEngine(PdfRenderer(androidPfd))
    },
    ioDispatcher = ioDispatcher,
    extractFallbackLinks = if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
        { bytes -> scanPdfPageLinks(bytes) }
    } else {
        null
    },
)
