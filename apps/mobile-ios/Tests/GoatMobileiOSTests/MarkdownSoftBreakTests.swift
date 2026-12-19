import XCTest
@testable import GoatMobileiOSCore

/// The Files preview joins soft breaks (RN FileMarkdownPreview omits preserveSoftBreaks); the feed keeps them.
final class MarkdownSoftBreakTests: XCTestCase {
    private func paragraph(_ source: String, preserve: Bool) -> String? {
        if case .paragraph(_, let text)? = MarkdownBlockParser.parseCached(source, preserveSoftBreaks: preserve).first { return text }
        return nil
    }

    func testTheFeedKeepsSoftBreaks() {
        XCTAssertEqual(paragraph("one\ntwo", preserve: true), "one\ntwo")
        XCTAssertEqual(MarkdownBlockParser.parseCached("one\ntwo"), MarkdownBlockParser.parseCached("one\ntwo", preserveSoftBreaks: true))
    }

    func testFilesJoinSoftBreaksAndKeepHardBreaks() {
        XCTAssertEqual(paragraph("one\ntwo\n  three", preserve: false), "one two three")
        XCTAssertEqual(paragraph("one  \ntwo", preserve: false), "one  \ntwo", "two trailing spaces are a hard break")
        XCTAssertEqual(paragraph("one\\\ntwo", preserve: false), "one\\\ntwo", "a trailing backslash is a hard break")
        XCTAssertEqual(paragraph("one\ntwo", preserve: true), "one\ntwo", "the cache keeps the two modes apart")
    }
}
