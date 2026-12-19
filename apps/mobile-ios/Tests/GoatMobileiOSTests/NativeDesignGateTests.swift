import Foundation
import XCTest

/// Permanent native design gate (mirrors the RN `MNB-09` / `colorClassCoverage` gate): `apps/mobile-ios/Sources/**`
/// never ships AI-slop sparkle glyphs or loud system hues on controls (`DESIGN.md` `PHIL-03`, §10.2 Wave 4A).
final class NativeDesignGateTests: XCTestCase {
    struct Rule {
        let id: String
        let pattern: String
    }

    static let rules: [Rule] = [
        Rule(id: "sparkles-symbol", pattern: #""sparkles?[".]"#),
        Rule(id: "wand-and-stars-symbol", pattern: #""wand\.and\.stars"#),
        Rule(id: "system-blue", pattern: #"\.systemBlue\b"#),
        Rule(id: "ios-blue-hex", pattern: #"(?i)(#|0x)007AFF\b"#),
        Rule(id: "swiftui-loud-hue", pattern: #"\b(Color|UIColor)\.(blue|green|yellow)\b"#),
        Rule(id: "style-loud-hue", pattern: #"\(\s*\.(blue|green|yellow)\s*\)"#),
        Rule(id: "style-loud-hue-opacity", pattern: #"\(\s*\.(blue|green|yellow)\.opacity\("#),
        Rule(id: "accent-color", pattern: #"(\bColor\.accentColor\b|\(\s*\.accentColor\b)"#),
    ]

    static var sourcesDirectory: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .appendingPathComponent("Sources", isDirectory: true)
    }

    /// Returns `path:line [rule] text` for every forbidden match in `text`.
    static func violations(in text: String, path: String) throws -> [String] {
        var found: [String] = []
        let compiled = try rules.map { ($0.id, try NSRegularExpression(pattern: $0.pattern)) }
        for (index, line) in text.components(separatedBy: .newlines).enumerated() {
            let range = NSRange(line.startIndex..., in: line)
            for (id, regex) in compiled where regex.firstMatch(in: line, range: range) != nil {
                found.append("\(path):\(index + 1) [\(id)] \(line.trimmingCharacters(in: .whitespaces))")
            }
        }
        return found
    }

    func testRulesCatchEveryForbiddenFormAndIgnoreNeutralLookalikes() throws {
        let forbidden = [
            #"GoatPrimaryButton("Go", systemImage: "sparkles") {}"#,
            #"Image(systemName: "sparkle.magnifyingglass")"#,
            #"Image(systemName: "wand.and.stars.inverse")"#,
            "view.tintColor = .systemBlue",
            "let tint = UIColor(hex: 0x007AFF)",
            ##"let tint = "#007aff""##,
            ".foregroundStyle(Color.blue)",
            ".background(Color.green)",
            ".tint(UIColor.yellow)",
            ".foregroundStyle(.yellow)",
            ".foregroundStyle(.blue.opacity(0.4))",
            ".tint(.accentColor)",
            ".background(Color.accentColor)",
        ]
        for sample in forbidden {
            XCTAssertFalse(try Self.violations(in: sample, path: "sample.swift").isEmpty, "Gate missed: \(sample)")
        }
        let allowed = [
            "case .green: return palette.statusOnline.color",
            "color = .blue",
            "self.blue = UInt8(hex & 0xFF)",
            #"Image(systemName: "photo.stack")"#,
            ".foregroundStyle(palette.focus.color)",
            ".foregroundStyle(accentColor)",
        ]
        for sample in allowed {
            XCTAssertTrue(try Self.violations(in: sample, path: "sample.swift").isEmpty, "False positive: \(sample)")
        }
    }

    func testNativeSourcesShipZeroSparklesSystemBlueOrLoudHues() throws {
        let root = Self.sourcesDirectory
        let enumerator = try XCTUnwrap(
            FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil),
            "Sources directory not found at \(root.path)"
        )
        var scanned = 0
        var violations: [String] = []
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            scanned += 1
            let text = try String(contentsOf: url, encoding: .utf8)
            let relative = url.path.replacingOccurrences(of: root.path + "/", with: "Sources/")
            violations += try Self.violations(in: text, path: relative)
        }
        XCTAssertGreaterThan(scanned, 50, "Gate scanned too few files; the Sources path is wrong")
        XCTAssertEqual(violations, [], "Forbidden native glyphs/hues:\n" + violations.joined(separator: "\n"))
    }
}
