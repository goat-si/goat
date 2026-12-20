package si.goat.mobile.features.devtools.mcpapp

import android.annotation.SuppressLint
import android.graphics.Color
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.JsPromptResult
import android.webkit.JsResult
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.atomic.AtomicBoolean
import si.goat.mobile.R
import si.goat.mobile.core.media.McpAppDocument

/**
 * Thread-safe bridge from [si.goat.mobile.core.media.McpAppBridge.postToApp] into the attached WebView's
 * outer page receive global (`__goatMcpAppReceive` / `__t3McpAppReceive`).
 */
internal class McpAppWebViewController {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var webView: WebView? = null
    private var pageReady = false
    private var paused = false
    private val pendingScripts = ArrayDeque<String>()

    /** Views whose renderer died: released with destroy() alone, since a dead renderer takes no other calls. */
    private val goneRendererViews = java.util.Collections.newSetFromMap(java.util.WeakHashMap<WebView, Boolean>())

    fun attach(view: WebView) {
        val shouldPause = synchronized(lock) {
            webView = view
            pageReady = false
            paused
        }
        if (shouldPause) {
            onMainThread {
                val stillActive = synchronized(lock) {
                    webView === view && paused && view !in goneRendererViews
                }
                if (stillActive) runCatching { view.onPause() }
            }
        }
    }

    fun pause() {
        val target = synchronized(lock) {
            paused = true
            webView?.takeUnless { it in goneRendererViews }
        } ?: return
        onMainThread {
            val stillAttached = synchronized(lock) {
                webView === target && paused && target !in goneRendererViews
            }
            if (stillAttached) runCatching { target.onPause() }
        }
    }

    fun resume() {
        val target = synchronized(lock) {
            paused = false
            webView?.takeUnless { it in goneRendererViews }
        } ?: return
        onMainThread {
            val stillAttached = synchronized(lock) {
                webView === target && !paused && target !in goneRendererViews
            }
            if (stillAttached) runCatching { target.onResume() }
        }
    }

    fun markPageReady() {
        val (view, queued) = synchronized(lock) {
            pageReady = true
            val scripts = pendingScripts.toList()
            pendingScripts.clear()
            webView to scripts
        }
        if (view != null && queued.isNotEmpty()) {
            mainHandler.post {
                queued.forEach { script ->
                    runCatching { view.evaluateJavascript(script, null) }
                }
            }
        }
    }

    /** The renderer of [view] died: stop routing scripts to it and remember to destroy it when it is released. */
    fun detachGoneRenderer(view: WebView) {
        synchronized(lock) {
            if (webView === view) {
                webView = null
                pageReady = false
                pendingScripts.clear()
            }
            goneRendererViews.add(view)
        }
    }

    fun release() {
        val view = synchronized(lock) {
            val current = webView
            webView = null
            pageReady = false
            pendingScripts.clear()
            current
        } ?: return
        destroyWebView(view)
    }

    fun releaseView(view: WebView) {
        val release = synchronized(lock) {
            if (goneRendererViews.remove(view)) {
                ReleaseKind.GONE_RENDERER
            } else if (webView === view) {
                webView = null
                pageReady = false
                pendingScripts.clear()
                ReleaseKind.LIVE
            } else {
                null
            }
        }
        when (release) {
            ReleaseKind.LIVE -> destroyWebView(view)
            ReleaseKind.GONE_RENDERER -> onMainThread { runCatching { view.destroy() } }
            null -> Unit
        }
    }

    private enum class ReleaseKind { LIVE, GONE_RENDERER }

    private fun onMainThread(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) block() else mainHandler.post { block() }
    }

    private fun destroyWebView(view: WebView) {
        val teardown = {
            runCatching {
                view.onPause()
                view.removeJavascriptInterface(MCP_APP_ANDROID_BRIDGE_NAME)
                view.stopLoading()
                view.loadUrl("about:blank")
                view.clearHistory()
                view.destroy()
            }
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            teardown()
        } else {
            mainHandler.post { teardown() }
        }
    }

    fun postToApp(message: String) {
        val script = buildMcpAppReceiveScript(message)
        val target = synchronized(lock) {
            val view = webView
            if (view == null || !pageReady) {
                if (pendingScripts.size < MAX_QUEUED_MESSAGES) {
                    pendingScripts.addLast(script)
                }
                null
            } else {
                view
            }
        }
        if (target != null) {
            mainHandler.post {
                val stillAttached = synchronized(lock) { webView === target }
                if (stillAttached) {
                    runCatching { target.evaluateJavascript(script, null) }
                }
            }
        }
    }

    private companion object {
        const val MAX_QUEUED_MESSAGES = 64
    }
}

