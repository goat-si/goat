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

    /// The colors and lines of the host's table. Where a line could not be seen on this app's surfaces it differs on purpose, and a
    /// see-through fill is mixed with the surface.
    func testEveryPaletteOfTheHostLooksTheSame() throws {
        let data = try Data(contentsOf: Self.hostFixtures)
        let raw = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["palette"] as? [[String: Any]])
        for (vector, source) in zip(try JSONDecoder().decode(HostVectors.self, from: data).palette, raw) {
            let base = vector.dark ? GoatColorPalette.dark : .light
            let theme: [String: Any] = ["marks": source["marks"] ?? NSNull(), "variants": [vector.dark ? "dark" : "light": ["marks": source["variantMarks"] ?? NSNull()]]]
            let palette = base.drawingMarks(GoatMarkTheme.decode(theme: theme, isDark: vector.dark, over: base.screen) ?? .plain)
            for style in vector.styles {
                let what = "\(vector.name) \(style.rank) \(style.tone)"
                let look = palette.look(of: InlineMark(rank: style.rank, tone: try XCTUnwrap(.init(name: style.tone))))
                XCTAssertEqual(look != nil, style.painted, what)
                guard let look else { continue }
                XCTAssertEqual(look.shape.rawValue, style.shape, what)
                XCTAssertEqual(look.isBold, style.bold, what)
                if style.shape == "underline" { XCTAssertEqual(look.lineWidth, style.lineWidth, what) }
                if let foreground = style.foreground {
                    XCTAssertEqual(look.color.hexString.lowercased(), style.background, what)
                    XCTAssertEqual(look.ink?.hexString.lowercased(), foreground, what)
                }
            }
        }
    }

    func testAndroidReadsTheSameVectors() throws {
        let host = Self.hostFixtures.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("mobile-android/app/src/test/resources/hostInlineMarkVectors.json")
        XCTAssertEqual(try Data(contentsOf: Self.hostFixtures), try Data(contentsOf: host))
        let android = Self.fixtures.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("mobile-android/app/src/test/resources/inlineMarkVectors.json")
        XCTAssertEqual(try Data(contentsOf: Self.fixtures), try Data(contentsOf: android))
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

    /// A mark goes on behind an image, which is drawn between its words. Nothing of its syntax stays, from either parser.
    func testAMarkAroundAnImageIsMarkedOnBothSides() {
        let source = ":mark[Result ![chart](https://a.si/c.png) is up]{rank=1} ok"
        func drawn(_ source: String) -> [String] {
            let document = RustRichMarkdownBridge.parseDocumentCached(source)
            let whole = ThreadMarkdownProseGroupBuilder.group(blocks: document.blocks, inlineSpansByBlockID: document.inlineSpansByBlockID)
            return whole.map { segment in
                switch segment {
                case .images: return "image"
                case .proseGroup(_, let entries):
                    return ThreadMarkdownProseGroupBuilder.buildProseResult(
                        entries: entries, rustDoc: document, palette: Self.drawing, isMutedProse: false, insideBorderedSurface: false
                    ).attributedString.string.trimmingCharacters(in: .whitespacesAndNewlines)
                default: return "other"
                }
            }
        }
        XCTAssertEqual(drawn(source), ["Result", "image", "is up ok"])
        XCTAssertEqual(drawn(":mark[![chart](https://a.si/c.png)]{rank=1}"), ["image"])
        XCTAssertEqual(drawn("a ![chart](https://a.si/c.png) b"), ["a", "image", "b"])

        guard case .text(let first)? = ThreadMarkdownMixedImages.pieces(of: source)?.first,
              case .text(let last)? = ThreadMarkdownMixedImages.pieces(of: source)?.last else { return XCTFail("no texts") }
        XCTAssertEqual([first, last].flatMap { marks(RustRichMarkdownBridge.parseInlineTextCached($0)) }.map { $0.text.trimmingCharacters(in: .whitespaces) }, ["Result", "is up"])

        let text = ":mark[Result chart is up]{rank=1} ok"
        let image = RustRichMarkdownInlineRunDTO(kind: .image, style: 0, linkIndex: nil, imageIndex: 0, mathIndex: nil, byteStart: 13, byteEnd: 18)
        let parsed = RustRichMarkdownTextDTO(
            text: text, runs: [run(.text, 0..<13), image, run(.text, 18..<text.utf8.count)],
            links: [.init(href: "https://a.si/c.png", target: .web(url: "https://a.si/c.png"))], mathRanges: []
        )
        var document = RustRichMarkdownParsedDocument.empty
        let blocks = RustRichMarkdownBridge.splitMixedImageParagraph(parsed, blockID: 3, preserveSoftBreaks: true, document: &document)
        XCTAssertEqual(blocks?.count, 3)
        let bits = InlineMark(rank: 1).styleBits
        XCTAssertEqual(document.inlineSpansByBlockID[3], [.text("Result")])
        XCTAssertEqual(document.inlineStylesByBlockID[3]?[0], bits)
        XCTAssertEqual(document.inlineSpansByBlockID[-300_002], [.text("is up"), .text(" ok")])

        let deep = String(repeating: ":mark[", count: 20) + "a ![b](https://a.si/c.png) c" + String(repeating: "]{rank=1}", count: 20)
        XCTAssertFalse(String(describing: ThreadMarkdownMixedImages.pieces(of: deep)).contains("rank"))
    }

    /// What the scan of the parsed text shows for the cases of the host: never syntax that the host takes away.
    func testNoCaseOfTheHostShowsSyntaxOnScreen() throws {
        for vector in try JSONDecoder().decode(HostVectors.self, from: Data(contentsOf: Self.hostFixtures)).cases {
            let input = vector.streaming == true ? InlineMarkScanner.live(vector.input) : vector.input
            let shown = prose(input).string
            for syntax in [":mark[", "]{rank", "]{tone"] where !vector.text.contains(syntax) {
                XCTAssertFalse(shown.contains(syntax), "\(vector.name) shows \(shown)")
            }
            XCTAssertFalse(shown.contains("\u{1}"), vector.name)
        }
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
        func shown(_ source: String) -> String {
            let entries = MarkdownBlockParser.parseCached(source).holdingBackMarks(in: source).map(ThreadMarkdownProseEntry.block)
            // The Rust core drops a space at the end, the parser without it keeps it.
            return ThreadMarkdownProseGroupBuilder.buildProseResult(
                entries: entries, rustDoc: nil, palette: Self.drawing, isMutedProse: false, insideBorderedSurface: false, live: live
            ).attributedString.string.trimmingCharacters(in: .whitespaces)
        }
        XCTAssertEqual(shown("first\n\nsee :mar"), "first\nsee")
        XCTAssertEqual(shown("first\n\nsee :market"), "first\nsee :market")
        XCTAssertEqual(shown("first\n\nsee :mark[x]{ra"), "first\nsee x")
        XCTAssertEqual(shown("first\n\nsee :mark[x]{rank=1}\n\nnext :m"), "first\nsee x\nnext")
        XCTAssertEqual(shown("first\n\nsee :mark[x]{rank=1}\n\nnext :me"), "first\nsee x\nnext :me")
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
        XCTAssertEqual(InlineMarkScanner.strip("ship it]{rank=1 tone=good} now :mark[and", isExcerpt: true), "ship it now and")
        XCTAssertEqual(InlineMarkScanner.strip("ship :mark[it]{ra…", isExcerpt: true), "ship it…")
        XCTAssertEqual(InlineMarkScanner.strip("ship :mark[it…", isExcerpt: true), "ship it…")
        for (excerpt, shown) in [
            ("plain…", "plain…"), ("Results:…", "Results:…"), ("ship it]{ra…", "ship it…"), ("see [a]…", "see [a]…"), ("go :ma…", "go …"),
            ("it\u{60}s :mark[done]{rank=1} and all works…", "it\u{60}s done and all works…"),
        ] { XCTAssertEqual(InlineMarkScanner.strip(excerpt, isExcerpt: true), shown) }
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

    /// Only the end of the reply is held back. A colon before a table or a code block is there to stay.
    func testOnlyTheLastBlockOfALiveReplyIsHeldBack() {
        func texts(_ source: String) -> [String] {
            MarkdownBlockParser.parseCached(source).holdingBackMarks(in: source).compactMap { if case .paragraph(_, let text) = $0 { text } else { nil } }
        }
        XCTAssertEqual(texts("Results:\n\n| a |\n| --- |\n| b |"), ["Results:"])
        XCTAssertEqual(texts("One:\n\nTwo:"), ["One:", "Two"])
        for ended in ["Results:\n\n", "Results:\n\n  ", "Results:\r\n\r\n"] { XCTAssertEqual(texts(ended), ["Results:"]) }
        let row = MarkdownBlock.table(id: 0, headers: ["a"], rows: [["b", ":mark[c]{ra", ""]])
        XCTAssertEqual([row].holdingBackMarks(in: "| b | :mark[c]{ra"), [.table(id: 0, headers: ["a"], rows: [["b", ":mark[c]{rank=2 tone=neutral}", ""]])])
        XCTAssertEqual([row].holdingBackMarks(in: "| b | :mark[c]{ra |"), [row])
        let fold = MarkdownBlock.details(id: 0, summary: "s", body: "a :mark[x]{ra", initiallyOpen: true)
        XCTAssertEqual([fold].holdingBackMarks(in: "<details><summary>s</summary>\n\na :mark[x]{ra"),
                       [.details(id: 0, summary: "s", body: "a :mark[x]{rank=2 tone=neutral}", initiallyOpen: true)])
        XCTAssertEqual([MarkdownBlock.codeBlock(id: 0, language: nil, code: "key:")].holdingBackMarks(in: "key:"), [.codeBlock(id: 0, language: nil, code: "key:")])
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
