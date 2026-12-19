package si.goat.mobile.ui.features.library

import android.annotation.SuppressLint
import android.text.Html
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import java.io.ByteArrayInputStream

/** RN features/artifacts/ArtifactsBrowser.tsx:712-720; features/threads/LiveVisualWebView.tsx:38-52. */
internal fun artifactSandboxDocument(kind: String, text: String): String {
    val document = if (kind == "svg") "<!doctype html><html><body style='margin:0;display:flex;justify-content:center'>$text</body></html>" else text
    val csp = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src blob: data:; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';"
    val isolated = "<meta http-equiv=\"Content-Security-Policy\" content=\"$csp\">$document"
    return "<!doctype html><html><body style='margin:0'><iframe sandbox='allow-scripts' style='border:0;width:100%;min-height:300px' srcdoc=\"${Html.escapeHtml(isolated)}\"></iframe></body></html>"
}

/** RN features/threads/LiveVisualWebView.tsx:1575-1606. */
@SuppressLint("SetJavaScriptEnabled")
internal fun newArtifactWebView(context: android.content.Context): WebView = WebView(context).apply {
    settings.javaScriptEnabled = true
    settings.allowFileAccess = false
    settings.allowContentAccess = false
    settings.allowFileAccessFromFileURLs = false
    settings.allowUniversalAccessFromFileURLs = false
    settings.javaScriptCanOpenWindowsAutomatically = false
    settings.setSupportMultipleWindows(false)
    settings.blockNetworkLoads = true
    settings.domStorageEnabled = false
    webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean = true
        override fun shouldInterceptRequest(view: WebView?, request: WebResourceRequest?): WebResourceResponse? {
            val scheme = request?.url?.scheme
            return if (scheme == "data" || scheme == "blob" || scheme == "about") null
            else WebResourceResponse("text/plain", "UTF-8", ByteArrayInputStream(ByteArray(0)))
        }
    }
}

/** RN features/artifacts/ArtifactsBrowser.tsx:712-720. */
@Composable
fun ArtifactHtml(kind: String, text: String) {
    val outer = artifactSandboxDocument(kind, text)
    AndroidView(modifier = Modifier.fillMaxWidth().heightIn(min = 300.dp), factory = ::newArtifactWebView,
        update = { it.loadDataWithBaseURL("about:blank", outer, "text/html", "UTF-8", null) }, onRelease = { it.destroy() })
}
