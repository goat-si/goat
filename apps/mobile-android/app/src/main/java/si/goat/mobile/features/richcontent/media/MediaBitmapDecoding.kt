package si.goat.mobile.features.richcontent.media

import si.goat.mobile.features.richcontent.rememberMessageLinkHandler
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.leaveAfterRendererLoss
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Matrix
import android.media.ExifInterface
import android.view.View
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.features.media.viewer.LightboxMath
import java.io.ByteArrayInputStream

/** RN `MAX_SVG_XML_BYTES` (`MarkdownImage.tsx:46`). */
internal const val MAX_SVG_XML_BYTES: Int = 2 * 1024 * 1024

/**
 * Dispatcher used by media composables when loading and decoding image bytes. Defaults to
 * [Dispatchers.IO] in production; unit tests may override it for deterministic execution.
 */
internal val LocalMediaDecodeDispatcher = staticCompositionLocalOf<CoroutineDispatcher> {
    Dispatchers.IO
}

/**
 * Decodes raster image bytes off the main thread using two-pass `BitmapFactory` bounds checking and
 * EXIF orientation correction so large attachments never cause OOMs.
 */
internal suspend fun decodeBoundedBitmap(
    bytes: ByteArray,
    maxDimensionPx: Int = LightboxMath.DEFAULT_DECODE_MAX_DIMENSION_PX,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): Bitmap? = withContext(dispatcher) {
    if (bytes.isEmpty()) return@withContext null
    runCatching {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@runCatching null

        val decodeOptions = BitmapFactory.Options().apply {
            inSampleSize = computeSampleSize(bounds.outWidth, bounds.outHeight, maxDimensionPx)
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, decodeOptions)
            ?: return@runCatching null
        applyExifOrientation(decoded, bytes)
    }.getOrNull()
}

