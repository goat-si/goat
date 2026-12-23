package si.goat.mobile.features.richcontent.media

import android.content.Context
import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color as AndroidColor
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.IOException
import java.net.URI
import kotlin.math.roundToInt
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage

private data class RenderedPdfPage(
    val imageBitmap: ImageBitmap,
    val pageWidthPt: Int,
    val pageHeightPt: Int,
    val displayAspectRatio: Float,
    val links: List<PdfPageLink>,
)

@Composable
internal fun PdfZoomablePageList(
    session: PdfSession,
    sourceUri: String?,
    initialPage: Int,
    onRenderError: () -> Unit,
    modifier: Modifier = Modifier,
    onOpenUrl: ((String) -> Boolean)? = null,
) {
    val colors = GoatTheme.colors
    var zoomScale by remember(session) { mutableFloatStateOf(PDF_MIN_ZOOM) }
    var panOffsetX by remember(session) { mutableFloatStateOf(0f) }
    var panOffsetY by remember(session) { mutableFloatStateOf(0f) }
    var viewportSize by remember { mutableStateOf(IntSize.Zero) }
    val listState = remember(session, initialPage) {
        LazyListState(
            firstVisibleItemIndex = pdfInitialPageIndex(
                initialPage = initialPage,
                pageCount = session.pageCount,
            ),
        )
    }

    val toggleZoom: () -> Unit = {
        val nextScale = togglePdfZoom(zoomScale)
        zoomScale = nextScale
        if (!isPdfZoomed(nextScale)) {
            panOffsetX = 0f
            panOffsetY = 0f
        } else {
            val (cx, cy) = clampPdfPanOffset(
                offsetX = panOffsetX,
                offsetY = panOffsetY,
                scale = nextScale,
                viewportWidthPx = viewportSize.width.toFloat(),
                viewportHeightPx = viewportSize.height.toFloat(),
            )
            panOffsetX = cx
            panOffsetY = cy
        }
    }

    val zoomStateDescription = if (isPdfZoomed(zoomScale)) {
        stringResource(R.string.media_zoomed_percent, (zoomScale * 100).roundToInt())
    } else {
        stringResource(R.string.media_default_zoom)
    }
    val zoomActionLabel = stringResource(
        if (isPdfZoomed(zoomScale)) R.string.media_reset_zoom else R.string.media_zoom_in,
    )

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .clipToBounds()
            .onSizeChanged { size ->
                viewportSize = size
                val (cx, cy) = clampPdfPanOffset(
                    offsetX = panOffsetX,
                    offsetY = panOffsetY,
                    scale = zoomScale,
                    viewportWidthPx = size.width.toFloat(),
                    viewportHeightPx = size.height.toFloat(),
                )
                panOffsetX = cx
                panOffsetY = cy
            }
            .semantics {
                stateDescription = zoomStateDescription
                customActions = listOf(
                    CustomAccessibilityAction(
                        label = zoomActionLabel,
                    ) {
                        toggleZoom()
                        true
                    },
                )
            }
            .pointerInput(session) {
                detectTapGestures(onDoubleTap = { toggleZoom() })
            }
            .pointerInput(session) {
                val touchSlop = viewConfiguration.touchSlop
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    var pastTouchSlop = false
                    var cumulativePan = Offset.Zero
                    do {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val pressedCount = event.changes.count { it.pressed }
                        if (pressedCount == 0) break
                        val zoomChange = event.calculateZoom()
                        val panChange = event.calculatePan()
                        if (!pastTouchSlop) {
                            cumulativePan += panChange
                            if (pressedCount >= 2 || cumulativePan.getDistance() > touchSlop) {
                                pastTouchSlop = true
                            }
                        }
                        if (!pastTouchSlop) continue

                        if (pressedCount >= 2) {
                            val nextScale = clampPdfZoom(zoomScale * zoomChange)
                            val (cx, cy) = clampPdfPanOffset(
                                offsetX = panOffsetX + panChange.x,
                                offsetY = panOffsetY + panChange.y,
                                scale = nextScale,
                                viewportWidthPx = viewportSize.width.toFloat(),
                                viewportHeightPx = viewportSize.height.toFloat(),
                            )
                            zoomScale = nextScale
                            panOffsetX = cx
                            panOffsetY = cy
                            event.changes.forEach { if (it.positionChanged()) it.consume() }
                        } else if (isPdfZoomed(zoomScale) && panChange != Offset.Zero) {
                            val updated = applyPdfPanDelta(
                                currentOffsetX = panOffsetX,
                                currentOffsetY = panOffsetY,
                                deltaX = panChange.x,
                                deltaY = panChange.y,
                                scale = zoomScale,
                                viewportWidthPx = viewportSize.width.toFloat(),
                                viewportHeightPx = viewportSize.height.toFloat(),
                            )
                            panOffsetX = updated.offsetX
                            panOffsetY = updated.offsetY
                            if (updated.shouldConsumeGesture) {
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        }
                    } while (event.changes.any { it.pressed })
                }
            },
    ) {
        LazyColumn(
            state = listState,
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    scaleX = zoomScale
                    scaleY = zoomScale
                    translationX = panOffsetX
                    translationY = panOffsetY
                },
            contentPadding = PaddingValues(12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            items(count = session.pageCount, key = { index -> index }) { pageIndex ->
                PdfPageCard(
                    session = session,
                    pageIndex = pageIndex,
                    totalPages = session.pageCount,
                    sourceUri = sourceUri,
                    onToggleZoom = toggleZoom,
                    onRenderError = onRenderError,
                    onOpenUrl = onOpenUrl,
                )
            }
        }
    }
}

