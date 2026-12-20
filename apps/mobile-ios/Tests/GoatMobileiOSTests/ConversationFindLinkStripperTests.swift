import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P19G-03: Find's image and link strip keeps RN's matches exactly (`conversationFindMatches.ts:41-42`) without the
/// patterns' rescans, which made one long line of unmatched `[` or `![` quadratic.
final class ConversationFindLinkStripperTests: XCTestCase {
    /// RN's patterns, kept here as the reference.
    private let imagePattern = try! NSRegularExpression(pattern: #"!\[([^\]]*)\]\([^)]*\)"#)
    private let linkPattern = try! NSRegularExpression(pattern: #"\[([^\]]+)\]\([^)]*\)"#)

    private func reference(_ regex: NSRegularExpression, _ text: String) -> String {
        regex.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..<text.endIndex, in: text), withTemplate: "$1")
    }

    /// A fixed-seed generator, so a failure reproduces.
    private struct SeededGenerator: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return state
        }
    }

    func testTheScanMatchesRNsPatternsOnRandomText() {
        let alphabet = ["!", "[", "]", "(", ")", "a", "b", " ", "\n", "é", "😀", "\\", "$1"]
        var generator = SeededGenerator(state: 0x6_3D_0E_1A)
        for round in 0..<5_000 {
            let length = Int.random(in: 0...40, using: &generator)
            let text = (0..<length).map { _ in alphabet.randomElement(using: &generator)! }.joined()
            var reads = 0
            let images = ConversationFindLinkStripper.stripImages(text, reads: &reads)
            XCTAssertEqual(images, reference(imagePattern, text), "images, round \(round): \(text.debugDescription)")
            let links = ConversationFindLinkStripper.stripLinks(text, reads: &reads)
            XCTAssertEqual(links, reference(linkPattern, text), "links, round \(round): \(text.debugDescription)")
            let chained = ConversationFindLinkStripper.stripLinks(images, reads: &reads)
            XCTAssertEqual(chained, reference(linkPattern, reference(imagePattern, text)), "chain, round \(round)")
        }
    }

    func testKnownShapes() {
        var reads = 0
        XCTAssertEqual(ConversationFindLinkStripper.stripImages("see ![a cat](cat.png) here", reads: &reads), "see a cat here")
        XCTAssertEqual(ConversationFindLinkStripper.stripImages("![](x)", reads: &reads), "")
        XCTAssertEqual(ConversationFindLinkStripper.stripLinks("[]( x)", reads: &reads), "[]( x)")
        XCTAssertEqual(ConversationFindLinkStripper.stripLinks("[GOAT](https://goat.si) [x] (y)", reads: &reads), "GOAT [x] (y)")
        XCTAssertEqual(ConversationFindEngine.plainFindText("**[docs](a)** and ![img](b)"), "docs and img")
    }

    /// One long line of each trigger reads each code unit a bounded number of times (counted reads, no clock).
    func testALongLineOfUnmatchedOpenersIsReadInOnePass() {
        for length in [20_000, 200_000] {
            let triggers = [
                ("[", String(repeating: "[", count: length)),
                ("![", String(repeating: "![", count: length / 2)),
                ("[a](", String(repeating: "[a](", count: length / 4)),
            ]
            for (name, line) in triggers {
                var imageReads = 0
                _ = ConversationFindLinkStripper.stripImages(line, reads: &imageReads)
                XCTAssertLessThanOrEqual(imageReads, 4 * line.utf16.count, "images over \(name) x \(length)")
                var linkReads = 0
                _ = ConversationFindLinkStripper.stripLinks(line, reads: &linkReads)
                XCTAssertLessThanOrEqual(linkReads, 4 * line.utf16.count, "links over \(name) x \(length)")
            }
        }
    }
}
