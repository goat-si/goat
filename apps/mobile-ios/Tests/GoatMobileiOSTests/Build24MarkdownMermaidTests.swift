import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Build 24 lane 2: Mermaid statements the native parser cannot draw go to Pele, participants show their alias, and
/// Markdown lists and quotes keep the blocks they hold.
@MainActor
final class Build24MarkdownMermaidTests: XCTestCase {
    private typealias Style = RustRichMarkdownStyle
    private typealias Builder = ThreadMarkdownProseGroupBuilder

    private struct Missing: Error { let text: String }

    // MARK: - Document helpers

    private static func text(_ value: String) -> RustRichMarkdownTextDTO {
        .init(text: value, runs: [], links: [], mathRanges: [])
    }

    /// Text made of runs; a run with a link points at that link.
    private static func rich(
        _ parts: [(kind: RustRichMarkdownRunKindDTO, text: String, style: UInt8, link: RustRichMarkdownLinkDTO?)]
    ) -> RustRichMarkdownTextDTO {
        var all = "", runs: [RustRichMarkdownInlineRunDTO] = [], links: [RustRichMarkdownLinkDTO] = []
        for part in parts {
            let start = all.utf8.count
            all += part.text
            if let link = part.link { links.append(link) }
            runs.append(.init(
                kind: part.kind, style: part.style, linkIndex: part.link == nil ? nil : links.count - 1,
                imageIndex: nil, mathIndex: nil, byteStart: start, byteEnd: all.utf8.count
            ))
        }
        return .init(text: all, runs: runs, links: links, mathRanges: [])
    }

    private static func web(_ url: String) -> RustRichMarkdownLinkDTO { .init(href: url, target: .web(url: url)) }

    private static func project(
        _ nodes: [(parent: Int?, kind: RustRichMarkdownNodeKindDTO)], id: Int = 7
    ) -> RustRichMarkdownParsedDocument {
        var depths: [Int] = []
        let mapped = nodes.map { node in
            let depth = node.parent.map { depths[$0] + 1 } ?? 0
            depths.append(depth)
            return RustRichMarkdownBlockNodeDTO(parent: node.parent, depth: depth, kind: node.kind)
        }
        return RustRichMarkdownBridge.project(
            document: .init(blocks: [.init(id: id, nodes: mapped)]), preserveSoftBreaks: true
        )
    }

    private static func attributed(
        _ blocks: [MarkdownBlock], _ doc: RustRichMarkdownParsedDocument?, fontSize: CGFloat = 16
    ) -> NSAttributedString {
        Builder.buildProseResult(
            entries: blocks.map { .block($0) }, rustDoc: doc, palette: .light, isMutedProse: false,
            insideBorderedSurface: false, fontSize: fontSize
        ).attributedString
    }

    private static func attributes(_ string: NSAttributedString, at needle: String) throws -> [NSAttributedString.Key: Any] {
        let range = (string.string as NSString).range(of: needle)
        guard range.location != NSNotFound else { throw Missing(text: "\(needle) is not drawn in \(string.string)") }
        return string.attributes(at: range.location, effectiveRange: nil)
    }

    private static func headIndent(_ string: NSAttributedString, at needle: String) throws -> CGFloat {
        try XCTUnwrap(try attributes(string, at: needle)[.paragraphStyle] as? NSParagraphStyle).headIndent
    }

    private static func isBold(_ font: ThreadMarkdownPlatformFont) -> Bool {
        #if canImport(UIKit)
        font.fontDescriptor.symbolicTraits.contains(.traitBold)
        #else
        font.fontDescriptor.symbolicTraits.contains(.bold)
        #endif
    }

    private static func isMonospaced(_ font: ThreadMarkdownPlatformFont) -> Bool {
        #if canImport(UIKit)
        font.fontDescriptor.symbolicTraits.contains(.traitMonoSpace)
        #else
        font.fontDescriptor.symbolicTraits.contains(.monoSpace)
        #endif
    }

    // MARK: - RM-05 Mermaid statements the native parser cannot draw