@Composable
private fun PdfPageCard(
    session: PdfSession,
    pageIndex: Int,
    totalPages: Int,
    sourceUri: String?,
    onToggleZoom: () -> Unit,
    onRenderError: () -> Unit,
    onOpenUrl: ((String) -> Boolean)? = null,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    var renderedPage by remember(session, pageIndex) { mutableStateOf<RenderedPdfPage?>(null) }
    val openUrl: (String) -> Boolean = remember(context, onOpenUrl) {
        onOpenUrl ?: { url -> tryOpenExternalPdfUrl(context, url) }
    }

    LaunchedEffect(session, pageIndex) {
        val screenWidthPx = context.resources.displayMetrics.widthPixels.coerceAtLeast(1)
        val maxSidePx = minOf(screenWidthPx * 2, PDF_RENDER_MAX_SIDE_PX)
        val result = try {
            session.withPage(pageIndex) { page ->
                val pageW = page.width.coerceAtLeast(1)
                val pageH = page.height.coerceAtLeast(1)
                val dims = computePdfPageRenderDimensions(
                    pageWidthPt = pageW,
                    pageHeightPt = pageH,
                    maxWidthPx = maxSidePx,
                    maxHeightPx = maxSidePx,
                )
                val bitmap = Bitmap.createBitmap(dims.widthPx, dims.heightPx, Bitmap.Config.ARGB_8888)
                try {
                    Canvas(bitmap).drawColor(AndroidColor.WHITE)
                    page.renderToBitmap(bitmap)
                    val links = page.extractLinks()
                    RenderedPdfPage(
                        imageBitmap = bitmap.asImageBitmap(),
                        pageWidthPt = pageW,
                        pageHeightPt = pageH,
                        displayAspectRatio = dims.aspectRatio.coerceIn(0.25f, 4f),
                        links = links,
                    )
                } catch (cause: Throwable) {
                    bitmap.recycle()
                    throw cause
                }
            }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: OutOfMemoryError) {
            onRenderError()
            null
        } catch (_: IllegalStateException) {
            onRenderError()
            null
        } catch (_: IOException) {
            onRenderError()
            null
        } catch (_: Throwable) {
            onRenderError()
            null
        }
        if (result != null) {
            renderedPage = result
        }
    }

    val pageOfA11y = stringResource(R.string.files_pdf_page_of, pageIndex + 1, totalPages)
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = pageOfA11y },
    ) {
        val activePage = renderedPage
        if (activePage != null) {
            PdfPageContent(
                pageBitmap = activePage.imageBitmap,
                pageNumber = pageIndex + 1,
                totalPages = totalPages,
                pageWidthPt = activePage.pageWidthPt,
                pageHeightPt = activePage.pageHeightPt,
                displayAspectRatio = activePage.displayAspectRatio,
                links = activePage.links,
                sourceUri = sourceUri,
                onToggleZoom = onToggleZoom,
                onOpenUrl = openUrl,
            )
        } else {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .aspectRatio(0.77f),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    color = colors.foregroundMuted,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(22.dp),
                )
            }
        }
    }
}

private const val PDF_LINK_LABEL_MAX_CHARS = 72

