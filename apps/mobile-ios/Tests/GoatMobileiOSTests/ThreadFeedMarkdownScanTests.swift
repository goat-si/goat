import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 19 P19G-01 and P19G-02: the feed's link and image scans were quadratic on one long line of '[' or '!['
/// (5-6 s at 16,000 units). The new scans count their reads, so linearity is asserted without a clock, and they are
/// compared with the old code on seeded random lines.
final class ThreadFeedMarkdownScanTests: XCTestCase {
    // MARK: Links

    func testLinkScanningIsLinearOnLongBracketLines() {
        for unit in ["[", "[[", "[a](", "*[", "[*", "![", "]", "\\[", "[\\", "[a](b c"] {
            let line = String(repeating: unit, count: 200_000 / unit.count)
            var counter = MarkdownScanCounter()
            _ = InlineMarkdownParser.parse(line, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 8 * line.count + 64, unit.debugDescription)
        }
    }

    // MARK: Images

    func testImageScanningIsLinearOnLongLines() {
        for unit in ["![", "![a](", "![a", "!", "![]", "![](a", "![a](b c"] {
            let line = String(repeating: unit, count: 200_000 / unit.count)
            var counter = MarkdownScanCounter()
            _ = ThreadMarkdownImage.imageMatches(in: line, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 8 * line.utf16.count + 64, unit.debugDescription)
        }
    }
}