private fun applyExifOrientation(bitmap: Bitmap, bytes: ByteArray): Bitmap {
    val orientation = runCatching {
        ByteArrayInputStream(bytes).use { stream ->
            ExifInterface(stream).getAttributeInt(
                ExifInterface.TAG_ORIENTATION,
                ExifInterface.ORIENTATION_NORMAL,
            )
        }
    }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)

    val matrix = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.setScale(-1f, 1f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.setRotate(180f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> {
            matrix.setRotate(180f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_TRANSPOSE -> {
            matrix.setRotate(90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.setRotate(90f)
        ExifInterface.ORIENTATION_TRANSVERSE -> {
            matrix.setRotate(-90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.setRotate(-90f)
        else -> return bitmap
    }
    return runCatching {
        val rotated = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
        if (rotated !== bitmap) bitmap.recycle()
        rotated
    }.getOrDefault(bitmap)
}

/** True when the payload represents an SVG image. */
internal fun isSvgPayload(nameOrSource: String, mimeType: String?, bytes: ByteArray?): Boolean {
    if (normalizeMimeType(mimeType) == "image/svg+xml") return true
    if (isSvgImageSource(nameOrSource)) return true
    if (bytes != null && bytes.isNotEmpty() && bytes.size <= MAX_SVG_XML_BYTES) {
        val head = String(bytes, 0, minOf(bytes.size, 512), Charsets.UTF_8).trimStart()
        if (head.startsWith("<svg", ignoreCase = true) ||
            (head.startsWith("<?xml", ignoreCase = true) && head.contains("<svg", ignoreCase = true))
        ) {
            return true
        }
    }
    return false
}

/** Decodes SVG XML up to [MAX_SVG_XML_BYTES]; returns null when invalid or oversized. */
internal fun decodeSvgXml(bytes: ByteArray): String? {
    if (bytes.isEmpty() || bytes.size > MAX_SVG_XML_BYTES) return null
    val xml = bytes.toString(Charsets.UTF_8)
    return if (xml.contains("<svg", ignoreCase = true)) xml else null
}

/**
 * Renders an inline SVG inside a locked-down [WebView] (JavaScript disabled, file/content/network
 * access blocked, transparent background).
 */
@Composable
internal fun LockedDownSvgView(
    svgXml: String,
    contentDescriptionText: String,
    modifier: Modifier = Modifier,
) {
    val wrappedHtml = buildSvgWrapperHtml(svgXml)
    val semanticsModifier = if (contentDescriptionText.isNotEmpty()) {
        modifier.semantics { contentDescription = contentDescriptionText }
    } else {
        modifier
    }
    LockedDownStaticWebView(
        html = wrappedHtml,
        transparent = true,
        zoomControls = false,
        modifier = semanticsModifier,
    )
}

/**
 * Renders an HTML attachment preview inside a locked-down [WebView] (JavaScript disabled,
 * file/content/network access blocked, pinch zoom enabled).
 */
@Composable
internal fun LockedDownHtmlView(
    html: String,
    modifier: Modifier = Modifier,
) {
    LockedDownStaticWebView(
        html = html,
        transparent = false,
        zoomControls = true,
        modifier = modifier,
        onOpenLink = rememberMessageLinkHandler().let { links -> { url -> runCatching { links.openUri(url) } } },
    )
}

private val STATIC_PAGE_LINK = Regex("""^(?:https?://|mailto:)\S+$""", RegexOption.IGNORE_CASE)

internal fun isStaticPageLink(url: String): Boolean = STATIC_PAGE_LINK.matches(url)

private fun buildSvgWrapperHtml(svgXml: String): String =
    """<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1" />
<style>
html, body { margin: 0; padding: 0; width: 100%; height: 100%; background: transparent; overflow: hidden; display: flex; align-items: center; justify-content: center; }
svg { max-width: 100%; max-height: 100%; width: 100%; height: 100%; object-fit: contain; display: block; }
</style>
</head>
<body>$svgXml</body>
</html>"""

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun LockedDownStaticWebView(
    html: String,
    transparent: Boolean,
    zoomControls: Boolean,
    modifier: Modifier = Modifier,
    /** Takes the web and mail links a person taps. The page itself never leaves this view. */
    onOpenLink: ((String) -> Unit)? = null,
) {
    val latestOnOpenLink by rememberUpdatedState(onOpenLink)
    val lifecycleOwner = LocalLifecycleOwner.current
    val webViewHolder = remember { arrayOfNulls<WebView>(1) }
    // How often the system ended this page's renderer. The view outlives a change of [html] and keeps writing here, so the
    // state stays the same object and starts again at 0 for a new page.
    var losses by remember { mutableIntStateOf(0) }
    // Only a lost view is replaced. A new page is loaded into the view that is there.
    var generation by remember { mutableIntStateOf(0) }
    LaunchedEffect(html) { losses = 0 }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            val current = webViewHolder[0] ?: return@LifecycleEventObserver
            when (event) {
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> runCatching { current.onPause() }
                Lifecycle.Event.ON_RESUME -> runCatching { current.onResume() }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    if (losses > MAX_PAGE_RECOVERIES) {
        LostPageNotice(onReload = { losses = 0 }, modifier = modifier)
        return
    }
    key(generation) {
        AndroidView(
            modifier = modifier,
            factory = { context ->
                WebView(context).apply {
                    if (transparent) {
                        setBackgroundColor(Color.TRANSPARENT)
                    }
                    if (!zoomControls) {
                        isClickable = false
                        isFocusable = false
                        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                        setOnTouchListener { _, _ -> false }
                    }
                    settings.apply {
                        javaScriptEnabled = false
                        domStorageEnabled = false
                        allowFileAccess = false
                        allowContentAccess = false
                        blockNetworkLoads = true
                        blockNetworkImage = true
                        cacheMode = WebSettings.LOAD_NO_CACHE
                        setSupportZoom(zoomControls)
                        builtInZoomControls = zoomControls
                        displayZoomControls = false
                    }
                    webViewClient = object : WebViewClient() {
                        override fun onRenderProcessGone(view: WebView?, detail: RenderProcessGoneDetail?): Boolean {
                            if (view != null && webViewHolder[0] === view) {
                                webViewHolder[0] = null
                                view.leaveAfterRendererLoss()
                                losses++
                                generation++
                            }
                            return true
                        }

                        override fun shouldOverrideUrlLoading(
                            view: WebView?,
                            request: WebResourceRequest?,
                        ): Boolean {
                            val url = request?.url?.toString().orEmpty()
                            if (request?.hasGesture() == true && isStaticPageLink(url)) latestOnOpenLink?.invoke(url)
                            return true
                        }

                        override fun shouldInterceptRequest(
                            view: WebView?,
                            request: WebResourceRequest?,
                        ): WebResourceResponse? =
                            // A data: address carries its own bytes; everything else is answered with nothing.
                            if (request?.url?.scheme.equals("data", ignoreCase = true) && request?.isForMainFrame == false) null
                            else WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))
                    }
                    webViewHolder[0] = this
                    if (!lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
                        runCatching { onPause() }
                    }
                }
            },
            update = { webView ->
                if (webView.tag != html) {
                    webView.tag = html
                    webView.loadDataWithBaseURL(null, html, "text/html", "utf-8", null)
                }
            },
            onRelease = { webView ->
                // A view that lost its renderer is already destroyed and no longer held.
                if (webViewHolder[0] === webView) {
                    webViewHolder[0] = null
                    runCatching { webView.onPause() }
                    webView.stopLoading()
                    webView.destroy()
                }
            },
        )
    }
}

/** A page whose renderer keeps ending is not opened again by itself. */
private const val MAX_PAGE_RECOVERIES = 2

@Composable
private fun LostPageNotice(onReload: () -> Unit, modifier: Modifier = Modifier) {
    Box(modifier.clickable(role = Role.Button, onClick = onReload), contentAlignment = Alignment.Center) {
        Text(
            text = appCopy()("Preview unavailable. Tap to reload."),
            style = MaterialTheme.typography.bodyMedium,
            color = GoatTheme.colors.foregroundMuted,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(16.dp),
        )
    }
}
