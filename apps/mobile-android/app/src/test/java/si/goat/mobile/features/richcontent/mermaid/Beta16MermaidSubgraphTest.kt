package si.goat.mobile.features.richcontent.mermaid

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.max

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta16MermaidSubgraphTest {
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    private val fourSubgraphKoreanFlowchart = """
        flowchart TB
          subgraph GROK["Grok Bot (v1.12.1) – 대화형"]
            direction TB
            G1["사용자 입력<br/>텔레그램 / 앱"] --> G2["의도 분석<br />컨텍스트 로드"]
            G2 --> G3["응답 스트리밍<br>도구 호출 → 결과"]
          end

          subgraph MAUS["Maus 스케줄러 – 이벤트 라우터"]
            direction TB
            M1["웹훅 / 크론 수신<br/>payload: JSON"] --> M2["필터링 & 중복 제거"]
            M2 --> M4{"전달 모드"}
            M4 -->|run| M5["봇 실행 (대기열 캡)"]
            M4 -->|notify| M6["알림 전송<br/>푸시 / 배지"]
          end

          subgraph OPEN["Open Runtime – 격리 실행기"]
            direction LR
            O1["샌드박스 워커<br/>CPU/RAM 제한"] --> O2["결과 아티팩트<br/>저장소: S3/로컬"]
          end

          subgraph GOAT["GOAT Host – 통합 오케스트레이터"]
            direction TB
            H1["스레드 상태 머신<br/>동기화 → UI"] --> H2["기기 브로드캐스트<br/>iOS / Android"]
          end

          G3 -->|trigger| M1
          M5 --> O1
          O2 --> H1
          M6 --> H2

          classDef accent fill:#115EA6,color:#fff
          class G1,M4 accent
          style H1 stroke-width:2px
          linkStyle 0 stroke:#888
          click H2 "https://goat.si" "Open"
    """.trimIndent()

    @Test
    fun parseAndLayout_fourSubgraphKoreanFlowchart_succeedsWithNonOverlappingBoxes() {
        val result = MermaidParser.parse(fourSubgraphKoreanFlowchart)
        assertTrue("Expected Ready for 4-subgraph Korean flowchart, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(MermaidDiagramType.FLOWCHART, diagram.diagramType)
        assertEquals(4, diagram.subgraphs.size)
        assertEquals(listOf("GROK", "MAUS", "OPEN", "GOAT"), diagram.subgraphs.map { it.id })
        assertEquals("Grok Bot (v1.12.1) – 대화형", diagram.subgraphs[0].title)

        // Ensure 'end' and directives did not fabricate bogus nodes.
        val nodeIds = diagram.nodes.map { it.id }.toSet()
        assertFalse("'end' must not be parsed as a node", "end" in nodeIds)
        assertFalse("'style' must not be parsed as a node", "style" in nodeIds)
        assertFalse("'click' must not be parsed as a node", "click" in nodeIds)
        assertFalse("'class' must not be parsed as a node", "class" in nodeIds)

        val nodesById = diagram.nodes.associateBy { it.id }
        val m4 = assertNotNullAndGet(nodesById["M4"], "Expected M4 diamond node")
        assertEquals("전달 모드", m4.label)
        assertEquals(MermaidNodeShape.DIAMOND, m4.shape)

        val m5 = assertNotNullAndGet(nodesById["M5"], "Expected M5 node")
        assertEquals("봇 실행 (대기열 캡)", m5.label)

        val g1 = assertNotNullAndGet(nodesById["G1"], "Expected G1 node")
        assertEquals("사용자 입력\n텔레그램 / 앱", g1.label)
        assertFalse("Raw <br/> must be normalized", g1.label.contains("<br", ignoreCase = true))

        val g2 = assertNotNullAndGet(nodesById["G2"], "Expected G2 node")
        assertEquals("의도 분석\n컨텍스트 로드", g2.label)

        val g3 = assertNotNullAndGet(nodesById["G3"], "Expected G3 node")
        assertEquals("응답 스트리밍\n도구 호출 → 결과", g3.label)

        val runEdge = diagram.edges.firstOrNull { it.fromId == "M4" && it.toId == "M5" }
        assertNotNull("Expected M4 -->|run| M5 edge", runEdge)
        assertEquals("run", runEdge?.label)

        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.GraphLayout
        assertEquals(4, layout.subgraphs.size)
        assertTrue(layout.width > 0f && layout.width.isFinite())
        assertTrue(layout.height > 0f && layout.height.isFinite())

        // Verify multiline Korean labels produce >1 wrapped line and taller rects.
        val positionedNodes = layout.nodes.associateBy { it.node.id }
        val g1Positioned = positionedNodes.getValue("G1")
        assertTrue("G1 should wrap into at least 2 lines", g1Positioned.wrappedLines.size >= 2)
        assertTrue("Multiline node height should exceed single-line height", g1Positioned.rect.height > 44f)

        // Verify zero pairwise node overlaps.
        for (i in layout.nodes.indices) {
            for (j in i + 1 until layout.nodes.size) {
                val a = layout.nodes[i]
                val b = layout.nodes[j]
                assertFalse(
                    "Nodes ${a.node.id} (${a.rect}) and ${b.node.id} (${b.rect}) must not overlap",
                    rectsOverlap(a.rect, b.rect),
                )
            }
        }

        // Verify zero pairwise sibling subgraph overlaps.
        for (i in layout.subgraphs.indices) {
            for (j in i + 1 until layout.subgraphs.size) {
                val a = layout.subgraphs[i]
                val b = layout.subgraphs[j]
                assertFalse(
                    "Subgraphs ${a.subgraph.id} (${a.rect}) and ${b.subgraph.id} (${b.rect}) must not overlap",
                    rectsOverlap(a.rect, b.rect),
                )
            }
        }

        // Verify every member node is strictly contained inside its subgraph rect below header.
        val subgraphRects = layout.subgraphs.associateBy { it.subgraph.id }
        for (sg in diagram.subgraphs) {
            val sgBox = subgraphRects.getValue(sg.id)
            assertTrue("Subgraph ${sg.id} must have at least 1 member node", sg.nodeIds.isNotEmpty())
            for (memberId in sg.nodeIds) {
                val memberRect = positionedNodes.getValue(memberId).rect
                assertTrue(
                    "Node $memberId ($memberRect) must fit inside subgraph ${sg.id} (${sgBox.rect})",
                    rectContains(sgBox.rect, memberRect),
                )
                assertTrue(
                    "Node $memberId top (${memberRect.top}) must be below header title Y (${sgBox.titlePos.y})",
                    memberRect.top > sgBox.titlePos.y,
                )
            }
        }

        // Render bitmaps in Light and Dark themes cleanly.
        val lightBitmap = renderMermaidToBitmap(layout, MermaidThemePalette.from(GoatTokens.LightColors), longestSidePx = 640)
        val darkBitmap = renderMermaidToBitmap(layout, MermaidThemePalette.from(GoatTokens.DarkColors), longestSidePx = 640)
        assertEquals(640, max(lightBitmap.width, lightBitmap.height))
        assertEquals(640, max(darkBitmap.width, darkBitmap.height))
    }

    @Test
    fun parseAndLayout_nestedSubgraphsAndHeaderVariants_preservesHierarchyWithoutOverlap() {
        val source = """
            flowchart TD
              subgraph "Outer Layer"
                subgraph INNER["내부 파이프라인"]
                  direction LR
                  A["입력<br/>검증"] --> B["변환"]
                end
                subgraph BARE_ID
                  C["출력"]
                end
                B --> C
              end
              EXT["외부 노드"] --> A
        """.trimIndent()

        val result = MermaidParser.parse(source)
        assertTrue("Expected Ready for nested subgraphs, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(3, diagram.subgraphs.size)
        val outer = diagram.subgraphs.first { it.title == "Outer Layer" }
        val inner = diagram.subgraphs.first { it.id == "INNER" }
        val bare = diagram.subgraphs.first { it.id == "BARE_ID" }
        assertEquals(null, outer.parentId)
        assertEquals(outer.id, inner.parentId)
        assertEquals(outer.id, bare.parentId)
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, inner.direction)
        assertEquals("BARE_ID", bare.title)

        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.GraphLayout
        val sgById = layout.subgraphs.associateBy { it.subgraph.id }
        val outerBox = sgById.getValue(outer.id)
        val innerBox = sgById.getValue(inner.id)
        val bareBox = sgById.getValue(bare.id)

        assertTrue("INNER must be contained inside Outer Layer", rectContains(outerBox.rect, innerBox.rect))
        assertTrue("BARE_ID must be contained inside Outer Layer", rectContains(outerBox.rect, bareBox.rect))
        assertFalse("Sibling subgraphs INNER and BARE_ID must not overlap", rectsOverlap(innerBox.rect, bareBox.rect))

        val extRect = layout.nodes.first { it.node.id == "EXT" }.rect
        assertFalse("External node EXT must not overlap Outer Layer", rectsOverlap(extRect, outerBox.rect))

        // INNER has direction LR, so A must be left of B.
        val aRect = layout.nodes.first { it.node.id == "A" }.rect
        val bRect = layout.nodes.first { it.node.id == "B" }.rect
        assertTrue("A (${aRect.centerX}) should be left of B (${bRect.centerX}) in LR subgraph", aRect.centerX < bRect.centerX)
    }

    @Test
    fun parseAndLayout_sequenceControlBlocksAndNotes_succeedsWithoutError() {
        val source = """
            sequenceDiagram
              participant User as 사용자
              participant Bot as Grok Bot
              participant Host
              Note over User,Bot: 세션 시작<br/>인증 완료
              User->>Bot: 요청 전송
              alt 캐시 적중
                Bot-->>User: 즉시 응답
              else 캐시 미스
                loop 재시도 (최대 3회)
                  Bot->>Host: 도구 호출
                  opt 타임아웃 경고
                    Note right of Host: 지연 감지
                  end
                  Host-->>Bot: 결과 반환
                end
                par 로깅
                  Bot->>Host: 텔레메트리 기록
                and 응답 전달
                  Bot-->>User: 최종 응답
                end
              end
              rect rgb(240, 240, 240)
                critical 상태 저장
                  Host->>Host: 체크포인트 저장
                option 디스크 오류
                  Note left of Host: 복구 모드 전환
                end
              end
        """.trimIndent()

        val result = MermaidParser.parse(source)
        assertTrue("Expected Ready for sequence control blocks, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(MermaidDiagramType.SEQUENCE, diagram.diagramType)
        assertEquals(listOf("User", "Bot", "Host"), diagram.participants)
        assertEquals(7, diagram.sequenceMessages.size)
        assertTrue("Expected sequence control blocks to be parsed", diagram.sequenceBlocks.size >= 5)
        assertEquals(3, diagram.sequenceNotes.size)

        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.SequenceLayout
        assertTrue(layout.width > 0f && layout.width.isFinite())
        assertTrue(layout.height > 0f && layout.height.isFinite())
        assertTrue(layout.blocks.size >= 5)
        assertEquals(3, layout.notes.size)

        // Messages must be strictly ordered top-to-bottom without colliding Y coordinates.
        for (i in 1 until layout.messages.size) {
            assertTrue(
                "Message $i y (${layout.messages[i].y}) must be below message ${i - 1} y (${layout.messages[i - 1].y})",
                layout.messages[i].y > layout.messages[i - 1].y,
            )
        }

        val bitmap = renderMermaidToBitmap(layout, MermaidThemePalette.from(GoatTokens.DarkColors), longestSidePx = 640)
        assertEquals(640, max(bitmap.width, bitmap.height))
    }

    @Test
    fun parseAndLayout_subgraphEdgeEndpointsApostrophesAndInlineComments_succeedsCleanly() {
        val source = """
            flowchart LR
              subgraph SRC["User's Source"]
                S1[User's Input] --> S2[Validate] %% inline comment
              end
              subgraph DST["Target"]
                D1[Save]
              end
              SRC -->|batch| DST
        """.trimIndent()

        val result = MermaidParser.parse(source)
        assertTrue("Expected Ready, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(2, diagram.subgraphs.size)
        // Bare subgraph references in `SRC -->|batch| DST` must not fabricate duplicate nodes.
        assertEquals(setOf("S1", "S2", "D1"), diagram.nodes.map { it.id }.toSet())
        assertEquals("User's Input", diagram.nodes.first { it.id == "S1" }.label)

        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.GraphLayout
        assertEquals(2, layout.subgraphs.size)
        assertEquals(2, layout.edges.size)
        assertFalse(rectsOverlap(layout.subgraphs[0].rect, layout.subgraphs[1].rect))
    }

    @Test
    fun parseFlowchart_excessiveSubgraphs_returnsBoundedError() {
        val excessive = buildString {
            append("flowchart TD\n")
            repeat(MAX_MERMAID_SUBGRAPHS + 2) { i ->
                append("subgraph S$i\n  n$i\nend\n")
            }
        }
        val result = MermaidParser.parse(excessive)
        assertTrue("Expected Error above subgraph cap, got $result", result is MermaidParseResult.Error)
    }

    @Test
    fun sequenceTimeline_preservesDividerPresenceBlockBoundariesAndNoteOrdering() {
        // 1. Divider before first message in a block (`else Miss` after a note, 0 messages before it).
        val beforeFirstMsg = MermaidParser.parse(
            """
            sequenceDiagram
              alt Cached
                Note over A,B: Hit
              else Miss
                A->>B: Fetch
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout1 = MermaidLayoutEngine.layout(beforeFirstMsg.diagram) as MermaidLayout.SequenceLayout
        assertEquals(1, layout1.blocks.size)
        assertEquals(1, layout1.blocks[0].dividers.size)
        val elseY1 = layout1.blocks[0].dividers[0].y
        assertTrue("Note must be above else divider", layout1.notes[0].rect.bottom <= elseY1)
        assertTrue("Fetch message must be below else divider", layout1.messages[0].y > elseY1)

        // 2. Outer divider after closed inner block must sit below the inner block box.
        val outerAfterInner = MermaidParser.parse(
            """
            sequenceDiagram
              alt A
                loop Retry
                  A->>B: Try
                end
              else B
                A->>B: Fallback
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout2 = MermaidLayoutEngine.layout(outerAfterInner.diagram) as MermaidLayout.SequenceLayout
        val altBox = layout2.blocks.first { it.block.kind == "alt" }
        val loopBox = layout2.blocks.first { it.block.kind == "loop" }
        assertEquals(1, altBox.dividers.size)
        assertTrue(
            "loop bottom (${loopBox.rect.bottom}) must be above outer else divider (${altBox.dividers[0].y})",
            loopBox.rect.bottom <= altBox.dividers[0].y,
        )

        // 3. Note after closed inner block inside outer block must sit outside inner block.
        val noteAfterInner = MermaidParser.parse(
            """
            sequenceDiagram
              alt Outer
                opt Inner
                  A->>B: msg
                end
                Note over A,B: After
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout3 = MermaidLayoutEngine.layout(noteAfterInner.diagram) as MermaidLayout.SequenceLayout
        val outer3 = layout3.blocks.first { it.block.kind == "alt" }
        val inner3 = layout3.blocks.first { it.block.kind == "opt" }
        val afterNote = layout3.notes.single()
        assertTrue("Note must be below closed inner block", afterNote.rect.top >= inner3.rect.bottom)
        assertTrue("Outer block must contain note", rectContains(outer3.rect, afterNote.rect))

        // 4. Note before `else` must stay in branch A above the `else` divider.
        val noteBeforeElse = MermaidParser.parse(
            """
            sequenceDiagram
              alt A
                A->>B: m1
                Note over A,B: End of A
              else B
                B->>A: m2
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout4 = MermaidLayoutEngine.layout(noteBeforeElse.diagram) as MermaidLayout.SequenceLayout
        val elseY4 = layout4.blocks.single().dividers.single().y
        assertTrue("Note before else must sit above else divider", layout4.notes.single().rect.bottom <= elseY4)

        // 5. Self-message on rightmost participant inside critical block must stay inside block right edge.
        val selfInsideBlock = MermaidParser.parse(
            """
            sequenceDiagram
              participant User
              participant Host
              critical 상태 저장
                Host->>Host: 체크포인트 저장
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout5 = MermaidLayoutEngine.layout(selfInsideBlock.diagram) as MermaidLayout.SequenceLayout
        val criticalBox = layout5.blocks.single()
        val selfMsg = layout5.messages.single()
        val expectedSelfLabelRight = selfMsg.fromX + 44f + MermaidTextMeasure.estimateTextWidth("체크포인트 저장", 12f)
        assertTrue(
            "Critical block right (${criticalBox.rect.right}) must contain self-message label ($expectedSelfLabelRight)",
            criticalBox.rect.right >= expectedSelfLabelRight,
        )
    }

    @Test
    fun parseAndLayout_cGateEdgeCases_directionInheritanceRootOwnershipInlineArrowsAndCaps() {
        // 1. Nested subgraph inherits parent `direction LR` during edge routing.
        val inheritedDir = MermaidParser.parse(
            """
            flowchart TD
              subgraph OUTER
                direction LR
                subgraph INNER
                  A["Alpha"] --> B["Beta"]
                  A --> C["Gamma<br/>Tall<br/>Node"]
                end
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val dirLayout = MermaidLayoutEngine.layout(inheritedDir.diagram) as MermaidLayout.GraphLayout
        val aRect = dirLayout.nodes.first { it.node.id == "A" }.rect
        val bRect = dirLayout.nodes.first { it.node.id == "B" }.rect
        val abEdge = dirLayout.edges.first { it.edge.fromId == "A" && it.edge.toId == "B" }
        assertEquals(aRect.right, abEdge.start.x, 0.5f)
        assertEquals(bRect.left, abEdge.end.x, 0.5f)

        // 2. Root-level explicit node ownership stays at root when referenced inside subgraphs.
        val rootOwned = MermaidParser.parse(
            """
            flowchart TD
              EXT1["External 1"]
              subgraph S1["Group"]
                EXT1 --> A["Inner A"]
                A --> EXT2
              end
              EXT2["External 2"] --> B["Root B"]
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val s1Members = rootOwned.diagram.subgraphs.single().nodeIds.toSet()
        assertEquals(setOf("A"), s1Members)

        // 3. Variable-length inline arrows (`---->`, `====>`, `--x`, `.-`).
        val inlineArrows = MermaidParser.parse(
            """
            flowchart LR
              A -- "yes" ----> B == "fast" ====> C -- stop --x D -. note .- E
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(listOf("A", "B", "C", "D", "E"), inlineArrows.diagram.nodes.map { it.id })
        assertEquals(4, inlineArrows.diagram.edges.size)
        assertEquals(listOf("yes", "fast", "stop", "note"), inlineArrows.diagram.edges.map { it.label })
        assertEquals(listOf(true, true, true, false), inlineArrows.diagram.edges.map { it.hasArrowhead })
        assertTrue(inlineArrows.diagram.edges[1].isThick)
        assertTrue(inlineArrows.diagram.edges[3].isDashed)

        // 4. Sequence block cap overflow returns Error instead of corrupting nesting.
        val seqOverCap = buildString {
            append("sequenceDiagram\n")
            repeat(MAX_MERMAID_SUBGRAPHS + 2) { i ->
                append("opt B$i\n  A->>B: m$i\nend\n")
            }
        }
        assertTrue(MermaidParser.parse(seqOverCap) is MermaidParseResult.Error)

        // 5. Long unwrapped sequence block label renders swiftly via fast ellipsize.
        val longLabel = "긴라벨".repeat(1_000)
        val longSeq = MermaidParser.parse("sequenceDiagram\n  alt $longLabel\n    A->>B: hi\n  end") as MermaidParseResult.Ready
        val longBitmap = renderMermaidToBitmap(
            MermaidLayoutEngine.layout(longSeq.diagram),
            MermaidThemePalette.from(GoatTokens.LightColors),
            longestSidePx = 512,
        )
        assertEquals(512, max(longBitmap.width, longBitmap.height))

        // 6. Antiparallel edges (both cyclic stacked and equal-Y horizontal) separate symmetrically.
        val anti = MermaidParser.parse(
            """
            flowchart TD
              R --> A
              R --> B
              A -->|fwd| B
              B -->|rev| A
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val antiLayout = MermaidLayoutEngine.layout(anti.diagram) as MermaidLayout.GraphLayout
        val fwd = antiLayout.edges.first { it.edge.fromId == "A" && it.edge.toId == "B" }
        val rev = antiLayout.edges.first { it.edge.fromId == "B" && it.edge.toId == "A" }
        val controlDist = kotlin.math.hypot(fwd.control.x - rev.control.x, fwd.control.y - rev.control.y)
        assertTrue(
            "Antiparallel edges must have distinct control points (${fwd.control} vs ${rev.control})",
            controlDist > 10f,
        )

        val rectLeft = MermaidRect(0f, 100f, 90f, 142f)
        val rectRight = MermaidRect(180f, 100f, 270f, 142f)
        val sameRowFwd = MermaidSubgraphLayout.routeSmartEdge(
            edge = MermaidEdge("e0", "A", "B", label = "fwd"),
            from = rectLeft,
            to = rectRight,
            direction = MermaidFlowDirection.TOP_DOWN,
            parallelIndex = 0,
            parallelCount = 2,
        )
        val sameRowRev = MermaidSubgraphLayout.routeSmartEdge(
            edge = MermaidEdge("e1", "B", "A", label = "rev"),
            from = rectRight,
            to = rectLeft,
            direction = MermaidFlowDirection.TOP_DOWN,
            parallelIndex = 1,
            parallelCount = 2,
        )
        assertTrue(
            "Equal-Y antiparallel edges must separate in Y (${sameRowFwd.control.y} vs ${sameRowRev.control.y})",
            kotlin.math.abs(sameRowFwd.control.y - sameRowRev.control.y) > 20f,
        )

        // 7. Crafted duplicate subgraph IDs (`S`, `S-2`, `S`) all survive without collision.
        val dupIds = MermaidParser.parse(
            """
            flowchart TD
              subgraph S
                N1
              end
              subgraph S-2
                N2
              end
              subgraph S
                N3
              end
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(3, dupIds.diagram.subgraphs.size)
        assertEquals(3, dupIds.diagram.subgraphs.map { it.id }.toSet().size)
        val dupLayout = MermaidLayoutEngine.layout(dupIds.diagram) as MermaidLayout.GraphLayout
        assertEquals(3, dupLayout.subgraphs.size)
    }

    private fun rectsOverlap(a: MermaidRect, b: MermaidRect): Boolean {
        val eps = 0.5f
        return a.left < b.right - eps &&
            a.right > b.left + eps &&
            a.top < b.bottom - eps &&
            a.bottom > b.top + eps
    }

    private fun rectContains(outer: MermaidRect, inner: MermaidRect): Boolean {
        val eps = 0.5f
        return inner.left >= outer.left - eps &&
            inner.right <= outer.right + eps &&
            inner.top >= outer.top - eps &&
            inner.bottom <= outer.bottom + eps
    }

    private fun <T> assertNotNullAndGet(value: T?, message: String): T {
        assertNotNull(message, value)
        return value!!
    }
}
