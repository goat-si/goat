import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The feed regex sweep: patterns that were super-linear on reply text are scans now. Each scan is bounded by a read
/// counter on long adversarial input (no clock), and compared with the old pattern on seeded random input.
final class ThreadFeedRegexSweepTests: XCTestCase {
    private struct Generator {
        var state: UInt64
        mutating func next(_ bound: Int) -> Int {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return Int((state >> 33) % UInt64(bound))
        }
    }

    private func random(_ alphabet: [String], seed: UInt64, count: Int = 4_000, length: Int = 30) -> [String] {
        var generator = Generator(state: seed)
        return (0..<count).map { _ in
            var text = ""
            for _ in 0..<generator.next(length) { text += alphabet[generator.next(alphabet.count)] }
            return text
        }
    }

    // MARK: live-html sanitizer

    private func oldSanitize(_ raw: String, mode: LiveHtmlRenderMode, stripScripts: Bool) -> String {
        func replace(_ text: String, _ pattern: String) -> String {
            let regex = try! NSRegularExpression(pattern: pattern)
            return regex.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: "")
        }
        var output = LiveHtmlSecurityPolicy.truncateToUTF8Budget(raw)
        for pattern in [#"(?is)<base\b[^>]*>"#, #"(?is)<meta\b[^>]*\bhttp-equiv\b[^>]*>"#, #"(?is)<iframe\b[^>]*>.*?</iframe>"#,
                        #"(?is)<iframe\b[^>]*/>"#, #"(?is)<object\b[^>]*>.*?</object>"#, #"(?is)<object\b[^>]*/>"#,
                        #"(?is)<embed\b[^>]*>"#, #"(?is)<link\b[^>]*>"#] { output = replace(output, pattern) }
        if mode == .svg || stripScripts {
            for pattern in [#"(?is)<script\b[^>]*>.*?</script>"#, #"(?is)<script\b[^>]*/>"#,
                            #"(?is)\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#] { output = replace(output, pattern) }
        }
        if mode == .svg {
            for pattern in [#"(?is)<foreignObject\b[^>]*>.*?</foreignObject>"#,
                            #"(?is)\b(?:href|xlink:href|src)\s*=\s*(?:"\s*(?:javascript|vbscript|data:text/html)[^"]*"|'\s*(?:javascript|vbscript|data:text/html)[^']*')"#] {
                output = replace(output, pattern)
            }
        }
        return output
    }

    func testTheSanitizerMatchesTheOldPatterns() {
        let alphabet = ["<", ">", "/", "/>", "iframe", "IFRAME", "</iframe>", "</IFrame>", "object", "</object>", "script", "\u{17F}cript",
                        "</script>", "base", "embed", "link", "lin\u{212A}", "meta", "http-equiv", "HTTP-EQUIV", "foreignObject",
                        "</foreignobject>", " ", "\n", "\t", "\u{A0}", "\u{85}", "on", "onclick", "ON", "o\u{212A}", "=", "\"", "'",
                        "x", "1", "_", "-", "\u{301}", "\u{130}", "\u{131}", "href", "javascript:", "\u{1F600}", "\u{0B}", "\u{1C}",
                        "\u{1680}"]
        let spaces = ["\u{85}", "\u{0B}", "\u{1C}", "\u{1680}", "\u{180E}", "\u{3000}", "\u{200B}"]
        let edges = spaces.flatMap { space in
            ["<b\(space)onclick=x>", "<b onclick=a\(space)b>", "<b on\(space)=x>", "<b onclick=\(space)\"x\">",
             "<foreignObject\(space)/></FOREIGNOBJECT>", "<meta\(space)http-equiv\(space)>"]
        }
        for (offset, fragment) in (random(alphabet, seed: 0x5A71) + edges).enumerated() {
            for (mode, scripts) in [(LiveHtmlRenderMode.liveHtml, false), (.liveHtml, true), (.svg, false)] {
                var counter = MarkdownScanCounter()
                let new = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: mode, stripScripts: scripts, counter: &counter)
                XCTAssertEqual(new, oldSanitize(fragment, mode: mode, stripScripts: scripts), "#\(offset) \(fragment.debugDescription)")
            }
        }
    }

