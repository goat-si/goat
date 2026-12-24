import XCTest
@testable import GoatMobileiOSCore

/// RP-02: the chart, live visual and diagram cards of a conversation offer Save as artifact (Features/Artifacts/ArtifactSave.swift).
final class Build26FenceArtifactHookTests: XCTestCase {
    func testEveryVisualFenceCanBeSaved() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let source = try String(
            contentsOf: root.appendingPathComponent("Sources/Features/Threads/Detail/ThreadRichFenceRoute.swift"), encoding: .utf8)
        for visual in [".chart", ".liveHtml", ".mermaid"] {
            XCTAssertEqual(source.components(separatedBy: ".artifactSaveable(\(visual), source: code").count, 2, visual)
        }
    }
}
