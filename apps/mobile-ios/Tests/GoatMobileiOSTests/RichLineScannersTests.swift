import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Patterns that ran out of ICU's backtracking stack on a 200,000-character line are scans now (regex sweep): the same
/// captures as the old pattern on seeded random lines, bounded work on long lines, and a result where ICU gave none.
final class RichLineScannersTests: XCTestCase {
    private struct Generator {
        var state: UInt64
        mutating func next(_ bound: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(bound))
        }
    }

    private func random(_ alphabet: [String], seed: UInt64, count: Int = 4_000, length: Int = 24) -> [String] {
        var generator = Generator(state: seed)
        return (0..<count).map { _ in
            var text = ""
            for _ in 0..<generator.next(length) { text += alphabet[generator.next(alphabet.count)] }
            return text
        }
    }

    private func captures(_ pattern: String, _ text: String, insensitive: Bool = false) -> [String?]? {
        let regex = try! NSRegularExpression(pattern: pattern, options: insensitive ? [.caseInsensitive] : [])
        guard let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<match.numberOfRanges).map { Range(match.range(at: $0), in: text).map { String(text[$0]) } }
    }

    /// Runs on a thread with a 1 MiB stack, as a feed render may.
    private func onSmallStack(_ body: @escaping @Sendable () -> Void) {
        let done = expectation(description: "small stack")
        let thread = Thread { body(); done.fulfill() }
        thread.stackSize = 1 << 20
        thread.start()
        wait(for: [done], timeout: 600)
    }

    private let spaces = [" ", "\t", "\n", "\r", "\u{0B}", "\u{0C}", "\u{85}", "\u{A0}", "\u{1680}", "\u{2028}", "\u{1C}", "\u{180E}"]

    func testFenceTitleMatchesBothOldPatterns() {
        let alphabet = ["title=", "TITLE=", "Title=", "tİtle=", "title", "=", "\"", "'", "a", "x y", "\u{301}"] + spaces
        for (pattern, mayBeEmpty) in [(#"(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+))"#, true),
                                      (#"(?:^|\s)title=(?:"([^"]+)"|'([^']+)'|(\S+))"#, false)] {
            for info in random(alphabet, seed: mayBeEmpty ? 0x717E : 0x717F) {
                let old = captures(pattern, info, insensitive: true)?.compactMap { $0 }.first
                var counter = MarkdownScanCounter()
                XCTAssertEqual(RichLineScanners.fenceTitle(in: info, quotedMayBeEmpty: mayBeEmpty, counter: &counter), old,
                               "\(mayBeEmpty) \(info.debugDescription)")
            }
        }
    }

    func testSequenceMessageMatchesTheOldPattern() {
        let pattern = #"^([^:\-\s]+)\s*(-->>|->>|-->|->)\s*([^:\-\s]+)\s*:\s*(.+)$"#
        let alphabet = ["a", "b", ">", "-", "->", "-->>", ":", "x"] + spaces + ["\r\n"]
        // Lines built from the pattern's parts (each part a short random run) reach the arrow and the label.
        var generator = Generator(state: 0x5EA)
        func part(_ pieces: [String], _ most: Int) -> String {
            (0..<generator.next(most + 1)).map { _ in pieces[generator.next(pieces.count)] }.joined()
        }
        let built = (0..<4_000).map { _ in
            "a" + part(["b", ">", "x"], 2) + part(spaces, 2) + ["->", "-->>", "->>", "-->"][generator.next(4)] + part([">", "-"], 1)
                + part(spaces, 2) + part(["a", ">", "b", ":"], 2) + part(spaces, 2) + ":" + part(alphabet, 4)
        }
        var matched = 0
        for line in random(alphabet, seed: 0x5E9) + built + ["a -> b : hi", "a -->> : x", "a->b:  ", "a->b: \n", "a->b:\r\n", "a->b: x\r\n",
                                                      "a->b:\n\n", "a-->>b:x", "a ->> b :\u{85}", "a->b: \u{0B}x"] {
            let old = captures(pattern, line).map { $0.map { $0 ?? "" } }
            var counter = MarkdownScanCounter()
            let new = RichLineScanners.sequenceMessage(in: line, counter: &counter).map { [$0.sender, $0.arrow, $0.receiver, $0.label] }
            XCTAssertEqual(new, old, line.debugDescription)
            if old != nil { matched += 1 }
        }
        XCTAssertGreaterThan(matched, 1_000, "the random lines must reach the label")
    }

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

