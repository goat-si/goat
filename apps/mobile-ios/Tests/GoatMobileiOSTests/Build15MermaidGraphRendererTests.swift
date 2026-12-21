import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build15MermaidGraphRendererTests: XCTestCase {
    static let junLiveFlowchartLR = """
    flowchart LR
      A["고객 피드백 수집"] --> B["우선순위 판단"]
      B --> C{"핵심 지표에 영향?"}
      C -- "예" --> D["빠른 프로토타입"]
      C -- "아니오" --> E["백로그 보관"]
      D --> F["실사용자 검증"]
      F --> G["정식 배포"]
    """

    // MARK: - 1. JUN's Exact Live iPhone Korean Flowchart LR (Parse + 2D Layout)

    func testJunLiveKoreanFlowchartParsesSevenNodesAndLabeledBranchesWithoutBogusNodes() {
        let diagram = MermaidParser.parse(Self.junLiveFlowchartLR)
        XCTAssertEqual(diagram.diagramType, .flowchart)
        XCTAssertEqual(diagram.direction, .leftRight)
        XCTAssertFalse(diagram.isFallback)

        // Exactly 7 unique nodes A..G, zero bogus `C -- "예"` nodes.
        XCTAssertEqual(diagram.nodes.map(\.id), ["A", "B", "C", "D", "E", "F", "G"])
        XCTAssertFalse(diagram.nodes.contains { $0.id.contains("--") || $0.label.contains("C --") })

        let nodesByID = Dictionary(uniqueKeysWithValues: diagram.nodes.map { ($0.id, $0) })
        XCTAssertEqual(nodesByID["A"]?.label, "고객 피드백 수집")
        XCTAssertEqual(nodesByID["A"]?.shape, .rectangle)
        XCTAssertEqual(nodesByID["B"]?.label, "우선순위 판단")
        XCTAssertEqual(nodesByID["C"]?.label, "핵심 지표에 영향?")
        XCTAssertEqual(nodesByID["C"]?.shape, .diamond)
        XCTAssertEqual(nodesByID["D"]?.label, "빠른 프로토타입")
        XCTAssertEqual(nodesByID["E"]?.label, "백로그 보관")
        XCTAssertEqual(nodesByID["F"]?.label, "실사용자 검증")
        XCTAssertEqual(nodesByID["G"]?.label, "정식 배포")

        XCTAssertEqual(diagram.edges.count, 6)
        let edgeCD = diagram.edges.first { $0.fromID == "C" && $0.toID == "D" }
        let edgeCE = diagram.edges.first { $0.fromID == "C" && $0.toID == "E" }
        XCTAssertEqual(edgeCD?.label, "예")
        XCTAssertEqual(edgeCE?.label, "아니오")
    }

    func testJunLiveKoreanFlowchart2DLayoutHasMonotonicRanksDistinctBranchLanesAndKoreanWidths() throws {
        let diagram = MermaidParser.parse(Self.junLiveFlowchartLR)
        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)

        XCTAssertEqual(layout.direction, .leftRight)
        XCTAssertEqual(layout.nodes.count, 7)
        XCTAssertEqual(layout.edges.count, 6)

        let byID = Dictionary(uniqueKeysWithValues: layout.nodes.map { ($0.id, $0) })
        let a = try XCTUnwrap(byID["A"])
        let b = try XCTUnwrap(byID["B"])
        let c = try XCTUnwrap(byID["C"])
        let d = try XCTUnwrap(byID["D"])
        let e = try XCTUnwrap(byID["E"])
        let f = try XCTUnwrap(byID["F"])
        let g = try XCTUnwrap(byID["G"])

        // Monotonically increasing X ranks from A to G in LR layout.
        XCTAssertLessThan(a.rect.midX, b.rect.midX)
        XCTAssertLessThan(b.rect.midX, c.rect.midX)
        XCTAssertLessThan(c.rect.midX, d.rect.midX)
        XCTAssertLessThan(c.rect.midX, e.rect.midX)
        XCTAssertLessThan(d.rect.midX, f.rect.midX)
        XCTAssertLessThan(f.rect.midX, g.rect.midX)

        // D and E share the same rank column and sit on 2 distinct perpendicular Y lanes with zero overlap.
        XCTAssertEqual(d.rank, e.rank)
        XCTAssertGreaterThan(abs(d.rect.midY - e.rect.midY), 40)
        XCTAssertFalse(d.rect.intersects(e.rect))

        // Pairwise non-overlap across all 7 nodes.
        for i in 0..<layout.nodes.count {
            for j in (i + 1)..<layout.nodes.count {
                XCTAssertFalse(
                    layout.nodes[i].rect.intersects(layout.nodes[j].rect),
                    "Nodes \(layout.nodes[i].id) and \(layout.nodes[j].id) overlap"
                )
            }
        }

        // CJK/Korean sizing gives ample width so Korean text never clips.
        XCTAssertGreaterThan(a.rect.width, 110)
        XCTAssertGreaterThan(c.rect.width, 130)
        XCTAssertGreaterThan(c.rect.height, 70)

        // Edge labels "예" and "아니오" sit cleanly on separate vertical positions between C and D/E.
        let edgeCD = try XCTUnwrap(layout.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "D" })
        let edgeCE = try XCTUnwrap(layout.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "E" })
        let labelCD = try XCTUnwrap(edgeCD.labelCenter)
        let labelCE = try XCTUnwrap(edgeCE.labelCenter)
        XCTAssertGreaterThan(labelCD.x, c.rect.maxX)
        XCTAssertLessThan(labelCD.x, d.rect.minX)
        XCTAssertGreaterThan(abs(labelCD.y - labelCE.y), 24)
    }

    // MARK: - 2. All Node Shapes, Edge Syntaxes, Chaining & Node ID Reuse

    func testAllNodeShapesAndEdgeSyntaxesParseCleanly() {
        let source = """
        flowchart TD
          %% Full-line comment
          A["고객 요청"] -- 예 --> B("검토") %% inline comment
          B -->|승인| C(["실행"])
          B -. "보류" .-> D((대기))
          C --> E[(데이터베이스)]
          E ==> F{{검증}}
          F --- G["아카이브"]:::muted
          D -.-> A
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.direction, .topDown)
        XCTAssertEqual(diagram.nodes.map(\.id), ["A", "B", "C", "D", "E", "F", "G"])

        let byID = Dictionary(uniqueKeysWithValues: diagram.nodes.map { ($0.id, $0) })
        XCTAssertEqual(byID["A"]?.shape, .rectangle)
        XCTAssertEqual(byID["B"]?.shape, .rounded)
        XCTAssertEqual(byID["C"]?.shape, .stadium)
        XCTAssertEqual(byID["D"]?.shape, .circle)
        XCTAssertEqual(byID["E"]?.shape, .cylinder)
        XCTAssertEqual(byID["E"]?.label, "데이터베이스")
        XCTAssertEqual(byID["F"]?.shape, .hexagon)
        XCTAssertEqual(byID["F"]?.label, "검증")
        XCTAssertEqual(byID["G"]?.label, "아카이브")

        XCTAssertEqual(diagram.edges.first { $0.fromID == "A" && $0.toID == "B" }?.label, "예")
        XCTAssertEqual(diagram.edges.first { $0.fromID == "B" && $0.toID == "C" }?.label, "승인")

        let dottedLabeled = diagram.edges.first { $0.fromID == "B" && $0.toID == "D" }
        XCTAssertEqual(dottedLabeled?.label, "보류")
        XCTAssertEqual(dottedLabeled?.isDashed, true)
        XCTAssertEqual(dottedLabeled?.hasArrowhead, true)

        let thickEdge = diagram.edges.first { $0.fromID == "E" && $0.toID == "F" }
        XCTAssertEqual(thickEdge?.isThick, true)
        XCTAssertEqual(thickEdge?.hasArrowhead, true)

        let undirectedEdge = diagram.edges.first { $0.fromID == "F" && $0.toID == "G" }
        XCTAssertEqual(undirectedEdge?.hasArrowhead, false)
    }

    func testChainedInlineLabeledEdgesAndNodeIDReuse() {
        let source = """
        flowchart LR
          A --> C
          C{"핵심 지표에 영향?"} -- "예" --> D["빠른 프로토타입"] -- "검증" --> F["배포"]
          C -- "아니오" --> E["백로그 보관"]
          style C fill:#f9f,stroke:#333
          classDef highlight fill:#eef
          class D highlight
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.map(\.id), ["A", "C", "D", "F", "E"])
        let nodeC = diagram.nodes.first { $0.id == "C" }
        XCTAssertEqual(nodeC?.shape, .diamond)
        XCTAssertEqual(nodeC?.label, "핵심 지표에 영향?")

        XCTAssertEqual(diagram.edges.count, 4)
        XCTAssertEqual(diagram.edges.first { $0.fromID == "C" && $0.toID == "D" }?.label, "예")
        XCTAssertEqual(diagram.edges.first { $0.fromID == "D" && $0.toID == "F" }?.label, "검증")
        XCTAssertEqual(diagram.edges.first { $0.fromID == "C" && $0.toID == "E" }?.label, "아니오")
    }

    func testSubgraphAndStyleDirectivesNeverProduceBogusNodes() {
        let source = """
        flowchart LR
          subgraph Pipeline
            A["입력"] --> B["출력"]
          end
          style A fill:#eee
          classDef accent stroke:#115EA6
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertEqual(diagram.nodes.map(\.id), ["A", "B"])
        XCTAssertFalse(diagram.nodes.contains { $0.id.lowercased().contains("subgraph") || $0.id.lowercased() == "end" })
        XCTAssertFalse(diagram.nodes.contains { $0.id.lowercased().contains("style") || $0.id.lowercased().contains("classdef") })
    }

    // MARK: - 3. Direction Layouts (TD, RL, BT) & Cyclic Graph Safety

    func testTopDownLayoutPlacesBranchesInDistinctHorizontalLanes() throws {
        let source = """
        flowchart TD
          Start["시작"] --> Check{"조건?"}
          Check -->|예| Yes["실행"]
          Check -->|아니오| No["건너뛰기"]
          Yes --> Done["완료"]
          No --> Done
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertEqual(diagram.direction, .topDown)
        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        let byID = Dictionary(uniqueKeysWithValues: layout.nodes.map { ($0.id, $0) })
        let start = try XCTUnwrap(byID["Start"])
        let check = try XCTUnwrap(byID["Check"])
        let yes = try XCTUnwrap(byID["Yes"])
        let no = try XCTUnwrap(byID["No"])
        let done = try XCTUnwrap(byID["Done"])

        XCTAssertLessThan(start.rect.midY, check.rect.midY)
        XCTAssertLessThan(check.rect.midY, yes.rect.midY)
        XCTAssertLessThan(yes.rect.midY, done.rect.midY)
        XCTAssertEqual(yes.rank, no.rank)
        XCTAssertFalse(yes.rect.intersects(no.rect))
        XCTAssertGreaterThan(abs(yes.rect.midX - no.rect.midX), 50)
    }

    func testRightLeftAndBottomTopReverseFlowAxes() throws {
        let rl = MermaidGraphLayoutEngine.layoutGraph(MermaidParser.parse("flowchart RL\nA --> B --> C\nC --> A"))
        let rlByID = Dictionary(uniqueKeysWithValues: rl.nodes.map { ($0.id, $0) })
        XCTAssertGreaterThan(try XCTUnwrap(rlByID["A"]).rect.midX, try XCTUnwrap(rlByID["B"]).rect.midX)
        XCTAssertGreaterThan(try XCTUnwrap(rlByID["B"]).rect.midX, try XCTUnwrap(rlByID["C"]).rect.midX)
        XCTAssertEqual(rl.edges.first { $0.edge.fromID == "A" && $0.edge.toID == "B" }?.isBackward, false)
        XCTAssertEqual(rl.edges.first { $0.edge.fromID == "B" && $0.edge.toID == "C" }?.isBackward, false)
        XCTAssertEqual(rl.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "A" }?.isBackward, true)

        let bt = MermaidGraphLayoutEngine.layoutGraph(MermaidParser.parse("graph BT\nA --> B --> C\nC --> A"))
        let btByID = Dictionary(uniqueKeysWithValues: bt.nodes.map { ($0.id, $0) })
        XCTAssertGreaterThan(try XCTUnwrap(btByID["A"]).rect.midY, try XCTUnwrap(btByID["B"]).rect.midY)
        XCTAssertGreaterThan(try XCTUnwrap(btByID["B"]).rect.midY, try XCTUnwrap(btByID["C"]).rect.midY)
        XCTAssertEqual(bt.edges.first { $0.edge.fromID == "A" && $0.edge.toID == "B" }?.isBackward, false)
        XCTAssertEqual(bt.edges.first { $0.edge.fromID == "B" && $0.edge.toID == "C" }?.isBackward, false)
        XCTAssertEqual(bt.edges.first { $0.edge.fromID == "C" && $0.edge.toID == "A" }?.isBackward, true)
    }

    func testUnclosedInlineArrowTokensScanInLinearTimeWithoutQuadraticFreeze() {
        let crafted = "flowchart LR\nA" + String(repeating: " -- ", count: 50_000)
        let start = CFAbsoluteTimeGetCurrent()
        let diagram = MermaidParser.parse(crafted)
        let elapsed = CFAbsoluteTimeGetCurrent() - start
        XCTAssertLessThan(elapsed, 2.0, "Unclosed inline arrow scan must stay O(N), took \(elapsed)s")
        XCTAssertTrue(diagram.edges.isEmpty)
    }

    func testSequenceBudgetCapsHugeDiagramsAndExportBoundsLongestSide() {
        let manyMessages = (0..<300).map { "A->>B: msg \($0)" }.joined(separator: "\n")
        let seq = MermaidParser.parse("sequenceDiagram\n" + manyMessages)
        XCTAssertTrue(seq.isFallback)
        XCTAssertTrue(seq.sequenceMessages.isEmpty)

        // Tall narrow TD diagram (240 x 3600) must export with longest side <= 1024 pt (<= 3072 px at 3x).
        let exportW = MermaidDiagramView.exportWidth(for: CGSize(width: 240, height: 3_600))
        let scaledH = exportW * (3_600 / 240)
        XCTAssertLessThanOrEqual(max(exportW, scaledH), 1_024)
    }

    func testOuterDelimiterValidationAndArrowEndpointBoundary() {
        // `--order` must not be split as `--o` arrow followed by `rder`.
        let diagram = MermaidParser.parse("""
        flowchart LR
          A["foo (bar)"] --> B["baz"]
          A --o B
          B --x C
        """)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.first { $0.id == "A" }?.label, "foo (bar)")
        XCTAssertEqual(diagram.edges.count, 3)
    }

    func testCyclicGraphAndSelfLoopTerminateCleanlyWithFiniteGeometry() {
        let source = """
        flowchart LR
          A["초기화"] --> B["실행"]
          B --> C{"재시도?"}
          C -- "예" --> A
          B -. "자기호출" .-> B
        """
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.count, 3)
        XCTAssertEqual(diagram.edges.count, 4)

        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)
        XCTAssertTrue(layout.width.isFinite && layout.width > 0)
        XCTAssertTrue(layout.height.isFinite && layout.height > 0)
        XCTAssertEqual(layout.nodes.count, 3)
        XCTAssertEqual(layout.edges.count, 4)
        XCTAssertTrue(layout.edges.contains(where: \.isBackward))
        for node in layout.nodes {
            XCTAssertTrue(node.rect.minX >= 0 && node.rect.minY >= 0)
        }
    }

    // MARK: - 4. Non-Flowchart Mermaid Types Stay Healthy

    func testSequenceAndStateDiagramParseAndLayoutCleanly() {
        let seq = MermaidParser.parse("""
        sequenceDiagram
          participant 클라이언트
          participant 서버
          클라이언트->>서버: 피드백 전송
          서버-->>클라이언트: 저장 완료
          서버->>서버: 비동기 집계
        """)
        XCTAssertEqual(seq.diagramType, .sequence)
        XCTAssertFalse(seq.isFallback)
        XCTAssertEqual(seq.participants, ["클라이언트", "서버"])
        XCTAssertEqual(seq.sequenceMessages.count, 3)

        let seqLayout = MermaidGraphLayoutEngine.layoutSequence(seq)
        XCTAssertEqual(seqLayout.participants.count, 2)
        XCTAssertEqual(seqLayout.messages.count, 3)
        XCTAssertGreaterThan(seqLayout.width, 200)
        XCTAssertGreaterThan(seqLayout.height, 140)
        XCTAssertTrue(seqLayout.messages[2].isSelf)

        let state = MermaidParser.parse("""
        stateDiagram-v2
          direction LR
          [*] --> 대기
          대기 --> 처리중 : 요청
          처리중 --> 완료 : 성공
          완료 --> [*]
        """)
        XCTAssertEqual(state.diagramType, .state)
        XCTAssertEqual(state.direction, .leftRight)
        XCTAssertFalse(state.isFallback)
        XCTAssertEqual(state.edges.count, 4)

        let stateLayout = MermaidGraphLayoutEngine.layoutGraph(state)
        XCTAssertEqual(stateLayout.nodes.count, state.nodes.count)
        XCTAssertEqual(stateLayout.edges.count, 4)
    }

    // MARK: - 5. Light & Dark SwiftUI Canvas + Fullscreen Export Proof

    @MainActor
    func testJunLiveFlowchartRendersToNonEmptyLightAndDarkImagesAndExportsPNG() throws {
        let diagram = MermaidParser.parse(Self.junLiveFlowchartLR)
        let layout = MermaidGraphLayoutEngine.layoutGraph(diagram)

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
            let canvas = MermaidGraphCanvasView(
                layout: layout,
                palette: palette,
                colorScheme: scheme,
                fitToContainer: false
            )
            .background(palette.card.color)

            let renderer = ImageRenderer(content: canvas)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.width, 600)
            XCTAssertGreaterThan(image.height, 180)
            if let dir = ProcessInfo.processInfo.environment["MERMAID_BUILD15_EVIDENCE_DIR"] {
                let name = scheme == .light ? "jun-flowchart-light.png" : "jun-flowchart-dark.png"
                let url = URL(fileURLWithPath: dir).appendingPathComponent(name)
                let output = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(output, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(output))
            }
        }

        let exportedURL = try XCTUnwrap(
            MermaidDiagramExport.png(
                MermaidGraphCanvasView(
                    layout: layout,
                    palette: .light,
                    colorScheme: .light,
                    fitToContainer: true
                ),
                palette: .light,
                colorScheme: .light,
                width: min(max(layout.width, 480), 1_200)
            )
        )
        defer { MermaidDiagramExport.discard(exportedURL) }
        let data = try Data(contentsOf: exportedURL)
        XCTAssertEqual(Array(data.prefix(4)), [0x89, 0x50, 0x4E, 0x47])
    }
}
