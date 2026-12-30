package si.goat.mobile.features.richcontent.livehtml

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentRequest
import si.goat.mobile.features.richcontent.Wave2LiveHtmlSurface
import si.goat.mobile.features.richcontent.Wave2NavigationDecision
import si.goat.mobile.designsystem.theme.GoatTokens

class LiveVisualProtocolAndDocumentTest {
    @Test
    fun generatesDistinct128BitHexSecretsAndValidatesBridgeMessages() {
        val secretA = generateBridgeSecret()
        val secretB = generateBridgeSecret()
        val hexRegex = Regex("^[0-9a-f]{32}$")
        assertTrue(hexRegex.matches(secretA))
        assertTrue(hexRegex.matches(secretB))
        assertNotEquals(secretA, secretB)

        // Valid authenticated messages
        assertEquals(
            LiveVisualBridgeMessage.Ready(height = 240),
            parseLiveVisualBridgeMessage("""{"secret":"$secretA","type":"goat/ready","height":240}""", secretA),
        )
        assertEquals(
            LiveVisualBridgeMessage.Size(height = 312, isFinal = true),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/size","height":312,"isFinal":true}""",
                secretA,
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.Size(height = 0, isFinal = false),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/size","height":-5,"isFinal":"yes"}""",
                secretA,
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.Overflow(x = true, y = false),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/overflow","x":true,"y":false}""",
                secretA,
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.Error(
                kind = LiveVisualErrorKind.SCRIPT,
                message = "SyntaxError",
                line = 12,
            ),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/error","kind":"script","message":"  SyntaxError ","line":12}""",
                secretA,
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.Error(
                kind = LiveVisualErrorKind.RUNTIME,
                message = "Render error",
                line = null,
            ),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/error","kind":"unknown","message":"   "}""",
                secretA,
                defaultErrorMessage = "Render error",
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.OpenLink(href = "https://example.com/a?b=1"),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/open-link","href":"https://example.com/a?b=1"}""",
                secretA,
            ),
        )
        assertEquals(
            LiveVisualBridgeMessage.FollowUp(prompt = "Drill into Q4", title = "Q4"),
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/follow-up","prompt":"  Drill into Q4  ","title":" Q4 "}""",
                secretA,
            ),
        )

        // Spoofed secret rejected
        assertNull(
            parseLiveVisualBridgeMessage("""{"secret":"$secretB","type":"goat/ready","height":240}""", secretA),
        )
        // Missing secret rejected
        assertNull(
            parseLiveVisualBridgeMessage("""{"type":"goat/ready","height":240}""", secretA),
        )
        // Wrong secret length rejected
        assertNull(
            parseLiveVisualBridgeMessage("""{"secret":"short","type":"goat/ready","height":240}""", "short"),
        )
        // Non-http(s) link protocol rejected even with valid secret
        assertNull(
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/open-link","href":"javascript:alert(1)"}""",
                secretA,
            ),
        )
        // Blank follow-up prompt rejected
        assertNull(
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"goat/follow-up","prompt":"   "}""",
                secretA,
            ),
        )
        // Legacy t3 message types rejected
        assertNull(
            parseLiveVisualBridgeMessage(
                """{"secret":"$secretA","type":"t3-html-render-overflow","x":true,"y":false}""",
                secretA,
            ),
        )
        // Strict JSON types: string height or string booleans rejected
        assertNull(
            parseLiveVisualBridgeMessage("""{"secret":"$secretA","type":"goat/ready","height":"240"}""", secretA),
        )
        assertNull(
            parseLiveVisualBridgeMessage("""{"secret":"$secretA","type":"goat/overflow","x":"true","y":false}""", secretA),
        )
        assertNull(parseLiveVisualBridgeMessage("not-json", secretA))
        assertNull(parseLiveVisualBridgeMessage("[1,2,3]", secretA))
    }

    @Test
    fun navigationStaysOnAboutBlankAndOnlyATappedWebLinkLeaves() {
        fun decide(url: String, main: Boolean = true, tapped: Boolean = false) = evaluateLiveVisualNavigationDecision(url, main, tapped)
        assertEquals(Wave2NavigationDecision.Allow, decide("about:blank"))
        assertEquals(Wave2NavigationDecision.Allow, decide("about:blank#chart"))
        for (url in listOf(
            "https://evil.example/steal", "http://127.0.0.1:8080", "wss://evil.example/ws", "file:///etc/passwd", "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
        )) {
            assertEquals(url, Wave2NavigationDecision.Block, decide(url))
        }
        assertEquals(Wave2NavigationDecision.Block, decide("https://evil.example/frame", main = false, tapped = true))
        assertEquals(Wave2NavigationDecision.OpenExternal("https://docs.goat.si/guide"), decide("https://docs.goat.si/guide", tapped = true))
    }

    @Test
    fun recognizesNetworkAddressesAndLinksThatMayOpen() {
        assertTrue(isBlockedSandboxEgressUrl("https://exfil.example/steal"))
        assertTrue(isBlockedSandboxEgressUrl("http://127.0.0.1:8080/leak"))
        assertTrue(isBlockedSandboxEgressUrl("wss://socket.example/c2"))
        assertTrue(isBlockedSandboxEgressUrl("ws://127.0.0.1:9000"))
        assertTrue(isBlockedSandboxEgressUrl("//protocol-relative.example/leak"))
        assertTrue(isBlockedSandboxEgressUrl("  HTTPS://UPPER.EXAMPLE/x  "))
        assertFalse(isBlockedSandboxEgressUrl("data:image/png;base64,AA=="))
        assertFalse(isBlockedSandboxEgressUrl("blob:null/1234-5678"))
        assertFalse(isBlockedSandboxEgressUrl("#section-1"))
        assertFalse(isBlockedSandboxEgressUrl(""))

        assertTrue(isAllowedExternalHttpUrl("https://example.com/path"))
        assertTrue(isAllowedExternalHttpUrl("http://example.com"))
        assertFalse(isAllowedExternalHttpUrl("javascript:alert(1)"))
        assertFalse(isAllowedExternalHttpUrl("file:///etc/passwd"))
        assertFalse(isAllowedExternalHttpUrl("https://example.com/\nheader"))
    }

    @Test
    fun enforcesTouchRecencyAndHeightClampAndStepping() {
        assertFalse(isRecentNativeTouch(0L, nowMs = 5000L))
        assertFalse(isRecentNativeTouch(1000L, nowMs = 2600L))
        assertTrue(isRecentNativeTouch(1000L, nowMs = 2500L))
        assertFalse(isRecentNativeTouch(3000L, nowMs = 2500L))

        assertEquals(LIVE_VISUAL_MIN_HEIGHT, clampLiveVisualHeight(Double.NaN))
        assertEquals(LIVE_VISUAL_MIN_HEIGHT, clampLiveVisualHeight(0.0))
        assertEquals(LIVE_VISUAL_MIN_HEIGHT, clampLiveVisualHeight(42.0))
        assertEquals(151, clampLiveVisualHeight(150.2))
        assertEquals(LIVE_VISUAL_MAX_HEIGHT, clampLiveVisualHeight(25_000.0))

        assertEquals(192, computeSteppedStreamHeight(128, 150.0, isFinal = false))
        assertEquals(192, computeSteppedStreamHeight(192, 140.0, isFinal = false))
        assertEquals(140, computeSteppedStreamHeight(192, 140.0, isFinal = true))
        assertTrue(computeSteppedStreamHeight(220, 3600.0, isFinal = false) >= 3600)
        assertEquals(3600, computeSteppedStreamHeight(220, 3600.0, isFinal = true))
        assertEquals(20_000, computeSteppedStreamHeight(220, 25_000.0, isFinal = true))
    }

    @Test
    fun theShellAndItsScriptsComeFromTheCore() {
        val secret = generateBridgeSecret()
        val theme = createGoatVizThemePayload(mobileHtmlRenderTheme(GoatTokens.LightColors, highContrast = true, reducedMotion = true))
        val shell = RustWave2RichContentAdapter.buildLiveHtmlDocument(
            "",
            Wave2LiveHtmlDocumentRequest(
                surface = Wave2LiveHtmlSurface.STREAM_SHELL, theme = theme, bridgeNonce = secret, fullscreen = true, compact = true,
            ),
        ).htmlOrNull!!
        for (part in listOf(
            "content=\"default-src 'none'", "connect-src 'none'", "webrtc 'block'", "__goatSandboxEgressLocked", LIVE_VISUAL_ANDROID_BRIDGE_NAME,
            "<html class=\"light\" data-theme=\"light\" data-high-contrast=\"true\" data-reduced-motion=\"true\"", "<body class=\"goat-fullscreen\">",
            "<div id=\"goat-viz-root\" data-density=\"compact\"></div>", "@layer goat-host,goat-reset,goat-kit,goat-user;", "(\"$secret\");",
            "--card:${theme.tokens.getValue("--card")}",
        )) {
            assertTrue(part, part in shell)
        }
        for (gone in listOf("unsafe-eval", "eval(", "new Function", "t3-")) assertFalse(gone, gone in shell)

        val dangerous = "</script><iframe src=x></iframe><div title=\"a\u2028b\">ok</div>"
        val patch = RustWave2RichContentAdapter.liveVisualPatchScriptOrNull(dangerous, isFinal = true, seq = 7, Wave2LiveHtmlSurface.INLINE_FRAGMENT)!!
        assertTrue("__goatVizPatch(" in patch && "\"seq\":7" in patch && "\\u2028" in patch)
        assertFalse("</" in patch || "iframe" in patch)
        assertTrue("__goatVizVisibility(false)" in RustWave2RichContentAdapter.liveVisualVisibilityScriptOrNull(false)!!)
        assertTrue("\"highContrast\":true" in RustWave2RichContentAdapter.liveVisualThemeScriptOrNull(theme)!!)
    }

    @Test
    fun theLimitsOfTheAppAreThoseOfTheCore() {
        for (surface in listOf(Wave2LiveHtmlSurface.INLINE_FRAGMENT, Wave2LiveHtmlSurface.ARTIFACT_DOCUMENT, Wave2LiveHtmlSurface.HOST_RENDER)) {
            val html = "x".repeat(surface.maxBytes)
            for (isFinal in listOf(false, true)) {
                assertTrue(html in RustWave2RichContentAdapter.liveVisualPatchScriptOrNull(html, isFinal, 1, surface)!!)
                assertNull(RustWave2RichContentAdapter.liveVisualPatchScriptOrNull(html + "x", isFinal, 1, surface))
            }
        }
    }
}