    private static let undrawable: [(name: String, source: String, shows: [String])] = [
        ("class member", "classDiagram\nAnimal <|-- Duck\nAnimal : +int age", ["Duck", "age"]),
        ("class body", "classDiagram\nclass Animal {\n+String name\n+eat() void\n}\nAnimal <|-- Duck", ["name", "eat"]),
        ("class cardinality", "classDiagram\nCustomer \"1\" --> \"*\" Ticket", ["Customer", "Ticket"]),
        ("ER attributes", "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nstring email\n}", ["CUSTOMER", "email"]),
        ("state alias", "stateDiagram-v2\nstate \"Waiting for input\" as wait\n[*] --> wait", ["Waiting"]),
        ("state description", "stateDiagram-v2\n[*] --> idle\nidle : Nothing to do", ["Nothing"]),
        ("lost message", "sequenceDiagram\nAlice->>Bob: hi\nBob-xAlice: refused", ["refused"]),
        ("dashed lost message", "sequenceDiagram\nAlice->>Bob: hi\nBob--xAlice: dropped", ["dropped"]),
        ("async message", "sequenceDiagram\nAlice->>Bob: hi\nBob-)Alice: later", ["later"]),
        ("dashed async message", "sequenceDiagram\nAlice->>Bob: hi\nBob--)Alice: eventually", ["eventually"]),
        ("participant with a space", "sequenceDiagram\nparticipant Web App\nWeb App->>Host: open", ["open"]),
        ("participant with a hyphen", "sequenceDiagram\nweb-app->>host: open\nhost->>host: check", ["open", "check"]),
        ("two-way message", "sequenceDiagram\nAlice<<->>Bob: sync", ["sync"]),
        ("two messages on a line", "sequenceDiagram\nAlice->>Bob: hi; Bob->>Alice: hello", ["hi", "hello"]),
        ("flowchart text in a dotted edge", "flowchart LR\nA-.maybe.->B", ["maybe"]),
        ("flowchart text in an edge", "flowchart LR\nA--maybe-->B", ["maybe"]),
        ("flowchart circle edge", "flowchart LR\nFirst --> Second\nSecond o--o Third", ["First", "Second", "Third"]),
        ("flowchart invisible edge", "flowchart LR\nFirst ~~~ Second", ["First", "Second"]),
        ("flowchart shape", "flowchart LR\nA[/Input/] --> B>Flag]", ["Input", "Flag"]),
        ("participant group", "sequenceDiagram\nbox Phones\nparticipant A\nend\nA->>B: hi", ["Phones"]),
    ]

    func testAnUnrecognizedStatementLeavesTheDiagramToPele() {
        for item in Self.undrawable {
            XCTAssertTrue(MermaidParser.parse(item.source).isFallback, "\(item.name) was dropped without a word")
        }
    }

    func testPeleDrawsWhatTheNativeParserCannot() {
        for item in Self.undrawable {
            guard case .ready(let diagram) = MermaidPeleEngine.shared.renderSync(item.source) else {
                XCTFail("Pele cannot draw \(item.name)")
                continue
            }
            for word in item.shows { XCTAssertTrue(diagram.svg.contains(word), "\(item.name) lost \(word)") }
        }
    }

    func testStatementsAreCheckedInTheChartToo() {
        XCTAssertTrue(MermaidParser.parse("xychart-beta\nx-axis [a, b]\ny-axis \"Revenue\" 0 --> 10\nbar [1, 2]").isFallback)
        XCTAssertTrue(MermaidParser.parse("xychart-beta horizontal\nx-axis [a, b]\nbar [1, 2]").isFallback)
        XCTAssertTrue(MermaidParser.parse("xychart-beta\nx-axis [a, b]\nbar [1, two]").isFallback)
        XCTAssertFalse(MermaidParser.parse("xychart-beta\ntitle \"T\"\nx-axis [a, b]\nbar [1, 2]\nline [2, 3]").isFallback)
    }

    func testDiagramsTheNativeParserDrawsStayNative() {
        let sources = [
            "sequenceDiagram\nautonumber\nA->>+B: hi\nactivate B\nB-->>-A: ok\ndeactivate B\nNote over A,B: both\nloop twice\nA->B: x\nend",
            "sequenceDiagram\n클라이언트->>서버: 요청",
            "stateDiagram-v2\ndirection LR\n[*] --> Idle\nIdle --> Busy : start\nBusy --> [*]",
            "classDiagram\nclass Animal\nAnimal <|-- Duck : is a",
            "flowchart LR\nA[시작] -->|예| B(둘 이상; 확인) & C{x}\nC -- 아니오 --> D:::warn\nclassDef warn fill:#f00\nweb-app --> D\nE",
            "sequenceDiagram\nA->>B: first; then rest",
            "erDiagram\nCUSTOMER ||--o{ ORDER : places\nORDER ||--|{ LINE-ITEM : contains",
        ]
        for source in sources { XCTAssertFalse(MermaidParser.parse(source).isFallback, source) }
    }

    // MARK: - RM-06 participant aliases

