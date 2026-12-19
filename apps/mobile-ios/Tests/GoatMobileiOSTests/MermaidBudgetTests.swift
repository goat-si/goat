import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class MermaidBudgetTests: XCTestCase {
    private func assertSourceOnly(_ source: String, file: StaticString = #filePath, line: UInt = #line) {
        let result = MermaidParser.parse(source)
        XCTAssertTrue(result.isFallback, file: file, line: line)
        XCTAssertEqual(result.rawSource.utf8.count, source.utf8.count, file: file, line: line)
        XCTAssertTrue(result.rawSource.utf8.elementsEqual(source.utf8), file: file, line: line)
        XCTAssertTrue(result.nodes.isEmpty && result.edges.isEmpty, file: file, line: line)
    }

    func testSourceLimitCountsBytesBeforeTrimmingAndStrippingComments() {
        let header = "graph TD\nA-->B\n%%"
        let padding = 640 * 1024 - header.utf8.count
        let atLimit = header + String(repeating: "é", count: padding / 2) + String(repeating: " ", count: padding % 2)
        XCTAssertFalse(MermaidParser.parse(atLimit).isFallback)
        assertSourceOnly(atLimit + " ")
    }

    func testUniqueNodesIncludeStandaloneAndGroupedNodes() {
        let nodes = (0..<128).map { "N\($0)" }.joined(separator: ";")
        let source = "flowchart LR; " + nodes + "; N0[First] & N1 --> N2"
        let diagram = MermaidParser.parse(source)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.count, 128)
        XCTAssertEqual(diagram.nodes.first?.label, "First")
        assertSourceOnly(source + " & Extra")
        assertSourceOnly(source + "\nExtra")
    }

    func testGroupProductCountsRepeatedIDsAndEveryHopAcrossStatements() {
        let left = Array(repeating: "A", count: 16).joined(separator: " & ")
        let right = Array(repeating: "B", count: 16).joined(separator: " & ")
        let full = "flowchart TD\n\(left) --> \(right)"
        let diagram = MermaidParser.parse(full)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.nodes.count, 2)
        XCTAssertEqual(diagram.edges.count, 256)
        assertSourceOnly(full + " & B")
        assertSourceOnly(full + " --> A")
        assertSourceOnly("graph LR; X --> Y;\n\(left) --> \(right)")
    }

    func testWideGroupsAndLongChainsFallBackWithoutRetainingPartialEdges() {
        let group = Array(repeating: "A", count: 2_000).joined(separator: "&")
        assertSourceOnly("graph TD\n\(group) --> \(group)")
        assertSourceOnly("graph TD\n" + String(repeating: "A-->", count: 257) + "B")
        assertSourceOnly("graph TD;" + String(repeating: "A;", count: 1_025))
    }

    @MainActor
    func testOverBudgetClosedFenceRendersAsSource() throws {
        let side = Array(repeating: "A", count: 17).joined(separator: "&")
        let source = "graph LR\n\(side) --> \(side)"
        assertSourceOnly(source)
        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (.dark, .dark)] {
            let view = ThreadMarkdownRendererView(markdown: "```mermaid\n\(source)\n```")
                .padding(12)
                .frame(width: 393, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
                .environment(\.threadFeedStaticRendering, true)
            let renderer = ImageRenderer(content: view)
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertGreaterThan(image.height, 60)
            XCTAssertLessThan(image.height, 500)
            if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
                let name = scheme == .light ? "mermaid-source-light.png" : "mermaid-source-dark.png"
                let url = URL(fileURLWithPath: dir).appendingPathComponent(name)
                let output = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(output, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(output))
            }
        }
    }

    func testGroupOrderAndQuotedSeparators() {
        let diagram = MermaidParser.parse(#"flowchart LR; A["1 & 2"] & B -->|yes| C & D --> E"#)
        XCTAssertEqual(diagram.nodes.map(\.id), ["A", "C", "D", "B", "E"])
        XCTAssertEqual(diagram.edges.map { $0.fromID + $0.toID }, ["AC", "AD", "BC", "BD", "CE", "DE"])
        XCTAssertEqual(diagram.edges.compactMap(\.label), Array(repeating: "yes", count: 4))
    }
}
