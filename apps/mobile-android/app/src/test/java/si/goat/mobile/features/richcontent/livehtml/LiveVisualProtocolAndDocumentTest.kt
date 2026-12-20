package si.goat.mobile.features.richcontent.livehtml

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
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
    fun blocksAllNavigationAwayFromAboutBlankAndAllNetworkEgressUrls() {
        assertTrue(shouldAllowLiveVisualNavigation("about:blank", isTopFrame = true))
        assertTrue(shouldAllowLiveVisualNavigation("about:blank#chart", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("https://evil.example/steal", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("http://127.0.0.1:8080", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("wss://evil.example/ws", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("ws://127.0.0.1:9000", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("file:///etc/passwd", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("javascript:alert(1)", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("data:text/html,<script>alert(1)</script>", isTopFrame = true))
        assertFalse(shouldAllowLiveVisualNavigation("https://evil.example/frame", isTopFrame = false))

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
    fun buildsThemeVariablesAndInjectScriptFromGoatTokens() {
        val darkTheme = mobileHtmlRenderTheme(
            colors = GoatTokens.DarkColors,
            fontScale = 2.4f,
            highContrast = true,
            reducedMotion = true,
            safeAreaInsets = LiveVisualSafeAreaInsets(top = 44, bottom = 34, left = 0, right = 0),
        )
        assertEquals("dark", darkTheme.mode)
        assertEquals(1.35f, darkTheme.fontScale, 0.0001f)
        // The variables follow the app tokens (RN htmlRenderTheme reads the same palette), whatever their values.
        assertEquals(GoatTokens.DarkColors.screen.toCssHex(), darkTheme.variables["--background"])
        assertEquals(GoatTokens.DarkColors.card.toCssHex(), darkTheme.variables["--card"])
        assertEquals(GoatTokens.DarkColors.foreground.toCssHex(), darkTheme.variables["--foreground"])
        assertTrue(darkTheme.variables.getValue("--card").matches(Regex("#[0-9a-f]{6}")))
        assertEquals("1.35", darkTheme.variables["--goat-font-scale"])
        assertEquals("34px", darkTheme.variables["--goat-safe-area-bottom"])
        assertTrue(darkTheme.highContrast)
        assertTrue(darkTheme.reducedMotion)

        val lightTheme = mobileHtmlRenderTheme(
            colors = GoatTokens.LightColors,
            fontScale = 0.5f,
        )
        assertEquals("light", lightTheme.mode)
        assertEquals(0.85f, lightTheme.fontScale, 0.0001f)
        assertEquals(GoatTokens.LightColors.screen.toCssHex(), lightTheme.variables["--background"])
        assertEquals(GoatTokens.LightColors.card.toCssHex(), lightTheme.variables["--card"])
        assertEquals(1f, clampMobileFontScale(Float.NaN), 0.0001f)

        val script = buildGoatVizThemeInjectScript(darkTheme)
        assertTrue(script.contains("__goatVizApplyTheme"))
        assertTrue(script.contains(""""highContrast":true"""))
        assertTrue(script.contains(""""fontScale":1.35"""))
        assertTrue(script.endsWith("true;"))
    }

    @Test
    fun buildsBootstrapDocumentWithStrictCspLayersModeAndNoLegacyStrings() {
        val secret = generateBridgeSecret()
        val theme = createGoatVizThemePayload(
            mobileHtmlRenderTheme(
                colors = GoatTokens.LightColors,
                highContrast = true,
                reducedMotion = true,
            ),
        )
        val shell = buildLiveVisualBootstrapShell(
            bridgeSecret = secret,
            initialTheme = theme,
            fullscreen = true,
            options = MobileLiveVisualShellOptions(compact = true),
        )

        assertTrue(shell.contains("""<meta http-equiv="Content-Security-Policy" content="$LIVE_VISUAL_CSP">"""))
        assertTrue(shell.contains("default-src 'none'"))
        assertTrue(shell.contains("connect-src blob: data:"))
        assertTrue(shell.contains("frame-src 'none'"))
        assertFalse(shell.contains("unsafe-eval"))
        assertFalse(shell.contains("allow-same-origin"))
        assertFalse(shell.contains("MutationObserver"))
        assertFalse(shell.contains("eval("))
        assertFalse(shell.contains("new Function"))
        assertFalse(Regex("t3-|t3/", RegexOption.IGNORE_CASE).containsMatchIn(shell))
        assertTrue(shell.contains("""<meta http-equiv="x-dns-prefetch-control" content="off">"""))
        assertTrue(shell.contains("""<html class="light" data-goat-live-visual="1" data-high-contrast="true" data-reduced-motion="true">"""))
        assertTrue(shell.contains("""<body class="goat-fullscreen">"""))
        assertTrue(shell.contains("""<div id="goat-viz-root" data-density="compact"></div>"""))
        assertTrue(shell.contains("@layer goat-host,goat-reset,goat-kit,goat-user;"))
        assertTrue(shell.contains("""var secret="$secret""""))
        assertTrue(shell.contains("__goatSandboxEgressLocked"))
        assertTrue(shell.contains("defineProp(window,\"__goatVizPatch\""))
        assertTrue(shell.contains("defineProp(window,\"__goatVizApplyTheme\""))
        assertTrue(shell.contains("defineProp(window,\"__goatVizVisibility\""))
        assertTrue(shell.contains(LIVE_VISUAL_ANDROID_BRIDGE_NAME))
    }

    @Test
    fun buildsEscapedPatchAndVisibilityScriptsAndChartRuntimeHelpers() {
        val visFalse = buildLiveVisualVisibilityScript(false)
        assertTrue(visFalse.contains("__goatVizVisibility(false)"))
        assertTrue(visFalse.endsWith("true;"))
        assertTrue(buildLiveVisualVisibilityScript(true).contains("__goatVizVisibility(true)"))

        val dangerousHtml = "</script><div title=\"a\u2028b\u2029c\">ok</div>"
        val patch = buildLiveVisualPatchScript(
            LiveVisualPatchPayload(html = dangerousHtml, isFinal = true, seq = 7),
        )
        assertTrue(patch.contains("__goatVizPatch("))
        assertFalse(patch.contains("</script>"))
        assertTrue(patch.contains("\\u003c/script>"))
        assertTrue(patch.contains("\\u2028"))
        assertTrue(patch.contains("\\u2029"))
        assertFalse(patch.contains(""""runtimeJs""""))
        assertTrue(patch.contains(""""isFinal":true"""))
        assertTrue(patch.contains(""""seq":7"""))

        val oversized = "a".repeat(WIDGET_STREAM_MAX_BYTES + 512)
        val cappedPatch = buildLiveVisualPatchScript(
            LiveVisualPatchPayload(html = oversized, isFinal = false, seq = 1),
        )
        assertTrue(cappedPatch.length < oversized.length)

        val chartPatch = buildLiveVisualPatchScript(
            LiveVisualPatchPayload(html = "<canvas></canvas>", isFinal = true, seq = 2, runtimeJs = "window.GoatViz={};"),
        )
        assertTrue(chartPatch.contains(""""runtimeJs":"window.GoatViz={};""""))

        val cdnHtml =
            """<script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.0/dist/chart.umd.min.js"></script><canvas id="c"></canvas><script>new Chart(c,{})</script>"""
        assertTrue(needsChartRuntime(cdnHtml))
        assertFalse(needsChartRuntime("<div class=\"card\"><p>Plain text</p></div>"))
        val rewritten = rewriteExternalChartScripts(cdnHtml)
        assertFalse(rewritten.contains("cdn.jsdelivr.net/npm/chart.js"))
        assertTrue(rewritten.contains("new Chart(c,{})"))
    }
}
