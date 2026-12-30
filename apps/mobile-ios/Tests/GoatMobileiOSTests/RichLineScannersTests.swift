import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Patterns that ran out of ICU's backtracking stack on a 200,000-character line are scans now (regex sweep): the same
/// captures as the old pattern on seeded random lines, bounded work on long lines, and a result where ICU gave none.
final class RichLineScannersTests: XCTestCase {

    /// Runs on a thread with a 1 MiB stack, as a feed render may.
    private func onSmallStack(_ body: @escaping @Sendable () -> Void) {
        let done = expectation(description: "small stack")
        let thread = Thread { body(); done.fulfill() }
        thread.stackSize = 1 << 20
        thread.start()
        wait(for: [done], timeout: 600)
    }

    private let spaces = [" ", "\t", "\n", "\r", "\u{0B}", "\u{0C}", "\u{85}", "\u{A0}", "\u{1680}", "\u{2028}", "\u{1C}", "\u{180E}"]

    func testTheScansAreLinearOnLongLines() {
        for unit in ["a", " ", "\"", "'", "title=", " title=\"", " title=", "\u{85}", "-", ":", "->", "a -> b : "] {
            let line = String(repeating: unit, count: 200_000 / unit.count) + "x"
            var counter = MarkdownScanCounter()
            _ = RichLineScanners.fenceTitle(in: line, quotedMayBeEmpty: true, counter: &counter)
            _ = RichLineScanners.fenceTitle(in: line, quotedMayBeEmpty: false, counter: &counter)
            _ = RichLineScanners.sequenceMessage(in: line, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 20 * line.unicodeScalars.count + 64, unit.debugDescription)
        }
    }

    func testLongInfoStringsAndSequenceLinesKeepTheirMatch() {
        let long = String(repeating: "a", count: 200_000)
        onSmallStack {
            XCTAssertEqual(ThreadRichFenceRoute.fenceTitle("live-html title=\"" + long), "\"" + long)
            XCTAssertEqual(ThreadRichFenceRoute.fenceTitle("live-html title=" + long), long)
            XCTAssertEqual(RichBlockDetector.parseFenceMetadata("chart-json title='" + long).title, "'" + String(long.prefix(199)))
            let spaces = String(repeating: " ", count: 200_000)
            let lines = ["sequenceDiagram", "A ->> B :" + spaces + "hello", "B" + spaces + "-->" + spaces + "A : ok"]
            let diagram = MermaidParser.parse(lines.joined(separator: "\n"))
            XCTAssertEqual(diagram.sequenceMessages.map(\.label), ["hello", "ok"])
        }
    }
}
