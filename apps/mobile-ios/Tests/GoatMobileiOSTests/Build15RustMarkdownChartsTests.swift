import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 15 Wave B4 verification suite:
/// 1. Markdown block/inline/link/image/frontmatter/checkbox parity + Rust `markdown_ffi` delegation contracts.
/// 2. Raw-source Rust AST projection (`projectRawSourceBlocks`) preserving inline syntax, `<details>` bodies,
///    table cell markup, and soft/hard break parity (C-Gate P0-2).
/// 3. Chart JSON parsing parity + Rust `wire_rich_ffi::rich_parse_chart_json` delegation contracts.
/// 4. Diagnostics redaction parity + Rust `core_platform_ffi::redact_diagnostic_text` delegation,
///    CRLF chunking, benign status-code preservation, defense-in-depth JSON/vendor scrubbing, and
///    fail-closed >256 KiB rejection (C-Gate P0-1 & P1-1).
final class Build15RustMarkdownChartsTests: XCTestCase {
    private static var repoRootURL: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repo root
    }

    private func readRepoFile(_ relativePath: String) throws -> String {
        try String(contentsOf: Self.repoRootURL.appendingPathComponent(relativePath), encoding: .utf8)
    }

    private func utf8Range(of needle: String, in haystack: String) -> (Int, Int) {
        let range = haystack.range(of: needle)!
        let start = haystack.utf8.distance(from: haystack.startIndex, to: range.lowerBound)
        let end = haystack.utf8.distance(from: haystack.startIndex, to: range.upperBound)
        return (start, end)
    }

    // MARK: - 1. Markdown Block, Inline, Link, Image, Frontmatter & Checkbox Parity

    func testFrontmatterMaskingPreservesExactUTF8ByteOffsetsAndTaskCheckboxToggling() {
        let doc = "---\ntitle: 한글 문서\ntags: [ios, rust]\n---\n- [ ] 첫 번째 작업\n- [x] 완료됨\n"
        let masked = RustRichMarkdownBridge.maskFrontmatter(doc)
        XCTAssertEqual(masked.utf8.count, doc.utf8.count, "Frontmatter masking must preserve exact UTF-8 byte offsets")
        XCTAssertFalse(masked.contains("한글 문서"))
        XCTAssertTrue(masked.contains("- [ ] 첫 번째 작업"))

        let range = doc.range(of: "[ ]")!
        let byteOffset = doc.utf8.distance(from: doc.startIndex, to: range.lowerBound)
        let checked = RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: byteOffset, checked: true)
        XCTAssertTrue(checked.contains("- [x] 첫 번째 작업"))
        let unchecked = RustRichMarkdownBridge.toggleTaskCheckbox(in: checked, markerByteOffset: byteOffset, checked: false)
        XCTAssertEqual(unchecked, doc)

        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: -1, checked: true), doc)
        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: 0, checked: true), doc)
        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: 99_999, checked: true), doc)

        XCTAssertEqual(RustRichMarkdownBridge.maskFrontmatter("# Heading\nBody"), "# Heading\nBody")
        let bomDoc = "\u{FEFF}---\na: 1\n...\nBody"
        let maskedBom = RustRichMarkdownBridge.maskFrontmatter(bomDoc)
        XCTAssertEqual(maskedBom.utf8.count, bomDoc.utf8.count)
        XCTAssertTrue(maskedBom.hasSuffix("\nBody"))
    }

    func testStrictMarkdownLinkAndImageSourceClassificationBlocksDangerousAndNonUTF8PercentSchemes() {
        let dangerousLinks = [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java%73cript:alert(1)",
            "vbscript:msgbox(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "https://example.com/\u{0000}evil",
            "https://example.com/\u{202E}spoof",
            "https://example.com/%00null",
            "https://example.com/%00%FF",
            "java%73cript:%FFalert(1)",
        ]
        for href in dangerousLinks {
            XCTAssertEqual(
                RustRichMarkdownBridge.classifyMarkdownLink(href),
                .blocked(isDangerous: true),
                "Dangerous link must be blocked: \(href)"
            )
            XCTAssertEqual(
                RustRichMarkdownBridge.classifyMarkdownImageSource(href),
                .blocked(isDangerous: true),
                "Dangerous image src must be blocked: \(href)"
            )
        }

        XCTAssertEqual(
            RustRichMarkdownBridge.classifyMarkdownLink("https://goat.si/docs"),
            .web(url: "https://goat.si/docs")
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.classifyMarkdownLink("mailto:dev@goat.si"),
            .email(address: "dev@goat.si")
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.classifyMarkdownLink("goat-thread://v1/thr_wave_b4"),
            .thread(threadID: "thr_wave_b4")
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.classifyMarkdownLink("#section-2"),
            .anchor(fragment: "section-2")
        )
        XCTAssertEqual(
            RustRichMarkdownBridge.classifyMarkdownImageSource("https://cdn.goat.si/img.png"),
            .web(url: "https://cdn.goat.si/img.png")
        )
        if case .blocked = RustRichMarkdownBridge.classifyMarkdownImageSource("mailto:dev@goat.si") {
            // expected
        } else {
            XCTFail("mailto: must be blocked as an image source")
        }

        // Direct FFI wrapper edge checks (P2-1): empty string returns empty DTO on all platforms
        XCTAssertEqual(RustRichMarkdownBridge.parseBasicMarkdown("")?.blocks, [])
        XCTAssertEqual(RustRichMarkdownBridge.parseRichMarkdown("")?.blocks, [])
    }

    func testRawFoldBodyDropsOnlyItsOwnSummary() {
        func body(_ source: String) -> String? {
            let doc = RustRichMarkdownDocumentDTO(
                blocks: [.init(id: 0, nodes: [.init(
                    parent: nil, depth: 0, kind: .details(summary: "Details", open: false),
                    sourceByteStart: 0, sourceByteEnd: source.utf8.count
                )])],
                sourceMarkdown: source
            )
            guard case .details(_, _, let body, _)? = RustRichMarkdownBridge.projectRawSourceBlocks(document: doc).blocks.first else { return nil }
            return body
        }
        let inner = "<details>\n<summary>Inner</summary>\nDeep\n</details>"
        XCTAssertEqual(body("<details>\nText\n\(inner)\n</details>"), "Text\n\(inner)")
        XCTAssertEqual(body("<details>\n\(inner)\n</details>"), inner)
        XCTAssertEqual(body("<details>\n<summary>Outer</summary>\nText\n\(inner)\n</details>"), "Text\n\(inner)")
        XCTAssertEqual(body("<details>\n<summary>Use <code><details></code></summary>\nText\n</details>"), "Text")
    }

    func testProjectRawSourceBlocksPreservesInlineMarkdownDetailsBodyTableCellsAndSoftBreaks() {
        let source = """
        ## **Bold** `Head`

        See **bold**, *italic*, `code`, $x^2$, [Docs](https://goat.si/docs), and [Thr](goat-thread://v1/thr_1).

        | 항목 | 타입 |
        | :--- | ---: |
        | 코어 | `string | number` |

        <details open>
        <summary>세부 로그</summary>
        **완료** `ok`
        </details>

        > Quote with **bold** and [ref](https://goat.si)

        - Parent **item**
          - Child `nested`
        """

        let hSpan = utf8Range(of: "## **Bold** `Head`", in: source)
        let pSpan = utf8Range(of: "See **bold**, *italic*, `code`, $x^2$, [Docs](https://goat.si/docs), and [Thr](goat-thread://v1/thr_1).", in: source)
        let c1Span = utf8Range(of: "항목", in: source)
        let c2Span = utf8Range(of: "타입", in: source)
        let r1Span = utf8Range(of: "코어", in: source)
        let r2Span = utf8Range(of: "`string | number`", in: source)
        let dSpan = utf8Range(of: "<details open>\n<summary>세부 로그</summary>\n**완료** `ok`\n</details>", in: source)
        let qSpan = utf8Range(of: "> Quote with **bold** and [ref](https://goat.si)", in: source)
        let li1Span = utf8Range(of: "Parent **item**", in: source)
        let li2Span = utf8Range(of: "Child `nested`", in: source)

        let emptyText = RustRichMarkdownTextDTO(text: "flattened", runs: [], links: [], mathRanges: [])
        let doc = RustRichMarkdownDocumentDTO(
            blocks: [
                .init(id: 0, nodes: [.init(parent: nil, depth: 0, kind: .heading(level: 2, text: emptyText), sourceByteStart: hSpan.0, sourceByteEnd: hSpan.1)]),
                .init(id: 1, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: emptyText), sourceByteStart: pSpan.0, sourceByteEnd: pSpan.1)]),
                .init(id: 2, nodes: [.init(parent: nil, depth: 0, kind: .table(
                    alignments: [.leading, .trailing],
                    header: [
                        .init(text: "항목", runs: [], links: [], mathRanges: [], sourceByteStart: c1Span.0, sourceByteEnd: c1Span.1),
                        .init(text: "타입", runs: [], links: [], mathRanges: [], sourceByteStart: c2Span.0, sourceByteEnd: c2Span.1),
                    ],
                    rows: [[
                        .init(text: "코어", runs: [], links: [], mathRanges: [], sourceByteStart: r1Span.0, sourceByteEnd: r1Span.1),
                        .init(text: "string | number", runs: [], links: [], mathRanges: [], sourceByteStart: r2Span.0, sourceByteEnd: r2Span.1),
                    ]]
                ))]),
                .init(id: 3, nodes: [.init(parent: nil, depth: 0, kind: .details(summary: "세부 로그", open: true), sourceByteStart: dSpan.0, sourceByteEnd: dSpan.1)]),
                .init(id: 4, nodes: [.init(parent: nil, depth: 0, kind: .blockQuote(alert: nil), sourceByteStart: qSpan.0, sourceByteEnd: qSpan.1)]),
                .init(id: 5, nodes: [
                    .init(parent: nil, depth: 0, kind: .listBlock(ordered: false, start: 1)),
                    .init(parent: 0, depth: 1, kind: .listItem(taskChecked: nil)),
                    .init(parent: 1, depth: 2, kind: .paragraph(text: emptyText), sourceByteStart: li1Span.0, sourceByteEnd: li1Span.1),
                    .init(parent: 1, depth: 2, kind: .listBlock(ordered: false, start: 1)),
                    .init(parent: 3, depth: 3, kind: .listItem(taskChecked: nil)),
                    .init(parent: 4, depth: 4, kind: .paragraph(text: emptyText), sourceByteStart: li2Span.0, sourceByteEnd: li2Span.1),
                ]),
            ],
            sourceMarkdown: source
        )

        let projected = RustRichMarkdownBridge.projectRawSourceBlocks(document: doc, startingBlockID: 10, preserveSoftBreaks: true)
        XCTAssertEqual(projected.blocks.count, 6)
        XCTAssertEqual(projected.blocks.map(\.id), [10, 11, 12, 13, 14, 15])
        XCTAssertEqual(projected.blocks[0], .heading(id: 10, level: 2, text: "**Bold** `Head`"))
        XCTAssertEqual(
            projected.blocks[1],
            .paragraph(id: 11, text: "See **bold**, *italic*, `code`, $x^2$, [Docs](https://goat.si/docs), and [Thr](goat-thread://v1/thr_1).")
        )
        XCTAssertEqual(projected.blocks[2], .table(id: 12, headers: ["항목", "타입"], rows: [["코어", "`string | number`"]]))
        XCTAssertEqual(projected.alignmentsByBlockID[12], [.leading, .trailing])
        XCTAssertEqual(projected.blocks[3], .details(id: 13, summary: "세부 로그", body: "**완료** `ok`", initiallyOpen: true))
        XCTAssertEqual(projected.blocks[4], .blockquote(id: 14, text: "Quote with **bold** and [ref](https://goat.si)"))
        XCTAssertEqual(projected.blocks[5], .nestedBulletList(id: 15, items: [
            MarkdownListItem(indentLevel: 0, text: "Parent **item**"),
            MarkdownListItem(indentLevel: 1, text: "Child `nested`"),
        ]))

        // Soft-break joining parity with `MarkdownSoftBreakTests` (`one\ntwo`, `one  \ntwo`, `one\\\ntwo`)
        for (input, expectedJoined) in [
            ("one\ntwo", "one two"),
            ("one  \ntwo", "one  \ntwo"),
            ("one\\\ntwo", "one\\\ntwo"),
        ] {
            let sbDoc = RustRichMarkdownDocumentDTO(
                blocks: [.init(id: 0, nodes: [.init(parent: nil, depth: 0, kind: .paragraph(text: emptyText), sourceByteStart: 0, sourceByteEnd: input.utf8.count)])],
                sourceMarkdown: input
            )
            let joined = RustRichMarkdownBridge.projectRawSourceBlocks(document: sbDoc, preserveSoftBreaks: false)
            XCTAssertEqual(joined.blocks.first, .paragraph(id: 0, text: expectedJoined))
        }
    }

    func testMarkdownBlockAndInlineParserParityAfterHelperConsolidation() {
        MarkdownBlockParser.resetCacheForTesting()
        InlineMarkdownParser.resetCacheForTesting()

        let md = """
        # Build 15

        **굵게**와 *기울임*, `a | b`, ~~취소~~, ~50ms~, $x^2 + y^2$은 $100-$200이 아님.
        참고: [스레드](goat-thread://v1/thr_b15) 및 (https://goat.si/spec)입니다.

        | 항목 | 타입 | 점수 |
        | :--- | :---: | ---: |
        | 코어 | `A \\| B` | 100 |

        <details open>
        <summary>세부 로그</summary>
        완료됨
        </details>

        $$
        E = mc^2
        $$
        """

        let parsed = MarkdownBlockParser.parseWithTableAlignments(md)
        XCTAssertEqual(parsed.blocks.count, 5)
        if case .heading(_, let level, let title) = parsed.blocks[0] {
            XCTAssertEqual(level, 1)
            XCTAssertEqual(title, "Build 15")
        } else { XCTFail("Expected H1 heading") }
        if case .paragraph(_, let paraText) = parsed.blocks[1] {
            XCTAssertTrue(paraText.contains("**굵게**"))
            XCTAssertTrue(paraText.contains("[스레드](goat-thread://v1/thr_b15)"))
            XCTAssertTrue(paraText.contains("$x^2 + y^2$"))
        } else { XCTFail("Expected paragraph with raw inline syntax intact") }
        if case .table(let tableID, let headers, let rows) = parsed.blocks[2] {
            XCTAssertEqual(headers, ["항목", "타입", "점수"])
            XCTAssertEqual(rows.count, 1)
            XCTAssertEqual(parsed.alignmentsByBlockID[tableID], [.leading, .center, .trailing])
            XCTAssertEqual(MarkdownBlockParser.cachedTableAlignments(headers: headers, rows: rows), [.leading, .center, .trailing])
        } else { XCTFail("Expected bounded GFM table") }
        if case .details(_, let summary, let body, let open) = parsed.blocks[3] {
            XCTAssertEqual(summary, "세부 로그")
            XCTAssertEqual(body, "완료됨")
            XCTAssertTrue(open)
        } else { XCTFail("Expected details block with non-empty body") }
        if case .mathBlock(_, let latex) = parsed.blocks[4] {
            XCTAssertEqual(latex, "E = mc^2")
        } else { XCTFail("Expected display math block") }

        let inlineSpans = InlineMarkdownParser.parse(
            "**굵게** *기울임* `code` ~~strike~~ ~50ms~ $x^2$은 $100-$200 [thr](goat-thread://v1/thr_1) [bad](javascript:alert(1)) (https://goat.si/a)입니다."
        )
        XCTAssertTrue(inlineSpans.contains(.bold("굵게")))
        XCTAssertTrue(inlineSpans.contains(.italic("기울임")))
        XCTAssertTrue(inlineSpans.contains(.inlineCode("code")))
        XCTAssertTrue(inlineSpans.contains(.strikethrough("strike")))
        XCTAssertTrue(inlineSpans.contains(.inlineMath("x^2")))
        XCTAssertTrue(inlineSpans.contains(.threadReference(label: "thr", urlString: "goat-thread://v1/thr_1")))
        XCTAssertTrue(inlineSpans.contains(.link(label: "https://goat.si/a", urlString: "https://goat.si/a")))
        XCTAssertFalse(inlineSpans.contains { if case .link(_, let u) = $0 { return u.contains("javascript:") } else { return false } })
    }

    func testMarkdownRustFFIDelegationAndABIMatchRustExports() throws {
        let fm = FileManager.default
        XCTAssertFalse(
            fm.fileExists(atPath: Self.repoRootURL.appendingPathComponent("apps/mobile-ios/Sources/Features/Threads/Detail/MarkdownBlockParser+Helpers.swift").path)
        )
        XCTAssertFalse(
            fm.fileExists(atPath: Self.repoRootURL.appendingPathComponent("apps/mobile-ios/Sources/Features/Threads/Detail/InlineMarkdownParser+Helpers.swift").path)
        )

        let blockParserSrc = try readRepoFile("apps/mobile-ios/Sources/Features/Threads/Detail/MarkdownBlockParser.swift")
        let inlineParserSrc = try readRepoFile("apps/mobile-ios/Sources/Features/Threads/Detail/InlineMarkdownParser.swift")
        let bridgeSrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/Markdown/RustRichMarkdownBridge.swift")
        let bridgeFFISrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/Markdown/RustRichMarkdownBridge+FFI.swift")
        let rustMarkdownFFI = try readRepoFile("crates/goat2-client-ffi/src/markdown_ffi.rs")
        let rustMarkdownSession = try readRepoFile("crates/goat2-client-ffi/src/markdown_ffi/session.rs")

        XCTAssertTrue(blockParserSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(blockParserSrc.contains("RustRichMarkdownBridge.parseBlocksWithAlignmentsViaRustFFI("))
        XCTAssertTrue(blockParserSrc.contains("#if !canImport(GoatClientCore)"))
        XCTAssertTrue(bridgeSrc.contains("projectRawSourceBlocks("))

        XCTAssertTrue(inlineParserSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(inlineParserSrc.contains("RustRichMarkdownBridge.parseInlineSpansViaRustFFI("))
        XCTAssertTrue(inlineParserSrc.contains("#if !canImport(GoatClientCore)"))

        let ffiPairs: [(swiftCall: String, rustExport: String, rustSource: String)] = [
            ("GoatClientCore.parseMarkdown(text:", "pub fn parse_markdown(text: String)", rustMarkdownFFI),
            ("GoatClientCore.ffiClassifyMarkdownLink(href:", "pub fn ffi_classify_markdown_link(href: String)", rustMarkdownFFI),
            ("GoatClientCore.ffiClassifyMarkdownImageSrc(src:", "pub fn ffi_classify_markdown_image_src(src: String)", rustMarkdownFFI),
            ("GoatClientCore.parseRichMarkdown(text:", "pub fn parse_rich_markdown(text: String)", rustMarkdownSession),
            ("GoatClientCore.maskMarkdownFrontmatter(text:", "pub fn mask_markdown_frontmatter(text: String)", rustMarkdownSession),
            ("GoatClientCore.toggleMarkdownTaskCheckbox(", "pub fn toggle_markdown_task_checkbox(", rustMarkdownSession),
            ("GoatClientCore.defaultRichMarkdownOptions()", "pub fn default_rich_markdown_options()", rustMarkdownSession),
        ]
        for pair in ffiPairs {
            XCTAssertTrue(
                bridgeFFISrc.contains(pair.swiftCall) || bridgeSrc.contains(pair.swiftCall),
                "Missing Swift Rust FFI delegation call: \(pair.swiftCall)"
            )
            XCTAssertTrue(
                pair.rustSource.contains(pair.rustExport),
                "Rust FFI export mismatch: expected \(pair.rustExport)"
            )
        }
    }

    // MARK: - 2. Chart JSON Parsing Parity & Rust `wire_rich_ffi` Delegation

    func testChartParserCoversAllKindsStreamingRepairAndRustEnvelopeParity() throws {
        let barJSON = #"{"type":"bar","title":"Latency","labels":["A","B"],"values":[12,24],"unit":"ms"}"#
        guard case .success(let localBar, let repaired) = GoatChartParser.parse(barJSON) else {
            return XCTFail("Expected bar chart to parse")
        }
        XCTAssertFalse(repaired)
        XCTAssertEqual(localBar.kind, .bar)
        XCTAssertEqual(localBar.labels, ["A", "B"])
        XCTAssertEqual(localBar.series.first?.values, [12, 24])

        let rustEnvelope = """
        {
          "schemaVersion": 1,
          "ok": true,
          "data": {
            "repaired": false,
            "spec": {
              "chartType": "bar",
              "orientation": "vertical",
              "title": "Latency",
              "unit": "ms",
              "showValues": false,
              "showLegend": false,
              "labels": ["A", "B"],
              "series": [{"name": "Latency", "values": [12, 24], "colorIndex": 0}]
            }
          }
        }
        """
        guard case .success(let rustBar, false) = RustRichContentBridge.decodeChartEnvelope(rustEnvelope, rawJSON: barJSON) else {
            return XCTFail("Expected Rust chart envelope to decode")
        }
        XCTAssertEqual(rustBar.kind, localBar.kind)
        XCTAssertEqual(rustBar.title, localBar.title)
        XCTAssertEqual(rustBar.labels, localBar.labels)
        XCTAssertEqual(rustBar.series.first?.values, localBar.series.first?.values)

        let partialKPI = #"{"kind":"kpi","title":"Live","items":[{"label":"QPS","value":1250,"delta":"+12%"#
        guard case .success(let kpiSpec, true) = GoatChartParser.parse(partialKPI, streaming: true) else {
            return XCTFail("Expected partial streaming KPI chart to repair and parse")
        }
        XCTAssertEqual(kpiSpec.kind, .kpi)
        XCTAssertEqual(kpiSpec.kpiItems.first?.formattedValue, "1250")
        XCTAssertEqual(kpiSpec.kpiItems.first?.trend, .up)

        let chartSrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/Renderers/GoatChartParser.swift")
        let richBridgeSrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/RustRichContentBridge.swift")
        let wireRichRust = try readRepoFile("crates/goat2-client-ffi/src/wire_rich_ffi.rs")

        XCTAssertTrue(chartSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(chartSrc.contains("RustRichContentBridge.parseChartJson(rawJSON, streaming: streaming)"))
        XCTAssertTrue(chartSrc.contains("#if !canImport(GoatClientCore)"))
        XCTAssertTrue(richBridgeSrc.contains("GoatClientCore.richParseChartJson(raw: raw, streaming: streaming)"))
        XCTAssertTrue(wireRichRust.contains("pub fn rich_parse_chart_json(raw: String, streaming: bool) -> String"))
    }

    // MARK: - 3. Diagnostics Redactor Parity, CRLF Chunking, Benign Status Preservation & Fail-Closed Cap

    func testDiagnosticsRedactorChunkingBenignStatusPreservationFailClosedCapAndRustContract() throws {
        // 1. LF and CRLF (\r\n) chunking splits cleanly on line boundaries without dropping UTF-8 bytes
        for ending in ["\n", "\r\n"] {
            let line = "로그라인 한글테스트 status_code=200\(ending)"
            let big = String(repeating: line, count: 3_500)
            XCTAssertGreaterThan(big.utf8.count, DiagnosticsRedactor.corePlatformChunkMaxUTF8Bytes)
            let chunks = DiagnosticsRedactor.chunkForCorePlatformRedactor(big)
            XCTAssertGreaterThan(chunks.count, 1)
            for (idx, chunk) in chunks.enumerated() {
                XCTAssertLessThanOrEqual(chunk.utf8.count, DiagnosticsRedactor.corePlatformChunkMaxUTF8Bytes)
                if idx < chunks.count - 1 {
                    XCTAssertTrue(chunk.hasSuffix(ending), "Chunk \(idx) must end cleanly on \(ending.debugDescription) boundary")
                }
            }
            XCTAssertEqual(chunks.joined(), big)
        }

        // 2. Benign numeric status/http/exit/error codes survive a redactor that treats bare `code` as sensitive
        let benignProtected = DiagnosticsRedactor.preservingBenignStatusCodes(
            "HTTP status code: 404 exit code: 1 code: SECRET_99"
        ) { masked in
            masked.replacingOccurrences(of: #"code:\s*\S+"#, with: "code: [REDACTED]", options: .regularExpression)
        }
        XCTAssertEqual(benignProtected, "HTTP status code: 404 exit code: 1 code: [REDACTED]")

        // 3. Oversized (>256 KiB) payload fails closed inside safeRedactedExport BEFORE any truncation
        let oversized = String(repeating: "a", count: DiagnosticsRedactor.maxDiagnosticsUTF8Bytes + 64)
        XCTAssertThrowsError(try DiagnosticsRedactor.safeRedactedExport(oversized)) { error in
            guard case DiagnosticsRedactionError.redactionFailed = error else {
                XCTFail("Expected fail-closed DiagnosticsRedactionError, got \(error)")
                return
            }
        }

        // 4. Standalone JSON & plain-text defense-in-depth scrubbing (pair_code, sig, userinfo, vendor tokens)
        let jsonSample = #"{"pair_code":849201,"sig":"sig_raw_001","privateKey":"priv_99","url":"https://leaf_tok@relay.goat.si/ws","safe":"ok"}"#
        let scrubbedJSON = try DiagnosticsRedactor.safeRedactedExport(jsonSample)
        XCTAssertFalse(scrubbedJSON.contains("849201"))
        XCTAssertFalse(scrubbedJSON.contains("sig_raw_001"))
        XCTAssertFalse(scrubbedJSON.contains("priv_99"))
        XCTAssertFalse(scrubbedJSON.contains("leaf_tok"))
        XCTAssertTrue(scrubbedJSON.contains("ok"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(scrubbedJSON))

        let plainSample = """
        Authorization: Bearer ghp_Build15SecretToken1234567890
        tskey-auth-k123456CNTRL-secretTailscaleKey99 goat_live_secretToken987654321
        redirect=https%3A%2F%2Fapp.goat.si%2Fcb%3Ftoken%3Dredirect_secret_123
        HTTP status code: 404
        """
        let exported = try DiagnosticsRedactor.safeRedactedExport(plainSample)
        XCTAssertFalse(exported.contains("ghp_Build15SecretToken1234567890"))
        XCTAssertFalse(exported.contains("secretTailscaleKey99"))
        XCTAssertFalse(exported.contains("goat_live_secretToken987654321"))
        XCTAssertFalse(exported.contains("redirect_secret_123"))
        XCTAssertTrue(exported.contains("HTTP status code: 404"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(exported))
        XCTAssertEqual(DiagnosticsRedactor.redact(exported), exported)

        // 5. Source & Rust ABI contract verification
        let redactorSrc = try readRepoFile("apps/mobile-ios/Sources/Features/Settings/Diagnostics/DiagnosticsRedactor.swift")
        let handlesRust = try readRepoFile("crates/goat2-client-ffi/src/core_platform_ffi/handles.rs")

        XCTAssertTrue(redactorSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.redactDiagnosticText(rawText:"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.wireRedactDiagnosticsJson(jsonStr:"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.wireRedactDiagnosticsText(text:"))
        XCTAssertTrue(redactorSrc.contains("redact(rustScrubbed, using: compiledRules)"))
        XCTAssertTrue(redactorSrc.contains("containsResidualSecret(text, using: compiledResidualPatterns)"))
        XCTAssertTrue(handlesRust.contains("pub fn redact_diagnostic_text(raw_text: String) -> String"))
    }
}
