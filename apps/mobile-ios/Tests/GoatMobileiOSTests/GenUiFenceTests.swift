import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Conformance with the GenUI cases of RN `apps/mobile/src/features/threads/liveVisualBlocks.test.ts`.
final class GenUiFenceTests: XCTestCase {
    private func fence(_ code: String, _ language: String = "genui", title: String? = nil) -> String {
        "```\(language)\(title.map { " title=\"\($0)\"" } ?? "")\n\(code)\n```"
    }

    private func cards(_ segments: [GenUiFenceSegment]) -> Int {
        segments.filter { if case .genui = $0 { return true } else { return false } }.count
    }

    /// "matches both web fence names and keeps streaming and source-offset metadata"
    func testMatchesBothFenceNamesWithStreamingAndOffsets() {
        let input = "Before\n\(fence(#"{"version":1}"#, "interactive-card", title: "Release"))\nAfter"
        XCTAssertEqual(GenUiFence.split(input, streaming: true), [
            .markdown("Before\n", sourceOffset: 0),
            .genui(code: #"{"version":1}"#, language: "interactive-card", title: "Release", closed: true, isFinal: true, sourceOffset: 7),
            .markdown("After", sourceOffset: input.utf16.count - 5),
        ])
        XCTAssertEqual(GenUiFence.split("```genui\n{\"version\":1", streaming: true).first,
                       .genui(code: #"{"version":1"#, language: "genui", title: nil, closed: false, isFinal: false, sourceOffset: 0))
    }

    /// "leaves a GenUI example inside a longer outer fence as Markdown"
    func testLeavesAnExampleInsideALongerOuterFenceAsMarkdown() {
        let input = "````markdown\n\(fence("{}"))\n````"
        XCTAssertEqual(GenUiFence.split(input), [.markdown(input, sourceOffset: 0)])
    }

    /// "renders at most eight cards and returns the ninth to a read-only Markdown code block"
    func testRendersAtMostEightCards() {
        let input = (0...8).map { fence(#"{"card":\#($0)}"#) }.joined(separator: "\n")
        let segments = GenUiFence.split(input)
        XCTAssertEqual(cards(segments), 8)
        guard case .markdown(let last, _)? = segments.last else { return XCTFail("the ninth stays Markdown") }
        XCTAssertTrue(last.contains("```genui\n{\"card\":8}\n```"))
    }

    /// "caps aggregate GenUI source at 256 KiB of UTF-8 bytes"
    func testCapsAggregateSourceByUTF8Bytes() {
        let first = String(repeating: "a", count: GenUiBudget.maxSourceBytesPerMessage - 3)
        let segments = GenUiFence.split("\(fence(first))\n\(fence("bbbb"))")
        XCTAssertEqual(segments.first, .genui(code: first, language: "genui", title: nil, closed: true, isFinal: true, sourceOffset: 0))
        guard case .markdown? = segments.last else { return XCTFail("the second card is over budget") }
        let multibyte = String(repeating: "가", count: 87_382)
        XCTAssertLessThan(multibyte.utf16.count, GenUiBudget.maxSourceBytesPerMessage)
        XCTAssertGreaterThan(multibyte.utf8.count, GenUiBudget.maxSourceBytesPerMessage)
        XCTAssertEqual(GenUiFence.split(fence(multibyte)), [.markdown(fence(multibyte), sourceOffset: 0)])
    }

    /// "hands a later piece only what the earlier pieces left"
    func testHandsALaterPieceOnlyWhatIsLeft() {
        let card: (Int) -> String = { "```genui\n{\"version\":1,\"cardId\":\"c\($0)\",\"root\":{\"type\":\"text\",\"id\":\"t\",\"text\":\"x\"}}\n```\n" }
        let eight = (0..<8).map(card).joined(separator: "\n")
        let afterFirst = GenUiFence.budgetAfter(eight, .message)
        XCTAssertEqual(afterFirst.cards, 0)
        XCTAssertEqual(cards(GenUiFence.split(eight, budget: afterFirst)), 0)
        XCTAssertEqual(cards(GenUiFence.split(eight, budget: .message)), 8)
    }

    /// "builds a fallback fence the card source cannot close"
    func testBuildsAFallbackFenceTheSourceCannotClose() {
        let source = "x\n```\n![tracker](https://example.invalid/p.png)\n````` y"
        let lines = GenUiFence.fencedCodeBlock(language: "genui", code: source).components(separatedBy: "\n")
        let fence = lines[0].replacingOccurrences(of: "genui", with: "")
        XCTAssertEqual(fence, String(repeating: "`", count: 6))
        XCTAssertEqual(lines.last, fence)
        for line in lines.dropFirst().dropLast() { XCTAssertNotEqual(line.trimmingCharacters(in: .whitespaces), fence) }
        XCTAssertEqual(GenUiFence.fencedCodeBlock(language: "ge`nui\n", code: "a"), "```genui\na\n```")
        XCTAssertTrue(GenUiFence.fencedCodeBlock(language: "genui", code: "````\u{301}").hasPrefix("`````genui"),
                      "a backtick with a combining mark counts toward the longest run")
        XCTAssertEqual(GenUiFence.fencedCodeBlock(language: "genui\r\nINJECT", code: "ok"), "```genuiINJECT\nok\n```",
                       "a CRLF in the language cannot start a new line (review P2, RN liveVisualBlocks.ts:86)")
    }

    /// Review P1: a CRLF fence keeps its whole body; only the line break before the closing fence goes.
    func testACRLFFenceKeepsItsWholeBody() {
        XCTAssertEqual(GenUiFence.split("```genui\r\n{\"a\":1}\r\n```\r\n"),
                       [.genui(code: "{\"a\":1}", language: "genui", title: nil, closed: true, isFinal: true, sourceOffset: 0)])
        XCTAssertEqual(GenUiFence.split("```genui\r\nab\r\ncd\r\n```"),
                       [.genui(code: "ab\r\ncd", language: "genui", title: nil, closed: true, isFinal: true, sourceOffset: 0)])
        XCTAssertEqual(GenUiFence.split("```genui\r\n\r\n```"),
                       [.genui(code: "", language: "genui", title: nil, closed: true, isFinal: true, sourceOffset: 0)],
                       "an empty CRLF body does not crash")
    }

    /// Fence tags fold ASCII case only, so a Turkish dotted or dotless i never makes "genui" (RN uses toLowerCase; the
    /// contract lowercases ASCII only, validate.rs:125).
    func testFenceTagsFoldASCIICaseOnly() {
        func isCard(_ tag: String) -> Bool {
            if case .genui? = GenUiFence.split("\u{60}\u{60}\u{60}\(tag)\n{}\n\u{60}\u{60}\u{60}").first { return true }
            return false
        }
        XCTAssertTrue(isCard("GENUI"))
        XCTAssertTrue(isCard("Interactive-Card"))
        XCTAssertFalse(isCard("GENU\u{0130}"), "Turkish capital dotted I")
        XCTAssertFalse(isCard("genu\u{0131}"), "Turkish dotless i")
        XCTAssertFalse(isCard("\u{0130}nteractive-card"))
        XCTAssertFalse(isCard("genui x\u{60}\u{301}"), "a backtick with a combining mark is still a backtick in the info string")
        // RN trims and splits the info string with JavaScript's whitespace (liveVisualBlocks.ts:166-174): U+FEFF is whitespace
        // there, U+0085 is not; Foundation and Character.isWhitespace treat them the other way round.
        XCTAssertFalse(isCard("genui\u{85}"), "U+0085 stays part of the tag")
        XCTAssertTrue(isCard("genui\u{FEFF}"), "U+FEFF is trimmed")
        XCTAssertTrue(isCard("genui\u{3000}title=x"), "U+3000 ends the tag")
    }


    /// Parity pass 18 P0: the fence-opening regex backtracked quadratically on a long run of backticks with a \r inside
    /// (20,000 backticks took 18.6 s). The splitter now scans each line once; the counter bounds the work by the text length.
    func testFenceScanningIsLinearOnALongFenceRunWithAnInnerCarriageReturn() {
        for fence in ["\u{60}", "~"] {
            let line = String(repeating: fence, count: 200_000) + "\rx"
            let message = "genui\n" + line + "\n"
            var counter = GenUiFence.ScanCounter()
            XCTAssertEqual(GenUiFence.split(message, counter: &counter), [.markdown(message, sourceOffset: 0)])
            XCTAssertLessThanOrEqual(counter.steps, 4 * message.utf16.count + 64, "work is linear in the text")
        }
    }

    /// RN strips one trailing \r and refuses a \r or \n anywhere else in the opening line (liveVisualBlocks.ts:91,146);
    /// ICU's `$` also matched before a final \r, so a ```genui line ending in \r\r opened a card natively.
    func testAnOpeningLineWithAnInnerCarriageReturnIsNotAFence() {
        for markdown in ["\u{60}\u{60}\u{60}genui\r\r\n{}\n\u{60}\u{60}\u{60}", "\u{60}\u{60}\u{60}genui\rx\n{}\n\u{60}\u{60}\u{60}"] {
            XCTAssertEqual(GenUiFence.split(markdown), [.markdown(markdown, sourceOffset: 0)], markdown.debugDescription)
        }
        XCTAssertEqual(GenUiFence.split("    \u{60}\u{60}\u{60}genui\n{}\n\u{60}\u{60}\u{60}").count, 1, "four spaces is not a fence")
    }

    /// RN's TITLE pattern runs on JavaScript's \s (liveVisualFence.ts:17); ICU's \s includes U+0085 and leaves out U+FEFF.
    func testTitleMetaUsesJavaScriptWhitespace() {
        XCTAssertNil(GenUiFence.title(fromMeta: "x\u{85}title=Hello"), "U+0085 is not a boundary")
        XCTAssertEqual(GenUiFence.title(fromMeta: "x\u{FEFF}title=Hello"), "Hello")
        XCTAssertEqual(GenUiFence.title(fromMeta: "title=Hello\u{3000}world"), "Hello")
        XCTAssertEqual(GenUiFence.title(fromMeta: "title=\"a b\""), "a b")
        XCTAssertEqual(GenUiFence.title(fromMeta: "title=\"abc"), "\"abc", "an unclosed quote falls back to the bare form")
        XCTAssertEqual(GenUiFence.title(fromMeta: "title= x TITLE=y"), "y")
        XCTAssertNil(GenUiFence.title(fromMeta: "subtitle=x"))
        XCTAssertNil(GenUiFence.title(fromMeta: "title=\"\""))
    }

    /// Title meta as RN's `parseLiveVisualFenceMeta` reads it, and a tilde fence.
    func testTitleMetaAndTildeFences() {
        XCTAssertEqual(GenUiFence.title(fromMeta: "title='Two words'"), "Two words")
        XCTAssertEqual(GenUiFence.title(fromMeta: "wide title=Report"), "Report")
        XCTAssertNil(GenUiFence.title(fromMeta: "title=\"  \""))
        XCTAssertEqual(GenUiFence.split("~~~GenUI\n{}\n~~~"),
                       [.genui(code: "{}", language: "genui", title: nil, closed: true, isFinal: true, sourceOffset: 0)])
    }
}
