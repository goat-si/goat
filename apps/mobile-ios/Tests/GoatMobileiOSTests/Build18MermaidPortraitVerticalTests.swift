import ImageIO
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

final class Build18MermaidPortraitVerticalTests: XCTestCase {
    static let junKoreanFlowchartLR = """
    flowchart LR
      A["고객 피드백 수집"] --> B["우선순위 판단"]
      B --> C{"핵심 지표에 영향?"}
      C -- "예" --> D["빠른 프로토타입"]
      C -- "아니오" --> E["백로그 보관"]
      D --> F["실사용자 검증"]
      F --> G["정식 배포"]
    """

    static let koreanSubgraphsFlowchartLR = """
    flowchart LR
      subgraph INGEST["1단계: 입력 수집"]
        direction LR
        A1["모바일 채팅<br/>피드백 수집"] --> A2["중복 필터링<br/>및 태깅"]
      end
      subgraph REVIEW["2단계: 우선순위 검증"]
        direction LR
        B1{"핵심 지표<br/>영향 여부?"} -->|예| B2["빠른 프로토타입<br/>실험 착수"]
        B1 -->|아니오| B3["백로그 보관"]
      end
      subgraph SHIP["3단계: 배포"]
        C1["실사용자 검증"] --> C2["정식 배포"]
      end
      A2 --> B1
      B2 --> C1
    """

    static let disconnectedSubgraphsLR = """
    flowchart LR
      subgraph CLIENT["클라이언트 (iOS)"]
        C1["마크다운 파서"] --> C2["네이티브 캔버스"]
      end
      subgraph HOST["호스트 엔진"]
        H1["메시지 수신"] --> H2["스트리밍 전송"]
      end
    """

    // MARK: - 1. Portrait Reflow Policy & Thresholds

    func testFlowchartLRReflowsVerticallyOnPhonePortraitAndPreservesLROnWideOrOriginal() throws {
        let diagram = MermaidParser.parse(Self.junKoreanFlowchartLR)
        XCTAssertTrue(diagram.supportsPortraitVerticalReflow)
        XCTAssertEqual(diagram.direction, .leftRight)

        // Portrait phone viewport (390pt < 520pt) -> automatic TD vertical reflow.
        let portrait = MermaidGraphLayoutEngine.layoutGraph(diagram, availableWidth: 390)
        XCTAssertEqual(portrait.direction, .topDown)
        XCTAssertGreaterThan(portrait.height, portrait.width, "Portrait vertical reflow must be taller than wide")
        XCTAssertLessThanOrEqual(portrait.width, 390, "Portrait reflow should fit comfortably on 390pt phone width without extreme shrink")

        let portraitByID = Dictionary(uniqueKeysWithValues: portrait.nodes.map { ($0.id, $0) })
        let pA = try XCTUnwrap(portraitByID["A"])
        let pB = try XCTUnwrap(portraitByID["B"])
        let pC = try XCTUnwrap(portraitByID["C"])
        let pD = try XCTUnwrap(portraitByID["D"])
        let pE = try XCTUnwrap(portraitByID["E"])
        let pF = try XCTUnwrap(portraitByID["F"])
        let pG = try XCTUnwrap(portraitByID["G"])

        // Nodes stack cleanly top-to-bottom.
        XCTAssertLessThan(pA.rect.midY, pB.rect.midY)
        XCTAssertLessThan(pB.rect.midY, pC.rect.midY)
        XCTAssertLessThan(pC.rect.midY, pD.rect.midY)
        XCTAssertLessThan(pC.rect.midY, pE.rect.midY)
        XCTAssertLessThan(pD.rect.midY, pF.rect.midY)
        XCTAssertLessThan(pF.rect.midY, pG.rect.midY)
        XCTAssertFalse(pD.rect.intersects(pE.rect))

        // Pairwise non-overlap across all nodes.
        for i in 0..<portrait.nodes.count {
            for j in (i + 1)..<portrait.nodes.count {
                XCTAssertFalse(
                    portrait.nodes[i].rect.intersects(portrait.nodes[j].rect),
                    "Nodes \(portrait.nodes[i].id) and \(portrait.nodes[j].id) overlap"
                )
            }
        }

        // Wide tablet/landscape viewport (>= 520pt) preserves LR.
        let tablet = MermaidGraphLayoutEngine.layoutGraph(diagram, availableWidth: 520)
        XCTAssertEqual(tablet.direction, .leftRight)
        XCTAssertGreaterThan(tablet.width, tablet.height)
        let tabletByID = Dictionary(uniqueKeysWithValues: tablet.nodes.map { ($0.id, $0) })
        XCTAssertLessThan(try XCTUnwrap(tabletByID["A"]).rect.midX, try XCTUnwrap(tabletByID["B"]).rect.midX)

        // User-selected Original mode on 390pt portrait preserves LR.
        let originalOnPhone = MermaidGraphLayoutEngine.layoutGraph(
            diagram,
            availableWidth: 390,
            directionPreference: .original
        )
        XCTAssertEqual(originalOnPhone.direction, .leftRight)
        XCTAssertGreaterThan(originalOnPhone.width, originalOnPhone.height)

        // User-selected Vertical mode on wide viewport forces TD.
        let verticalOnTablet = MermaidGraphLayoutEngine.layoutGraph(
            diagram,
            availableWidth: 820,
            directionPreference: .vertical
        )
        XCTAssertEqual(verticalOnTablet.direction, .topDown)
        XCTAssertGreaterThan(verticalOnTablet.height, verticalOnTablet.width)
    }

