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
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("fenceOpenerVectors.json")
        let root = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        for vector in try XCTUnwrap(root["vectors"] as? [[String: Any]]) {
            let line = expand(try XCTUnwrap(vector["line"]))
            let actual = FenceOpenerScan.parse(line, indent: .threeSpaces, forbidden: "\r\n")
            let expected = vector["opener"] as? [String: Any]
            XCTAssertEqual(actual?.fence, expected.map { expand($0["fence"]!) }, String(line.prefix(40)))
            XCTAssertEqual(actual?.info, expected?["info"] as? String, String(line.prefix(40)))
        }
    }

    func testFeedAndStreamingRejectFourSpaceAndBacktickInfo() {
        for line in ["    ```swift", "```a`b"] {
            XCTAssertNil(MarkdownBlockParser.parseOpeningFence(line))
            XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence(line + "\nbody"))
        }
        XCTAssertTrue(ThreadRichFenceRoute.endsInsideOpenFence("```swift\nbody"))
    }

    func testRichBlockRejectsEmbeddedCarriageReturn() {
        let markdown = "```chart-json\rbad\n{}\n```"
        XCTAssertTrue(RichBlockDetector.detectBlocks(in: markdown).isEmpty)
        XCTAssertFalse(ThreadRichFenceRoute.endsInsideOpenFence("    ```swift\nbody"))
    }

    func testPromptAndImageSkipLongFencedBody() {
        let marker = String(repeating: "`", count: 65_000)
        let ref = "[a](goat-context://v1/file/f1)"
        let text = marker + "\n" + ref + "\n![hidden](https://example.com/a.png)\n" + marker + "\n![visible](https://example.com/b.png)"
        XCTAssertTrue(ThreadPromptLink.promptText(text).contains(ref))
        XCTAssertEqual(ThreadMarkdownImage.all(in: text).map(\.source), ["https://example.com/b.png"])
    }

    func testLibraryLongFenceKeepsCode() {
        let marker = String(repeating: "~", count: 65_000)
        let result = HostMemoryReader.readView(of: marker + "lang\ninside <!-- retained -->\n" + marker + "\nafter")
        XCTAssertEqual(result.lines.map(\.text), ["inside <!-- retained -->", "after"])
        XCTAssertEqual(result.lines.first?.kind, .code)
    }
}
