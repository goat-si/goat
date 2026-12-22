package si.goat.mobile.features.mcpapp

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.devtools.mcpapp.GOAT_MCP_APP_RECEIVE_GLOBAL
import si.goat.mobile.features.devtools.mcpapp.LEGACY_MCP_APP_RECEIVE_GLOBAL
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_ANDROID_BRIDGE_NAME
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_MAX_DOWNLOAD_BYTES
import si.goat.mobile.features.devtools.mcpapp.McpAppConfirmCopy
import si.goat.mobile.features.devtools.mcpapp.ResourcesMcpAppStrings
import si.goat.mobile.features.devtools.mcpapp.buildMcpAppOuterDocument
import si.goat.mobile.features.devtools.mcpapp.buildMcpAppReceiveScript
import si.goat.mobile.features.devtools.mcpapp.isAllowedMcpAppExternalUrl
import si.goat.mobile.features.devtools.mcpapp.mcpAppClosedText
import si.goat.mobile.features.devtools.mcpapp.mcpAppNavigatedAwayText
import si.goat.mobile.features.devtools.mcpapp.mcpAppUnableToLoadText
import si.goat.mobile.features.devtools.mcpapp.mcpAppWebViewLabel
import si.goat.mobile.features.devtools.mcpapp.shouldAllowMcpAppNavigation

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpAppWebPolicyTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    private val appUri = "http://127.0.0.1:43123/api/assets/tok/app.html?goat-color-scheme=dark"
    private val frameDomains = listOf(
        "https://embed.trusted.example",
        "https://*.cdn.example",
        "https://charts.example:8443",
    )

    @Test
    fun navigationPolicyAllowsOuterDocumentAndExactMintedAppUrl() {
        assertTrue(shouldAllowMcpAppNavigation("about:blank", appUri, frameDomains))
        assertTrue(shouldAllowMcpAppNavigation("about:blank#section", appUri, frameDomains))
        assertTrue(shouldAllowMcpAppNavigation(appUri, appUri, frameDomains))
        assertTrue(shouldAllowMcpAppNavigation("$appUri#view", appUri, frameDomains))
    }

    @Test
    fun navigationPolicyNormalizesDefaultPortsAndHostCaseForExactAppUrl() {
        val httpsApp = "https://Assets.Example.com/app/index.html?v=1"
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://assets.example.com:443/app/index.html?v=1#hash",
                appUri = httpsApp,
                frameDomains = emptyList(),
            ),
        )
        assertFalse(
            shouldAllowMcpAppNavigation(
                url = "https://assets.example.com:8443/app/index.html?v=1",
                appUri = httpsApp,
                frameDomains = emptyList(),
            ),
        )
    }

    @Test
    fun navigationPolicyAllowsCspHttpsFrameDomainsLikeRnAndroid() {
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://embed.trusted.example/widget",
                appUri = appUri,
                frameDomains = frameDomains,
            ),
        )
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://sub.cdn.example/frame",
                appUri = appUri,
                frameDomains = frameDomains,
            ),
        )
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://deep.sub.cdn.example:443/frame",
                appUri = appUri,
                frameDomains = frameDomains,
            ),
        )
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://charts.example:8443/view",
                appUri = appUri,
                frameDomains = frameDomains,
            ),
        )
        // RN allows CSP-declared https frame domains on Android whatever the WebView reports as the frame
        // (McpAppWebView.tsx:136-140, `isTopFrame === false || platformOs === "android"`).
        assertTrue(
            shouldAllowMcpAppNavigation(
                url = "https://embed.trusted.example/widget",
                appUri = appUri,
                frameDomains = frameDomains,
            ),
        )
    }

    @Test
    fun navigationPolicyBlocksUntrustedSchemesOriginsPortsCredentialsAndDowngrades() {
        val blockedCases = listOf(
            "" to true,
            "about:blank?x=1" to true,
            "about:srcdoc" to false,
            "intent://scan/#Intent;end" to true,
            "file:///etc/passwd" to true,
            "file:///etc/passwd" to false,
            "javascript:alert(1)" to true,
            "javascript:alert(1)" to false,
            "data:text/html,<script>alert(1)</script>" to false,
            "tel:+15551234567" to false,
            "sms:+15551234567" to true,
            "itms-services://?action=download-manifest&url=https://evil.example/app.plist" to true,
            "shortcuts://run-shortcut?name=exfil" to true,
            "https://evil.example/phish" to true,
            "https://evil.example/phish" to false,
            "https://evil-cdn.example/frame" to false,
            "https://.cdn.example/leading-dot" to false,
            "https://cdn.example/apex" to false,
            "https://embed.trusted.example:8443/wrong-port" to false,
            "https://charts.example/default-port-mismatch" to false,
            "https://user:pass@embed.trusted.example/creds" to false,
            "https://@embed.trusted.example/empty-user" to false,
            "http://embed.trusted.example/downgrade" to false,
            "http://evil.example/phish" to true,
            "http://127.0.0.1:43123/api/admin" to true,
            "https://embed.trusted.example/ctrl\u0007" to false,
            "https://embed.trusted.example/newline\n" to false,
        )

        // The second value records how the request was reported; on Android the gate does not depend on it.
        for ((url, _) in blockedCases) {
            assertFalse(
                "Expected block for url=$url",
                shouldAllowMcpAppNavigation(url, appUri, frameDomains),
            )
        }
    }

    @Test
    fun externalUrlAllowlistPermitsOnlyCleanHttpAndHttpsUrls() {
        assertTrue(isAllowedMcpAppExternalUrl("https://example.com/docs?q=1#top"))
        assertTrue(isAllowedMcpAppExternalUrl("http://localhost:3000/callback"))

        val rejected = listOf(
            "",
            " https://example.com",
            "https://example.com ",
            "https://user:pass@example.com/",
            "https://@example.com/",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/plain,hello",
            "intent://scan/#Intent;end",
            "mailto:test@example.com",
            "tel:+15551234567",
            "goat2://settings",
            "/relative/path",
            "http:no-slashes",
            "https://example.com/bad\nline",
        )
        for (url in rejected) {
            assertFalse("Expected external URL rejection for $url", isAllowedMcpAppExternalUrl(url))
        }
    }

    @Test
    fun outerDocumentEscapesAllowAttributeAndScriptBreakoutsInUrlAndSecret() {
        val maliciousUrl = "https://app.example/view?a=</script><script>alert(1)</script>&b=\"quote\""
        val maliciousAllow = "camera \"onload=alert(1)\" & <microphone>"
        val maliciousSecret = "sec</script>\"ret\\1\u2028\u2029"

        val html = buildMcpAppOuterDocument(
            src = maliciousUrl,
            allow = maliciousAllow,
            secret = maliciousSecret,
        )

        assertTrue(html.startsWith("<!doctype html>"))
        assertTrue(html.contains("sandbox=\"allow-scripts allow-forms\""))
        assertTrue(
            html.contains(
                "allow=\"camera &quot;onload=alert(1)&quot; &amp; &lt;microphone&gt;\"",
            ),
        )
        // Only the one legitimate closing </script> tag may exist in the document.
        assertEquals(1, "</script>".toRegex(RegexOption.IGNORE_CASE).findAll(html).count())
        assertTrue(html.contains("\\u003c/script\\u003e"))
        assertTrue(html.contains("\\u2028\\u2029"))
        assertTrue(html.contains("window.$LEGACY_MCP_APP_RECEIVE_GLOBAL=window.$GOAT_MCP_APP_RECEIVE_GLOBAL="))
        assertTrue(html.contains("window.$MCP_APP_ANDROID_BRIDGE_NAME.postMessage("))
        assertTrue(html.contains("navigator.userActivation"))
        assertTrue(html.contains("document.activeElement===frame"))
        assertTrue(html.contains("send({goat2:\"navigated\"})"))
    }

    @Test
    fun receiveScriptSafelyEscapesJsonRpcPayloadAndTargetsBothReceiveGlobals() {
        val payload = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"html\":\"</script><b>ok</b>\"}}"
        val script = buildMcpAppReceiveScript(payload)

        assertTrue(script.contains(GOAT_MCP_APP_RECEIVE_GLOBAL))
        assertTrue(script.contains(LEGACY_MCP_APP_RECEIVE_GLOBAL))
        assertFalse(script.contains("</script>"))
        assertTrue(script.contains("\\u003c/script\\u003e"))
        assertTrue(script.contains("JSON.parse("))
    }

    @Test
    fun confirmCopyAndConstantsMatchRnStrings() {
        val strings = ResourcesMcpAppStrings(ApplicationProvider.getApplicationContext<Context>().resources)
        assertEquals("__goatMcpAppReceive", GOAT_MCP_APP_RECEIVE_GLOBAL)
        assertEquals("__t3McpAppReceive", LEGACY_MCP_APP_RECEIVE_GLOBAL)
        assertEquals(25 * 1024 * 1024, MCP_APP_MAX_DOWNLOAD_BYTES)
        assertEquals("Cancel", strings.cancel())
        assertEquals("Exit full screen", strings.exitFullscreen())
        assertEquals("This app cannot be shown.", strings.unavailable())

        val openLink = McpAppConfirmCopy.openLink("Linear", "https://linear.app", strings)
        assertEquals("Open a link from Linear?", openLink.title)
        assertEquals("https://linear.app", openLink.message)
        assertEquals("Open", openLink.action)
        assertEquals("Cancel", openLink.cancelLabel)

        val sendMessage = McpAppConfirmCopy.sendMessage("Linear", "Create issue", strings)
        assertEquals("Send this message from Linear?", sendMessage.title)
        assertEquals("Create issue", sendMessage.message)
        assertEquals("Send", sendMessage.action)

        val saveFile = McpAppConfirmCopy.saveFile("Linear", listOf("report.csv", "chart.png"), strings)
        assertEquals("Save a file from Linear?", saveFile.title)
        assertEquals("report.csv, chart.png", saveFile.message)
        assertEquals("Save", saveFile.action)

        val toolWithTitle = McpAppConfirmCopy.callTool("Linear", "create_issue", "Create Issue", "{}", strings)
        assertEquals("Allow Linear to run Create Issue?", toolWithTitle.title)
        assertEquals("{}", toolWithTitle.message)
        assertEquals("Allow", toolWithTitle.action)

        val toolWithoutTitle = McpAppConfirmCopy.callTool("Linear", "create_issue", null, "{}", strings)
        assertEquals("Allow Linear to run create_issue?", toolWithoutTitle.title)

        assertEquals("Unable to load the Linear app", mcpAppUnableToLoadText("Linear", strings))
        assertEquals("The Linear app was closed", mcpAppClosedText("Linear", strings))
        assertEquals("The Linear app left its page and was stopped", mcpAppNavigatedAwayText("Linear", strings))
        assertEquals("Linear app", mcpAppWebViewLabel("Linear", strings))
    }
}
