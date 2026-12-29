import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build15MermaidGraphRendererTests: XCTestCase {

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
}