private class McpAppJsRelay(
    private val expectedSecret: String,
    private val onEvent: (McpAppRelayEvent) -> Unit,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val active = AtomicBoolean(true)

    fun deactivate() {
        active.set(false)
    }

    @JavascriptInterface
    fun postMessage(payload: String?) {
        if (!active.get()) return
        val event = parseMcpAppRelayMessage(payload, expectedSecret) ?: return
        mainHandler.post {
            if (active.get()) {
                onEvent(event)
            }
        }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
internal fun McpAppWebViewHost(
    document: McpAppDocument,
    secret: String,
    frameDomains: List<String>,
    controller: McpAppWebViewController,
    onRelayEvent: (McpAppRelayEvent) -> Unit,
    onPageLoaded: () -> Unit,
    onLoadError: () -> Unit,
    onRenderProcessGone: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val latestOnRelayEvent = rememberUpdatedState(onRelayEvent)
    val latestOnPageLoaded = rememberUpdatedState(onPageLoaded)
    val latestOnLoadError = rememberUpdatedState(onLoadError)
    val latestOnRenderProcessGone = rememberUpdatedState(onRenderProcessGone)

    val outerHtml = remember(document.frameUrl, document.allow, secret) {
        buildMcpAppOuterDocument(
            src = document.frameUrl,
            allow = document.allow,
            secret = secret,
        )
    }
    val relay = remember(secret) {
        McpAppJsRelay(
            expectedSecret = secret,
            onEvent = { event -> latestOnRelayEvent.value(event) },
        )
    }

    DisposableEffect(relay) {
        onDispose { relay.deactivate() }
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, controller) {
        if (!lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
            controller.pause()
        }
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_PAUSE, Lifecycle.Event.ON_STOP -> controller.pause()
                Lifecycle.Event.ON_RESUME -> controller.resume()
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    AndroidView(
        modifier = modifier.fillMaxSize(),
        factory = { context ->
            WebView(context).apply {
                layoutParams = ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                )
                setBackgroundColor(Color.TRANSPARENT)
                isNestedScrollingEnabled = true
                val defaultTitle = context.getString(R.string.mcp_app_default_title)
                val serverName = McpAppStateMachine.serverLabel(document.server, defaultTitle)
                contentDescription = context.getString(R.string.mcp_app_webview_label, serverName)
                configureHardenedWebSettings(settings)
                addJavascriptInterface(relay, MCP_APP_ANDROID_BRIDGE_NAME)
                webChromeClient = object : WebChromeClient() {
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
                webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(
                        view: WebView?,
                        request: WebResourceRequest?,
                    ): Boolean {
                        val url = request?.url?.toString().orEmpty()
                        return !shouldAllowMcpAppNavigation(
                            url = url,
                            appUri = document.frameUrl,
                            frameDomains = frameDomains,
                        )
                    }

                    override fun shouldInterceptRequest(
                        view: WebView?,
                        request: WebResourceRequest?,
                    ): WebResourceResponse? {
                        val url = request?.url?.toString().orEmpty()
                        if (url.isNotEmpty() && !shouldAllowMcpAppNavigation(url, document.frameUrl, frameDomains)) {
                            return WebResourceResponse(
                                "text/plain",
                                "utf-8",
                                403,
                                "Forbidden",
                                mapOf("X-Content-Type-Options" to "nosniff"),
                                java.io.ByteArrayInputStream(ByteArray(0)),
                            )
                        }
                        return super.shouldInterceptRequest(view, request)
                    }

                    override fun onPageFinished(view: WebView?, url: String?) {
                        controller.markPageReady()
                        latestOnPageLoaded.value()
                    }

                    override fun onReceivedError(
                        view: WebView?,
                        request: WebResourceRequest?,
                        error: WebResourceError?,
                    ) {
                        if (isDocumentFailureRequest(request, document.frameUrl)) {
                            latestOnLoadError.value()
                        }
                    }

                    override fun onReceivedHttpError(
                        view: WebView?,
                        request: WebResourceRequest?,
                        errorResponse: WebResourceResponse?,
                    ) {
                        val status = errorResponse?.statusCode ?: 0
                        if (status >= 400 && isDocumentFailureRequest(request, document.frameUrl)) {
                            latestOnLoadError.value()
                        }
                    }

                    override fun onRenderProcessGone(
                        view: WebView?,
                        detail: RenderProcessGoneDetail?,
                    ): Boolean {
                        relay.deactivate()
                        if (view != null) {
                            controller.detachGoneRenderer(view)
                        }
                        latestOnRenderProcessGone.value()
                        return true
                    }
                }
                controller.attach(this)
                if (!isAllowedMcpAppExternalUrl(document.frameUrl)) {
                    latestOnLoadError.value()
                } else {
                    loadDataWithBaseURL("about:blank", outerHtml, "text/html", "utf-8", null)
                }
            }
        },
        onRelease = { view ->
            relay.deactivate()
            controller.releaseView(view)
        },
    )
}

private fun isDocumentFailureRequest(
    request: WebResourceRequest?,
    frameUrl: String,
): Boolean {
    if (request == null) return true
    if (request.isForMainFrame) return true
    val requestUrl = request.url?.toString() ?: return false
    return isSameMcpAppHttpUrlIgnoringFragment(requestUrl, frameUrl)
}

@SuppressLint("SetJavaScriptEnabled")
@Suppress("DEPRECATION")
private fun configureHardenedWebSettings(settings: WebSettings) {
    settings.javaScriptEnabled = true
    settings.domStorageEnabled = false
    settings.allowFileAccess = false
    settings.allowContentAccess = false
    settings.allowFileAccessFromFileURLs = false
    settings.allowUniversalAccessFromFileURLs = false
    settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
    settings.javaScriptCanOpenWindowsAutomatically = false
    settings.setSupportMultipleWindows(false)
    settings.setGeolocationEnabled(false)
    settings.mediaPlaybackRequiresUserGesture = true
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        settings.safeBrowsingEnabled = true
    }
}
