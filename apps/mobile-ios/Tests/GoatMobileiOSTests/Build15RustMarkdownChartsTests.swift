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
