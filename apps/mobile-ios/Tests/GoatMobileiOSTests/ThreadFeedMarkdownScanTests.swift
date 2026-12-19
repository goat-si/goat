import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 19 P19G-01 and P19G-02: the feed's link and image scans were quadratic on one long line of '[' or '!['
/// (5-6 s at 16,000 units). The new scans count their reads, so linearity is asserted without a clock, and they are
/// compared with the old code on seeded random lines.
final class ThreadFeedMarkdownScanTests: XCTestCase {
    private struct Generator {
        var state: UInt64
        mutating func next(_ bound: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(bound))
        }
    }

    private func randomLines(_ alphabet: [String], seed: UInt64, count: Int = 6_000) -> [String] {
        var generator = Generator(state: seed)
        return (0..<count).map { _ in
            var line = ""
            for _ in 0..<generator.next(40) { line += alphabet[generator.next(alphabet.count)] }
            return line
        }
    }

    // MARK: Links

    func testLinkScanningIsLinearOnLongBracketLines() {
        for unit in ["[", "[[", "[a](", "*[", "[*", "![", "]", "\\[", "[\\", "[a](b c"] {
            let line = String(repeating: unit, count: 200_000 / unit.count)
            var counter = MarkdownScanCounter()
            _ = InlineMarkdownParser.parse(line, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 8 * line.count + 64, unit.debugDescription)
        }
    }

    /// The old scan, verbatim (ThreadDetailState.swift parseMarkdownLink before this change), as the reference.
    private func referenceLink(in chars: [Character], from start: Int) -> (label: String, url: String, nextIndex: Int)? {
        guard start < chars.count, chars[start] == "[" else { return nil }
        var i = start + 1
        var bracketDepth = 1
        while i < chars.count, bracketDepth > 0 {
            if chars[i] == "\\" { i += 2; continue }
            if chars[i] == "\n" { return nil }
            if chars[i] == "[" { bracketDepth += 1 } else if chars[i] == "]" { bracketDepth -= 1 }
            if bracketDepth > 0 { i += 1 }
        }
        guard bracketDepth == 0, i < chars.count else { return nil }
        let label = String(chars[(start + 1)..<i])
        guard !label.isEmpty else { return nil }
        let openParenIdx = i + 1
        guard openParenIdx < chars.count, chars[openParenIdx] == "(" else { return nil }
        var j = openParenIdx + 1
        var parenDepth = 1
        while j < chars.count, parenDepth > 0 {
            let c = chars[j]
            if c == "\\" { j += 2; continue }
            if c.isWhitespace || c == "\n" { return nil }
            if c == "(" { parenDepth += 1 } else if c == ")" { parenDepth -= 1 }
            if parenDepth > 0 { j += 1 }
        }
        guard parenDepth == 0, j < chars.count else { return nil }
        let rawURL = String(chars[(openParenIdx + 1)..<j]).trimmingCharacters(in: .whitespaces)
        guard !rawURL.isEmpty else { return nil }
        return (label, rawURL, j + 1)
    }

    func testLinkScanMatchesTheOldScanAtEveryBracket() {
        let alphabet = ["[", "]", "(", ")", "\\", "\n", " ", "a", "!", "*", "\u{60}", "h", "\u{A0}", "e\u{301}", "\t"]
        for line in randomLines(alphabet, seed: 0x11AB) {
            let chars = Array(line)
            var counter = MarkdownScanCounter()
            let matches = InlineMarkdownParser.LinkMatches(chars, counter: &counter)
            for start in chars.indices where chars[start] == "[" {
                let old = referenceLink(in: chars, from: start)
                let new = InlineMarkdownParser.markdownLink(in: chars, from: start, matches: matches)
                XCTAssertEqual(old?.label, new?.label, line.debugDescription)
                XCTAssertEqual(old?.url, new?.url, line.debugDescription)
                XCTAssertEqual(old?.nextIndex, new?.nextIndex, line.debugDescription)
            }
        }
    }

    // MARK: Images

    private let oldImagePattern = try! NSRegularExpression(pattern: #"!\[([^\]\n]*)\]\(([^)\s]+)\)"#)

    func testImageScanningIsLinearOnLongLines() {
        for unit in ["![", "![a](", "![a", "!", "![]", "![](a", "![a](b c"] {
            let line = String(repeating: unit, count: 200_000 / unit.count)
            var counter = MarkdownScanCounter()
            _ = ThreadMarkdownImage.imageMatches(in: line, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 8 * line.utf16.count + 64, unit.debugDescription)
        }
    }

    func testImageScanMatchesTheOldRegex() {
        let alphabet = ["!", "[", "]", "(", ")", "\n", " ", "a", "\r", "\u{A0}", "\u{2028}", "\u{85}", "\u{0B}", "\u{1F600}", "\t"]
        // ICU's \s is White_Space: U+0085, U+000B and U+1680 end a destination, U+001C and U+180E do not.
        let edges = ["\u{85}", "\u{0B}", "\u{1C}", "\u{1680}", "\u{180E}", "\u{202F}", "\u{3000}", "\u{200B}"].map { "![a](b\($0)c) ![d](e)" }
        for line in randomLines(alphabet, seed: 0x1A6E) + edges {
            let text = line as NSString
            let old = oldImagePattern.matches(in: line, range: NSRange(location: 0, length: text.length)).map {
                [NSStringFromRange($0.range), text.substring(with: $0.range(at: 1)), text.substring(with: $0.range(at: 2))]
            }
            var counter = MarkdownScanCounter()
            let new = ThreadMarkdownImage.imageMatches(in: line, counter: &counter).map {
                [NSStringFromRange($0.range), $0.alt, $0.source]
            }
            XCTAssertEqual(old, new, line.debugDescription)
        }
    }
}
