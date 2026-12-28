package si.goat.mobile.features.richcontent.mermaid

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas as AndroidCanvas
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.MotionEvent
import android.view.View
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.JavascriptInterface
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.ByteArrayInputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.leaveAfterRendererLoss
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.richcontent.RichContentSharing

private const val MAX_RENDER_PROCESS_RECOVERIES = 2
private const val FULLSCREEN_SCRIM_ALPHA = 0.22f
private val FULLSCREEN_SHARE_ICON_SIZE = 20.dp

/**
 * Returns `true` for every URL that must be intercepted and rejected inside the zero-network
 * offline Pele Mermaid sandbox. Only `about:blank` (the local shell base URL) is allowed.
 */
internal fun isMermaidPeleRequestBlocked(url: String?): Boolean {
    if (url.isNullOrBlank()) return true
    val normalized = url.trim().substringBefore('#')
    return !normalized.equals(MERMAID_PELE_BASE_URL, ignoreCase = true)
}

/**
 * Configures [webView] as a strict offline zero-network sandbox for rendering `pele 1.8.0` SVGs.
 * - `blockNetworkLoads = true` & `blockNetworkImage = true`
 * - `allowFileAccess = false`, `allowContentAccess = false`, file-URL cross-origin disabled
 * - Zero cookies, DOM storage, database, cache, popups, or mixed content
 * - Opaque [backgroundColorArgb] prevents any white flash in Dark mode.
 */
@SuppressLint("SetJavaScriptEnabled")
internal fun configureMermaidPeleWebViewSettings(
    webView: WebView,
    fullscreen: Boolean,
    backgroundColorArgb: Int,
) {
    webView.settings.apply {
        javaScriptEnabled = true
        blockNetworkLoads = true
        blockNetworkImage = true
        allowFileAccess = false
        allowContentAccess = false
        @Suppress("DEPRECATION")
        allowFileAccessFromFileURLs = false
        @Suppress("DEPRECATION")
        allowUniversalAccessFromFileURLs = false
        domStorageEnabled = false
        @Suppress("DEPRECATION")
        databaseEnabled = false
        cacheMode = WebSettings.LOAD_NO_CACHE
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        javaScriptCanOpenWindowsAutomatically = false
        setSupportMultipleWindows(false)
        mediaPlaybackRequiresUserGesture = true
        setSupportZoom(fullscreen)
        builtInZoomControls = fullscreen
        displayZoomControls = false
    }
    runCatching {
        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(false)
        cookieManager.setAcceptThirdPartyCookies(webView, false)
    }
    webView.setBackgroundColor(backgroundColorArgb)
    webView.overScrollMode = if (fullscreen) View.OVER_SCROLL_ALWAYS else View.OVER_SCROLL_NEVER
    webView.isVerticalScrollBarEnabled = fullscreen
    webView.isHorizontalScrollBarEnabled = fullscreen
    if (!fullscreen) {
        webView.isClickable = false
        webView.isFocusable = false
    }
}

@SuppressLint("ViewConstructor")
private class MermaidPelePlatformWebView(
    context: Context,
    private val fullscreenMode: Boolean,
) : WebView(context) {
    var appliedBackgroundColorArgb: Int? = null

    override fun scrollTo(x: Int, y: Int) {
        if (fullscreenMode) {
            super.scrollTo(x, y)
        } else {
            super.scrollTo(0, 0)
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!fullscreenMode) {
            // Inline mode delegates tap-to-fullscreen to the Compose overlay so parent chat scrolling stays fluid.
            return false
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> {
                parent?.requestDisallowInterceptTouchEvent(true)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                parent?.requestDisallowInterceptTouchEvent(false)
            }
        }
        return super.onTouchEvent(event)
    }
}

private class MermaidPeleJsBridge(
    private val mainHandler: Handler,
    private val onRawMessage: (String) -> Unit,
) {
    @JavascriptInterface
    fun postMessage(raw: String) {
        mainHandler.post { onRawMessage(raw) }
    }
}