    func testFlowchartRLMapsToBTOnPhonePortrait() throws {
        let source = """
        flowchart RL
          A["시작 단계"] --> B["검토 단계"] --> C["완료 단계"]
          C --> A
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertTrue(diagram.supportsPortraitVerticalReflow)
        XCTAssertEqual(diagram.direction, .rightLeft)

        let portrait = MermaidGraphLayoutEngine.layoutGraph(diagram, availableWidth: 390)
        XCTAssertEqual(portrait.direction, .bottomTop)
        XCTAssertGreaterThan(portrait.height, portrait.width)

        let byID = Dictionary(uniqueKeysWithValues: portrait.nodes.map { ($0.id, $0) })
        let a = try XCTUnwrap(byID["A"])
        let b = try XCTUnwrap(byID["B"])
        let c = try XCTUnwrap(byID["C"])
        // Bottom-to-top: A at bottom (largest midY), B in middle, C at top (smallest midY).
        XCTAssertGreaterThan(a.rect.midY, b.rect.midY)
        XCTAssertGreaterThan(b.rect.midY, c.rect.midY)

        // Forward edges A->B, B->C are forward; cycle C->A is backward.
        XCTAssertEqual(portrait.edges.first { $0.edge.fromID == "A" && $0.edge.toID == "B" }?.isBackward, false)
        XCTAssertEqual(portrait.edges.first { $0.edge.fromID == "B" && $0.edge.toID == "C" }?.isBackward, false)
        XCTAssertEqual(portrait.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "A" }?.isBackward, true)

        // Original preference preserves RL.
        let original = MermaidGraphLayoutEngine.layoutGraph(
            diagram,
            availableWidth: 390,
            directionPreference: .original
        )
        XCTAssertEqual(original.direction, .rightLeft)
        let origByID = Dictionary(uniqueKeysWithValues: original.nodes.map { ($0.id, $0) })
        XCTAssertGreaterThan(try XCTUnwrap(origByID["A"]).rect.midX, try XCTUnwrap(origByID["B"]).rect.midX)
    }

    func testStateDiagramLRReflowsVerticallyWhileTDAndSequenceStayUntouched() throws {
        let stateLR = MermaidParser.parse("""
        stateDiagram-v2
          direction LR
          [*] --> 대기
          대기 --> 처리중 : 요청
          처리중 --> 완료 : 성공
        """)
        XCTAssertTrue(stateLR.supportsPortraitVerticalReflow)
        let statePortrait = MermaidGraphLayoutEngine.layoutGraph(stateLR, availableWidth: 390)
        XCTAssertEqual(statePortrait.direction, .topDown)
        XCTAssertGreaterThan(statePortrait.height, statePortrait.width)

        let tdDiagram = MermaidParser.parse("flowchart TD\nA --> B --> C")
        XCTAssertFalse(tdDiagram.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: tdDiagram, availableWidth: 390))
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: tdDiagram, showSource: false, preRenderedSVG: nil))

        let btDiagram = MermaidParser.parse("flowchart BT\nA --> B --> C")
        XCTAssertFalse(btDiagram.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: btDiagram, showSource: false, preRenderedSVG: nil))

        let sequence = MermaidParser.parse("sequenceDiagram\nA->>B: hello\nB-->>A: world")
        XCTAssertFalse(sequence.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: sequence, showSource: false, preRenderedSVG: nil))

        let xyChart = MermaidParser.parse("xychart-beta\nx-axis [A, B]\nbar [1, 2]")
        XCTAssertFalse(xyChart.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: xyChart, showSource: false, preRenderedSVG: nil))

        // Toggle is shown only for horizontal diagrams in diagram mode without preRenderedSVG.
        XCTAssertTrue(MermaidDiagramView.isDirectionToggleVisible(for: stateLR, showSource: false, preRenderedSVG: nil))
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: stateLR, showSource: true, preRenderedSVG: nil))
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: stateLR, showSource: false, preRenderedSVG: "<svg/>"))
    }

    // MARK: - 2. Subgraphs Inside Horizontal Flowcharts Reflow Cleanly Vertically

    func testSubgraphsInsideFlowchartLRReflowVerticallyWithoutOverlapOrClipping() throws {
        let diagram = MermaidParser.parse(Self.koreanSubgraphsFlowchartLR)
        XCTAssertTrue(diagram.supportsPortraitVerticalReflow)
        XCTAssertEqual(diagram.subgraphs.count, 3)

        let portrait = MermaidGraphLayoutEngine.layoutGraph(diagram, availableWidth: 390)
        XCTAssertEqual(portrait.direction, .topDown)
        XCTAssertGreaterThan(portrait.height, portrait.width, "Reflowed subgraph pipeline must stack vertically")
        XCTAssertLessThanOrEqual(portrait.width, 390, "Reflowed subgraph pipeline must fit within 390pt phone width")

        let sgByID = Dictionary(uniqueKeysWithValues: portrait.subgraphs.map { ($0.id, $0) })
        let nodeByID = Dictionary(uniqueKeysWithValues: portrait.nodes.map { ($0.id, $0) })

        let ingest = try XCTUnwrap(sgByID["INGEST"])
        let review = try XCTUnwrap(sgByID["REVIEW"])
        let ship = try XCTUnwrap(sgByID["SHIP"])

        // Connected subgraphs stack top-to-bottom: INGEST -> REVIEW -> SHIP.
        XCTAssertLessThan(ingest.rect.maxY, review.rect.minY)
        XCTAssertLessThan(review.rect.maxY, ship.rect.minY)

        // Internal `direction LR` inside subgraphs also reflowed vertically (A1 above A2, C1 above C2).
        let a1 = try XCTUnwrap(nodeByID["A1"])
        let a2 = try XCTUnwrap(nodeByID["A2"])
        let c1 = try XCTUnwrap(nodeByID["C1"])
        let c2 = try XCTUnwrap(nodeByID["C2"])
        XCTAssertLessThan(a1.rect.midY, a2.rect.midY)
        XCTAssertLessThan(c1.rect.midY, c2.rect.midY)

        // Pairwise non-overlap across all subgraphs and all nodes, and strict member containment.
        for i in 0..<portrait.subgraphs.count {
            for j in (i + 1)..<portrait.subgraphs.count {
                XCTAssertFalse(
                    portrait.subgraphs[i].rect.intersects(portrait.subgraphs[j].rect),
                    "Subgraphs \(portrait.subgraphs[i].id) and \(portrait.subgraphs[j].id) overlap"
                )
            }
        }
        for i in 0..<portrait.nodes.count {
            for j in (i + 1)..<portrait.nodes.count {
                XCTAssertFalse(
                    portrait.nodes[i].rect.intersects(portrait.nodes[j].rect),
                    "Nodes \(portrait.nodes[i].id) and \(portrait.nodes[j].id) overlap"
                )
            }
        }
        for sg in diagram.subgraphs {
            let box = try XCTUnwrap(sgByID[sg.id])
            for memberID in sg.memberNodeIDs {
                let node = try XCTUnwrap(nodeByID[memberID])
                XCTAssertTrue(
                    box.rect.contains(node.rect),
                    "Subgraph \(sg.id) \(box.rect) must enclose member \(memberID) \(node.rect)"
                )
                XCTAssertGreaterThanOrEqual(node.rect.minY, box.rect.minY + box.headerHeight)
            }
        }

        // Disconnected subgraphs inside `flowchart LR` also stack top-to-bottom on portrait phone.
        let disconnected = MermaidParser.parse(Self.disconnectedSubgraphsLR)
        let disconnectedPortrait = MermaidGraphLayoutEngine.layoutGraph(disconnected, availableWidth: 390)
        XCTAssertEqual(disconnectedPortrait.direction, .topDown)
        XCTAssertGreaterThan(disconnectedPortrait.height, disconnectedPortrait.width)
        XCTAssertLessThanOrEqual(disconnectedPortrait.width, 390)
        let dSG = Dictionary(uniqueKeysWithValues: disconnectedPortrait.subgraphs.map { ($0.id, $0) })
        let clientBox = try XCTUnwrap(dSG["CLIENT"])
        let hostBox = try XCTUnwrap(dSG["HOST"])
        XCTAssertFalse(clientBox.rect.intersects(hostBox.rect))
        XCTAssertLessThan(clientBox.rect.maxY, hostBox.rect.minY, "Disconnected LR subgraphs must stack vertically on phone")
    }

    // MARK: - 3. Light & Dark 390pt Card PNG Evidence Rendering

    @MainActor
    func testPortraitVerticalCardsRenderCrisplyInLightAndDarkOn390ptPhoneWidth() throws {
        let evidenceDir = ProcessInfo.processInfo.environment["MERMAID_BUILD18_EVIDENCE_DIR"]

        func renderCard(
            source: String,
            width: CGFloat,
            preference: MermaidDirectionPreference = .auto,
            palette: GoatColorPalette,
            scheme: ColorScheme,
            filename: String
        ) throws -> CGImage {
            let view = MermaidDiagramView(
                source: source,
                availableWidth: width,
                initialDirectionPreference: preference
            )
            .padding(12)
            .frame(width: width, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .environment(\.threadFeedStaticRendering, true)

            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage)
            if let evidenceDir {
                let url = URL(fileURLWithPath: evidenceDir).appendingPathComponent(filename)
                let output = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(output, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(output))
            }
            return image
        }

        for (palette, scheme, suffix) in [
            (GoatColorPalette.light, ColorScheme.light, "light"),
            (GoatColorPalette.dark, ColorScheme.dark, "dark"),
        ] {
            let flowImg = try renderCard(
                source: Self.junKoreanFlowchartLR,
                width: 390,
                palette: palette,
                scheme: scheme,
                filename: "b18-flowchart-lr-portrait-\(suffix).png"
            )
            XCTAssertEqual(flowImg.width, 780)
            XCTAssertGreaterThan(flowImg.height, flowImg.width, "390pt portrait LR card must render tall vertical diagram")

            let subgraphImg = try renderCard(
                source: Self.koreanSubgraphsFlowchartLR,
                width: 390,
                palette: palette,
                scheme: scheme,
                filename: "b18-subgraph-lr-portrait-\(suffix).png"
            )
            XCTAssertEqual(subgraphImg.width, 780)
            XCTAssertGreaterThan(subgraphImg.height, subgraphImg.width, "390pt portrait subgraph LR card must render tall vertical diagram")
        }

        // Original mode on 390pt renders horizontal (shorter card height than vertical reflow).
        let originalImg = try renderCard(
            source: Self.junKoreanFlowchartLR,
            width: 390,
            preference: .original,
            palette: .light,
            scheme: .light,
            filename: "b18-flowchart-lr-original-light.png"
        )
        let portraitImg = try renderCard(
            source: Self.junKoreanFlowchartLR,
            width: 390,
            preference: .auto,
            palette: .light,
            scheme: .light,
            filename: "b18-flowchart-lr-portrait-check.png"
        )
        XCTAssertGreaterThan(portraitImg.height, originalImg.height * 2)
    }

    // MARK: - 4. Boundary Widths, Nested Subgraph Directions & Header Helpers

    func testViewportWidthResolutionThresholdBoundariesAndNestedSubgraphDirectionReflow() throws {
        let diagram = MermaidParser.parse(Self.junKoreanFlowchartLR)

        // Exact threshold boundary: 519 < 520 reflows, 520 >= 520 preserves horizontal, non-finite/non-positive stays safe.
        XCTAssertTrue(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: 519))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: 520))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: nil))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: 0))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: -10))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: .nan))
        XCTAssertFalse(MermaidGraphLayoutEngine.shouldReflowToVertical(diagram: diagram, availableWidth: .infinity))

        // Viewport width resolution priority: explicit > live measured > iOS compact fallback (390pt) > nil.
        XCTAssertEqual(
            MermaidDiagramView.resolvedViewportWidth(explicitWidth: 360, measuredWidth: 700, isCompactHorizontalSizeClass: false),
            360
        )
        XCTAssertEqual(
            MermaidDiagramView.resolvedViewportWidth(explicitWidth: nil, measuredWidth: 700, isCompactHorizontalSizeClass: true),
            700
        )
        XCTAssertEqual(
            MermaidDiagramView.resolvedViewportWidth(explicitWidth: nil, measuredWidth: nil, isCompactHorizontalSizeClass: true),
            390
        )
        XCTAssertNil(
            MermaidDiagramView.resolvedViewportWidth(explicitWidth: nil, measuredWidth: nil, isCompactHorizontalSizeClass: false)
        )

        // Localized toggle copy in English and Korean.
        XCTAssertEqual(MermaidDiagramView.directionToggleLabel(isVertical: true, isKorean: false), "Vertical")
        XCTAssertEqual(MermaidDiagramView.directionToggleLabel(isVertical: false, isKorean: false), "Original")
        XCTAssertEqual(MermaidDiagramView.directionToggleLabel(isVertical: true, isKorean: true), "세로")
        XCTAssertEqual(MermaidDiagramView.directionToggleLabel(isVertical: false, isKorean: true), "원본")

        // Nested `direction RL` inside `flowchart TB` reflows to `BT` on 390pt portrait phone.
        let nestedRL = MermaidParser.parse("""
        flowchart TB
          subgraph INNER["역방향 내부 단계"]
            direction RL
            R1["첫 단계"] --> R2["다음 단계"]
          end
        """)
        XCTAssertTrue(nestedRL.supportsPortraitVerticalReflow)
        let portraitNested = MermaidGraphLayoutEngine.layoutGraph(nestedRL, availableWidth: 390)
        let nestedNodes = Dictionary(uniqueKeysWithValues: portraitNested.nodes.map { ($0.id, $0) })
        let r1 = try XCTUnwrap(nestedNodes["R1"])
        let r2 = try XCTUnwrap(nestedNodes["R2"])
        XCTAssertGreaterThan(r1.rect.midY, r2.rect.midY, "Inner RL subgraph must reflow to BT (R1 below R2) on portrait phone")

        let originalNested = MermaidGraphLayoutEngine.layoutGraph(
            nestedRL,
            availableWidth: 390,
            directionPreference: .original
        )
        let origNodes = Dictionary(uniqueKeysWithValues: originalNested.nodes.map { ($0.id, $0) })
        XCTAssertGreaterThan(
            try XCTUnwrap(origNodes["R1"]).rect.midX,
            try XCTUnwrap(origNodes["R2"]).rect.midX,
            "Original preference preserves inner RL (R1 right of R2)"
        )

        // `graph LR` alias reflows identically to `flowchart LR`.
        let graphLR = MermaidParser.parse("graph LR\nX[\"입력\"] --> Y[\"처리\"] --> Z[\"출력\"]")
        XCTAssertTrue(graphLR.supportsPortraitVerticalReflow)
        let graphLRPortrait = MermaidGraphLayoutEngine.layoutGraph(graphLR, availableWidth: 390)
        XCTAssertEqual(graphLRPortrait.direction, .topDown)
        XCTAssertGreaterThan(graphLRPortrait.height, graphLRPortrait.width)

        // Untouched diagram families & fallback never enable portrait reflow or header toggle.
        let classDiagram = MermaidParser.parse("classDiagram\nAnimal <|-- Duck\nAnimal <|-- Fish")
        XCTAssertEqual(classDiagram.diagramType, .classDiagram)
        XCTAssertFalse(classDiagram.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: classDiagram, showSource: false, preRenderedSVG: nil))

        let erDiagram = MermaidParser.parse("erDiagram\nCUSTOMER ||--o{ ORDER : places")
        XCTAssertEqual(erDiagram.diagramType, .erDiagram)
        XCTAssertFalse(erDiagram.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: erDiagram, showSource: false, preRenderedSVG: nil))

        let fallback = MermaidParser.parse("pie title Pets\n\"Dogs\" : 386\n\"Cats\" : 85")
        XCTAssertTrue(fallback.isFallback)
        XCTAssertFalse(fallback.supportsPortraitVerticalReflow)
        XCTAssertFalse(MermaidDiagramView.isDirectionToggleVisible(for: fallback, showSource: false, preRenderedSVG: nil))
    }

    // MARK: - 5. Interactive Width Shrink / Rotation Regression (C-Gate P1 Proof)

    #if canImport(AppKit)
    @MainActor
    func testInteractiveCardShrinksCleanlyFromWideLandscapeTo358ptPortraitWithoutLatching() throws {
        // Medium LR graph whose horizontal width (~650pt) fits natively on an 812pt landscape viewport
        // and must still shrink to 358pt and reflow vertically when the container narrows to portrait.
        let source = """
        flowchart LR
          A["요청 수신"] --> B["인증 검증"] --> C["비동기 처리"] --> D["응답 반환"]
        """
        let diagram = MermaidParser.parse(source)
        let lrLayout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        XCTAssertGreaterThan(lrLayout.width, 520, "LR graph must exceed portrait threshold")
        XCTAssertLessThan(lrLayout.width, 812, "LR graph must fit natively at 812pt landscape")

        var observedCardSize: CGSize = .zero
        let makeHostView: (CGFloat) -> AnyView = { containerWidth in
            AnyView(
                ScrollView(.vertical) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        MermaidDiagramView(source: source)
                            .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                                observedCardSize = size
                            }
                    }
                    .frame(width: containerWidth, alignment: .leading)
                }
                .frame(width: containerWidth, height: 900)
                .environment(\.goatPalette, .light)
                .environment(\.colorScheme, .light)
                .environment(\.locale, Locale(identifier: "ko_KR"))
            )
        }

        let host = NSHostingView(rootView: makeHostView(812))
        host.frame = CGRect(x: 0, y: 0, width: 812, height: 900)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        host.layoutSubtreeIfNeeded()
        let wideSize = observedCardSize
        XCTAssertEqual(wideSize.width, 812, accuracy: 2, "Wide landscape viewport should measure 812pt")
        XCTAssertLessThan(wideSize.height, 220, "Wide landscape LR card should stay compact horizontally")

        // Shrink container from 812pt landscape down to 358pt phone feed width.
        host.rootView = makeHostView(358)
        host.frame = CGRect(x: 0, y: 0, width: 358, height: 900)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        host.layoutSubtreeIfNeeded()

        XCTAssertEqual(
            observedCardSize.width,
            358,
            accuracy: 2,
            "Card must shrink to proposed 358pt width instead of latching onto the 812pt LR child width"
        )
        XCTAssertGreaterThan(
            observedCardSize.height,
            wideSize.height + 120,
            "Shrinking from 812pt to 358pt must re-engage vertical reflow (taller portrait card)"
        )
    }
    #endif
}