    func testParticipantAliasIsDrawnAndMessagesMatchTheID() throws {
        let diagram = MermaidParser.parse("""
        sequenceDiagram
          participant U as 사용자
          actor H as 맥 스튜디오 호스트
          U->>H: 요청
          create participant W as 작업자
          H->>W: 시작
          Note over U: 기다림
        """)
        XCTAssertFalse(diagram.isFallback)
        XCTAssertEqual(diagram.participants, ["U", "H", "W"])
        XCTAssertEqual(diagram.participantLabels, ["U": "사용자", "H": "맥 스튜디오 호스트", "W": "작업자"])
        XCTAssertEqual(diagram.sequenceMessages.map(\.sender), ["U", "H"])

        let layout = MermaidGraphLayoutEngine.layoutSequence(diagram)
        XCTAssertEqual(layout.participants.map(\.labelLines), [["사용자"], ["맥 스튜디오 호스트"], ["작업자"]])
        let host = layout.participants[1]
        XCTAssertGreaterThan(
            host.topRect.width, MermaidGraphLayoutEngine.estimatedTextWidth("맥 스튜디오 호스트", fontSize: 12.5)
        )
        XCTAssertEqual(layout.messages[0].fromX, layout.participants[0].lifelineX)
        XCTAssertEqual(layout.messages[0].toX, host.lifelineX)
        XCTAssertEqual(layout.messages[1].toX, layout.participants[2].lifelineX)
    }

    func testALongAliasWrapsInsideItsBox() throws {
        let alias = "결제 승인과 환불을 처리하는 아주 긴 이름의 외부 서비스"
        let diagram = MermaidParser.parse("sequenceDiagram\nparticipant P as \(alias)\nparticipant Q as 위<br/>아래\nP->>Q: x")
        let layout = MermaidGraphLayoutEngine.layoutSequence(diagram)
        XCTAssertFalse(diagram.isFallback)
        for participant in layout.participants {
            XCTAssertGreaterThan(participant.labelLines.count, 1)
            for line in participant.labelLines {
                XCTAssertLessThan(
                    MermaidGraphLayoutEngine.estimatedTextWidth(line, fontSize: 12.5), participant.topRect.width
                )
            }
            XCTAssertGreaterThanOrEqual(participant.topRect.height, CGFloat(participant.labelLines.count) * 15)
            XCTAssertLessThan(participant.topRect.maxY, try XCTUnwrap(layout.messages.first).y)
        }
        XCTAssertEqual(layout.participants[1].labelLines, ["위", "아래"])
        XCTAssertEqual(layout.participants[0].labelLines.joined(separator: " "), alias)
    }

    // MARK: - RM-10 blocks inside lists and quotes

    /// 1. Build, a code block, "Then test"; 2. a table; 3. Done
    private static let richList: [(parent: Int?, kind: RustRichMarkdownNodeKindDTO)] = [
        (nil, .listBlock(ordered: true, start: 9)),
        (0, .listItem(taskChecked: nil)),
        (1, .paragraph(text: text("Build"))),
        (1, .codeBlock(language: "sh", code: "swift build", fenceClosed: true)),
        (1, .paragraph(text: text("Then test"))),
        (0, .listItem(taskChecked: nil)),
        (5, .paragraph(text: text("Compare"))),
        (5, .table(alignments: [.leading], header: [text("H")], rows: [[text("C")]])),
        (0, .listItem(taskChecked: nil)),
        (8, .paragraph(text: text("Done"))),
        (8, .mathBlock(tex: "x^2")),
    ]

    func testAListKeepsItsCodeTableAndMathAsBlocks() throws {
        let doc = Self.project(Self.richList)
        XCTAssertEqual(doc.blocks.count, 1, "Callers that read only blocks still get one list")
        let kinds = doc.renderBlocks.map { block -> String in
            switch block {
            case .nestedOrderedList: "list"
            case .codeBlock(_, "sh", "swift build"): "code"
            case .table(_, ["H"], [["C"]]): "table"
            case .mathBlock(_, "x^2"): "math"
            default: "other"
            }
        }
        XCTAssertEqual(kinds, ["list", "code", "list", "table", "list", "math"])
        XCTAssertEqual(Set(doc.renderBlocks.map(\.id)).count, 6)
        XCTAssertEqual(
            doc.renderBlocks.compactMap { doc.listItemMarkersByBlockID[$0.id] }, [["9."], ["", "10."], ["11."]]
        )
        XCTAssertEqual(doc.renderBlocks.compactMap { doc.contentIndentByBlockID[$0.id]?.level }, [0, 0, 0])
        let table = try XCTUnwrap(doc.renderBlocks.first { if case .table = $0 { true } else { false } })
        XCTAssertEqual(doc.tableAlignmentsByBlockID[table.id], [.leading])
        XCTAssertNotNil(doc.tableCellSpansByBlockID[table.id])
    }

