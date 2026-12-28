package si.goat.mobile.features.richcontent.mermaid

import androidx.compose.ui.graphics.toArgb
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlin.coroutines.CoroutineContext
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
import kotlin.math.max

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17MermaidPortraitVerticalTest {
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private val horizontalKoreanSubgraphFlowchart = """
        flowchart LR
          subgraph IN["입력 단계<br/>모바일 요청"]
            A["사용자 프롬프트<br/>한국어 입력"] --> B["의도 분석<br/>컨텍스트 로드"]
          end
          subgraph PROC["처리 파이프라인"]
            direction LR
            C["모델 추론<br/>스트리밍"] --> D{"도구 호출<br/>필요?"}
            D -->|예| E["샌드박스 실행"]
            D -->|아니오| F["응답 조립"]
          end
          subgraph OUT["출력 단계"]
            direction RL
            G["UI 렌더링<br/>메시지 표시"] --> H["알림 완료"]
          end
          B -->|전달| C
          E --> G
          F --> G
    """.trimIndent()

    @Test
    fun narrowPhoneViewport_reflowsLeftRightFlowchartToTopDown() {
        val diagram = (MermaidParser.parse(
            """
            flowchart LR
              A["클라이언트<br/>앱"] --> B["게이트웨이"] --> C["호스트<br/>엔진"] --> D["응답 완료"]
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidFlowDirection.LEFT_RIGHT, diagram.direction)
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(diagram))
        assertTrue(
            MermaidOrientationPolicy.shouldUsePortraitVertical(
                diagram = diagram,
                viewportWidthDp = 390f,
                override = MermaidOrientationOverride.AUTO,
            ),
        )
        assertTrue(
            MermaidOrientationPolicy.shouldUsePortraitVertical(
                diagram = diagram,
                viewportWidthDp = 519.5f,
                override = MermaidOrientationOverride.AUTO,
            ),
        )

        val portrait = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 390f,
        ) as MermaidLayout.GraphLayout

        assertEquals(MermaidFlowDirection.TOP_DOWN, portrait.direction)
        val byId = portrait.nodes.associateBy { it.node.id }
        assertTrue(byId.getValue("A").rect.centerY < byId.getValue("B").rect.centerY)
        assertTrue(byId.getValue("B").rect.centerY < byId.getValue("C").rect.centerY)
        assertTrue(byId.getValue("C").rect.centerY < byId.getValue("D").rect.centerY)

        val wide = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 520f,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, wide.direction)
        assertTrue(
            "Portrait reflow width (${portrait.width}) should be narrower than horizontal LR (${wide.width})",
            portrait.width < wide.width,
        )
        assertTrue(
            "Portrait reflow should stack taller than wide (${portrait.height} > ${portrait.width})",
            portrait.height > portrait.width,
        )
    }

    @Test
    fun narrowPhoneViewport_reflowsRightLeftFlowchartToBottomTop() {
        val diagram = (MermaidParser.parse(
            """
            graph RL
              A["출발"] --> B["중간"] --> C["도착"]
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidFlowDirection.RIGHT_LEFT, diagram.direction)
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(diagram))

        val portrait = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 360f,
        ) as MermaidLayout.GraphLayout

        assertEquals(MermaidFlowDirection.BOTTOM_TOP, portrait.direction)
        val byId = portrait.nodes.associateBy { it.node.id }
        assertTrue(
            "RL->BT should place A below B (${byId.getValue("A").rect.centerY} > ${byId.getValue("B").rect.centerY})",
            byId.getValue("A").rect.centerY > byId.getValue("B").rect.centerY,
        )
        assertTrue(
            "RL->BT should place B below C (${byId.getValue("B").rect.centerY} > ${byId.getValue("C").rect.centerY})",
            byId.getValue("B").rect.centerY > byId.getValue("C").rect.centerY,
        )

        val wide = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 640f,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.RIGHT_LEFT, wide.direction)
        val wideById = wide.nodes.associateBy { it.node.id }
        assertTrue(wideById.getValue("A").rect.centerX > wideById.getValue("B").rect.centerX)
    }

    @Test
    fun stateDiagram_horizontalDirectionParsesAndReflowsVerticallyOnPhone() {
        val lrState = (MermaidParser.parse(
            """
            stateDiagram-v2
              direction LR
              [*] --> Idle
              Idle --> Running : 시작
              Running --> Done : 완료
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidDiagramType.STATE, lrState.diagramType)
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, lrState.direction)
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(lrState))

        val portraitLr = MermaidLayoutEngine.layoutForViewport(lrState, viewportWidthDp = 390f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.TOP_DOWN, portraitLr.direction)
        val lrNodes = portraitLr.nodes.associateBy { it.node.id }
        assertTrue(lrNodes.getValue("Idle").rect.centerY < lrNodes.getValue("Running").rect.centerY)
        assertTrue(lrNodes.getValue("Running").rect.centerY < lrNodes.getValue("Done").rect.centerY)

        val wideLr = MermaidLayoutEngine.layoutForViewport(lrState, viewportWidthDp = 520f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, wideLr.direction)

        val rlState = (MermaidParser.parse(
            """
            stateDiagram-v2
              direction RL
              Draft --> Review
              Review --> Published
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidFlowDirection.RIGHT_LEFT, rlState.direction)
        val portraitRl = MermaidLayoutEngine.layoutForViewport(rlState, viewportWidthDp = 412f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.BOTTOM_TOP, portraitRl.direction)
        val rlNodes = portraitRl.nodes.associateBy { it.node.id }
        assertTrue(rlNodes.getValue("Draft").rect.centerY > rlNodes.getValue("Review").rect.centerY)
        assertTrue(rlNodes.getValue("Review").rect.centerY > rlNodes.getValue("Published").rect.centerY)
    }

    @Test
    fun wideViewportAndUserToggle_preserveOrOverrideDirectionCleanly() {
        val diagram = (MermaidParser.parse("flowchart LR\n  A --> B --> C") as MermaidParseResult.Ready).diagram

        // Exact 520dp threshold keeps original LR layout.
        assertFalse(
            MermaidOrientationPolicy.shouldUsePortraitVertical(
                diagram = diagram,
                viewportWidthDp = MERMAID_PORTRAIT_VERTICAL_BREAKPOINT_DP,
                override = MermaidOrientationOverride.AUTO,
            ),
        )

        // Narrow phone starts vertical; tapping toggle switches to ORIGINAL horizontal.
        val narrowAfterFirstTap = MermaidOrientationPolicy.nextToggleOverride(
            currentlyVertical = true,
            viewportWidthDp = 390f,
        )
        assertEquals(MermaidOrientationOverride.ORIGINAL, narrowAfterFirstTap)
        val overriddenOriginal = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 390f,
            orientationOverride = narrowAfterFirstTap,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, overriddenOriginal.direction)
        val origById = overriddenOriginal.nodes.associateBy { it.node.id }
        assertTrue(origById.getValue("A").rect.centerX < origById.getValue("B").rect.centerX)

        // Tapping toggle again returns to vertical on narrow phone.
        val narrowAfterSecondTap = MermaidOrientationPolicy.nextToggleOverride(
            currentlyVertical = false,
            viewportWidthDp = 390f,
        )
        assertTrue(
            MermaidOrientationPolicy.shouldUsePortraitVertical(
                diagram = diagram,
                viewportWidthDp = 390f,
                override = narrowAfterSecondTap,
            ),
        )

        // Wide screen starts original; tapping toggle switches to VERTICAL.
        val wideAfterFirstTap = MermaidOrientationPolicy.nextToggleOverride(
            currentlyVertical = false,
            viewportWidthDp = 720f,
        )
        assertEquals(MermaidOrientationOverride.VERTICAL, wideAfterFirstTap)
        val wideVertical = MermaidLayoutEngine.layoutForViewport(
            diagram = diagram,
            viewportWidthDp = 720f,
            orientationOverride = wideAfterFirstTap,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.TOP_DOWN, wideVertical.direction)
    }

    @Test
    fun verticalFlowchartsAndNonGraphDiagrams_stayUntouched() {
        val td = (MermaidParser.parse("flowchart TD\n  A --> B --> C") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(td))
        assertFalse(MermaidOrientationPolicy.shouldUsePortraitVertical(td, 360f, MermaidOrientationOverride.AUTO))
        assertEquals(
            MermaidFlowDirection.TOP_DOWN,
            (MermaidLayoutEngine.layoutForViewport(td, 360f) as MermaidLayout.GraphLayout).direction,
        )

        val bt = (MermaidParser.parse("flowchart BT\n  A --> B --> C") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(bt))
        assertEquals(
            MermaidFlowDirection.BOTTOM_TOP,
            (MermaidLayoutEngine.layoutForViewport(bt, 360f) as MermaidLayout.GraphLayout).direction,
        )

        val defaultState = (MermaidParser.parse("stateDiagram-v2\n  [*] --> Idle\n  Idle --> Done") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(defaultState))

        val sequence = (MermaidParser.parse("sequenceDiagram\n  A->>B: Ping\n  B-->>A: Pong") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(sequence))
        assertTrue(MermaidLayoutEngine.layoutForViewport(sequence, 360f) is MermaidLayout.SequenceLayout)

        val xy = (MermaidParser.parse("xychart-beta\n  x-axis [Q1, Q2]\n  bar [10, 20]") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(xy))
        assertTrue(MermaidLayoutEngine.layoutForViewport(xy, 360f) is MermaidLayout.XYChartLayout)

        val cls = (MermaidParser.parse("classDiagram\n  Animal <|-- Dog") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(cls))

        val er = (MermaidParser.parse("erDiagram\n  USER ||--o{ ORDER : places") as MermaidParseResult.Ready).diagram
        assertFalse(MermaidOrientationPolicy.supportsPortraitVerticalReflow(er))
    }

    @Test
    fun compoundSubgraphHorizontalFlowchart_reflowsVerticallyWithoutOverlapAndRendersLightAndDark() {
        val diagram = (MermaidParser.parse(horizontalKoreanSubgraphFlowchart) as MermaidParseResult.Ready).diagram
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(diagram))

        val reflowedDiagram = MermaidOrientationPolicy.reflowForPortraitVertical(diagram)
        assertEquals(MermaidFlowDirection.TOP_DOWN, reflowedDiagram.direction)
        val reflowedSgById = reflowedDiagram.subgraphs.associateBy { it.id }
        assertNull("Inherited subgraph direction remains null to inherit TD", reflowedSgById.getValue("IN").direction)
        assertEquals(MermaidFlowDirection.TOP_DOWN, reflowedSgById.getValue("PROC").direction)
        assertEquals(MermaidFlowDirection.BOTTOM_TOP, reflowedSgById.getValue("OUT").direction)

        val originalLayout = MermaidLayoutEngine.layoutForViewport(diagram, viewportWidthDp = 720f) as MermaidLayout.GraphLayout
        val portraitLayout = MermaidLayoutEngine.layoutForViewport(diagram, viewportWidthDp = 390f) as MermaidLayout.GraphLayout

        assertEquals(MermaidFlowDirection.LEFT_RIGHT, originalLayout.direction)
        assertEquals(MermaidFlowDirection.TOP_DOWN, portraitLayout.direction)
        assertEquals(3, portraitLayout.subgraphs.size)

        // Subgraphs IN -> PROC -> OUT stack vertically from top to bottom.
        val sgRects = portraitLayout.subgraphs.associateBy { it.subgraph.id }
        val inBox = sgRects.getValue("IN")
        val procBox = sgRects.getValue("PROC")
        val outBox = sgRects.getValue("OUT")
        assertTrue("IN must sit above PROC", inBox.rect.bottom <= procBox.rect.top)
        assertTrue("PROC must sit above OUT", procBox.rect.bottom <= outBox.rect.top)

        // Portrait compound layout is drastically narrower and taller than original LR.
        assertTrue(
            "Portrait width (${portraitLayout.width}) should be narrower than original LR (${originalLayout.width})",
            portraitLayout.width < originalLayout.width * 0.65f,
        )
        assertTrue(
            "Portrait height (${portraitLayout.height}) should exceed width (${portraitLayout.width})",
            portraitLayout.height > portraitLayout.width,
        )

        // Zero pairwise node overlaps.
        for (i in portraitLayout.nodes.indices) {
            for (j in i + 1 until portraitLayout.nodes.size) {
                val a = portraitLayout.nodes[i]
                val b = portraitLayout.nodes[j]
                assertFalse(
                    "Nodes ${a.node.id} and ${b.node.id} must not overlap",
                    rectsOverlap(a.rect, b.rect),
                )
            }
        }

        // Zero pairwise sibling subgraph overlaps.
        for (i in portraitLayout.subgraphs.indices) {
            for (j in i + 1 until portraitLayout.subgraphs.size) {
                val a = portraitLayout.subgraphs[i]
                val b = portraitLayout.subgraphs[j]
                assertFalse(
                    "Subgraphs ${a.subgraph.id} and ${b.subgraph.id} must not overlap",
                    rectsOverlap(a.rect, b.rect),
                )
            }
        }

        // Strict parent containment below subgraph title header and multiline Korean wrapping.
        val positionedNodes = portraitLayout.nodes.associateBy { it.node.id }
        assertTrue("Korean <br/> label should wrap into >= 2 lines", positionedNodes.getValue("A").wrappedLines.size >= 2)
        assertTrue("Subgraph IN title with <br/> should wrap into >= 2 lines", inBox.titleLines.size >= 2)
        for (sg in reflowedDiagram.subgraphs) {
            val sgBox = sgRects.getValue(sg.id)
            for (memberId in sg.nodeIds) {
                val memberRect = positionedNodes.getValue(memberId).rect
                assertTrue(
                    "Node $memberId must be contained inside subgraph ${sg.id}",
                    rectContains(sgBox.rect, memberRect),
                )
                assertTrue(
                    "Node $memberId top must be below subgraph ${sg.id} title",
                    memberRect.top > sgBox.titlePos.y,
                )
            }
        }

        // OUT had direction RL -> BT, so G sits below H inside OUT.
        assertTrue(
            "OUT subgraph RL->BT should place G below H",
            positionedNodes.getValue("G").rect.centerY > positionedNodes.getValue("H").rect.centerY,
        )

        // Light and Dark bitmap rendering succeeds cleanly.
        val lightBitmap = renderMermaidToBitmap(portraitLayout, MermaidThemePalette.from(GoatTokens.LightColors), longestSidePx = 640)
        val darkBitmap = renderMermaidToBitmap(portraitLayout, MermaidThemePalette.from(GoatTokens.DarkColors), longestSidePx = 640)
        assertEquals(640, max(lightBitmap.width, lightBitmap.height))
        assertEquals(640, max(darkBitmap.width, darkBitmap.height))
        assertTrue("Portrait bitmap should be taller than wide", lightBitmap.height > lightBitmap.width)
    }

    @Test
    fun computeMermaidRenderState_cachesOriginalAndPortraitLayoutsOnlyWhenReflowable() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val lrState = computeMermaidRenderState("flowchart LR\n  A --> B --> C", dispatcher)
        assertTrue(lrState is MermaidRenderState.Ready)
        val lrReady = lrState as MermaidRenderState.Ready
        assertTrue(lrReady.canReflowPortraitVertical)
        assertNotNull(lrReady.portraitVerticalLayout)
        assertEquals(
            MermaidFlowDirection.LEFT_RIGHT,
            (lrReady.originalLayout as MermaidLayout.GraphLayout).direction,
        )
        assertEquals(
            MermaidFlowDirection.TOP_DOWN,
            (lrReady.portraitVerticalLayout as MermaidLayout.GraphLayout).direction,
        )

        val tdState = computeMermaidRenderState("flowchart TD\n  A --> B --> C", dispatcher)
        val tdReady = tdState as MermaidRenderState.Ready
        assertFalse(tdReady.canReflowPortraitVertical)
        assertNull(tdReady.portraitVerticalLayout)

        val seqState = computeMermaidRenderState("sequenceDiagram\n  A->>B: Hi", dispatcher)
        val seqReady = seqState as MermaidRenderState.Ready
        assertFalse(seqReady.canReflowPortraitVertical)
        assertNull(seqReady.portraitVerticalLayout)

        // resolveLayout switches cleanly across the 520dp threshold and user overrides.
        val narrowResolved = MermaidOrientationPolicy.resolveLayout(
            originalLayout = lrReady.originalLayout,
            portraitVerticalLayout = lrReady.portraitVerticalLayout,
            viewportWidthDp = 390f,
            override = MermaidOrientationOverride.AUTO,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.TOP_DOWN, narrowResolved.direction)

        val wideResolved = MermaidOrientationPolicy.resolveLayout(
            originalLayout = lrReady.originalLayout,
            portraitVerticalLayout = lrReady.portraitVerticalLayout,
            viewportWidthDp = 520f,
            override = MermaidOrientationOverride.AUTO,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, wideResolved.direction)

        val originalOverrideResolved = MermaidOrientationPolicy.resolveLayout(
            originalLayout = lrReady.originalLayout,
            portraitVerticalLayout = lrReady.portraitVerticalLayout,
            viewportWidthDp = 390f,
            override = MermaidOrientationOverride.ORIGINAL,
        ) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, originalOverrideResolved.direction)
    }

    @Test
    fun nestedHorizontalSubgraphInsideVerticalFlowchart_reflowsCleanlyAndToggleCopyMatchesLocale() {
        val source = """
            flowchart TB
              subgraph OUTER["외부 오케스트레이터"]
                subgraph INNER["내부 파이프라인"]
                  direction LR
                  S1["단계 1<br/>파싱"] --> S2["단계 2<br/>레이아웃"] --> S3["단계 3<br/>렌더링"]
                end
                subgraph TAIL["완료"]
                  S4["출력"]
                end
                S3 --> S4
              end
        """.trimIndent()
        val diagram = (MermaidParser.parse(source) as MermaidParseResult.Ready).diagram
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(diagram))

        val wideLayout = MermaidLayoutEngine.layoutForViewport(diagram, viewportWidthDp = 720f) as MermaidLayout.GraphLayout
        val narrowLayout = MermaidLayoutEngine.layoutForViewport(diagram, viewportWidthDp = 390f) as MermaidLayout.GraphLayout

        val wideNodes = wideLayout.nodes.associateBy { it.node.id }
        assertTrue(wideNodes.getValue("S1").rect.centerX < wideNodes.getValue("S2").rect.centerX)
        assertTrue(wideNodes.getValue("S2").rect.centerX < wideNodes.getValue("S3").rect.centerX)

        val narrowNodes = narrowLayout.nodes.associateBy { it.node.id }
        assertTrue(narrowNodes.getValue("S1").rect.centerY < narrowNodes.getValue("S2").rect.centerY)
        assertTrue(narrowNodes.getValue("S2").rect.centerY < narrowNodes.getValue("S3").rect.centerY)
        assertTrue(narrowLayout.width < wideLayout.width)

        val sgById = narrowLayout.subgraphs.associateBy { it.subgraph.id }
        assertTrue(rectContains(sgById.getValue("OUTER").rect, sgById.getValue("INNER").rect))
        assertTrue(rectContains(sgById.getValue("OUTER").rect, sgById.getValue("TAIL").rect))
        assertFalse(rectsOverlap(sgById.getValue("INNER").rect, sgById.getValue("TAIL").rect))

        // Verify compact toggle copy in English and Korean locales.
        val enVert = MermaidOrientationPolicy.toggleCopy(useVertical = true, isKorean = false)
        val enOrig = MermaidOrientationPolicy.toggleCopy(useVertical = false, isKorean = false)
        assertEquals("Vertical", enVert.activeLabel)
        assertEquals("Original", enOrig.activeLabel)

        val koVert = MermaidOrientationPolicy.toggleCopy(useVertical = true, isKorean = true)
        val koOrig = MermaidOrientationPolicy.toggleCopy(useVertical = false, isKorean = true)
        assertEquals("세로", koVert.activeLabel)
        assertEquals("원본", koOrig.activeLabel)
    }

    @Test
    fun renderMermaidBitmapAsync_dispatchesOffMainThreadAndReflectsLightDarkThemeSwitch() = runTest {
        val testDispatcher = StandardTestDispatcher(testScheduler)
        var dispatchedBlocks = 0
        val trackingDispatcher = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                dispatchedBlocks++
                testDispatcher.dispatch(context, block)
            }
        }

        val diagram = (MermaidParser.parse(horizontalKoreanSubgraphFlowchart) as MermaidParseResult.Ready).diagram
        val portraitLayout = MermaidLayoutEngine.layoutForViewport(diagram, viewportWidthDp = 390f)
        val lightTheme = MermaidThemePalette.from(GoatTokens.LightColors)
        val darkTheme = MermaidThemePalette.from(GoatTokens.DarkColors)

        val lightBitmap = checkNotNull(renderMermaidBitmapAsync(
            layout = portraitLayout,
            theme = lightTheme,
            longestSidePx = 512,
            dispatcher = trackingDispatcher,
        ))
        val darkBitmap = checkNotNull(renderMermaidBitmapAsync(
            layout = portraitLayout,
            theme = darkTheme,
            longestSidePx = 512,
            dispatcher = trackingDispatcher,
        ))

        assertTrue("Expected bitmap export to dispatch onto worker dispatcher", dispatchedBlocks >= 2)
        assertEquals(lightTheme.background.toArgb(), lightBitmap.getPixel(0, 0))
        assertEquals(darkTheme.background.toArgb(), darkBitmap.getPixel(0, 0))
        assertTrue(lightBitmap.height > lightBitmap.width)
        assertTrue(darkBitmap.height > darkBitmap.width)
    }

    private fun rectsOverlap(a: MermaidRect, b: MermaidRect): Boolean =
        a.left < b.right - 0.5f &&
            a.right > b.left + 0.5f &&
            a.top < b.bottom - 0.5f &&
            a.bottom > b.top + 0.5f

    private fun rectContains(outer: MermaidRect, inner: MermaidRect): Boolean =
        inner.left >= outer.left - 0.5f &&
            inner.top >= outer.top - 0.5f &&
            inner.right <= outer.right + 0.5f &&
            inner.bottom <= outer.bottom + 0.5f
}
