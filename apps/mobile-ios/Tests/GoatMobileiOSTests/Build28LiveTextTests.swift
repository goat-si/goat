import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The text of a reply while it is written: what it may keep in the shared caches, and that a text grown piece by piece is
/// the same as one built at once.
@MainActor
final class Build28LiveTextTests: XCTestCase {
    override func setUp() async throws {
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
        RustRichMarkdownBridge.trimMemory()
    }

    // MARK: Samples

    static let samples: [(name: String, text: String)] = [
        ("lists", "Steps:\n\n- one item\n- two **bold** items\n  - nested one\n\n1. first\n2. second\n3. third one that is long enough to need a second line on a phone screen"),
        ("quotes", "Before.\n\n> quoted words that go on for more than a single line on the screen of a phone\n\nAfter the quote.\n\n> another one"),
        ("links", "See [the pull request](https://github.com/a/b/pull/1) and [docs](https://example.com/x).\n\nOpen [App.swift](Sources/App.swift:12) next.\n\nDone."),
        ("code", "Call `run()` first.\n\nThen `stop()` and read `Sources/App.swift` again.\n\nThat is all."),
        ("korean", "안녕하세요. 이 답변은 여러 문단으로 되어 있습니다.\n\n- 첫 번째 **항목**\n- 두 번째 항목은 화면 너비보다 길어서 다음 줄로 넘어갑니다\n\n> 인용문도 있습니다 👩‍👩‍👧\n\n끝."),
    ]

    static func entries(_ blocks: [MarkdownBlock]) -> [ThreadMarkdownProseEntry] {
        ThreadMarkdownProseGroupBuilder.group(blocks: blocks).flatMap { segment -> [ThreadMarkdownProseEntry] in
            if case .proseGroup(_, let entries) = segment { entries } else { [] }
        }
    }

    static func build(_ entries: [ThreadMarkdownProseEntry], live: ThreadMarkdownLiveProse? = nil) -> ThreadMarkdownProseRenderResult {
        ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: .light, isMutedProse: false, insideBorderedSurface: false, live: live
        )
    }

    /// Two builds make their own link icons, so those are compared by what they draw.
    static func assertSame(_ one: NSAttributedString, _ other: NSAttributedString, _ what: String, line: UInt = #line) {
        func drawn(_ text: NSAttributedString) -> NSAttributedString {
            let copy = NSMutableAttributedString(attributedString: text)
            text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, range, _ in
                guard let icon = value as? NSTextAttachment else { return }
                copy.addAttribute(.attachment, value: "\(icon.bounds) \(icon.image?.size ?? .zero)", range: range)
            }
            return copy
        }
        XCTAssertTrue(drawn(one).isEqual(to: drawn(other)), what, line: line)
    }
}