    func testPiecesOfAListLineUp() throws {
        let doc = Self.project(Self.richList)
        let segments = Builder.group(blocks: doc.renderBlocks, inlineSpansByBlockID: doc.inlineSpansByBlockID)
        XCTAssertEqual(segments.count, 6)
        var indents: [CGFloat] = []
        for (block, needle) in zip(doc.renderBlocks, ["Build", "", "Then test", "", "Done", ""]) {
            if needle.isEmpty {
                indents.append(Builder.contentIndent(try XCTUnwrap(doc.contentIndentByBlockID[block.id]), fontSize: 16))
            } else {
                indents.append(try Self.headIndent(Self.attributed([block], doc), at: needle))
            }
        }
        XCTAssertGreaterThan(try XCTUnwrap(indents.first), 0)
        XCTAssertEqual(Set(indents).count, 1, "\(indents)")
        let continued = Self.attributed([try XCTUnwrap(doc.renderBlocks.dropFirst(2).first)], doc)
        XCTAssertTrue(continued.string.hasPrefix("Then test"), "A continued item shows no second marker")
    }

    func testTextAfterANestedListStaysAfterIt() {
        let doc = Self.project([
            (nil, .listBlock(ordered: false, start: 1)),
            (0, .listItem(taskChecked: nil)),
            (1, .paragraph(text: Self.text("a"))),
            (1, .listBlock(ordered: false, start: 1)),
            (3, .listItem(taskChecked: nil)),
            (4, .paragraph(text: Self.text("b"))),
            (4, .codeBlock(language: nil, code: "c", fenceClosed: true)),
            (1, .paragraph(text: Self.text("d"))),
        ])
        let drawn = doc.renderBlocks.map { block -> String in
            switch block {
            case .nestedBulletList(_, let items): items.map { "\($0.indentLevel)\($0.text)" }.joined(separator: " ")
            case .codeBlock(let id, _, let code): "\(doc.contentIndentByBlockID[id]?.level ?? -1)\(code)"
            default: "?"
            }
        }
        XCTAssertEqual(drawn, ["0a 1b", "1c", "0d"])
    }

    func testAQuoteKeepsItsListAndCode() throws {
        let doc = Self.project([
            (nil, .blockQuote(alert: .warning)),
            (0, .paragraph(text: Self.text("Before you start"))),
            (0, .listBlock(ordered: false, start: 1)),
            (2, .listItem(taskChecked: nil)),
            (3, .paragraph(text: Self.text("Back up"))),
            (3, .codeBlock(language: "sh", code: "tar c .", fenceClosed: true)),
            (0, .codeBlock(language: "sh", code: "ls", fenceClosed: true)),
        ])
        let quote = try XCTUnwrap(doc.renderBlocks.first)
        XCTAssertEqual(doc.renderBlocks.count, 1)
        let held = try XCTUnwrap(doc.containerChildBlocksByBlockID[quote.id])
        XCTAssertEqual(held.count, 3)
        let inner = doc.child(blocks: held, trailingFenceOpen: false)
        XCTAssertEqual(inner.renderBlocks.count, 4, "The list in the quote is drawn in pieces too")
        XCTAssertEqual(Set(inner.renderBlocks.map(\.id) + held.map(\.id) + [quote.id]).count, 6)
        let segments = Builder.group(
            blocks: doc.renderBlocks, inlineSpansByBlockID: doc.inlineSpansByBlockID,
            containerIDs: Set(doc.containerChildBlocksByBlockID.keys)
        )
        XCTAssertEqual(segments, [.block(quote)])
    }

    func testAPlainQuoteInAListItemIsIndented() throws {
        let doc = Self.project([
            (nil, .listBlock(ordered: false, start: 1)),
            (0, .listItem(taskChecked: nil)),
            (1, .paragraph(text: Self.text("Step"))),
            (1, .blockQuote(alert: nil)),
            (3, .paragraph(text: Self.text("Be careful"))),
            (0, .listItem(taskChecked: nil)),
            (5, .paragraph(text: Self.text("Next"))),
        ])
        let quote = try XCTUnwrap(doc.renderBlocks.first { if case .blockquote = $0 { true } else { false } })
        XCTAssertEqual(doc.contentIndentByBlockID[quote.id], MarkdownContentIndent(level: 0, marker: "•"))
        let segments = Builder.group(
            blocks: doc.renderBlocks, inlineSpansByBlockID: doc.inlineSpansByBlockID,
            containerIDs: Set(doc.containerChildBlocksByBlockID.keys)
        )
        XCTAssertTrue(segments.contains(.block(quote)), "Only a block of its own takes the item's indent")
    }