    func testTheSanitizerIsLinearOnLongFragments() {
        for unit in [" ", "<iframe", "<iframe>", "<base", "<meta http-equiv", " on", " onx=\"", "<script>", "<foreignObject>", "<iframe/",
                     "\" on=", "<embed", "<link"] {
            let fragment = String(repeating: unit, count: 200_000 / unit.count) + "x"
            var counter = MarkdownScanCounter()
            _ = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: .svg, stripScripts: true, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 40 * fragment.unicodeScalars.count, unit.debugDescription)
        }
    }

    // MARK: artifact template attributes

    func testTemplateAttributePairsMatchTheOldPattern() {
        let regex = try! NSRegularExpression(pattern: #"([A-Za-z_][\w-]*)=(?:"([^"]*)"|'([^']*)'|([^\s"'}]+))"#)
        let alphabet = ["a", "Z", "_", "-", "1", "=", "\"", "'", "}", " ", "\u{A0}", "\u{301}", "é", "\u{200C}", "x=", "k\u{2028}",
                        "\u{85}", "\u{0B}", "\u{1C}", "\u{2160}", "\u{B2}", "\u{663}"]
        let edges = ["\u{85}", "\u{0B}", "\u{1C}", "\u{1680}", "\u{180E}", "\u{3000}"].map { "a=b\($0)c k=\($0)v" }
        for source in random(alphabet, seed: 0xA77E) + edges {
            let old = regex.matches(in: source, range: NSRange(source.startIndex..., in: source)).compactMap { pair -> [String]? in
                guard let key = Range(pair.range(at: 1), in: source) else { return nil }
                let value = (2...4).lazy.compactMap { Range(pair.range(at: $0), in: source).map { String(source[$0]) } }.first ?? ""
                return [String(source[key]), value]
            }
            var counter = MarkdownScanCounter()
            let new = ThreadArtifactTemplate.attributePairs(in: source, counter: &counter).map { [$0.key, $0.value] }
            XCTAssertEqual(new, old, source.debugDescription)
        }
    }

    func testTemplateAttributePairsAreLinear() {
        for unit in ["a", "a-", "a=\"", "a='", "_", "a=\"b\" "] {
            let source = String(repeating: unit, count: 200_000 / unit.count) + "x"
            var counter = MarkdownScanCounter()
            _ = ThreadArtifactTemplate.attributePairs(in: source, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 4 * source.unicodeScalars.count + 64, unit.debugDescription)
        }
    }

    // MARK: tool name suffix

    func testCompletionSuffixMatchesTheOldPattern() {
        let alphabet = [" ", "\t", "\n", "\r", "\u{85}", "\u{2028}", "\u{A0}", "complete", "COMPLETED", "Complete", "d", "x", "mcp", "_"]
        for name in random(alphabet, seed: 0xC0DE, length: 8) {
            let old = name.replacingOccurrences(of: #"\s+(?:complete|completed)\s*$"#, with: "", options: [.regularExpression, .caseInsensitive])
            XCTAssertEqual(GoatMcpToolName.withoutCompletionSuffix(name), old, name.debugDescription)
        }
        // The old pattern needed about an hour on each of these; a regression hangs this test.
        for line in [String(repeating: " ", count: 200_000) + "x", String(repeating: " complete", count: 22_000) + "x",
                     " complete" + String(repeating: " ", count: 200_000) + "x"] {
            XCTAssertEqual(GoatMcpToolName.withoutCompletionSuffix(line), line)
        }
    }
// MARK: approval permission text

    func testPermissionPatternMatchesTheOldPattern() {
        let old = #"accessibility|screen\s*(?:&|and)?\s*(?:system\s+audio\s+)?recording|computer[\s-]use\s+permission|helper\s+(?:did\s+not|didn't)\s+(?:answer|respond)|wayland[_\s-]*portal|desktop\s+portal|at[\s_-]*spi|toolkit-accessibility|uac[_\s-]*secure[_\s-]*desktop|secure\s+desktop|session[\s_-]*0|uia[_\s-]*helper|ui\s+automation"#
        let alphabet = ["screen", "SCREEN", " ", "\t", "\u{85}", "&", "and", "AND", "system", "audio", "recording", "x", "an", "&&"]
        for text in random(alphabet, seed: 0x5C2E, length: 12) {
            let options: String.CompareOptions = [.regularExpression, .caseInsensitive]
            XCTAssertEqual(text.range(of: ThreadApprovalPresentation.permissionPattern, options: options),
                           text.range(of: old, options: options), text.debugDescription)
        }
        // The old pattern needed minutes on this; a regression hangs this test.
        let long = "screen" + String(repeating: " ", count: 200_000) + "x"
        XCTAssertNil(long.range(of: ThreadApprovalPresentation.permissionPattern, options: [.regularExpression, .caseInsensitive]))
    }
func testTemplateKeysUseIcuWordCharacters() {
        // Review of #6799: ICU's \w and Swift's Unicode properties disagree on some scalars (U+F870 among them).
        let regex = try! NSRegularExpression(pattern: #"([A-Za-z_][\w-]*)=(?:"([^"]*)"|'([^']*)'|([^\s"'}]+))"#)
        var mismatches: [String] = []
        for value in 0x80...0x10FFFF {
            guard let scalar = Unicode.Scalar(value), (value & 0xFF) == 0 || value < 0x3000 || (0xF000...0xFFFF).contains(value)
                || (0x1F000...0x1FFFF).contains(value) else { continue }
            let source = "x\(Character(scalar))k=v"
            let old = regex.matches(in: source, range: NSRange(location: 0, length: (source as NSString).length)).compactMap { pair in
                Range(pair.range(at: 1), in: source).map { String(source[$0]) }
            }
            var counter = MarkdownScanCounter()
            let new = ThreadArtifactTemplate.attributePairs(in: source, counter: &counter).map(\.key)
            if new != old { mismatches.append(String(value, radix: 16)) }
        }
        XCTAssertEqual(mismatches, [], "scalars where the scan and ICU disagree")
        XCTAssertNil(ThreadArtifactTemplate.directive(
            "::artifact-template{x\u{F870}artifact_kind=document display_name=Report skill_directory=/tmp skill_name=demo}"))
    }
}
