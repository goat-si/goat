package expo.modules.goatthreadfeed

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.os.SystemClock
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/**
 * The one WebView pool for html renders and MCP apps: at most `WebViewLru` caps live views (2, 1 under
 * memory pressure, 0 in the background). Each row keeps its own navigation rule; messages pass through
 * unchanged as `onWebViewMessage` (the secret checks stay in the existing TypeScript).
 */
class FeedWebViewPool(private val context: Context) {
  internal var visible: (String) -> Boolean = { true }
  internal var enabled = true
  private val coordinator = SharedFeedWebViewCoordinator
  private val views = HashMap<String, WebView>()
  private val rows = HashMap<String, FeedRow>()
  private val main = Handler(Looper.getMainLooper())
  private var renderProfileCleared = false
  var onEvicted: ((String) -> Unit)? = null
  var onMessage: ((String, String) -> Unit)? = null
  var onOpenLink: ((String, String) -> Unit)? = null

  val liveRowIds: List<String> get() = views.keys.toList()

  fun suspendViews() {
    enabled = false
    liveRowIds.forEach(::evict)
  }

  /** A live WebView for the row, or null while the pool cannot grant one (or cannot isolate it). */
  fun acquire(row: FeedRow): WebView? {
    val isolation = FeedWebViewIsolation.plan(row.kind, WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE))
    if (isolation == WebViewIsolation.Unavailable) return null
    if (!coordinator.acquire(this, row.id)) return null
    val existing = views[row.id]
    if (existing != null && rows[row.id] == row) return existing
    views.remove(row.id)?.let(::tearDown)
    try {
      val view = create(row, isolation)
      views[row.id] = view
      rows[row.id] = row
      load(row, view)
      return view
    } catch (failure: RuntimeException) {
      remove(row.id)
      throw failure
    }
  }

  fun setPressure(pressure: WebViewPressure) = coordinator.setPressure(pressure)

  fun remove(rowId: String) {
    coordinator.release(this, rowId)
    rows.remove(rowId)
    views.remove(rowId)?.let { tearDown(it) }
  }

  fun evaluate(rowId: String, script: String, completion: (Boolean) -> Unit) {
    val view = views[rowId] ?: return completion(false)
    view.evaluateJavascript(script) { completion(true) }
  }

  internal fun evict(id: String) {
    remove(id)
    onEvicted?.invoke(id)
  }

  private fun tearDown(view: WebView) {
    (view.parent as? android.view.ViewGroup)?.removeView(view)
    view.stopLoading()
    view.removeJavascriptInterface("ReactNativeWebView")
    view.destroy()
  }

  @SuppressLint("SetJavaScriptEnabled", "JavascriptInterface")
  private fun create(row: FeedRow, isolation: WebViewIsolation): WebView {
    val view = WebView(context)
    val rowId = row.id
    // The profile must be set before the view does anything else.
    if (isolation is WebViewIsolation.Profile) isolate(view, isolation.name)
    var lastTouchAt: Long? = null
    view.setOnTouchListener { _, event ->
      if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN) lastTouchAt = SystemClock.uptimeMillis()
      false
    }
    view.setBackgroundColor(Color.TRANSPARENT)
    view.isVerticalScrollBarEnabled = false
    with(view.settings) {
      javaScriptEnabled = true
      allowFileAccess = false
      allowContentAccess = false
      mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
      javaScriptCanOpenWindowsAutomatically = false
      setGeolocationEnabled(false)
      mediaPlaybackRequiresUserGesture = true
      // Html renders turn window.open into an external link after a real touch; MCP apps get no windows.
      setSupportMultipleWindows(row.kind == FeedKind.HTML_RENDER)
    }
    view.addJavascriptInterface(object {
      @JavascriptInterface
      fun postMessage(data: String) { main.post { if (views[rowId] === view) onMessage?.invoke(rowId, data) } }
    }, "ReactNativeWebView")
    // The bridge-secret preload belongs to html renders and is pinned to the render's own origin.
    val preloadOrigin = originOf(row.string("uri"))
    val preload = if (row.kind == FeedKind.HTML_RENDER && preloadOrigin != null) row.string("preloadScript") else null
    if (preload != null && preloadOrigin != null && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      WebViewCompat.addDocumentStartJavaScript(view, preload, setOf(preloadOrigin))
    }
    view.webViewClient = object : WebViewClient() {
      override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
        views[rowId] !== view || !allows(rowId, request.url.toString(), request.isForMainFrame)

      override fun onPageStarted(view: WebView, url: String?, favicon: android.graphics.Bitmap?) {
        if (views[rowId] !== view) return
        if (preload != null && !WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
          view.evaluateJavascript(preload, null)
        }
      }

      override fun onPageFinished(view: WebView, url: String?) {
        if (views[rowId] !== view) return
        rows[rowId]?.string("themeScript")?.let { view.evaluateJavascript(it, null) }
      }

      override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
        if (views[rowId] === view) evict(rowId)
        return true
      }
    }
    view.webChromeClient = object : WebChromeClient() {
      override fun onCreateWindow(view: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: Message?): Boolean {
        if (views[rowId] !== view) return false
        val touched = lastTouchAt ?: return false
        val href = view.hitTestResult.extra
        if (rows[rowId]?.kind == FeedKind.HTML_RENDER && SystemClock.uptimeMillis() - touched <= 1500 &&
          href != null && feedIsHttpUrl(href)) {
          onOpenLink?.invoke(rowId, href)
        }
        return false
      }
    }
    return view
  }

  /**
   * Moves the view into the renders' own profile: no app cookies, storage or cache reach a render, and
   * renders start empty once per feed (like the RN incognito view) without touching the app's jar.
   */
  private fun isolate(view: WebView, name: String) {
    WebViewCompat.setProfile(view, name)
    val profile = ProfileStore.getInstance().getOrCreateProfile(name)
    if (!renderProfileCleared) {
      renderProfileCleared = true
      profile.cookieManager.removeAllCookies(null)
      profile.webStorage.deleteAllData()
    }
    profile.cookieManager.setAcceptThirdPartyCookies(view, false)
    view.settings.cacheMode = WebSettings.LOAD_NO_CACHE
  }

  /** The render's http(s) origin, or null (no document-start script without a known origin). */
  private fun originOf(uri: String?): String? {
    val parsed = uri?.let { Uri.parse(it) } ?: return null
    val scheme = parsed.scheme?.lowercase() ?: return null
    val host = parsed.host ?: return null
    if (scheme != "http" && scheme != "https" || host.isEmpty()) return null
    val port = if (parsed.port == -1) "" else ":" + parsed.port
    return scheme + "://" + host + port
  }

  private fun allows(rowId: String, url: String, mainFrame: Boolean): Boolean {
    val row = rows[rowId] ?: return false
    return if (row.kind == FeedKind.HTML_RENDER) {
      FeedNavigationPolicy.htmlRenderAllows(url, row.string("uri") ?: "")
    } else {
      val domains = row.fields["frameDomains"]?.array?.mapNotNull { it.string } ?: emptyList()
      FeedNavigationPolicy.mcpAppAllows(url, mainFrame, row.string("appUri") ?: "", domains, "android")
    }
  }

  private fun load(row: FeedRow, view: WebView) {
    when (row.kind) {
      FeedKind.HTML_RENDER -> row.string("uri")?.let { view.loadUrl(it) }
      FeedKind.MCP_APP -> row.string("document")?.let { view.loadDataWithBaseURL(null, it, "text/html", "utf-8", null) }
      else -> Unit
    }
  }
}