/**
 * Sandboxed offline `pele 1.8.0` WebView rendering any of the 33 Mermaid diagram families to SVG.
 * Auto-sizes inline from the SVG's reported `(width, height)`, applies RN's exact Light/Dark
 * `--pele-*` CSS variables live, and supports tap-to-fullscreen (inline) or pinch-zoom (fullscreen).
 */
@Composable
internal fun MermaidPeleWebView(
    source: String,
    theme: MermaidThemePalette,
    isDark: Boolean,
    fullscreen: Boolean,
    reportedDimensions: Pair<Float, Float>?,
    onDimensionsReported: (Float, Float) -> Unit,
    onError: (String) -> Unit,
    onTapToExpand: (() -> Unit)? = null,
    onWebViewReady: ((WebView?) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val backgroundArgb = theme.background.toArgb()

    val latestOnDimensions by rememberUpdatedState(onDimensionsReported)
    val latestOnError by rememberUpdatedState(onError)
    val latestOnWebViewReady by rememberUpdatedState(onWebViewReady)
    val latestTheme by rememberUpdatedState(theme)
    val latestIsDark by rememberUpdatedState(isDark)

    var peleScript by remember { mutableStateOf<String?>(null) }
    var generation by remember { mutableIntStateOf(0) }
    var crashCount by remember(source) { mutableIntStateOf(0) }
    var ready by remember(source, generation) { mutableStateOf(false) }
    // The renderer ended too often for this diagram. The page stays away, and the caller shows why.
    var isStopped by remember(source) { mutableStateOf(false) }

    val webViewHolder = remember { arrayOfNulls<MermaidPelePlatformWebView>(1) }
    val webViewPaused = remember { booleanArrayOf(false) }

    LaunchedEffect(Unit) {
        val loaded = MermaidPeleAssetLoader.loadAsync(context)
        if (loaded.isNullOrEmpty()) {
            latestOnError("Offline Mermaid renderer asset is unavailable.")
        } else {
            peleScript = loaded
        }
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            val view = webViewHolder[0] ?: return@LifecycleEventObserver
            when (event) {
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> {
                    if (!webViewPaused[0]) {
                        webViewPaused[0] = true
                        runCatching { view.onPause() }
                    }
                }
                Lifecycle.Event.ON_RESUME -> {
                    if (webViewPaused[0]) {
                        webViewPaused[0] = false
                        runCatching { view.onResume() }
                    }
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    // Apply Light/Dark theme changes in-place without reloading the 700 KB Pele bundle.
    LaunchedEffect(theme, isDark, ready, generation) {
        val view = webViewHolder[0] ?: return@LaunchedEffect
        if (view.appliedBackgroundColorArgb != backgroundArgb) {
            view.appliedBackgroundColorArgb = backgroundArgb
            view.setBackgroundColor(backgroundArgb)
        }
        if (ready) {
            view.evaluateJavascript(buildMermaidPeleThemeScript(theme, isDark), null)
        }
    }

    val containerModifier = if (fullscreen) {
        modifier.fillMaxSize()
    } else if (reportedDimensions != null) {
        val (w, h) = reportedDimensions
        val aspectRatio = (w / h).coerceIn(0.15f, 5f)
        modifier
            .widthIn(max = w.dp)
            .fillMaxWidth()
            .aspectRatio(aspectRatio)
    } else {
        modifier
            .fillMaxWidth()
            .height(MERMAID_PELE_DEFAULT_INLINE_HEIGHT_DP.dp)
    }

    val loadedScript = peleScript
    val mermaidDiagramTitle = stringResource(R.string.mermaid_diagram_title)
    val openFullscreenHint = stringResource(R.string.mermaid_open_fullscreen_hint)

    Box(
        modifier = containerModifier,
        contentAlignment = Alignment.Center,
    ) {
        if (loadedScript != null && !isStopped) {
            key(source, generation) {
                val bridgeSecret = remember(source, generation) { generateMermaidBridgeSecret() }
                val documentHtml = remember(source, generation, loadedScript, fullscreen) {
                    buildMermaidPeleHtmlDocument(
                        mermaidSource = source,
                        peleScript = loadedScript,
                        theme = latestTheme,
                        isDark = latestIsDark,
                        bridgeSecret = bridgeSecret,
                        fullscreen = fullscreen,
                    )
                }
                val pendingRevealCancelled = remember(source, generation) { booleanArrayOf(false) }
                val localWebViewHolder = remember(source, generation) { arrayOfNulls<MermaidPelePlatformWebView>(1) }

                DisposableEffect(source, generation) {
                    onDispose {
                        pendingRevealCancelled[0] = true
                        // A page that lost its renderer is already destroyed and no longer held.
                        val existing = localWebViewHolder[0]
                        localWebViewHolder[0] = null
                        if (existing != null && webViewHolder[0] === existing) {
                            webViewHolder[0] = null
                            webViewPaused[0] = false
                            latestOnWebViewReady?.invoke(null)
                        }
                        if (existing != null) {
                            runCatching {
                                existing.onPause()
                                existing.removeJavascriptInterface(MERMAID_PELE_ANDROID_BRIDGE_NAME)
                                existing.stopLoading()
                                existing.loadUrl(MERMAID_PELE_BASE_URL)
                                existing.clearHistory()
                                existing.removeAllViews()
                                existing.destroy()
                            }
                        }
                    }
                }

                AndroidView(
                    modifier = Modifier
                        .fillMaxSize()
                        .alpha(if (ready) 1f else 0f),
                    factory = { viewContext ->
                        val webView = MermaidPelePlatformWebView(viewContext, fullscreenMode = fullscreen)
                        webView.alpha = 0f
                        webView.appliedBackgroundColorArgb = backgroundArgb
                        configureMermaidPeleWebViewSettings(
                            webView = webView,
                            fullscreen = fullscreen,
                            backgroundColorArgb = backgroundArgb,
                        )

                        fun scheduleDoubleFrameReveal() {
                            if (ready || pendingRevealCancelled[0]) return
                            webView.postOnAnimation {
                                if (pendingRevealCancelled[0]) return@postOnAnimation
                                webView.postOnAnimation {
                                    if (!pendingRevealCancelled[0]) {
                                        webView.alpha = 1f
                                        ready = true
                                        latestOnWebViewReady?.invoke(webView)
                                    }
                                }
                            }
                        }

                        val bridge = MermaidPeleJsBridge(mainHandler) { raw ->
                            if (pendingRevealCancelled[0]) return@MermaidPeleJsBridge
                            val msg = parseMermaidPeleBridgeMessage(raw, bridgeSecret)
                                ?: return@MermaidPeleJsBridge
                            when (msg) {
                                is MermaidPeleBridgeMessage.Ready -> {
                                    latestOnDimensions(msg.width, msg.height)
                                    scheduleDoubleFrameReveal()
                                }
                                is MermaidPeleBridgeMessage.Error -> {
                                    latestOnError(msg.message)
                                }
                            }
                        }
                        webView.addJavascriptInterface(bridge, MERMAID_PELE_ANDROID_BRIDGE_NAME)

                        webView.webChromeClient = object : WebChromeClient() {
                            override fun onPermissionRequest(request: PermissionRequest) {
                                request.deny()
                            }

                            override fun onGeolocationPermissionsShowPrompt(
                                origin: String,
                                callback: GeolocationPermissions.Callback,
                            ) {
                                callback.invoke(origin, false, false)
                            }

                            override fun onCreateWindow(
                                view: WebView,
                                isDialog: Boolean,
                                isUserGesture: Boolean,
                                resultMsg: Message?,
                            ): Boolean = false

                            override fun onJsAlert(
                                view: WebView?,
                                url: String?,
                                message: String?,
                                result: JsResult?,
                            ): Boolean {
                                result?.cancel()
                                return true
                            }

                            override fun onJsConfirm(
                                view: WebView?,
                                url: String?,
                                message: String?,
                                result: JsResult?,
                            ): Boolean {
                                result?.cancel()
                                return true
                            }

                            override fun onJsPrompt(
                                view: WebView?,
                                url: String?,
                                message: String?,
                                defaultValue: String?,
                                result: JsPromptResult?,
                            ): Boolean {
                                result?.cancel()
                                return true
                            }
                        }

                        webView.webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(
                                view: WebView,
                                request: WebResourceRequest,
                            ): Boolean = true

                            override fun shouldInterceptRequest(
                                view: WebView,
                                request: WebResourceRequest,
                            ): WebResourceResponse? {
                                val targetUrl = request.url?.toString()
                                if (isMermaidPeleRequestBlocked(targetUrl)) {
                                    return WebResourceResponse(
                                        "text/plain",
                                        "utf-8",
                                        403,
                                        "Blocked",
                                        emptyMap(),
                                        ByteArrayInputStream(ByteArray(0)),
                                    )
                                }
                                return null
                            }

                            override fun onRenderProcessGone(
                                view: WebView,
                                detail: RenderProcessGoneDetail,
                            ): Boolean {
                                if (localWebViewHolder[0] !== view) return true
                                pendingRevealCancelled[0] = true
                                localWebViewHolder[0] = null
                                if (webViewHolder[0] === view) {
                                    // The full screen view draws this page when it shares a picture.
                                    latestOnWebViewReady?.invoke(null)
                                    webViewHolder[0] = null
                                    webViewPaused[0] = false
                                }
                                view.leaveAfterRendererLoss()
                                ready = false
                                if (crashCount < MAX_RENDER_PROCESS_RECOVERIES) {
                                    crashCount += 1
                                    generation += 1
                                } else {
                                    isStopped = true
                                    latestOnError("Diagram renderer process terminated.")
                                }
                                return true
                            }
                        }

                        localWebViewHolder[0] = webView
                        webViewHolder[0] = webView

                        val shouldPause = !lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
                        webViewPaused[0] = shouldPause
                        if (shouldPause) {
                            runCatching { webView.onPause() }
                        }
                        webView.loadDataWithBaseURL(
                            MERMAID_PELE_BASE_URL,
                            documentHtml,
                            "text/html",
                            "utf-8",
                            null,
                        )
                        webView
                    },
                    update = update@{ view ->
                        // Can run once more for a page that has just lost its renderer.
                        if (localWebViewHolder[0] !== view) return@update
                        if (view.appliedBackgroundColorArgb != backgroundArgb) {
                            view.appliedBackgroundColorArgb = backgroundArgb
                            view.setBackgroundColor(backgroundArgb)
                        }
                        view.alpha = if (ready) 1f else 0f
                    },
                )
            }
        }

        if (!fullscreen && onTapToExpand != null) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .clickable(
                        role = Role.Button,
                        onClickLabel = openFullscreenHint,
                        onClick = onTapToExpand,
                    )
                    .semantics {
                        contentDescription = mermaidDiagramTitle
                        role = Role.Button
                    },
            )
        }

        if (!ready && !isStopped) {
            CircularProgressIndicator(
                modifier = Modifier.size(20.dp),
                strokeWidth = 2.dp,
                color = GoatTheme.colors.foregroundMuted,
            )
        }
    }
}

/**
 * Recessed Precision fullscreen modal for Pele-rendered Mermaid diagrams with pinch-to-zoom,
 * pan, PNG share capture, and 48dp monochrome actions.
 */
@Composable
internal fun MermaidPeleFullscreenDialog(
    source: String,
    theme: MermaidThemePalette,
    isDark: Boolean,
    reportedDimensions: Pair<Float, Float>?,
    onDimensionsReported: (Float, Float) -> Unit,
    onError: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val mermaidDiagramTitle = stringResource(R.string.mermaid_diagram_title)
    val shareLabel = stringResource(R.string.media_share_image)
    val doneLabel = stringResource(R.string.action_done)
    val sheetShape = RoundedCornerShape(topStart = GoatRadius.Sheet, topEnd = GoatRadius.Sheet)
    var fullscreenWebView by remember { mutableStateOf<WebView?>(null) }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
        ),
    ) {
        BackHandler(onBack = onDismiss)
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = FULLSCREEN_SCRIM_ALPHA))
                .statusBarsPadding()
                .padding(top = 6.dp),
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                shape = sheetShape,
                color = theme.background,
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .navigationBarsPadding(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatLayout.HeaderHeight)
                            .padding(start = 16.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = mermaidDiagramTitle,
                            style = GoatType.HeaderTitle,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .weight(1f)
                                .semantics { heading() },
                        )
                        val shareReady = fullscreenWebView != null
                        Box(
                            modifier = Modifier
                                .size(GoatLayout.MinTouchTarget)
                                .clip(CircleShape)
                                .clickable(
                                    enabled = shareReady,
                                    role = Role.Button,
                                    onClickLabel = shareLabel,
                                    onClick = {
                                        val webView = fullscreenWebView ?: return@clickable
                                        val w = webView.width
                                        val h = webView.height
                                        if (w <= 0 || h <= 0) return@clickable
                                        haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                        val bitmap = runCatching {
                                            Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).also { bmp ->
                                                val canvas = AndroidCanvas(bmp)
                                                canvas.drawColor(theme.background.toArgb())
                                                webView.draw(canvas)
                                            }
                                        }.getOrNull() ?: return@clickable
                                        scope.launch {
                                            val pngBytes = withContext(Dispatchers.Default) { mermaidPng(bitmap).also { bitmap.recycle() } }
                                            if (pngBytes != null) {
                                                RichContentSharing.shareBytes(
                                                    context = context,
                                                    fileName = "Mermaid diagram.png",
                                                    mimeType = "image/png",
                                                    bytes = pngBytes,
                                                )
                                            }
                                        }
                                    },
                                )
                                .semantics {
                                    contentDescription = shareLabel
                                    role = Role.Button
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Share,
                                contentDescription = null,
                                tint = if (shareReady) colors.foreground else colors.foregroundMuted.copy(alpha = 0.45f),
                                modifier = Modifier.size(FULLSCREEN_SHARE_ICON_SIZE),
                            )
                        }
                        Box(
                            modifier = Modifier
                                .sizeIn(
                                    minWidth = GoatLayout.MinTouchTarget,
                                    minHeight = GoatLayout.MinTouchTarget,
                                )
                                .clip(CircleShape)
                                .clickable(
                                    role = Role.Button,
                                    onClickLabel = doneLabel,
                                    onClick = onDismiss,
                                )
                                .semantics {
                                    role = Role.Button
                                    contentDescription = doneLabel
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            Box(
                                modifier = Modifier
                                    .heightIn(min = GoatLayout.HeaderActionButtonSize)
                                    .clip(CircleShape)
                                    .background(colors.card, CircleShape)
                                    .border(GoatTokens.BorderWidth, colors.border, CircleShape)
                                    .padding(horizontal = 16.dp, vertical = 8.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(
                                    text = doneLabel,
                                    style = GoatType.Pill,
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                    GoatHairline()
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                    ) {
                        MermaidPeleWebView(
                            source = source,
                            theme = theme,
                            isDark = isDark,
                            fullscreen = true,
                            reportedDimensions = reportedDimensions,
                            onDimensionsReported = onDimensionsReported,
                            onError = onError,
                            onWebViewReady = { fullscreenWebView = it },
                        )
                    }
                }
            }
        }
    }
}
