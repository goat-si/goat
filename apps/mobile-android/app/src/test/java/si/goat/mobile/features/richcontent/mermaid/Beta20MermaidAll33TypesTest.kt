package si.goat.mobile.features.richcontent.mermaid

import android.content.Context
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.compose.ui.graphics.toArgb
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta20MermaidAll33TypesTest {
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
        MermaidPeleAssetLoader.clearCacheForTest()
    }

    private val koreanGanttFixture = """
        gantt
          title 모바일 베타 20 일정
          dateFormat YYYY-MM-DD
          section 설계
          머메이드 전수조사 :done, a1, 2026-12-20, 1d
          오프라인 렌더러 설계 :active, a2, after a1, 2d
          section 구현
          안드로이드 통합 :a3, after a2, 2d
          검증 및 배포 :milestone, m1, after a3, 0d
    """.trimIndent()

    private val all33Fixtures: Map<MermaidDiagramType, String> = linkedMapOf(
        MermaidDiagramType.FLOWCHART to "flowchart TD\n  A[시작] --> B{검증}\n  B -->|성공| C[완료]",
        MermaidDiagramType.SEQUENCE to "sequenceDiagram\n  Alice->>Bob: 안녕하세요\n  Bob-->>Alice: 반갑습니다",
        MermaidDiagramType.CLASS_DIAGRAM to "classDiagram\n  Animal <|-- Dog",
        MermaidDiagramType.STATE to "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Active",
        MermaidDiagramType.ER_DIAGRAM to "erDiagram\n  USER ||--o{ ORDER : places",
        MermaidDiagramType.XY_CHART to "xychart-beta\n  title \"응답 시간\"\n  x-axis [\"월\", \"화\", \"수\"]\n  bar [12, 18, 9]",
        MermaidDiagramType.PIE to "pie title 브라우저 점유율\n  \"Chrome\" : 65\n  \"Safari\" : 20",
        MermaidDiagramType.GANTT to koreanGanttFixture,
        MermaidDiagramType.GIT_GRAPH to "gitGraph\n  commit id: \"init\"\n  branch feat\n  checkout feat\n  commit",
        MermaidDiagramType.MINDMAP to "mindmap\n  root((GOAT))\n    Android\n    iOS",
        MermaidDiagramType.TIMELINE to "timeline\n  title 출시 로드맵\n  2026 Q1 : 알파\n  2026 Q2 : 베타",
        MermaidDiagramType.JOURNEY to "journey\n  title 온보딩\n  section 시작\n    설치: 5: 사용자",
        MermaidDiagramType.QUADRANT_CHART to "quadrantChart\n  title 우선순위\n  x-axis 낮음 --> 높음\n  y-axis 낮음 --> 높음\n  수정: [0.9, 0.9]",
        MermaidDiagramType.REQUIREMENT to "requirementDiagram\n  requirement req1 {\n    id: 1\n    text: Render all 33 types\n    risk: low\n    verifymethod: test\n  }",
        MermaidDiagramType.C4 to "C4Context\n  title GOAT System\n  Person(user, \"User\")\n  System(app, \"GOAT App\")\n  Rel(user, app, \"Uses\")",
        MermaidDiagramType.SANKEY to "sankey-beta\n\nInput,Process,10\nProcess,Output,8",
        MermaidDiagramType.BLOCK to "block-beta\n  columns 2\n  A[\"클라이언트\"] B[\"호스트\"]",
        MermaidDiagramType.PACKET to "packet-beta\n  0-15: \"Source Port\"\n  16-31: \"Dest Port\"",
        MermaidDiagramType.KANBAN to "kanban\n  todo[할 일]\n    t1[간트 수정]",
        MermaidDiagramType.ARCHITECTURE to "architecture-beta\n  service api(server)[API]\n  service db(database)[DB]\n  api:R -- L:db",
        MermaidDiagramType.RADAR to "radar-beta\n  title 품질 지표\n  axis a[\"속도\"], b[\"안정성\"], c[\"보안\"]\n  curve c1{90, 95, 100}",
        MermaidDiagramType.TREEMAP to "treemap-beta\n\"GOAT\"\n  \"Android\": 50\n  \"iOS\": 50",
        MermaidDiagramType.INFO to "info",
        MermaidDiagramType.AGENTFLOW to "agentflow-beta\n  user([User]) --> agent[Agent]",
        MermaidDiagramType.USECASE to "usecase-beta\n  actor User\n  UC1(\"View Diagram\")\n  User --> UC1",
        MermaidDiagramType.RAILROAD to "railroad-ebnf-beta\n  expr = \"mermaid\" , body ;",
        MermaidDiagramType.TREE_VIEW to "treeView-beta\n  \"root\"\n    \"child1\"",
        MermaidDiagramType.VENN to "venn-beta\n  set A[\"iOS\"]\n  set B[\"Android\"]",
        MermaidDiagramType.CYNEFIN to "cynefin-beta\n  complex\n    \"Mermaid 33\"\n  clear\n    \"Offline\"",
        MermaidDiagramType.WARDLEY to "wardley-beta\n  title Map\n  component User [0.9, 0.5]\n  component App [0.5, 0.7]\n  User -> App",
        MermaidDiagramType.SWIMLANE to "swimlane-beta\n  subgraph User\n    A[Open]\n  end",
        MermaidDiagramType.ISHIKAWA to "ishikawa-beta\n  Problem\n    Cause A\n      Detail 1",
        MermaidDiagramType.EVENT_MODELING to "eventmodeling\n  tf 01\n    ui Screen\n  tf 02\n    cmd DoIt\n  tf 03\n    evt Done",
    )

    @Test
    fun bundledPeleAsset_existsMatchesPele180AndContainsNoScriptCloseTag() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val script = MermaidPeleAssetLoader.loadSync(context)
        assertNotNull("Expected assets/$MERMAID_PELE_ASSET_PATH to be bundled", script)
        val content = script!!
        assertTrue(
            "Expected Pele 1.8.0 MIT header, got: ${content.take(120)}",
            content.startsWith("/*! Pele 1.8.0 | MIT License | https://github.com/obsidianmd/pele */"),
        )
        assertTrue("Expected ~699 KB pele bundle, got ${content.length} chars", content.length > 650_000)
        assertFalse(
            "Bundled pele script must not contain raw </script tag",
            Regex("</script", RegexOption.IGNORE_CASE).containsMatchIn(content),
        )
        // Cached read returns identical reference.
        assertEquals(content.length, MermaidPeleAssetLoader.loadSync(context)?.length)
    }

    @Test
    fun detectDiagramType_coversAll33PeleTypesAliasesFrontmatterAndDirectives() {
        assertEquals(33, MermaidDiagramType.ALL_PELE_SUPPORTED.size)
        assertEquals(33, all33Fixtures.size)
        assertEquals(MermaidDiagramType.ALL_PELE_SUPPORTED.toSet(), all33Fixtures.keys)

        for ((expectedType, fixture) in all33Fixtures) {
            assertEquals(
                "Expected $expectedType for fixture:\n$fixture",
                expectedType,
                MermaidParser.detectDiagramType(fixture),
            )
        }

        // Frontmatter + multi-line init directive before Korean gantt chart.
        val wrappedGantt = """
            ---
            title: 베타 20
            ---
            %%{init: {
              "theme": "dark"
            }}%%
            %% Korean gantt comment
            $koreanGanttFixture
        """.trimIndent()
        assertEquals(MermaidDiagramType.GANTT, MermaidParser.detectDiagramType(wrappedGantt))

        // Inline directive on the same line as the diagram keyword (single-line and multi-line close).
        assertEquals(
            MermaidDiagramType.GANTT,
            MermaidParser.detectDiagramType("""%%{init: {"theme": "dark"}}%% gantt""" + "\n  title Inline"),
        )
        assertEquals(
            MermaidDiagramType.GANTT,
            MermaidParser.detectDiagramType("%%{init: {\n  \"theme\": \"dark\"\n}}%% gantt\n  title MultiClose"),
        )

        // Variant aliases supported by pele 1.8.0.
        assertEquals(MermaidDiagramType.FLOWCHART, MermaidParser.detectDiagramType("flowchart-elk TD\n  A --> B"))
        assertEquals(MermaidDiagramType.C4, MermaidParser.detectDiagramType("C4Container\n  title C"))
        assertEquals(MermaidDiagramType.C4, MermaidParser.detectDiagramType("C4Component\n  title C"))
        assertEquals(MermaidDiagramType.C4, MermaidParser.detectDiagramType("C4Dynamic\n  title C"))
        assertEquals(MermaidDiagramType.C4, MermaidParser.detectDiagramType("C4Deployment\n  title C"))
        assertEquals(MermaidDiagramType.RAILROAD, MermaidParser.detectDiagramType("railroad-beta\n  a = b ;"))
        assertEquals(MermaidDiagramType.RAILROAD, MermaidParser.detectDiagramType("railroad-abnf-beta\n  a = b"))
        assertEquals(MermaidDiagramType.RAILROAD, MermaidParser.detectDiagramType("railroad-peg-beta\n  a <- b"))
        assertEquals(MermaidDiagramType.REQUIREMENT, MermaidParser.detectDiagramType("requirement\n  requirement r1 {}"))
        assertEquals(MermaidDiagramType.UNKNOWN, MermaidParser.detectDiagramType("notARealMermaidType\n  foo"))
        assertEquals(MermaidDiagramType.UNKNOWN, MermaidParser.detectDiagramType("   "))
    }

    @Test
    fun computeMermaidRenderState_routesAll27NonCanvasTypesAndComplexNativeSyntaxToPeleWebView() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)

        // All 27 non-native-canvas types (including Korean gantt) must route to PeleWebView, NEVER Error.
        for ((type, fixture) in all33Fixtures) {
            val state = computeMermaidRenderState(fixture, dispatcher)
            if (type.supportsNativeCanvas) {
                assertTrue(
                    "Native-capable $type should render via Ready or PeleWebView, got $state",
                    state is MermaidRenderState.Ready || state is MermaidRenderState.PeleWebView,
                )
            } else {
                assertTrue(
                    "Non-canvas type $type must route to PeleWebView (never unavailable Error), got $state",
                    state is MermaidRenderState.PeleWebView,
                )
                val peleState = state as MermaidRenderState.PeleWebView
                assertEquals(type, peleState.diagramType)
                assertEquals(fixture.trim(), peleState.source)
            }
        }

        // Complex composite state diagram declined by hand-rolled parser must fall through to PeleWebView.
        val compositeState = """
            stateDiagram-v2
              [*] --> Idle
              state Active {
                [*] --> Running
                Running --> Paused
              }
              Idle --> Active
        """.trimIndent()
        val compositeResult = computeMermaidRenderState(compositeState, dispatcher)
        assertTrue("Expected PeleWebView for composite state, got $compositeResult", compositeResult is MermaidRenderState.PeleWebView)
        assertEquals(MermaidDiagramType.STATE, (compositeResult as MermaidRenderState.PeleWebView).diagramType)

        // Safety caps & unrecognized types must still fail closed with Error (no WebView spawn).
        val overLimit = computeMermaidRenderState("gantt\n  title ${"a".repeat(MAX_MERMAID_SOURCE_CHARACTERS + 1)}", dispatcher)
        assertTrue("Over-limit source must stay Error, got $overLimit", overLimit is MermaidRenderState.Error)

        val unknown = computeMermaidRenderState("completelyUnknownDiagram\n  hello", dispatcher)
        assertTrue("Unknown diagram type must stay Error, got $unknown", unknown is MermaidRenderState.Error)
    }

    @Test
    fun buildMermaidPeleHtmlDocument_enforcesCspZeroXssBreakoutAndExactLightDarkThemeVars() {
        val secret = generateMermaidBridgeSecret()
        assertEquals(32, secret.length)

        val hostileSource = """
            gantt
              title </script><img src=x onerror=alert(1)> & "quote" \u2028\u2029
              section XSS
              Task --> </SCRIPT><svg onload=alert(2)> :a1, 2026-01-01, 2d
        """.trimIndent()

        val lightPalette = MermaidThemePalette.from(GoatTokens.LightColors)
        val darkPalette = MermaidThemePalette.from(GoatTokens.DarkColors)

        val lightHtml = buildMermaidPeleHtmlDocument(
            mermaidSource = hostileSource,
            peleScript = "var pele={render:function(){return {svg:'<svg></svg>',width:100,height:50};}};",
            theme = lightPalette,
            isDark = false,
            bridgeSecret = secret,
            fullscreen = false,
        )
        val darkHtml = buildMermaidPeleHtmlDocument(
            mermaidSource = koreanGanttFixture,
            peleScript = "var pele={};",
            theme = darkPalette,
            isDark = true,
            bridgeSecret = secret,
            fullscreen = true,
        )

        // Strict CSP & DNS prefetch lockdown.
        assertTrue(lightHtml.contains(MERMAID_PELE_CSP))
        assertTrue(lightHtml.contains("default-src 'none'"))
        assertTrue(lightHtml.contains("connect-src 'none'"))
        assertTrue(lightHtml.contains("frame-src 'none'"))
        assertTrue(lightHtml.contains("object-src 'none'"))
        assertTrue(lightHtml.contains("""<meta http-equiv="x-dns-prefetch-control" content="off">"""))

        // Zero raw XSS breakout from Mermaid source + strict SVG fragment allowlist & src strip.
        assertFalse(lightHtml.contains("<img src=x"))
        assertFalse(lightHtml.contains("<svg onload="))
        assertTrue(lightHtml.contains("\\u003c/script\\u003e"))
        assertTrue(lightHtml.contains("isAllowedFragmentHref"))
        assertTrue(lightHtml.contains("""norm.indexOf("#")===0"""))
        assertTrue(lightHtml.contains("""local==="src"||name==="src""""))
        assertEquals(2, Regex("<script>").findAll(lightHtml).count())
        assertEquals(2, Regex("</script>").findAll(lightHtml).count())

        // Exact RN --pele-* CSS variables in Light and Dark modes.
        val expectedVars = listOf(
            "--pele-bg",
            "--pele-fg",
            "--pele-muted",
            "--pele-line",
            "--pele-surface",
            "--pele-surface-alt",
            "--pele-border",
            "--pele-accent",
            "--pele-font",
            "--pele-font-mono",
        )
        val lightVars = buildPeleCssVariables(lightPalette)
        val darkVars = buildPeleCssVariables(darkPalette)
        for (varName in expectedVars) {
            assertTrue("Missing $varName in Light HTML", lightHtml.contains("$varName:${lightVars.getValue(varName)};"))
            assertTrue("Missing $varName in Dark HTML", darkHtml.contains("$varName:${darkVars.getValue(varName)};"))
        }
        assertTrue(lightHtml.contains("color-scheme:light;"))
        assertTrue(darkHtml.contains("color-scheme:dark;"))
        assertFalse(lightVars.getValue("--pele-bg") == darkVars.getValue("--pele-bg"))

        // Live theme update script stays valid JSON and respects dark flag.
        val themeScript = buildMermaidPeleThemeScript(darkPalette, isDark = true)
        assertTrue(themeScript.contains("__goatMermaidApplyTheme"))
        assertTrue(themeScript.contains(",true);"))

        // Locale independence (comma decimal separator locales must still emit valid CSS rgba).
        val prevLocale = Locale.getDefault()
        try {
            Locale.setDefault(Locale.FRANCE)
            val css = formatCssColor(lightPalette.muted)
            assertTrue("Expected dot decimal in CSS rgba, got $css", css.startsWith("rgba(") && !css.contains("0,65"))
        } finally {
            Locale.setDefault(prevLocale)
        }
    }

    @Test
    fun webViewSandboxSettings_requestBlocking_andBridgeValidation_failClosed() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val webView = WebView(context)
        val darkPalette = MermaidThemePalette.from(GoatTokens.DarkColors)

        configureMermaidPeleWebViewSettings(
            webView = webView,
            fullscreen = false,
            backgroundColorArgb = darkPalette.background.toArgb(),
        )
        assertTrue(webView.settings.javaScriptEnabled)
        assertTrue(webView.settings.blockNetworkLoads)
        assertTrue(webView.settings.blockNetworkImage)
        assertFalse(webView.settings.allowFileAccess)
        assertFalse(webView.settings.allowContentAccess)
        assertFalse(webView.settings.domStorageEnabled)
        assertEquals(WebSettings.LOAD_NO_CACHE, webView.settings.cacheMode)
        assertFalse(webView.settings.javaScriptCanOpenWindowsAutomatically)
        assertFalse(webView.settings.supportZoom())

        configureMermaidPeleWebViewSettings(
            webView = webView,
            fullscreen = true,
            backgroundColorArgb = darkPalette.background.toArgb(),
        )
        assertTrue(webView.settings.supportZoom())
        assertTrue(webView.settings.builtInZoomControls)
        assertFalse(webView.settings.displayZoomControls)
        webView.destroy()

        // Request egress blocking fails closed (null/blank blocked) and allows only about:blank.
        assertTrue(isMermaidPeleRequestBlocked(null))
        assertTrue(isMermaidPeleRequestBlocked(""))
        assertTrue(isMermaidPeleRequestBlocked("   "))
        assertFalse(isMermaidPeleRequestBlocked("about:blank"))
        assertFalse(isMermaidPeleRequestBlocked("about:blank#hash"))
        assertTrue(isMermaidPeleRequestBlocked("https://example.com/x.js"))
        assertTrue(isMermaidPeleRequestBlocked("http://127.0.0.1:8080/"))
        assertTrue(isMermaidPeleRequestBlocked("file:///etc/passwd"))
        assertTrue(isMermaidPeleRequestBlocked("content://com.example/secret"))
        assertTrue(isMermaidPeleRequestBlocked("wss://evil.example/ws"))
        assertTrue(isMermaidPeleRequestBlocked("//evil.example/a.svg"))

        // Bridge message secret & payload validation.
        val secret = generateMermaidBridgeSecret()
        val wrongSecret = "0".repeat(32).let { if (it == secret) "1".repeat(32) else it }
        assertNull(parseMermaidPeleBridgeMessage("""{"secret":"$wrongSecret","type":"mermaid/ready","width":800,"height":137}""", secret))
        assertNull(parseMermaidPeleBridgeMessage("""{"secret":"$secret","type":"mermaid/ready","width":-10,"height":137}""", secret))
        assertNull(parseMermaidPeleBridgeMessage("""{"secret":"$secret","type":"mermaid/unknown"}""", secret))

        val ready = parseMermaidPeleBridgeMessage("""{"secret":"$secret","type":"mermaid/ready","width":800,"height":137}""", secret)
        assertEquals(MermaidPeleBridgeMessage.Ready(width = 800f, height = 137f), ready)

        val clamped = parseMermaidPeleBridgeMessage("""{"secret":"$secret","type":"mermaid/ready","width":999999,"height":0.2}""", secret)
        assertEquals(
            MermaidPeleBridgeMessage.Ready(width = MERMAID_PELE_MAX_DIMENSION_PX, height = MERMAID_PELE_MIN_DIMENSION_PX),
            clamped,
        )

        val err = parseMermaidPeleBridgeMessage("""{"secret":"$secret","type":"mermaid/error","message":"Parse error on line 2"}""", secret)
        assertEquals(MermaidPeleBridgeMessage.Error("Parse error on line 2"), err)
    }
}