    func testDisplayMathInAQuoteIsABlockWithoutQuoteMarks() throws {
        // What the Rust parser gives for "> Energy\n> $$\n> y^2\n> $$": its TeX still has the marks of the lines.
        let line = "Energy\n$$\ny^2\n$$"
        let paragraph = RustRichMarkdownTextDTO(
            text: line,
            runs: [
                .init(kind: .text, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 0, byteEnd: 6),
                .init(kind: .softBreak, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: nil, byteStart: 6, byteEnd: 7),
                .init(kind: .displayMath, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: 0, byteStart: 7, byteEnd: line.utf8.count),
            ],
            links: [], mathRanges: [.init(displayMode: true, tex: "> y^2\n>")]
        )
        let doc = Self.project([(nil, .blockQuote(alert: nil)), (0, .paragraph(text: paragraph)), (0, .paragraph(text: Self.text("after")))])
        let held = try XCTUnwrap(doc.containerChildBlocksByBlockID[7])
        XCTAssertEqual(held.count, 3)
        guard case .paragraph(_, "Energy") = held[0], case .mathBlock(_, "y^2") = held[1],
              case .paragraph(_, "after") = held[2] else { return XCTFail("\(held)") }
        XCTAssertEqual(doc.inlineSpansByBlockID[7]?.contains(.inlineMath("y^2")), true)

        let brackets = "\\[\nE=mc^2\n\\]"
        let bracketed = RustRichMarkdownTextDTO(
            text: brackets,
            runs: [.init(kind: .displayMath, style: 0, linkIndex: nil, imageIndex: nil, mathIndex: 0, byteStart: 0, byteEnd: brackets.utf8.count)],
            links: [], mathRanges: [.init(displayMode: true, tex: "> E=mc^2\n>")]
        )
        let quote = Self.project([(nil, .blockQuote(alert: nil)), (0, .paragraph(text: bracketed))])
        guard case .mathBlock(_, "E=mc^2")? = quote.containerChildBlocksByBlockID[7]?.first else { return XCTFail("\(quote)") }
    }

    func testMathTheParserLiftsOutOfAListKeepsItsIndent() {
        let source = "10. item\n\n    $$\n    x\n    $$\n\n$$\ny\n$$"
        func at(_ needle: String) -> Int { source.utf8.count - (source.range(of: needle).map { source[$0.lowerBound...].utf8.count } ?? 0) }
        let doc = RustRichMarkdownBridge.project(document: .init(blocks: [
            .init(id: 1, nodes: [
                .init(parent: nil, depth: 0, kind: .listBlock(ordered: true, start: 10)),
                .init(parent: 0, depth: 1, kind: .listItem(taskChecked: nil)),
                .init(parent: 1, depth: 2, kind: .paragraph(text: Self.text("item"))),
                .init(parent: 1, depth: 2, kind: .blockQuote(alert: nil)),
                .init(parent: 3, depth: 3, kind: .listBlock(ordered: true, start: 1_000)),
                .init(parent: 4, depth: 4, kind: .listItem(taskChecked: nil)),
                .init(parent: 5, depth: 5, kind: .paragraph(text: Self.text("quoted"))),
            ]),
            .init(id: 2, nodes: [.init(parent: nil, depth: 0, kind: .mathBlock(tex: "x"), sourceByteStart: at("$$\n    x"), sourceByteEnd: at("\n\n$$\ny"))]),
            .init(id: 3, nodes: [.init(parent: nil, depth: 0, kind: .mathBlock(tex: "y"), sourceByteStart: at("$$\ny"), sourceByteEnd: source.utf8.count)]),
        ], sourceMarkdown: source), preserveSoftBreaks: true)
        XCTAssertEqual(doc.contentIndentByBlockID[2], MarkdownContentIndent(level: 0, marker: "10."))
        XCTAssertNil(doc.contentIndentByBlockID[3])
    }

