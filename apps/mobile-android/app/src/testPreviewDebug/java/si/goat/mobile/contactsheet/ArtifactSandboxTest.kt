package si.goat.mobile.contactsheet

import android.net.Uri
import android.webkit.WebResourceRequest
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.ui.features.library.artifactSandboxDocument
import si.goat.mobile.ui.features.library.newArtifactWebView

/** RN features/threads/LiveVisualWebView.tsx:38-52. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ArtifactSandboxTest {
    @Test fun untrustedMarkupCannotEscapeTheSandboxAttribute() {
        val document = artifactSandboxDocument("html", "</iframe><script>window.top.location='https://example.com'</script>")
        assertTrue(document.contains("sandbox='allow-scripts'"))
        assertFalse(document.contains("allow-same-origin"))
        assertTrue(document.contains("default-src"))
        assertTrue(document.contains("form-action"))
        assertFalse(document.contains("</iframe><script>"))
        assertTrue(document.contains("&lt;/iframe&gt;&lt;script&gt;"))
    }
    @Test fun webViewBlocksNavigationAndNetworkResources() {
        val web = newArtifactWebView(ApplicationProvider.getApplicationContext())
        try {
            assertFalse(web.settings.allowFileAccess)
            assertFalse(web.settings.allowContentAccess)
            assertTrue(web.settings.blockNetworkLoads)
            val request = object : WebResourceRequest {
                override fun getUrl() = Uri.parse("https://example.com/private")
                override fun isForMainFrame() = false
                override fun isRedirect() = false
                override fun hasGesture() = false
                override fun getMethod() = "GET"
                override fun getRequestHeaders() = emptyMap<String, String>()
            }
            assertTrue(web.webViewClient.shouldOverrideUrlLoading(web, request))
            assertNotNull(web.webViewClient.shouldInterceptRequest(web, request))
        } finally { web.destroy() }
    }

}
