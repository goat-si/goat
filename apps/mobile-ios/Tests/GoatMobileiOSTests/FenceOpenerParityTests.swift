import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class FenceOpenerParityTests: XCTestCase {
    private func expand(_ value: Any) -> String {
        if let text = value as? String { return text }
        return (value as! [Any]).map { part in
            if let text = part as? String { return text }
            let pair = part as! [Any]
            return String(repeating: pair[0] as! String, count: pair[1] as! Int)
        }.joined()
    }

    func testSharedRNVectors() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Fixtures/fenceOpenerVectors.json")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        let vectors = try XCTUnwrap(root["vectors"] as? [[String: Any]])
        XCTAssertEqual(vectors.count, 15)
        for vector in vectors {
            let line = expand(try XCTUnwrap(vector["line"]))
            let actual = FenceOpenerScan.parse(line, indent: .threeSpaces, forbidden: "\r\n")
            let expected = vector["opener"] as? [String: Any]
            XCTAssertEqual(actual?.fence, expected.map { expand($0["fence"]!) }, String(line.prefix(40)))
            XCTAssertEqual(actual?.info, expected?["info"] as? String, String(line.prefix(40)))
            let opens = try XCTUnwrap(vector["opens"] as? Bool)
            let suffix = String(line.prefix(40))
            XCTAssertEqual(ThreadRichFenceRoute.endsInsideOpenFence(line + "\nbody"), expected != nil, suffix)
            // Rich blocks strip the CR of a CRLF pair. Feed permits CR in the info string.
            let nested = line + "\n```chart-json\n{}\n```"
            XCTAssertEqual(RichBlockDetector.detectBlocks(in: nested).isEmpty, opens || line.hasSuffix("\r"), suffix)
            XCTAssertEqual(MarkdownBlockParser.parseOpeningFence(line) != nil, opens || line.contains("\r"), suffix)
        }
    }

    func testFeedAndStreamingDifferOnBackticksInInfo() {
        XCTAssertNil(MarkdownBlockParser.parseOpeningFence("    ```swift"))
        XCTAssertNil(MarkdownBlockParser.parseOpeningFence("```a`b"))
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("    ```swift\nbody"))
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("```a`b\nbody"))
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("```swift\nbody"))
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("````swift\nbody\n```"))
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("````swift\nbody\n`````"))
    }

    @MainActor
    func testStreamingStoreTracksMixedWidthClosers() {
        let store = ThreadStreamingTailStore()
        store.reset(messageID: "test", initialText: "```x\rhidden\nbody")
        XCTAssertFalse(store.isInsideOpenFence)
        store.reset(messageID: "test", initialText: "```x\u{2028}hidden\nbody")
        XCTAssertFalse(store.isInsideOpenFence)
        store.reset(messageID: "test", initialText: "```swift\ncode\n```\u{FEFF}")
        XCTAssertFalse(store.isInsideOpenFence)
        store.reset(messageID: "test", initialText: "````swift\nbody")
        _ = store.renderedBlocks
        XCTAssertTrue(store.isInsideOpenFence)
        store.appendChunk("\n```")
        _ = store.renderedBlocks
        XCTAssertTrue(store.isInsideOpenFence)
        store.appendChunk("\n`````")
        _ = store.renderedBlocks
        XCTAssertFalse(store.isInsideOpenFence)
    }

    func testRichBlockRejectsEmbeddedCarriageReturn() {
        let markdown = "```chart-json\rbad\n{}\n```"
        XCTAssertTrue(RichBlockDetector.detectBlocks(in: markdown).isEmpty)
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("    ```swift\nbody"))
    }

    func testIndentationAndCloserRulesStayWithTheirCallers() {
        let example = "```swift\n    ```\n\nbody"
        XCTAssertEqual(MarkdownBlockParser.splitStablePrefixAndTail(example).stablePrefix, "")
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence(example))
        XCTAssertFalse(MarkdownBlockParser.isClosingFence("```\u{a0}", char: "`", minLength: 3))
        XCTAssertTrue(MarkdownBlockParser.isClosingFence("   ````\t", char: "`", minLength: 3))
        let ref = "[a](goat-context://v1/file/f1)"
        let fenced = "> ~~~swift\n> " + ref + "\n> ~~~"
        let pair = fenced + "\n" + ref + "\n"
        XCTAssertEqual(ThreadPromptLink.promptText(pair + pair), String(repeating: fenced + "\na\n", count: 2))
    }

    func testOnlyValidOpenersHidePromptLinksAndImages() {
        let ref = "[a](goat-context://v1/file/f1)"
        for opener in ["    ```swift", "\t```swift", "```a`b"] {
            let text = opener + "\n" + ref + "\n![out](out.png)\n```"
            XCTAssertFalse(ThreadPromptLink.promptText(text).contains(ref), opener)
            XCTAssertEqual(ThreadMarkdownImage.all(in: text).map(\.source), ["out.png"], opener)
        }
        let mixed = "```~~~\n![in](in.png)\n```info\n![still-in](in2.png)\n```\n![out](out.png)"
        XCTAssertEqual(ThreadMarkdownImage.all(in: mixed).map(\.source), ["out.png"])
    }

    func testPromptAndImageSkipLongFencedBody() {
        let marker = String(repeating: "`", count: 65_000)
        let ref = "[a](goat-context://v1/file/f1)"
        let text = marker + "\n" + ref + "\n![hidden](https://example.com/a.png)\n" + marker + "\n![visible](https://example.com/b.png)"
        XCTAssertTrue(ThreadPromptLink.promptText(text).contains(ref))
        XCTAssertEqual(ThreadMarkdownImage.all(in: text).map(\.source), ["https://example.com/b.png"])
    }

    func testCRLFKeepsUTF16OffsetsAndSkipsOnlyFencedContent() {
        let ref = "[a](goat-context://v1/file/f1)"
        let closed = "문서🙂\r\n~~~swift\r\n" + ref + "\r\n![in](in.png)\r\n~~~\r\n"
        let input = closed + ref + "\r\n![out](out.png)"
        XCTAssertEqual(ThreadPromptLink.promptText(input), closed + "a\r\n![out](out.png)")
        XCTAssertEqual(ThreadMarkdownImage.all(in: input).map(\.source), ["out.png"])
        XCTAssertEqual(ThreadPromptLink.promptText("~~~\n" + ref), "~~~\na")
        XCTAssertTrue(ThreadMarkdownImage.all(in: "~~~\n![in](in.png)").isEmpty)
    }

    func testWhitespaceAndInfoUseJavaScriptScalars() {
        XCTAssertNil(MarkdownBlockParser.parseOpeningFence("```a`\u{301}"))
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("```x\n```\u{85}"))
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("```x\n```\u{FEFF}"))
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("```x\u{2028}y"))
        let library = HostMemoryReader.readView(of: "title\n\u{FEFF}~~~swift\ninside\n~~~")
        XCTAssertEqual(library.lines.last?.kind, .code)
    }

    func testLibraryLongFenceKeepsCode() {
        let marker = String(repeating: "~", count: 65_000)
        let result = HostMemoryReader.readView(of: marker + "lang\ninside <!-- retained -->\n" + marker + "\nafter")
        XCTAssertEqual(result.lines.map(\.text), ["inside <!-- retained -->", "after"])
        XCTAssertEqual(result.lines.first?.kind, .code)
    }
}
