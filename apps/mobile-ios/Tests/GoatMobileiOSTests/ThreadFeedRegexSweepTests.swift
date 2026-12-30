import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The feed regex sweep: patterns that were super-linear on reply text are scans now. Each scan is bounded by a read
/// counter on long adversarial input (no clock), and compared with the old pattern on seeded random input.
final class ThreadFeedRegexSweepTests: XCTestCase {
    // MARK: live-html sanitizer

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

    func testTemplateAttributePairsAreLinear() {
        for unit in ["a", "a-", "a=\"", "a='", "_", "a=\"b\" "] {
            let source = String(repeating: unit, count: 200_000 / unit.count) + "x"
            var counter = MarkdownScanCounter()
            _ = ThreadArtifactTemplate.attributePairs(in: source, counter: &counter)
            XCTAssertLessThanOrEqual(counter.steps, 4 * source.unicodeScalars.count + 64, unit.debugDescription)
        }
    }

// MARK: approval permission text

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