    func testTextAfterAPlainNestedListStaysAfterIt() {
        let doc = Self.project([
            (nil, .listBlock(ordered: false, start: 1)), (0, .listItem(taskChecked: nil)), (1, .paragraph(text: Self.text("a"))),
            (1, .listBlock(ordered: false, start: 1)), (3, .listItem(taskChecked: nil)), (4, .paragraph(text: Self.text("b"))),
            (1, .paragraph(text: Self.text("d"))),
        ])
        XCTAssertEqual(Self.attributed(doc.renderBlocks, doc).string, "•\ta\n◦\tb\nd")
    }

    func testPlainListsAndQuotesStayWhole() {
        let list = Self.project([
            (nil, .listBlock(ordered: false, start: 1)), (0, .listItem(taskChecked: nil)), (1, .paragraph(text: Self.text("a"))),
        ])
        XCTAssertEqual(list.renderBlocks, [.bulletList(id: 7, items: ["a"])])
        let quote = Self.project([(nil, .blockQuote(alert: nil)), (0, .paragraph(text: Self.text("a\nb")))])
        XCTAssertEqual(quote.renderBlocks, [.blockquote(id: 7, text: "a\nb")], "Single line breaks stay")
        XCTAssertTrue(list.containerChildBlocksByBlockID.isEmpty && quote.containerChildBlocksByBlockID.isEmpty)
    }

    func testPieceIDsStayWhileAReplyStreamsAndAFenceInAListIsOpen() throws {
        let early = Self.project(Array(Self.richList.prefix(4)))
        let late = Self.project(Self.richList)
        XCTAssertEqual(early.renderBlocks.map(\.id), Array(late.renderBlocks.map(\.id).prefix(2)))
        XCTAssertFalse(early.trailingFenceOpen)
        var open = Array(Self.richList.prefix(4))
        open[3].kind = .codeBlock(language: "mermaid", code: "flowchart", fenceClosed: false)
        let streaming = Self.project(open)
        XCTAssertTrue(streaming.trailingFenceOpen)
        XCTAssertEqual(streaming.renderBlocks.last, .codeBlock(
            id: try XCTUnwrap(streaming.renderBlocks.last?.id), language: "mermaid", code: "flowchart"
        ))
        let deep = Self.project(Self.richList, id: 900_000)
        XCTAssertEqual(Set(deep.renderBlocks.map(\.id)).count, 6)
    }

    // MARK: - RM-12, RM-28 fences