internal data class PdfAccessibleLink(
    val rawUri: String,
    val resolvedUrl: String,
    val label: String,
    val boundsPt: PdfPageRect,
)

internal fun pdfLinkAccessibilityLabel(
    resolvedUrl: String,
    formatLabel: (String) -> String,
): String {
    val target = runCatching {
        val parsed = URI(resolvedUrl)
        val host = parsed.host?.takeIf { it.isNotBlank() } ?: return@runCatching resolvedUrl
        val path = parsed.path?.trimEnd('/').orEmpty()
        val combined = if (path.isNotEmpty()) "$host$path" else host
        if (combined.length > PDF_LINK_LABEL_MAX_CHARS) {
            combined.take(PDF_LINK_LABEL_MAX_CHARS - 1) + "…"
        } else {
            combined
        }
    }.getOrDefault(resolvedUrl)
    return formatLabel(target)
}

internal fun pdfLinkAccessibilityLabel(
    resolvedUrl: String,
    resources: Resources,
): String = pdfLinkAccessibilityLabel(resolvedUrl) { target ->
    resources.getString(R.string.files_pdf_open_link_a11y, target)
}

internal fun resolveAccessiblePdfLinks(
    links: List<PdfPageLink>,
    sourceUri: String?,
    formatLabel: (String) -> String,
): List<PdfAccessibleLink> = links.mapNotNull { link ->
    val resolved = pdfLinkUrl(link.uri, sourceUri) ?: return@mapNotNull null
    val unionRect = unionPdfPageRects(link.bounds) ?: return@mapNotNull null
    PdfAccessibleLink(
        rawUri = link.uri,
        resolvedUrl = resolved,
        label = pdfLinkAccessibilityLabel(resolved, formatLabel),
        boundsPt = unionRect,
    )
}

internal fun resolveAccessiblePdfLinks(
    links: List<PdfPageLink>,
    sourceUri: String?,
    resources: Resources,
): List<PdfAccessibleLink> = resolveAccessiblePdfLinks(links, sourceUri) { target ->
    resources.getString(R.string.files_pdf_open_link_a11y, target)
}

internal fun mapPdfPageRectToContainerPx(
    rect: PdfPageRect,
    containerWidthPx: Float,
    containerHeightPx: Float,
    pageWidthPt: Int,
    pageHeightPt: Int,
): PdfPageRect? {
    if (containerWidthPx <= 0f || containerHeightPx <= 0f || pageWidthPt <= 0 || pageHeightPt <= 0) {
        return null
    }
    val fitScale = minOf(containerWidthPx / pageWidthPt, containerHeightPx / pageHeightPt)
    if (fitScale <= 0f) return null
    val renderedW = pageWidthPt * fitScale
    val renderedH = pageHeightPt * fitScale
    val offsetLeft = (containerWidthPx - renderedW) / 2f
    val offsetTop = (containerHeightPx - renderedH) / 2f
    val left = (offsetLeft + rect.left * fitScale).coerceIn(0f, containerWidthPx)
    val top = (offsetTop + rect.top * fitScale).coerceIn(0f, containerHeightPx)
    val right = (offsetLeft + rect.right * fitScale).coerceIn(left, containerWidthPx)
    val bottom = (offsetTop + rect.bottom * fitScale).coerceIn(top, containerHeightPx)
    return PdfPageRect(left = left, top = top, right = right, bottom = bottom)
}

private fun unionPdfPageRects(bounds: List<PdfPageRect>): PdfPageRect? {
    if (bounds.isEmpty()) return null
    var left = Float.POSITIVE_INFINITY
    var top = Float.POSITIVE_INFINITY
    var right = Float.NEGATIVE_INFINITY
    var bottom = Float.NEGATIVE_INFINITY
    for (rect in bounds) {
        if (rect.left < left) left = rect.left
        if (rect.top < top) top = rect.top
        if (rect.right > right) right = rect.right
        if (rect.bottom > bottom) bottom = rect.bottom
    }
    return if (left.isFinite() && top.isFinite() && right.isFinite() && bottom.isFinite() &&
        right >= left && bottom >= top
    ) {
        PdfPageRect(left = left, top = top, right = right, bottom = bottom)
    } else {
        null
    }
}

