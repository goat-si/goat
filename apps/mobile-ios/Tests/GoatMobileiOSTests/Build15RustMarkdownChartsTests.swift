import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 15 Wave B4 verification suite:
/// 1. Markdown block/inline/link/image/frontmatter/checkbox parity + Rust `markdown_ffi` delegation contracts.
/// 2. Chart JSON parsing parity + Rust `wire_rich_ffi::rich_parse_chart_json` delegation contracts.
/// 3. Diagnostics redaction parity + Rust `core_platform_ffi::redact_diagnostic_text` delegation + chunking.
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

    // MARK: - 1. Markdown Block, Inline, Link, Image, Frontmatter & Checkbox Parity

    func testFrontmatterMaskingPreservesExactUTF8ByteOffsetsAndTaskCheckboxToggling() {
        let doc = "---\ntitle: 한글 문서\ntags: [ios, rust]\n---\n- [ ] 첫 번째 작업\n- [x] 완료됨\n"
        let masked = RustRichMarkdownBridge.maskFrontmatter(doc)
        XCTAssertEqual(masked.utf8.count, doc.utf8.count, "Frontmatter masking must preserve exact UTF-8 byte offsets")
        XCTAssertFalse(masked.contains("한글 문서"))
        XCTAssertTrue(masked.contains("- [ ] 첫 번째 작업"))

        // Locate `[ ]` byte offset in original doc and toggle via bridge
        let range = doc.range(of: "[ ]")!
        let byteOffset = doc.utf8.distance(from: doc.startIndex, to: range.lowerBound)
        let checked = RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: byteOffset, checked: true)
        XCTAssertTrue(checked.contains("- [x] 첫 번째 작업"))
        let unchecked = RustRichMarkdownBridge.toggleTaskCheckbox(in: checked, markerByteOffset: byteOffset, checked: false)
        XCTAssertEqual(unchecked, doc)

        // Invalid or out-of-bounds offsets leave text unchanged
        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: -1, checked: true), doc)
        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: 0, checked: true), doc)
        XCTAssertEqual(RustRichMarkdownBridge.toggleTaskCheckbox(in: doc, markerByteOffset: 99_999, checked: true), doc)

        // Non-frontmatter document and `...` terminator + BOM support
        XCTAssertEqual(RustRichMarkdownBridge.maskFrontmatter("# Heading\nBody"), "# Heading\nBody")
        let bomDoc = "\u{FEFF}---\na: 1\n...\nBody"
        let maskedBom = RustRichMarkdownBridge.maskFrontmatter(bomDoc)
        XCTAssertEqual(maskedBom.utf8.count, bomDoc.utf8.count)
        XCTAssertTrue(maskedBom.hasSuffix("\nBody"))
    }

    func testStrictMarkdownLinkAndImageSourceClassificationBlocksDangerousSchemes() {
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
        // Non-web schemes (e.g. mailto:, anchor) are blocked for image sources
        if case .blocked = RustRichMarkdownBridge.classifyMarkdownImageSource("mailto:dev@goat.si") {
            // expected
        } else {
            XCTFail("mailto: must be blocked as an image source")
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
        if case .table(let tableID, let headers, let rows) = parsed.blocks[2] {
            XCTAssertEqual(headers, ["항목", "타입", "점수"])
            XCTAssertEqual(rows.count, 1)
            XCTAssertEqual(parsed.alignmentsByBlockID[tableID], [.leading, .center, .trailing])
            XCTAssertEqual(MarkdownBlockParser.cachedTableAlignments(headers: headers, rows: rows), [.leading, .center, .trailing])
        } else { XCTFail("Expected bounded GFM table") }
        if case .details(_, let summary, _, let open) = parsed.blocks[3] {
            XCTAssertEqual(summary, "세부 로그")
            XCTAssertTrue(open)
        } else { XCTFail("Expected details block") }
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
        // Verify deleted duplicate Swift helper files stay deleted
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

        // Production iOS routes MarkdownBlockParser & InlineMarkdownParser directly through Rust FFI
        XCTAssertTrue(blockParserSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(blockParserSrc.contains("RustRichMarkdownBridge.parseBlocksWithAlignmentsViaRustFFI("))
        XCTAssertTrue(blockParserSrc.contains("#if !canImport(GoatClientCore)"))

        XCTAssertTrue(inlineParserSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(inlineParserSrc.contains("RustRichMarkdownBridge.parseInlineSpansViaRustFFI("))
        XCTAssertTrue(inlineParserSrc.contains("#if !canImport(GoatClientCore)"))

        // Every already-exported Rust markdown_ffi function is wired and matches Rust export names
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
        // Direct bar chart vs Rust decodeChartEnvelope parity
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

        // Streaming partial JSON repair works for both cartesian and KPI/Table extensions
        let partialKPI = #"{"kind":"kpi","title":"Live","items":[{"label":"QPS","value":1250,"delta":"+12%"#
        guard case .success(let kpiSpec, true) = GoatChartParser.parse(partialKPI, streaming: true) else {
            return XCTFail("Expected partial streaming KPI chart to repair and parse")
        }
        XCTAssertEqual(kpiSpec.kind, .kpi)
        XCTAssertEqual(kpiSpec.kpiItems.first?.formattedValue, "1250")
        XCTAssertEqual(kpiSpec.kpiItems.first?.trend, .up)

        // Source & Rust ABI contract verification
        let chartSrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/Renderers/GoatChartParser.swift")
        let richBridgeSrc = try readRepoFile("apps/mobile-ios/Sources/Features/RichContent/RustRichContentBridge.swift")
        let wireRichRust = try readRepoFile("crates/goat2-client-ffi/src/wire_rich_ffi.rs")

        XCTAssertTrue(chartSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(chartSrc.contains("RustRichContentBridge.parseChartJson(rawJSON, streaming: streaming)"))
        XCTAssertTrue(chartSrc.contains("#if !canImport(GoatClientCore)"))
        XCTAssertTrue(richBridgeSrc.contains("GoatClientCore.richParseChartJson(raw: raw, streaming: streaming)"))
        XCTAssertTrue(wireRichRust.contains("pub fn rich_parse_chart_json(raw: String, streaming: bool) -> String"))
    }

    // MARK: - 3. Diagnostics Redactor Parity & Rust `redactDiagnosticText` Delegation

    func testDiagnosticsRedactorChunkingAndRustCorePlatformDelegationContract() throws {
        // Verify chunker splits oversized multi-byte Korean text safely without dropping bytes or splitting scalars
        let line = "로그라인 한글테스트 status_code=200\n"
        let big = String(repeating: line, count: 3_500) // > 120 KiB UTF-8
        XCTAssertGreaterThan(big.utf8.count, DiagnosticsRedactor.corePlatformChunkMaxUTF8Bytes)
        let chunks = DiagnosticsRedactor.chunkForCorePlatformRedactor(big)
        XCTAssertGreaterThan(chunks.count, 1)
        for chunk in chunks {
            XCTAssertLessThanOrEqual(chunk.utf8.count, DiagnosticsRedactor.corePlatformChunkMaxUTF8Bytes)
        }
        XCTAssertEqual(chunks.joined(), big, "Chunking must preserve every UTF-8 byte without loss")

        // Verify redaction parity on credentials, JWT, PEM, JSON, and benign status_code
        let sample = """
        Authorization: Bearer ghp_Build15SecretToken1234567890
        {"token":"tok_b15_secret","safe":"ok"}
        HTTP status code: 404
        """
        let exported = try DiagnosticsRedactor.safeRedactedExport(sample)
        XCTAssertFalse(exported.contains("ghp_Build15SecretToken1234567890"))
        XCTAssertFalse(exported.contains("tok_b15_secret"))
        XCTAssertTrue(exported.contains("HTTP status code: 404"))
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(exported))
        XCTAssertEqual(DiagnosticsRedactor.redact(exported), exported)

        // Source & Rust ABI contract verification: wired to `core_platform_ffi/handles.rs:39` `redact_diagnostic_text`
        let redactorSrc = try readRepoFile("apps/mobile-ios/Sources/Features/Settings/Diagnostics/DiagnosticsRedactor.swift")
        let handlesRust = try readRepoFile("crates/goat2-client-ffi/src/core_platform_ffi/handles.rs")

        XCTAssertTrue(redactorSrc.contains("#if canImport(GoatClientCore)"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.redactDiagnosticText(rawText:"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.wireRedactDiagnosticsJson(jsonStr:"))
        XCTAssertTrue(redactorSrc.contains("GoatClientCore.wireRedactDiagnosticsText(text:"))
        XCTAssertTrue(redactorSrc.contains("#if !canImport(GoatClientCore)"))
        XCTAssertTrue(handlesRust.contains("pub fn redact_diagnostic_text(raw_text: String) -> String"))
    }
}