    func testAClosedMathFenceIsDrawnAsMath() {
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "math", isClosed: true, rendersMath: true), .math)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "Math display", isClosed: true, rendersMath: true), .math)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "math", isClosed: false, rendersMath: true), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "math", isClosed: true, rendersMath: false), .code)
        XCTAssertEqual(ThreadRichFenceRoute.route(language: "mathematica", isClosed: true, rendersMath: true), .code)
    }

    func testAChartFenceKeepsItsTitle() {
        let card = ThreadFencedBlockView.chartCard(info: "chart-json title=\"월간 매출\"", code: "{}", isClosed: true)
        XCTAssertEqual(card.fallbackTitle, "월간 매출")
        XCTAssertNil(ThreadFencedBlockView.chartCard(info: "chart-json", code: "{}", isClosed: true).fallbackTitle)
    }

    // MARK: - RM-13, RM-27 inline styles

    func testALinkWithACodeLabelIsALink() throws {
        let doc = Self.project([(nil, .paragraph(text: Self.rich([
            (.text, "See ", 0, nil),
            (.code, "route.swift", Style.code, Self.web("https://example.com/r")),
            (.code, "x", Style.code, .init(href: "javascript:a", target: .blocked(isDangerous: true))),
        ])))])
        XCTAssertEqual(doc.inlineSpansByBlockID[7], [
            .text("See "), .link(label: "route.swift", urlString: "https://example.com/r"), .inlineCode("x"),
        ])
        let attributes = try Self.attributes(Self.attributed(doc.blocks, doc), at: "route.swift")
        XCTAssertEqual((attributes[.link] as? URL)?.absoluteString, "https://example.com/r")
        XCTAssertTrue(Self.isMonospaced(try XCTUnwrap(attributes[.font] as? ThreadMarkdownPlatformFont)))
        XCTAssertNotNil(attributes[.backgroundColor])
    }

    func testStruckTextKeepsItsWeightAndSlant() throws {
        let bold = Style.strikethrough | Style.strong, italic = Style.strikethrough | Style.emphasis
        let line = Self.rich([(.text, "plain", Style.strikethrough, nil), (.text, "heavy", bold, nil), (.text, "slanted", italic, nil)])
        let paragraph = Self.project([(nil, .paragraph(text: line))])
        let list = Self.project([(nil, .listBlock(ordered: false, start: 1)), (0, .listItem(taskChecked: nil)), (1, .paragraph(text: line))])
        for doc in [paragraph, list] {
            let string = Self.attributed(doc.blocks, doc)
            var fonts: [ThreadMarkdownPlatformFont] = []
            for word in ["plain", "heavy", "slanted"] {
                let attributes = try Self.attributes(string, at: word)
                XCTAssertEqual(attributes[.strikethroughStyle] as? Int, NSUnderlineStyle.single.rawValue, word)
                fonts.append(try XCTUnwrap(attributes[.font] as? ThreadMarkdownPlatformFont))
            }
            XCTAssertFalse(Self.isBold(fonts[0]))
            XCTAssertTrue(Self.isBold(fonts[1]))
            XCTAssertNotEqual(fonts[2], fonts[0], "Italic")
        }
        let cells = Self.project([(nil, .table(alignments: [.leading], header: [line], rows: [[line]]))])
        XCTAssertEqual(cells.tableCellSpansByBlockID[7]?.headerStyles, [[1: Style.strong, 2: Style.emphasis]])
        XCTAssertEqual(cells.tableCellSpansByBlockID[7]?.rowStyles, [[[1: Style.strong, 2: Style.emphasis]]])
    }

    func testATaskShowsItsCheckboxInsteadOfABullet() {
        let doc = Self.project([
            (nil, .listBlock(ordered: false, start: 1)),
            (0, .listItem(taskChecked: true)), (1, .paragraph(text: Self.text("done"))),
            (0, .listItem(taskChecked: false)), (3, .paragraph(text: Self.text("open"))),
            (0, .listItem(taskChecked: nil)), (5, .paragraph(text: Self.text("note"))),
        ])
        XCTAssertEqual(doc.listItemMarkersByBlockID[7], ["☑", "☐", "•"])
        XCTAssertEqual(Self.attributed(doc.blocks, doc).string, "☑\tdone\n☐\topen\n•\tnote")
        let numbered = Self.project([
            (nil, .listBlock(ordered: true, start: 1)), (0, .listItem(taskChecked: true)), (1, .paragraph(text: Self.text("done"))),
        ])
        XCTAssertEqual(Self.attributed(numbered.blocks, numbered).string, "1.\t☑ done")
    }

    // MARK: - RM-19, RM-24 markers

    private static func ordered(start: Int, items: [String]) -> RustRichMarkdownParsedDocument {
        var nodes: [(parent: Int?, kind: RustRichMarkdownNodeKindDTO)] = [(nil, .listBlock(ordered: true, start: start))]
        for item in items {
            nodes.append((0, .listItem(taskChecked: nil)))
            nodes.append((nodes.count - 1, .paragraph(text: text(item))))
        }
        return project(nodes)
    }

    func testItemsOfAListShareOneMarkerWidth() throws {
        let doc = Self.ordered(start: 998, items: ["nine", "ten", "eleven", "twelve"])
        let string = Self.attributed(doc.blocks, doc)
        let indents = try ["nine", "ten", "eleven", "twelve"].map { try Self.headIndent(string, at: $0) }
        XCTAssertEqual(Set(indents).count, 1, "\(indents)")

        let wide = Self.ordered(start: 1_000_000, items: ["one", "two"])
        let large = Self.attributed(wide.blocks, wide, fontSize: 34)
        let marker = ("1000001." as NSString).size(withAttributes: [
            .font: ThreadMarkdownPlatformFont.monospacedDigitSystemFont(ofSize: 34, weight: .regular),
        ]).width
        XCTAssertGreaterThan(try Self.headIndent(large, at: "two"), marker, "A wide marker keeps its room")
    }

    func testANestedListHasItsOwnMarkerWidth() throws {
        let doc = Self.project([
            (nil, .listBlock(ordered: true, start: 1)),
            (0, .listItem(taskChecked: nil)), (1, .paragraph(text: Self.text("outer"))),
            (1, .listBlock(ordered: true, start: 99_998)),
            (3, .listItem(taskChecked: nil)), (4, .paragraph(text: Self.text("inner"))),
            (3, .listItem(taskChecked: nil)), (6, .paragraph(text: Self.text("second"))),
            (3, .listItem(taskChecked: nil)), (8, .paragraph(text: Self.text("third"))),
            (0, .listItem(taskChecked: nil)), (10, .paragraph(text: Self.text("last"))),
        ])
        let string = Self.attributed(doc.blocks, doc)
        XCTAssertEqual(try Self.headIndent(string, at: "inner"), try Self.headIndent(string, at: "third"))
        XCTAssertEqual(try Self.headIndent(string, at: "outer"), try Self.headIndent(string, at: "last"))
        XCTAssertGreaterThan(try Self.headIndent(string, at: "inner"), try Self.headIndent(string, at: "outer") + 14)
    }

    func testAListCanStartAtZero() {
        let doc = Self.ordered(start: 0, items: ["a", "b"])
        XCTAssertEqual(doc.blocks, [.orderedList(id: 7, startIndex: 0, items: ["a", "b"])])
        XCTAssertEqual(doc.listItemMarkersByBlockID[7], ["0.", "1."])
        let raw = RustRichMarkdownBridge.projectRawSourceBlocks(document: .init(blocks: [.init(id: 1, nodes: [
            .init(parent: nil, depth: 0, kind: .listBlock(ordered: true, start: 0)),
            .init(parent: 0, depth: 1, kind: .listItem(taskChecked: nil)),
            .init(parent: 1, depth: 2, kind: .paragraph(text: Self.text("a"))),
        ])]))
        XCTAssertEqual(raw.blocks, [.orderedList(id: 0, startIndex: 0, items: ["a"])])
    }

    // MARK: - RM-26 table copy

    func testATableIsCopiedAsMarkdownAndCSV() {
        let doc = Self.project([(nil, .table(
            alignments: [.leading, .center, .trailing],
            header: [Self.text("이름"), Self.text("a|b"), Self.text("Cost")],
            rows: [
                [Self.rich([(.text, "bold ", Style.strong, nil), (.text, "x", 0, nil)]),
                 Self.rich([(.code, "p | q", Style.code, nil)]), Self.text("1,200")],
                [Self.rich([(.code, "doc", Style.code, Self.web("https://e.com"))]), Self.text("say \"hi\"<br>now"),
                 Self.rich([(.text, "old", Style.strikethrough | Style.strong, nil)])],
                [Self.text("short")],
            ]
        ))])
        guard case .table(_, let headers, let rows) = doc.blocks[0] else { return XCTFail("no table") }
        let spans = doc.tableCellSpansByBlockID[7]
        XCTAssertEqual(
            MarkdownTableClipboard.markdown(
                headers: headers, alignments: doc.tableAlignmentsByBlockID[7] ?? [], rows: rows, spans: spans
            ),
            """
            | 이름 | a\\|b | Cost |
            | --- | :---: | ---: |
            | **bold** x | `p \\| q` | 1,200 |
            | [`doc`](https://e.com) | say "hi"<br>now | ~~**old**~~ |
            | short |  |  |
            """
        )
        XCTAssertEqual(
            MarkdownTableClipboard.csv(headers: headers, rows: rows, spans: spans),
            "이름,a|b,Cost\nbold x,p | q,\"1,200\"\ndoc,\"say \"\"hi\"\" now\",old\nshort,,"
        )
        XCTAssertEqual(
            MarkdownTableClipboard.markdown(headers: ["**A**"], alignments: [], rows: [["b|c"]], spans: nil),
            "| **A** |\n| --- |\n| b\\|c |"
        )
        XCTAssertEqual(
            MarkdownTableClipboard.csv(headers: ["**A**"], rows: [["[b](https://e.com)"], ["> 90%"], ["- 3.5"]], spans: nil), "A\nb\n> 90%\n- 3.5",
            "A table without parsed cells is copied as it reads too"
        )
    }

    // MARK: - RM-28 alert labels

    func testAlertLabelsFollowTheLanguageAndTheTextSize() throws {
        let korean = Locale(identifier: "ko"), english = Locale(identifier: "en")
        let kinds: [RustGithubAlertKind] = [.note, .tip, .important, .warning, .caution]
        XCTAssertEqual(kinds.map { $0.label(locale: english) }, ["Note", "Tip", "Important", "Warning", "Caution"])
        XCTAssertEqual(kinds.map { $0.label(locale: korean) }, ["참고", "팁", "중요", "경고", "주의"])
        let doc = Self.project([(nil, .blockQuote(alert: .tip)), (0, .paragraph(text: Self.text("body")))])
        func size(_ body: CGFloat) throws -> CGFloat {
            let attributes = try Self.attributes(Self.attributed(doc.blocks, doc, fontSize: body), at: RustGithubAlertKind.tip.label)
            return try XCTUnwrap(attributes[.font] as? ThreadMarkdownPlatformFont).pointSize
        }
        XCTAssertEqual(try size(16), 12)
        XCTAssertEqual(try size(32), 24)
        XCTAssertEqual(try size(12), 12, "Never below the readable minimum")
    }
}
