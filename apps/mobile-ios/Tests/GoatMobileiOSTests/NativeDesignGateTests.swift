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
}
