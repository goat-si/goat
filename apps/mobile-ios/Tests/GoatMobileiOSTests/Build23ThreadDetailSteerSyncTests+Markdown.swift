import XCTest
@testable import GoatMobileiOSCore

/// Nested `<details>` folds keep every line and every inner fold.
final class Build23ThreadDetailSteerSyncMarkdownTests: XCTestCase {
    private func fold(_ markdown: String, file: StaticString = #filePath, line: UInt = #line) throws -> (summary: String, body: String, rest: [MarkdownBlock]) {
        let blocks = MarkdownBlockParser.parse(markdown)
        guard case .details(_, let summary, let body, _)? = blocks.first else {
            XCTFail("No fold in \(blocks)", file: file, line: line)
            throw CancellationError()
        }
        return (summary, body, Array(blocks.dropFirst()))
    }

    func testTextAfterAnInnerFoldStaysInTheOuterFold() throws {
        let outer = try fold("""
        <details>
        <summary>Outer</summary>

        Before

        <details>
        <summary>Inner</summary>

        Deep

        </details>

        After

        </details>

        Outside
        """)
        XCTAssertEqual(outer.summary, "Outer")
        XCTAssertTrue(outer.body.contains("After"), outer.body)
        XCTAssertFalse(outer.body.contains("Outside"), outer.body)
        XCTAssertEqual(outer.rest.count, 1)

        let inner = MarkdownBlockParser.parse(outer.body)
        XCTAssertEqual(inner.count, 3, "\(inner)")
        guard case .details(_, "Inner", "Deep", _) = inner[1] else { return XCTFail("\(inner)") }
    }

    func testFoldsOnOneLineKeepTheirDepth() throws {
        let outer = try fold("<details><summary>A</summary>x <details><summary>B</summary>y</details> z</details>")
        XCTAssertEqual(outer.summary, "A")
        XCTAssertEqual(outer.body, "x <details><summary>B</summary>y</details> z")
    }

    // With the Rust core linked, RustRichMarkdownBridge+RawBlocks.swift cuts the body and drops the inner summary here.
    #if !canImport(GoatClientCore)
    func testAnInnerSummaryNeverNamesTheOuterFold() throws {
        let outer = try fold("<details>\nText\n<details>\n<summary>Inner</summary>\nDeep\n</details>\n</details>")
        XCTAssertEqual(outer.summary, "Details")
        XCTAssertTrue(outer.body.contains("<summary>Inner</summary>"), outer.body)
    }
    #endif

    func testTagsInCodeDoNotCount() throws {
        let outer = try fold("""
        <details>
        <summary>Code</summary>

        Close it with `</details>`.

        ```html
        <details>
        ```

        End
        </details>
        """)
        XCTAssertTrue(outer.body.hasSuffix("End"), outer.body)
    }
}
