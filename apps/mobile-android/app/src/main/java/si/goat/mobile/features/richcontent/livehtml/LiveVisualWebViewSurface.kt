package si.goat.mobile.features.richcontent.livehtml

import si.goat.mobile.designsystem.components.leaveAfterRendererLoss
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.richcontent.LocalRichContentScope
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.graphics.Color as AndroidColor
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.io.ByteArrayInputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.math.abs
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentRequest
import si.goat.mobile.features.richcontent.Wave2LiveHtmlRenderMode
import si.goat.mobile.features.richcontent.Wave2LiveHtmlSurface
import si.goat.mobile.features.richcontent.Wave2NavigationDecision
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage

/**
 * Resolves the opaque Android backing color for a live-HTML WebView surface so Chromium's
 * compositor never flashes blinding white in Dark mode during initial mount, scroll recycle,
 * crash recovery, or expand/collapse transitions.
 */
internal fun resolveLiveVisualSurfaceBackgroundColor(
    colors: GoatColorTokens,
    fullscreen: Boolean,
): Int = (if (fullscreen) colors.screen else colors.card).toArgb()

/** Updates [webView]'s backing canvas color in-place without triggering a reload. */
internal fun applyLiveVisualWebViewBackground(
    webView: WebView,
    backgroundColorArgb: Int,
) {
    if (webView is LiveVisualPlatformWebView) {
        if (webView.appliedBackgroundColorArgb == backgroundColorArgb) return
        webView.appliedBackgroundColorArgb = backgroundColorArgb
    }
    webView.setBackgroundColor(backgroundColorArgb)
}

@SuppressLint("SetJavaScriptEnabled")
internal fun configureLiveVisualWebViewSettings(
    webView: WebView,
    fullscreen: Boolean,
    overflowX: Boolean = false,
    backgroundColorArgb: Int = AndroidColor.TRANSPARENT,
) {
    webView.settings.apply {
        javaScriptEnabled = true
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
        blockNetworkLoads = true
    }
    runCatching {
        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(false)
        cookieManager.setAcceptThirdPartyCookies(webView, false)
    }
    applyLiveVisualWebViewBackground(webView, backgroundColorArgb)
    webView.overScrollMode = if (fullscreen) View.OVER_SCROLL_ALWAYS else View.OVER_SCROLL_NEVER
    webView.isVerticalScrollBarEnabled = fullscreen
    webView.isHorizontalScrollBarEnabled = fullscreen || overflowX
}

internal fun openExternalHttpLink(context: Context, url: String): Boolean {
    if (!isAllowedExternalHttpUrl(url) || isWebLinkNeverFromAMessage(url)) return false
    return runCatching {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).apply {
            addCategory(Intent.CATEGORY_BROWSABLE)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(intent)
        true
    }.getOrDefault(false)
}

/**
 * Custom [WebView] enforcing inline vertical scroll lock (so the parent chat feed scrolls) while
 * allowing horizontal drags for overflowing tables/charts, fullscreen scrolling, and native touch
 * recency tracking for `goat/open-link` and `goat/follow-up`.
 */
