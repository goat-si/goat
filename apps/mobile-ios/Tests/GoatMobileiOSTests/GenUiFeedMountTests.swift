import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class GenUiFeedMountTests: XCTestCase {
    private let source = """
    ~~~genui
    {"version":1,"cardId":"deploy","intents":{"open":{"kind":"open_file","relativePath":"deploy.md","line":12}},"root":{"type":"button","id":"b","label":"Open","intentId":"open"}}
    """

    private func pixels<V: View>(_ view: V) throws -> Data {
        let renderer = ImageRenderer(content: view.frame(width: 350).fixedSize(horizontal: false, vertical: true)
            .environment(\.threadFeedStaticRendering, true)
            .environment(\.genUiHost, GenUiHostActions(openFile: { _, _ in })))
        return try XCTUnwrap(renderer.cgImage?.dataProvider?.data) as Data
    }

    func testStreamingFallbackMatchesLockedPreviewUntilFenceCloses() throws {
        let tail = ThreadStreamingTailStore()
        func render(_ text: String, streaming: Bool = true) throws -> Data {
            try pixels(StreamingMessageTailView(messageID: "m", fallbackText: text, streamingTail: tail, isStreaming: streaming))
        }
        let fallback = try render(source)
        let final = try render(source, streaming: false)
        XCTAssertFalse(fallback == final, "open card must not enable file action before first tail snapshot")
        tail.reset(messageID: "m", initialText: source)
        XCTAssertTrue(try render(source) == fallback, "same preview whether the live tail or the snapshot supplies the text")
        tail.appendChunk("\n~~~")
        XCTAssertTrue(try render(source) == final, "closing a fence enables a complete card even before turn end")
    }

    func testReasoningUsesCardButToolOutputsRemainPlain() throws {
        func render(_ detail: String, kind: ThreadFeedItemKind) throws -> Data {
            let item = ThreadFeedActivity(id: "work", createdAt: Date(timeIntervalSince1970: 0), runID: "r",
                                          kind: kind, lifecycle: .completed, label: "Details", detail: detail)
            let row = ThreadWorkActivityRow(activity: item, isLive: false, standInGroupID: nil, standInLabel: nil)
            return try pixels(ThreadWorkActivityRowView(row: row, isExpanded: true, isCopied: false,
                                                        onToggle: {}, onCopied: {}, onOpenThread: nil))
        }
        let a = source + "\n~~~"
        let b = a.replacingOccurrences(of: "~~~genui", with: "~~~interactive-card")
        XCTAssertTrue(try render(a, kind: .reasoning) == render(b, kind: .reasoning), "the two languages present the same card")
        XCTAssertFalse(try render(a, kind: .commandExecution) == render(b, kind: .commandExecution), "tool output stays literal")
    }

    func testParseCacheDistinguishesExactSourceSpelling() {
        let valid = #"{"version":1,"cardId":"key","root":{"type":"toggle","id":"t","stateKey":"k","label":"Test"}}"#
        let cache = GenUiCardParseCache()
        XCTAssertNotNil(cache.activeSpec(code: valid, isFinal: true))
        XCTAssertNil(cache.activeSpec(code: valid.replacingOccurrences(of: "stateKey", with: "stateKey"), isFinal: true))
    }

    func testMarkdownCacheKeepsExactCardBody() throws {
        let key = "~~~genui\n" + #"{"version":1,"cardId":"cache","root":{"type":"toggle","id":"t","stateKey":"k","label":"Test"}}"# + "\n~~~"
        _ = MarkdownBlockParser.parseCached(key)
        let changed = key.replacingOccurrences(of: "stateKey", with: "stateKey")
        guard case .codeBlock(_, _, let body) = MarkdownBlockParser.parseCached(changed).first else {
            return XCTFail("missing code block")
        }
        XCTAssertThrowsError(try GenUiValidator.parse(body).get())
    }

    func testStreamingBudgetSpansCommittedPrefixAndCurrentTail() {
        let tail = ThreadStreamingTailStore()
        tail.reset(messageID: "m", initialText: String(repeating: source + "\n~~~\n\n", count: 7))
        tail.appendChunk("<details>\n<summary>More</summary>\n\n" + source)
        var plan = GenUiBlockPlan(blocks: tail.renderedBlocks, lastBlockOpen: tail.isInsideOpenFence)
        XCTAssertEqual(plan.cards.count, 8)
        XCTAssertEqual(plan.cards.values.filter { !$0.isFinal }.count, 1)
        tail.appendChunk("\n~~~\n\n</details>\n\n" + source + "\n~~~")
        plan = GenUiBlockPlan(blocks: tail.renderedBlocks, lastBlockOpen: tail.isInsideOpenFence)
        XCTAssertEqual(plan.cards.count, 8)
        XCTAssertTrue(plan.cards.values.allSatisfy(\.isFinal))
        XCTAssertNil(plan.cards[tail.renderedBlocks.last?.id ?? -1])
    }

    func testInlineDetailsExamplesDoNotSpendFoldDepth() {
        let example = String(repeating: "Example: `<details>`\n", count: 9) + "`</details>`\n\n" + source + "\n~~~"
        let plan = GenUiBlockPlan(blocks: MarkdownBlockParser.parse(example), lastBlockOpen: false)
        XCTAssertEqual(plan.cards.count, 1)
    }
}
