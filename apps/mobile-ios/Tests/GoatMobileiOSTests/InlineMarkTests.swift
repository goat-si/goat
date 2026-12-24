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
            XCTAssertEqual(String(tail.input.dropLast(InlineMarkScanner.partialOpenerLength(tail.input))), tail.shown, tail.input)
        }
    }

    func testAndroidReadsTheSameVectors() throws {
        let android = Self.fixtures.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("mobile-android/app/src/test/resources/inlineMarkVectors.json")
        XCTAssertEqual(try Data(contentsOf: Self.fixtures), try Data(contentsOf: android))
    }

    /// Every start of a reply reads without mark syntax, and loses no word of it.
    func testNoStartOfAReplyShowsSyntax() throws {
        let reply = "결과 :mark[배포 **완료** [로그](https://goat.si)]{rank=1 tone=good} 뒤 :mark[주의]{tone=warn}."
        for end in reply.indices {
            let start = String(reply[..<end])
            let text = shown(RustRichMarkdownBridge.parseInlineSpansCached(String(start.dropLast(InlineMarkScanner.partialOpenerLength(start)))))
            for syntax in [":mark", ":m", "{", "}", "rank", "tone"] { XCTAssertFalse(text.contains(syntax), "\(start) shows \(text)") }
        }
    }

    func testRandomInputNeitherCrashesNorKeepsAnOpener() {
        let parts = [":mark[", "]", "[", "{", "}", "{rank=1}", "{tone=good", "rank=", "\n", "\n\n", "\u{60}", "\u{60}\u{60}\u{60}", "\\", "é", "한", "👩‍👩‍👧", "a", " ", ":", "$", "(", ")", "\0"]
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
        }
    }

    func testLongInputTakesLinearTime() {
        for unit in [":mark[", "]{rank=1", ":mark[a]{", "\u{60}", ":mark[a [b]{rank=1} ", "\\:mark[a]", ":mark[a]{rank   "] {
            let text = String(repeating: unit, count: 40_000)
            let start = ContinuousClock.now
            _ = InlineMarkScanner.strip(text)
            _ = InlineMarkScanner.guardingEscapes(text)
            _ = InlineMarkSpans.applied(to: [.text(text)])
            XCTAssertLessThan(ContinuousClock.now - start, .seconds(8), unit)
        }
    }

    // MARK: - Parsed text of the Rust core

    private func run(_ kind: RustRichMarkdownRunKindDTO, _ range: Range<Int>, link: Int? = nil, style: UInt8 = 0) -> RustRichMarkdownInlineRunDTO {
        .init(kind: kind, style: style, linkIndex: link, imageIndex: nil, mathIndex: nil, byteStart: range.lowerBound, byteEnd: range.upperBound)
    }

    func testABareLinkGivesBackTheEndOfItsMark() {
        let text = ":mark[see https://goat.si]{rank=1 tone=good} ok"
        let parsed = RustRichMarkdownTextDTO(
            text: text, runs: [run(.text, 0..<10), run(.text, 10..<33, link: 0), run(.text, 33..<text.utf8.count)],
            links: [.init(href: "https://goat.si]{rank=1", target: .web(url: "https://goat.si]{rank=1"))], mathRanges: []
        )
        let spans = RustRichMarkdownBridge.richSpans(parsed, preserveSoftBreaks: true)
        let bits = InlineMark(rank: 1, tone: .good).styleBits
        XCTAssertEqual(spans, [
            RichMarkdownSpan(span: .text("see "), style: bits),
            RichMarkdownSpan(span: .link(label: "https://goat.si", urlString: "https://goat.si"), style: bits),
            .text(" ok"),
        ])
    }

    func testALinkMadeOfAMarksBracketsIsMarked() {
        let spans = InlineMarkSpans.applied(to: [
            .text("read :mark"), RichMarkdownSpan(span: .link(label: "docs", urlString: "https://goat.si")), .text("{tone=warn} now"),
        ])
        XCTAssertEqual(spans, [
            .text("read "),
            RichMarkdownSpan(span: .link(label: "docs", urlString: "https://goat.si"), style: InlineMark(tone: .warn).styleBits),
            .text(" now"),
        ])
    }

    /// The parser gets a stand-in for the backslash. What it calls code gets the backslash back, all other text loses the stand-in.
    func testTheStandInForABackslashNeverStays() {
        let text = "a \u{1}:mark[b] \u{1}:mark[c]"
        let parsed = RustRichMarkdownTextDTO(text: text, runs: [run(.text, 0..<2), run(.code, 2..<11), run(.text, 11..<21)], links: [], mathRanges: [])
        XCTAssertEqual(RustRichMarkdownBridge.richSpans(parsed, preserveSoftBreaks: true).spans, [.text("a "), .inlineCode("\\:mark[b]"), .text(" :mark[c]")])

        let sources = [
            "\u{60}\u{60}\u{60}md\n> \u{60}\u{60}\u{60}\n\\:mark[x]\n\u{60}\u{60}\u{60}", "- step\n\n      \\:mark[x]", "\\:mark[docs](javascript:alert(1))",
            "![\\:mark[x]](https://a.si/b.png)", "a \\:mark[x]\n\n| \\:mark[y] |\n| --- |\n| \\:mark[z] |", "$x \\:mark[ y$ and $$\\:mark[z$$",
        ]
        for source in sources {
            let document = String(describing: RustRichMarkdownBridge.parseDocumentCached(source)) + String(describing: RustRichMarkdownBridge.parseInlineSpansCached(source))
            XCTAssertFalse(document.contains("\u{1}") || document.contains("u{01}"), source)
            XCTAssertFalse(prose(source).string.contains("\u{1}"), source)
        }
        guard case .codeBlock(_, _, let code)? = RustRichMarkdownBridge.parseDocumentCached(sources[0]).blocks.first else { return XCTFail("no code") }
        XCTAssertEqual(code, "> \u{60}\u{60}\u{60}\n\\:mark[x]")
    }

    func testAMarkMadeOfABlockedLinkIsMarked() {
        let parsed = RustRichMarkdownTextDTO(
            text: ":markdocs{rank=1}", runs: [run(.text, 0..<5), run(.text, 5..<9, link: 0), run(.text, 9..<17)],
            links: [.init(href: "javascript:x", target: .blocked(isDangerous: true))], mathRanges: []
        )
        XCTAssertEqual(RustRichMarkdownBridge.richSpans(parsed, preserveSoftBreaks: true), [RichMarkdownSpan(span: .text("docs"), style: InlineMark(rank: 1).styleBits)])
    }

    func testAMarkKeepsTheStylesOfTheParser() {
        let struck = RichMarkdownSpan(span: .strikethrough("old"), style: RustRichMarkdownStyle.strong)
        let spans = InlineMarkSpans.applied(to: [.text(":mark["), struck, .text("]{rank=3 tone=danger}")])
        XCTAssertEqual(spans.count, 1)
        XCTAssertEqual(spans[0].style, RustRichMarkdownStyle.strong | InlineMark(rank: 3, tone: .danger).styleBits)
        for rank in 1...3 {
            for tone in InlineMark.Tone.allCases {
                XCTAssertEqual(InlineMark(styleBits: InlineMark(rank: rank, tone: tone).styleBits | 0x0F), InlineMark(rank: rank, tone: tone))
            }
        }
        XCTAssertNil(InlineMark(styleBits: 0x0F))
        XCTAssertNil(InlineMark(styleBits: 0xF0))
    }

    // MARK: - The feed's text

    /// Every rank drawn.
    private static let drawing = GoatColorPalette.light.drawingMarks(GoatMarkTheme(shape: .plate, intensity: .high))

    private func prose(_ source: String, palette: GoatColorPalette = InlineMarkTests.drawing, live: ThreadMarkdownLiveProse? = nil) -> NSAttributedString {
        let entries = MarkdownBlockParser.parseCached(source).map(ThreadMarkdownProseEntry.block)
        return ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries, rustDoc: nil, palette: palette, isMutedProse: false, insideBorderedSurface: false, live: live
        ).attributedString
    }

    func testMarksReachTextWithoutAParsedDocument() throws {
        let text = prose("# :mark[Done]{rank=1 tone=good}\n\n- a :mark[b]{rank=1 tone=warn}\n\n> :mark[c]{rank=1}")
        XCTAssertFalse(text.string.contains("mark"))
        var fills: [String: GoatHexColor] = [:]
        text.enumerateAttribute(.goatMark, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            guard let fill = (value as? String).flatMap(GoatMarkLook.fill) else { return }
            XCTAssertEqual(fill.shape, .plate)
            fills[(text.string as NSString).substring(with: range)] = fill.color
        }
        XCTAssertEqual(Set(fills.keys), ["Done", "b", "c"])
        XCTAssertEqual(fills["Done"], GoatHexColor(hex: 0x15803D))
        XCTAssertEqual(fills["b"], GoatHexColor(hex: 0xC2410C))
    }

    func testAnotherMarkStyleRedrawsTheSameText() {
        // Code that shows mark syntax must not lend its style to the words beside it.
        var document = RustRichMarkdownParsedDocument.empty
        document.inlineSpansByBlockID = [0: [.text("see "), .inlineCode(":mark[x]{rank=1}"), .text(" there")]]
        let block = MarkdownBlock.paragraph(id: 0, text: "see :mark[x]{rank=1} there")
        let parsed = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: [.block(block)], rustDoc: document, palette: Self.drawing, isMutedProse: false, insideBorderedSurface: false
        ).attributedString
        XCTAssertEqual(parsed.string, "see :mark[x]{rank=1} there")
        parsed.enumerateAttribute(.goatMark, in: NSRange(location: 0, length: parsed.length)) { value, _, _ in XCTAssertNil(value) }

        let source = "a :mark[b]{rank=1} style"
        func hasMark(_ palette: GoatColorPalette) -> Bool {
            let text = prose(source, palette: palette)
            return text.attribute(.goatMark, at: 2, effectiveRange: nil) != nil
        }
        XCTAssertTrue(hasMark(Self.drawing))
        XCTAssertFalse(hasMark(.light))
        XCTAssertFalse(hasMark(GoatColorPalette.light.drawingMarks(GoatMarkTheme(intensity: .off))))
        XCTAssertTrue(hasMark(Self.drawing))
    }

    func testALiveReplyHoldsAPartialOpenerAndGivesItBack() {
        let live = ThreadMarkdownLiveProse()
        XCTAssertEqual(prose("first\n\nsee :mar", live: live).string, "first\nsee ")
        XCTAssertEqual(prose("first\n\nsee :market", live: live).string, "first\nsee :market")
        XCTAssertEqual(prose("first\n\nsee :mark[x]{ra", live: live).string, "first\nsee x")
        XCTAssertEqual(prose("first\n\nsee :mark[x]{rank=1}\n\nnext :m", live: live).string, "first\nsee x\nnext ")
        XCTAssertEqual(prose("first\n\nsee :mark[x]{rank=1}\n\nnext :me", live: live).string, "first\nsee x\nnext :me")
    }

    func testTableCellsAreCleanOnScreenAndOnCopy() {
        let source = ":mark[90%]{tone=good}"
        XCTAssertEqual(MarkdownTableClipboard.csv(headers: ["a"], rows: [[source]], spans: nil), "a\n90%")
        XCTAssertFalse(MarkdownTableClipboard.markdown(headers: ["a"], alignments: [], rows: [[source]], spans: nil).contains("mark"))
        let code = MarkdownTableCellStyles.applying(
            InlineMark().styleBits, to: AttributedString("x"), span: .inlineCode("x"), font: .body, palette: .light
        )
        XCTAssertNil(code.strikethroughStyle, "a mark on code must not strike it")
    }

    func testPreviewsAndSpeechReadCleanText() {
        let source = ":mark[careful]{rank=1} now"
        XCTAssertEqual(HostPhoneAlertEvent.sanitizePreviewLine(source), "careful now")
        XCTAssertEqual(ThreadRemoteReportsParser.previewText(for: source), "careful now")
        XCTAssertEqual(ThreadReadAloud.spokenText(source), "careful now")
        XCTAssertEqual(subagentCardDetail(source), "careful now")
        XCTAssertEqual(goatBotPlainLine(source), "careful now")
        XCTAssertEqual(BotStatusLine.sanitizedRosterExcerpt(source), "careful now")
        XCTAssertEqual(ConversationFindEngine.plainFindText(source), "careful now")
    }

    func testVoiceOverNamesATonesMeaningInTheAppsLanguage() {
        let locale = GoatL10n.activeLocale
        defer { GoatL10n.setActiveLocale(locale) }
        GoatL10n.setActiveLocale(Locale(identifier: "de"))
        XCTAssertEqual(InlineMark(tone: .warn).spokenLabel, "Warnung")
        XCTAssertEqual(InlineMark(rank: 1).spokenLabel, "Wichtig")
        XCTAssertNil(InlineMark().spokenLabel)
    }

    func testCodeKeepsAnEscapedOpenerAsTyped() {
        let source = "\\:mark[a] \u{60}\\:mark[b]\u{60}"
        XCTAssertEqual(shown(RustRichMarkdownBridge.parseInlineSpansCached(source)), ":mark[a] \\:mark[b]")
        XCTAssertEqual(InlineMarkScanner.guardingEscapes(source).utf8.count, source.utf8.count)
    }

    /// The system may archive the text it copies or drags. It can only do that with values it can encode.
    func testMarkedTextCanBeArchived() throws {
        let text = prose("a :mark[b]{rank=1} c")
        let mark = try XCTUnwrap(text.attribute(.goatMark, at: 2, effectiveRange: nil))
        XCTAssertNoThrow(try NSKeyedArchiver.archivedData(withRootObject: ["mark": mark], requiringSecureCoding: true))
    }

    #if canImport(UIKit)
    /// Reading the pasteboard back would ask for permission.
    func testCopyingSelectedMarksWorks() {
        let view = GoatSelectableProseUITextView()
        view.attributedText = prose("a :mark[ship it]{rank=1 tone=good} now")
        view.selectedRange = NSRange(location: 0, length: view.textStorage.length)
        let before = UIPasteboard.general.changeCount
        view.copy(nil)
        XCTAssertGreaterThan(UIPasteboard.general.changeCount, before)
    }
    #endif
}