@SuppressLint("ViewConstructor")
private class LiveVisualPlatformWebView(
    context: Context,
    var fullscreenMode: Boolean,
) : WebView(context) {
    var overflowX: Boolean = false
    var lastTouchEndAtMs: Long = 0L
    var appliedBackgroundColorArgb: Int? = null

    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private var downX = 0f
    private var downY = 0f

    override fun scrollTo(x: Int, y: Int) {
        if (!fullscreenMode) {
            super.scrollTo(x, 0)
        } else {
            super.scrollTo(x, y)
        }
    }

    override fun overScrollBy(
        deltaX: Int,
        deltaY: Int,
        scrollX: Int,
        scrollY: Int,
        scrollRangeX: Int,
        scrollRangeY: Int,
        maxOverScrollX: Int,
        maxOverScrollY: Int,
        isTouchEvent: Boolean,
    ): Boolean {
        val clampedDeltaY = if (fullscreenMode) deltaY else 0
        val clampedMaxOverScrollY = if (fullscreenMode) maxOverScrollY else 0
        return super.overScrollBy(
            deltaX,
            clampedDeltaY,
            scrollX,
            if (fullscreenMode) scrollY else 0,
            scrollRangeX,
            if (fullscreenMode) scrollRangeY else 0,
            maxOverScrollX,
            clampedMaxOverScrollY,
            isTouchEvent,
        )
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_UP) {
            lastTouchEndAtMs = System.currentTimeMillis()
        }
        return super.dispatchTouchEvent(ev)
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
                if (fullscreenMode) {
                    parent?.requestDisallowInterceptTouchEvent(true)
                }
            }

            MotionEvent.ACTION_MOVE -> {
                if (fullscreenMode) {
                    parent?.requestDisallowInterceptTouchEvent(true)
                } else {
                    val dx = abs(event.x - downX)
                    val dy = abs(event.y - downY)
                    if (overflowX && dx > touchSlop && dx > dy) {
                        parent?.requestDisallowInterceptTouchEvent(true)
                    } else if (dy > touchSlop && dy >= dx) {
                        parent?.requestDisallowInterceptTouchEvent(false)
                    }
                }
            }

            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_CANCEL,
            -> {
                if (!fullscreenMode) {
                    parent?.requestDisallowInterceptTouchEvent(false)
                }
            }
        }
        return super.onTouchEvent(event)
    }
}

private class LiveVisualJsBridge(
    private val mainHandler: Handler,
    private val onRawMessage: (String) -> Unit,
) {
    @JavascriptInterface
    fun postMessage(raw: String) {
        mainHandler.post { onRawMessage(raw) }
    }
}

/**
 * The sandboxed WebView. With [document], [html] is finished and loaded once: a page of its own as written, or an SVG, which
 * runs no scripts. Otherwise it is patched into GOAT's shell, also while it is still being written.
 */
