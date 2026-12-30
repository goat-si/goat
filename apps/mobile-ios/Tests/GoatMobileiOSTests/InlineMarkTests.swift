import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// `:mark[text]{rank tone}` in the feed: the shared vectors, live text, tables and what Copy takes.
@MainActor
final class InlineMarkTests: XCTestCase {
    private struct Vectors: Decodable {
        struct Mark: Decodable, Equatable { var text: String; let rank: Int; let tone: String }
        struct Text: Decodable { let name: String, input: String, strip: String; let shown: String?; let marks: [Mark] }
        struct Block: Decodable { let name: String, input: String, strip: String }
        struct Holdback: Decodable { let input: String, shown: String }
        let vectors: [Text], blocks: [Block], holdback: [Holdback]
    }

    private static let fixtures = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("Fixtures/inlineMarkVectors.json")

    private func vectors() throws -> Vectors {
        try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: Self.fixtures))
    }

    private func shown(_ spans: [MarkdownInlineSpan]) -> String { RustRichMarkdownBridge.flattenedText(from: spans, fallback: "") }

    /// The marks of parsed text, neighbours of one mark joined.
    private func marks(_ text: RustRichMarkdownBridge.InlineText) -> [Vectors.Mark] {
        var marks: [Vectors.Mark] = []
        var last: Int?
        for (index, span) in text.spans.enumerated() {
            guard let mark = text.styles[index].flatMap(InlineMark.init(styleBits:)) else { continue }
            let next = Vectors.Mark(text: shown([span]), rank: mark.rank, tone: mark.tone.name)
            if last == index - 1, let before = marks.last, before.rank == next.rank, before.tone == next.tone {
                marks[marks.count - 1].text += next.text
            } else {
                marks.append(next)
            }
            last = index
        }
        return marks
    }

    func testSharedVectorsOnScreenAndOnCopy() throws {
        let all = try vectors()
        XCTAssertGreaterThan(all.vectors.count, 35)
        for vector in all.vectors {
            XCTAssertEqual(InlineMarkScanner.strip(vector.input), vector.strip, vector.name)
            guard let expected = vector.shown else { continue }
            let text = RustRichMarkdownBridge.parseInlineTextCached(vector.input)
            XCTAssertEqual(shown(text.spans), expected, vector.name)
            // Two marks of one kind side by side read as one here.
            XCTAssertEqual(marks(text), vector.marks, vector.name)
        }
        for block in all.blocks { XCTAssertEqual(InlineMarkScanner.strip(block.input), block.strip, block.name) }
        for tail in all.holdback {
            XCTAssertEqual(InlineMarkScanner.live(tail.input), tail.shown, tail.input)
        }
    }

    // MARK: - The vectors of the host

    /// crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json, byte for byte.
    private struct HostVectors: Decodable {
        struct Mark: Decodable, Equatable { let start, end, rank: Int; let tone: String }
        struct Case: Decodable { let name, input, text: String; let streaming: Bool?; let marks: [Mark] }
        struct Style: Decodable { let rank: Int; let tone, shape: String; let painted, bold: Bool; let lineWidth: Int; let background, foreground, line: String? }
        struct Palette: Decodable { let name: String; let dark: Bool; let styles: [Style] }
        let cases: [Case], palette: [Palette]
    }

    private static let hostFixtures = fixtures.deletingLastPathComponent().appendingPathComponent("hostInlineMarkVectors.json")

    func testEveryCaseOfTheHostReadsTheSame() throws {
        let vectors = try JSONDecoder().decode(HostVectors.self, from: Data(contentsOf: Self.hostFixtures))
        XCTAssertGreaterThanOrEqual(vectors.cases.count, 80)
        for vector in vectors.cases {
            let input = vector.streaming == true ? InlineMarkScanner.live(vector.input) : vector.input
            XCTAssertEqual(InlineMarkScanner.strip(input), vector.text, vector.name)
            let bytes = Array(input.utf8)
            var length = 0
            var marks: [HostVectors.Mark] = []
            for piece in InlineMarkScanner.sourcePieces(input) ?? [] {
                let end = length + String(decoding: bytes[piece.range], as: UTF8.self).utf16.count
                if let mark = piece.mark {
                    let start = marks.last.map { $0.end == length && $0.rank == mark.rank && $0.tone == mark.tone.name } == true ? marks.removeLast().start : length
                    marks.append(.init(start: start, end: end, rank: mark.rank, tone: mark.tone.name))
                }
                length = end
            }
            XCTAssertEqual(marks, vector.marks, vector.name)
        }
    }

    /// Every start of a reply reads without mark syntax, and loses no word of it.
    func testNoStartOfAReplyShowsSyntax() throws {
        let reply = "결과 :mark[배포 **완료** [로그](https://goat.si)]{rank=1 tone=good} 뒤 :mark[주의]{tone=warn}."
        for end in reply.indices {
            let start = String(reply[..<end])
            let text = shown(RustRichMarkdownBridge.parseInlineSpansCached(InlineMarkScanner.live(start)))
            for syntax in [":mark", ":m", "{", "}", "rank", "tone"] { XCTAssertFalse(text.contains(syntax), "\(start) shows \(text)") }
        }
    }

    func testRandomInputNeverCrashesAndKeepsItsOrder() {
        let parts = [":mark[", "]", "[", "{", "}", "{rank=1}", "{tone=good", "rank=", "\n", "\n\n", "\u{60}", "\u{60}\u{60}\u{60}", "\\", "é", "한", "👩‍👩‍👧", "a", " ", ":", "$", "(", ")", "\0", "\u{1}", "![a](https://a.si/b.png)"]
        var seed: UInt64 = 7
        for _ in 0..<4000 {
            var input = ""
            for _ in 0..<12 {
                seed = seed &* 6364136223846793005 &+ 1442695040888963407
                input += parts[Int(seed >> 33) % parts.count]
            }
            let bytes = Array(input.utf8)
            let kept = InlineMarkScanner.pieces(bytes)?.map(\.range) ?? [0..<bytes.count]
            XCTAssertEqual(kept.map(\.lowerBound), kept.map(\.lowerBound).sorted())
            _ = InlineMarkScanner.strip(input)
            _ = RustRichMarkdownBridge.parseInlineTextCached(input, transient: true)
            _ = ThreadMarkdownMixedImages.pieces(of: input)
        }
    }

    func testLongInputTakesLinearTime() {
        for unit in [":mark[", "]{rank=1", ":mark[a]{", "\u{60}", ":mark[a [b]{rank=1} ", "\\:mark[a]", ":mark[a]{rank   ", ":mark[a\\]\\[", ":mark[a]\n> "] {
            let text = String(repeating: unit, count: 40_000)
            let start = ContinuousClock.now
            _ = InlineMarkScanner.strip(text)
            _ = InlineMarkScanner.live(text)
            _ = InlineMarkScanner.guardingEscapes(text)
            _ = InlineMarkSpans.applied(to: [.text(text)])
            XCTAssertLessThan(ContinuousClock.now - start, .seconds(8), unit)
        }
    }
}