@Composable
internal fun PdfPageContent(
    pageBitmap: ImageBitmap,
    pageNumber: Int,
    totalPages: Int,
    pageWidthPt: Int,
    pageHeightPt: Int,
    displayAspectRatio: Float,
    links: List<PdfPageLink>,
    sourceUri: String?,
    onToggleZoom: () -> Unit,
    onOpenUrl: (String) -> Boolean,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var imageSize by remember(pageBitmap) { mutableStateOf(IntSize.Zero) }
    val accessibleLinks = remember(links, sourceUri, context) {
        resolveAccessiblePdfLinks(links, sourceUri, context.resources)
    }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .aspectRatio(displayAspectRatio)
            .onSizeChanged { imageSize = it },
    ) {
        Image(
            bitmap = pageBitmap,
            contentDescription = stringResource(R.string.files_pdf_page_of, pageNumber, totalPages),
            contentScale = ContentScale.Fit,
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(links, sourceUri, pageWidthPt, pageHeightPt, onOpenUrl) {
                    detectTapGestures(
                        onDoubleTap = { onToggleZoom() },
                        onTap = if (links.isNotEmpty()) {
                            { tapOffset ->
                                val point = mapTapToPdfPagePoint(
                                    tapX = tapOffset.x,
                                    tapY = tapOffset.y,
                                    containerWidthPx = imageSize.width.toFloat(),
                                    containerHeightPx = imageSize.height.toFloat(),
                                    pageWidthPt = pageWidthPt,
                                    pageHeightPt = pageHeightPt,
                                )
                                val hit = point?.let { findPdfLinkAtPoint(it, links) }
                                val resolved = hit?.let { pdfLinkUrl(it.uri, sourceUri) }
                                if (resolved != null) {
                                    onOpenUrl(resolved)
                                }
                            }
                        } else {
                            null
                        },
                    )
                },
        )

        if (accessibleLinks.isNotEmpty()) {
            PdfAccessibleLinkOverlay(
                accessibleLinks = accessibleLinks,
                pageWidthPt = pageWidthPt,
                pageHeightPt = pageHeightPt,
                sourceUri = sourceUri,
                onOpenUrl = onOpenUrl,
                modifier = Modifier.fillMaxSize(),
            )
        }
    }
}

@Composable
private fun PdfAccessibleLinkOverlay(
    accessibleLinks: List<PdfAccessibleLink>,
    pageWidthPt: Int,
    pageHeightPt: Int,
    sourceUri: String?,
    onOpenUrl: (String) -> Boolean,
    modifier: Modifier = Modifier,
) {
    Layout(
        content = {
            accessibleLinks.forEach { link ->
                Box(
                    modifier = Modifier.semantics {
                        role = Role.Button
                        contentDescription = link.label
                        onClick(label = link.label) {
                            val resolved = pdfLinkUrl(link.rawUri, sourceUri)
                            if (resolved != null) onOpenUrl(resolved) else false
                        }
                    },
                )
            }
        },
        modifier = modifier,
    ) { measurables, constraints ->
        val containerW = constraints.maxWidth.coerceAtLeast(1)
        val containerH = constraints.maxHeight.coerceAtLeast(1)
        val placements = measurables.mapIndexed { index, measurable ->
            val link = accessibleLinks[index]
            val rectPx = mapPdfPageRectToContainerPx(
                rect = link.boundsPt,
                containerWidthPx = containerW.toFloat(),
                containerHeightPx = containerH.toFloat(),
                pageWidthPt = pageWidthPt,
                pageHeightPt = pageHeightPt,
            )
            val left = rectPx?.left?.roundToInt()?.coerceIn(0, containerW - 1) ?: 0
            val top = rectPx?.top?.roundToInt()?.coerceIn(0, containerH - 1) ?: 0
            val width = rectPx?.let { (it.right - it.left).roundToInt() }
                ?.coerceIn(1, containerW - left)
                ?: 1
            val height = rectPx?.let { (it.bottom - it.top).roundToInt() }
                ?.coerceIn(1, containerH - top)
                ?: 1
            val placeable = measurable.measure(Constraints.fixed(width, height))
            Triple(placeable, left, top)
        }
        layout(containerW, containerH) {
            placements.forEach { (placeable, x, y) ->
                placeable.placeRelative(x, y)
            }
        }
    }
}

internal fun tryOpenExternalPdfUrl(context: Context, url: String): Boolean {
    if (isWebLinkNeverFromAMessage(url)) return false
    return runCatching {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(intent)
        true
    }.getOrDefault(false)
}