@Composable
internal fun LiveVisualWebViewSurface(
    html: String,
    isFinal: Boolean,
    title: String,
    theme: MobileHtmlRenderTheme,
    fullscreen: Boolean,
    compact: Boolean,
    visible: Boolean,
    surface: Wave2LiveHtmlSurface = Wave2LiveHtmlSurface.INLINE_FRAGMENT,
    document: Wave2LiveHtmlRenderMode? = null,
    onReady: ((Int) -> Unit)? = null,
    onHeightChange: ((Int, Boolean) -> Unit)? = null,
    onError: ((LiveVisualRuntimeError) -> Unit)? = null,
    onFollowUp: ((String, String?) -> Unit)? = null,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    // A page that sets no background expects a browser's white one. It stays hidden until it is ready, so nothing flashes.
    val surfaceBackgroundArgb = if (document == Wave2LiveHtmlRenderMode.LIVE_HTML) AndroidColor.WHITE else resolveLiveVisualSurfaceBackgroundColor(colors, fullscreen = fullscreen)
    val scope = rememberCoroutineScope()
    val mainHandler = remember { Handler(Looper.getMainLooper()) }

    val latestOnReady by rememberUpdatedState(onReady)
    val latestOnHeightChange by rememberUpdatedState(onHeightChange)
    val latestOnError by rememberUpdatedState(onError)
    val latestOnFollowUp by rememberUpdatedState(onFollowUp)
    val latestTheme by rememberUpdatedState(theme)
    val latestScope by rememberUpdatedState(LocalRichContentScope.current)
    fun openVisualLink(url: String) {
        if (!isAllowedExternalHttpUrl(url) || latestScope?.onOpenWebLink?.invoke(url) == true) return
        if (!openExternalHttpLink(context, url)) RichContentWebLinks.sayNotOpened(context)
    }

    var generation by remember { mutableIntStateOf(0) }
    val bridgeSecret = remember { generateBridgeSecret() }
    // No script can bring a new theme into an SVG, so it is loaded again.
    val initialTheme = remember(generation, theme.takeIf { document == Wave2LiveHtmlRenderMode.SVG }) { createGoatVizThemePayload(latestTheme) }
    val themeScript = remember(theme) { RustWave2RichContentAdapter.liveVisualThemeScriptOrNull(createGoatVizThemePayload(theme)).orEmpty() }
    val visibilityScript = remember(visible) { RustWave2RichContentAdapter.liveVisualVisibilityScriptOrNull(visible).orEmpty() }
    val latestThemeScript by rememberUpdatedState(themeScript)
    val latestVisibilityScript by rememberUpdatedState(visibilityScript)

    var ready by remember(initialTheme) { mutableStateOf(false) }
    var overflowX by remember(initialTheme) { mutableStateOf(false) }
    // The renderer ended too often. The page stays away, and the caller shows why.
    var isStopped by remember { mutableStateOf(false) }
    val webViewHolder = remember { arrayOfNulls<LiveVisualPlatformWebView>(1) }
    val webViewPaused = remember { booleanArrayOf(false) }
    val lifecycleOwner = LocalLifecycleOwner.current
    var lifecycleResumed by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }

    fun syncWebViewActive(active: Boolean) {
        val view = webViewHolder[0] ?: return
        if (!active && !webViewPaused[0]) {
            webViewPaused[0] = true
            runCatching { view.onPause() }
        } else if (active && webViewPaused[0]) {
            webViewPaused[0] = false
            runCatching { view.onResume() }
        }
    }

    val latestVisible by rememberUpdatedState(visible)
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> {
                    lifecycleResumed = false
                    syncWebViewActive(false)
                }
                Lifecycle.Event.ON_RESUME -> {
                    lifecycleResumed = true
                    syncWebViewActive(latestVisible)
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val patchController = remember(scope, context, surface) {
        LiveVisualPatchController(
            scope = scope,
            processTerminatedMessage = context.getString(R.string.rich_live_visual_process_terminated),
            surface = surface,
            onEvaluateScript = { script ->
                webViewHolder[0]?.evaluateJavascript(script, null)
            },
        )
    }

    val shellHtml = remember(bridgeSecret, initialTheme, fullscreen, compact, document, generation) {
        if (document != null) return@remember null
        RustWave2RichContentAdapter.buildLiveHtmlDocument(
            fragment = "",
            request = Wave2LiveHtmlDocumentRequest(
                surface = Wave2LiveHtmlSurface.STREAM_SHELL,
                theme = initialTheme,
                bridgeNonce = bridgeSecret,
                fullscreen = fullscreen,
                compact = compact,
            ),
        ).htmlOrNull
    }

    LaunchedEffect(patchController, html, isFinal) {
        patchController.updateContent(html = html, isFinal = isFinal)
    }

    LaunchedEffect(patchController, themeScript) {
        patchController.updateThemeScript(themeScript)
    }

    LaunchedEffect(patchController, visibilityScript) {
        patchController.updateVisibilityScript(visibilityScript)
    }

    LaunchedEffect(visible, lifecycleResumed, generation) {
        syncWebViewActive(visible && lifecycleResumed)
    }

    DisposableEffect(patchController) {
        onDispose {
            patchController.dispose()
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        if (!isStopped) key(generation, initialTheme) {
            val pendingRevealCancelled = remember(generation) { booleanArrayOf(false) }
            val localWebViewHolder = remember(generation) { arrayOfNulls<LiveVisualPlatformWebView>(1) }

            DisposableEffect(generation) {
                onDispose {
                    pendingRevealCancelled[0] = true
                    // A page that lost its renderer is already destroyed and no longer held.
                    val existing = localWebViewHolder[0]
                    localWebViewHolder[0] = null
                    if (existing != null && webViewHolder[0] === existing) {
                        webViewHolder[0] = null
                        webViewPaused[0] = false
                    }
                    if (existing != null) {
                        runCatching {
                            existing.onPause()
                            existing.removeJavascriptInterface(LIVE_VISUAL_ANDROID_BRIDGE_NAME)
                            existing.stopLoading()
                            existing.loadUrl(LIVE_VISUAL_BASE_URL)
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
                    .alpha(if (ready) 1f else 0f)
                    .semantics { contentDescription = title },
                factory = { viewContext ->
                    val webView = LiveVisualPlatformWebView(viewContext, fullscreenMode = fullscreen)
                    webView.contentDescription = title
                    // Keep the native surface hidden and painted to the exact theme canvas before first frame
                    // so Chromium's initial backing store never flashes white on Dark themes.
                    webView.alpha = 0f
                    configureLiveVisualWebViewSettings(
                        webView = webView,
                        fullscreen = fullscreen,
                        overflowX = false,
                        backgroundColorArgb = surfaceBackgroundArgb,
                    )

                    fun scheduleDoubleFrameReveal() {
                        if (ready || pendingRevealCancelled[0]) return
                        webView.postOnAnimation {
                            if (pendingRevealCancelled[0]) return@postOnAnimation
                            webView.postOnAnimation {
                                if (!pendingRevealCancelled[0]) {
                                    webView.alpha = 1f
                                    ready = true
                                }
                            }
                        }
                    }

                    val defaultErrorMessage = viewContext.getString(R.string.rich_live_visual_render_error)
                    val bridge = LiveVisualJsBridge(mainHandler) { raw ->
                        if (pendingRevealCancelled[0]) return@LiveVisualJsBridge
                        val message = parseLiveVisualBridgeMessage(raw, bridgeSecret, defaultErrorMessage)
                            ?: return@LiveVisualJsBridge
                        when (message) {
                            is LiveVisualBridgeMessage.Ready -> {
                                scheduleDoubleFrameReveal()
                                latestOnReady?.invoke(message.height)
                            }

                            is LiveVisualBridgeMessage.Size -> {
                                scheduleDoubleFrameReveal()
                                latestOnHeightChange?.invoke(message.height, message.isFinal)
                            }

                            is LiveVisualBridgeMessage.Overflow -> {
                                overflowX = message.x
                                webView.overflowX = message.x
                                webView.isHorizontalScrollBarEnabled = fullscreen || message.x
                            }

                            is LiveVisualBridgeMessage.Error -> {
                                latestOnError?.invoke(
                                    LiveVisualRuntimeError(
                                        kind = message.kind,
                                        message = message.message,
                                        line = message.line,
                                    ),
                                )
                            }

                            is LiveVisualBridgeMessage.OpenLink -> {
                                if (isRecentNativeTouch(webView.lastTouchEndAtMs)) {
                                    openVisualLink(message.href)
                                }
                            }

                            is LiveVisualBridgeMessage.FollowUp -> {
                                if (isRecentNativeTouch(webView.lastTouchEndAtMs)) {
                                    latestOnFollowUp?.invoke(message.prompt, message.title)
                                }
                            }
                        }
                    }
                    webView.addJavascriptInterface(bridge, LIVE_VISUAL_ANDROID_BRIDGE_NAME)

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
                        ): Boolean {
                            val extraUrl = view.hitTestResult.extra
                            if (isUserGesture &&
                                isRecentNativeTouch(webView.lastTouchEndAtMs) &&
                                extraUrl != null &&
                                isAllowedExternalHttpUrl(extraUrl)
                            ) {
                                openVisualLink(extraUrl)
                            }
                            return false
                        }
                    }

                    webView.webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(
                            view: WebView,
                            request: WebResourceRequest,
                        ): Boolean {
                            val targetUrl = request.url?.toString().orEmpty()
                            val userActivated = request.hasGesture() && isRecentNativeTouch(webView.lastTouchEndAtMs)
                            return when (
                                val decision = evaluateLiveVisualNavigationDecision(
                                    url = targetUrl,
                                    isMainFrame = request.isForMainFrame,
                                    isUserLinkActivated = userActivated,
                                )
                            ) {
                                // Only a refresh brings a page to about:blank, and that would leave it empty.
                                Wave2NavigationDecision.Allow -> document != null && request.isForMainFrame
                                is Wave2NavigationDecision.OpenExternal -> {
                                    openVisualLink(decision.url)
                                    true
                                }
                                Wave2NavigationDecision.Block -> true
                            }
                        }

                        override fun shouldInterceptRequest(
                            view: WebView,
                            request: WebResourceRequest,
                        ): WebResourceResponse? {
                            val targetUrl = request.url?.toString().orEmpty()
                            if (isBlockedSandboxEgressUrl(targetUrl)) {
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

                        override fun onPageFinished(view: WebView, url: String?) {
                            if (document != null) {
                                scheduleDoubleFrameReveal()
                                return
                            }
                            patchController.onShellLoaded(
                                themeScript = latestThemeScript,
                                visibilityScript = latestVisibilityScript,
                            )
                        }

                        override fun onRenderProcessGone(
                            view: WebView,
                            detail: RenderProcessGoneDetail,
                        ): Boolean {
                            if (localWebViewHolder[0] !== view) return true
                            pendingRevealCancelled[0] = true
                            localWebViewHolder[0] = null
                            if (webViewHolder[0] === view) {
                                webViewHolder[0] = null
                                webViewPaused[0] = false
                            }
                            view.leaveAfterRendererLoss()
                            ready = false
                            overflowX = false
                            val fatalError = patchController.onRenderProcessGone()
                            if (fatalError != null) {
                                isStopped = true
                                latestOnError?.invoke(fatalError)
                            } else {
                                generation = patchController.generation
                            }
                            return true
                        }
                    }

                    localWebViewHolder[0] = webView
                    webViewHolder[0] = webView
                    val shouldPause = !latestVisible || !lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
                    webViewPaused[0] = shouldPause
                    if (shouldPause) {
                        runCatching { webView.onPause() }
                    }
                    // Without a document of the Rust core nothing is shown. It is the only one that is sanitized and locked down.
                    fun load(source: String?) {
                        if (source != null) {
                            webView.loadDataWithBaseURL(LIVE_VISUAL_BASE_URL, source, "text/html", "utf-8", null)
                        } else {
                            mainHandler.post {
                                isStopped = true
                                latestOnError?.invoke(LiveVisualRuntimeError(LiveVisualErrorKind.RUNTIME, defaultErrorMessage))
                            }
                        }
                    }
                    if (document != null) {
                        scope.launch {
                            // A page can be 1 MiB, too much to go through on the main thread.
                            val source = withContext(Dispatchers.Default) {
                                RustWave2RichContentAdapter.buildLiveHtmlDocument(
                                    fragment = html,
                                    request = Wave2LiveHtmlDocumentRequest(
                                        surface = Wave2LiveHtmlSurface.ARTIFACT_DOCUMENT,
                                        mode = document,
                                        theme = initialTheme,
                                        bridgeNonce = bridgeSecret,
                                        fullscreen = fullscreen,
                                    ),
                                ).htmlOrNull
                            }
                            if (!pendingRevealCancelled[0]) load(source)
                        }
                    } else {
                        load(shellHtml)
                    }
                    webView
                },
                update = update@{ view ->
                    // Can run once more for a page that has just lost its renderer.
                    if (localWebViewHolder[0] !== view) return@update
                    view.fullscreenMode = fullscreen
                    view.overflowX = overflowX
                    view.isHorizontalScrollBarEnabled = fullscreen || overflowX
                    applyLiveVisualWebViewBackground(view, surfaceBackgroundArgb)
                    view.alpha = if (ready) 1f else 0f
                },
            )
        }

        if (!ready && !isStopped) {
            Box(
                modifier = Modifier.fillMaxSize(),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(24.dp),
                    strokeWidth = 2.dp,
                    color = GoatTheme.colors.foregroundMuted,
                )
            }
        }
    }
}
