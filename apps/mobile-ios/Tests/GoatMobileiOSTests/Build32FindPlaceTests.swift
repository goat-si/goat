import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 32: where the match of Find stands in its message, and how far the feed goes for it.
final class Build32FindPlaceTests: XCTestCase {
    private typealias Drawn = ThreadFeedMatchPlace.DrawnText

    private func matches(_ query: String, in markdown: String) -> [ConversationFindMatch] {
        ConversationFindEngine.findMatches(in: [ConversationFindEntry(id: "m", text: markdown)], query: query)
    }

    private func place(_ match: ConversationFindMatch, of markdown: String, in texts: [Drawn], height: CGFloat) -> ThreadFeedMatchPlace {
        ThreadFeedMatchPlace.find(match, of: markdown, in: texts, row: 0...height)
    }

    private func shown(_ place: ThreadFeedMatchPlace, in texts: [Drawn]) -> (text: Int, words: String, location: Int)? {
        guard case .drawn(let text, let range) = place else { return nil }
        return (text, (texts[text].text as NSString).substring(with: range), range.location)
    }

    func testAMatchIsFoundInTheTextThatDrawsIt() throws {
        let markdown = "# Title\n\nOne **needle** here.\n\n- first Needle\n- 두 번째 👩‍👩‍👧 needle"
        let text = "Title\nOne needle here.\n•\tfirst Needle\n•\t두 번째 👩‍👩‍👧 needle"
        let texts = [Drawn(text: text, top: 0, bottom: 100)], found = matches("needle", in: markdown)
        XCTAssertEqual(found.count, 3)
        var locations: [Int] = []
        for match in found {
            let shown = try XCTUnwrap(shown(place(match, of: markdown, in: texts, height: 100), in: texts))
            XCTAssertEqual(shown.words.lowercased(), "needle")
            locations.append(shown.location)
        }
        XCTAssertEqual(locations, locations.sorted())
        XCTAssertEqual(Set(locations).count, 3)
    }

    /// The same passage in prose and in code, in both orders. The code tells no text view, so it gets a place by its lines.
    func testTheSameWordsInCodeAndProseAreToldApart() throws {
        let same = "run the install command again and wait for the result"
        let prose = Drawn(text: "Before.", top: 0, bottom: 20)
        let codeFirst = "Before.\n\n```sh\n\(same)\n```\n\n\(same)", first = matches("install", in: codeFirst)
        let afterCode = [prose, Drawn(text: same, top: 120, bottom: 140)]
        guard case .estimated(let y) = place(first[0], of: codeFirst, in: afterCode, height: 140) else { return XCTFail("code has no text view") }
        XCTAssertTrue((20...120).contains(y), "\(y)")
        XCTAssertEqual(shown(place(first[1], of: codeFirst, in: afterCode, height: 140), in: afterCode)?.text, 1)

        let proseFirst = "\(same)\n\n```sh\n\(same)\n```\n\nAfter.", second = matches("install", in: proseFirst)
        let beforeCode = [Drawn(text: same, top: 0, bottom: 20), Drawn(text: "After.", top: 120, bottom: 140)]
        XCTAssertEqual(shown(place(second[0], of: proseFirst, in: beforeCode, height: 140), in: beforeCode)?.text, 0)
        guard case .estimated(let z) = place(second[1], of: proseFirst, in: beforeCode, height: 140) else { return XCTFail("code has no text view") }
        XCTAssertTrue((20...120).contains(z), "\(z)")
    }

    func testIdenticalPassagesKeepTheirOrder() throws {
        let part = "The same words with a needle in them.", markdown = Array(repeating: part, count: 5).joined(separator: "\n\n")
        let texts = [Drawn(text: Array(repeating: part, count: 5).joined(separator: "\n"), top: 0, bottom: 500)]
        let locations = matches("needle", in: markdown).compactMap { shown(place($0, of: markdown, in: texts, height: 500), in: texts)?.location }
        XCTAssertEqual(locations, (0..<5).map { $0 * (part.count + 1) + 22 })
    }

    /// Marks and emoji are no letters. One at the end of a text is still in that text.
    func testAMarkAtTheEndOfATextIsFoundThere() {
        let markdown = "Is it done?\n\n```\nlet a = 1\n```\n\nAll done 🎉"
        let texts = [Drawn(text: "Is it done?", top: 0, bottom: 20), Drawn(text: "All done 🎉", top: 100, bottom: 120)]
        for (query, text) in [("?", 0), ("🎉", 1)] {
            let found = shown(place(matches(query, in: markdown)[0], of: markdown, in: texts, height: 120), in: texts)
            XCTAssertEqual(found?.text, text, query)
            XCTAssertEqual(found?.words, query)
        }
    }

    /// A reply that is only code, and one with a table, by their lines.
    func testCodeAndTablesGoByTheirLines() {
        let code = "```\n" + (0..<100).map { $0 == 80 ? "needle" : "line \($0)" }.joined(separator: "\n") + "\n```"
        guard case .estimated(let y) = place(matches("needle", in: code)[0], of: code, in: [], height: 1_000) else { return XCTFail("no text view") }
        XCTAssertEqual(y, 805, accuracy: 15)
        let table = "Before.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | needle |\n\nAfter."
        let texts = [Drawn(text: "Before.", top: 0, bottom: 20), Drawn(text: "After.", top: 180, bottom: 200)]
        guard case .estimated(let z) = place(matches("needle", in: table)[0], of: table, in: texts, height: 200) else { return XCTFail("no text view") }
        XCTAssertTrue((100...180).contains(z), "\(z)")
    }

    func testTheFeedGoesToTheLineOnlyWhenTheEndOfTheMessageDoesNotShowIt() {
        func offset(_ line: ClosedRange<CGFloat>) -> CGFloat {
            ThreadFeedMatchOffset.offset(line: line, atBottom: 1_000, viewport: 600, insetTop: 0, cover: 100)
        }
        XCTAssertEqual(offset(1_300...1_320), 1_000, "it shows already")
        for line: ClosedRange<CGFloat> in [200...220, 1_050...1_070, 1_580...1_600] {
            let top = line.lowerBound - offset(line)
            XCTAssertTrue(top > 100 && top < 546, "\(line) at \(top)")
        }
    }
}
