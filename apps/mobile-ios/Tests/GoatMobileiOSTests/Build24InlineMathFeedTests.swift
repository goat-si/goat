import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// The integration of iOS-B24-L3: the feed's prose sets inline formulas in every kind of block.
@MainActor
final class Build24InlineMathFeedTests: XCTestCase {
    func testEveryProseBlockSetsItsFormulas() {
        let blocks: [(markdown: String, latex: String)] = [
            (#"## Mean $\bar{x}$"#, #"\bar{x}"#), (#"Mean $\frac{a}{b}$ here"#, #"\frac{a}{b}"#), ("- Item $x_i$", "x_i"),
            ("1. Item $x_j$", "x_j"), (#"> Quote $\binom{n}{k}$"#, #"\binom{n}{k}"#),
        ]
        for (markdown, latex) in blocks {
            let text = prose(markdown)
            var found: [NativeInlineMathAttachment] = []
            text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, range, _ in
                guard let math = value as? NativeInlineMathAttachment else { return }
                found.append(math)
                XCTAssertNotNil(text.attribute(.paragraphStyle, at: range.location, effectiveRange: nil), markdown)
            }
            XCTAssertEqual(found.map(\.latex), [latex], markdown)
        }
        XCTAssertTrue(prose(#"Mean $\unknown{x}$ here"#).string.contains(#"\unknown{x}"#))
    }

    func testATableSetsItsFormulas() {
        func height(_ cell: String) -> CGFloat {
            let view = ThreadMarkdownRendererView(markdown: "| Name | Value |\n|---|---|\n| Mean | \(cell) |").frame(width: 350)
            #if canImport(UIKit)
            return UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 350, height: CGFloat.greatestFiniteMagnitude)).height
            #else
            return NSHostingView(rootView: view).fittingSize.height
            #endif
        }
        XCTAssertGreaterThan(height(#"$\frac{a}{b}$"#), height("a") + 2)
        XCTAssertEqual(height("$x$"), height("x"), accuracy: 2.5)
    }

    private func prose(_ markdown: String) -> NSAttributedString {
        let entries = MarkdownBlockParser.parse(markdown).map(ThreadMarkdownProseEntry.block)
        return ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .light, isMutedProse: false, insideBorderedSurface: false
        ).attributedString
    }
}
