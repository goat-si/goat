import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave8FLocalizationCompletenessTests: XCTestCase {
    private static let requiredLocales: [String] = [
        "de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh",
    ]

    private struct XCStringsCatalog: Decodable {
        let sourceLanguage: String
        let version: String
        let strings: [String: StringEntry]

        struct StringEntry: Decodable {
            let comment: String?
            let extractionState: String?
            let localizations: [String: Localization]?
        }

        struct Localization: Decodable {
            let stringUnit: StringUnit?
        }

        struct StringUnit: Decodable {
            let state: String
            let value: String
        }
    }

    private static func xcstringsURL(filePath: StaticString = #filePath) -> URL {
        URL(fileURLWithPath: "\(filePath)")
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .appendingPathComponent("Resources")
            .appendingPathComponent("Localizable.xcstrings")
    }

    private func loadCatalog() throws -> XCStringsCatalog {
        let url = Self.xcstringsURL()
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: url.path),
            "Expected Xcode String Catalog at \(url.path)"
        )
        let data = try Data(contentsOf: url)
        return try JSONDecoder().decode(XCStringsCatalog.self, from: data)
    }

    /// Extracts Apple/printf format specifiers (e.g. `%@`, `%lld`, `%1$@`, `%2$lld`), skipping escaped `%%`.
    /// Also reports any invalid/unexpected stray `%` tokens.
    private func parseFormatSpecifiers(in value: String) -> (specifiers: [String], invalidTokens: [String]) {
        var specifiers: [String] = []
        var invalidTokens: [String] = []
        let chars = Array(value)
        var i = 0
        while i < chars.count {
            if chars[i] == "%" {
                if i + 1 < chars.count && chars[i + 1] == "%" {
                    i += 2
                    continue
                }
                let start = i
                i += 1
                var digits = ""
                while i < chars.count && chars[i].isNumber {
                    digits.append(chars[i])
                    i += 1
                }
                var positional = ""
                if !digits.isEmpty && i < chars.count && chars[i] == "$" {
                    positional = "\(digits)$"
                    i += 1
                } else if !digits.isEmpty {
                    invalidTokens.append(String(chars[start..<min(i + 1, chars.count)]))
                    continue
                }
                if i < chars.count && chars[i] == "@" {
                    specifiers.append("%\(positional)@")
                    i += 1
                } else if i + 2 < chars.count && chars[i] == "l" && chars[i + 1] == "l" && chars[i + 2] == "d" {
                    specifiers.append("%\(positional)lld")
                    i += 3
                } else {
                    let end = min(i + 2, chars.count)
                    invalidTokens.append(String(chars[start..<end]))
                    if i < chars.count { i += 1 }
                }
            } else {
                i += 1
            }
        }
        return (specifiers, invalidTokens)
    }

    func testFormatSpecifierParityAcrossAllNineLocales() throws {
        let catalog = try loadCatalog()
        var stringArgKeys = 0
        var intArgKeys = 0
        var multiArgKeys = 0

        for (key, entry) in catalog.strings.sorted(by: { $0.key < $1.key }) {
            let localizations = try XCTUnwrap(entry.localizations)
            let enValue = try XCTUnwrap(localizations["en"]?.stringUnit?.value)
            let enParsed = parseFormatSpecifiers(in: enValue)
            XCTAssertTrue(
                enParsed.invalidTokens.isEmpty,
                "Key '\(key)' [en] has invalid format tokens \(enParsed.invalidTokens) in '\(enValue)'"
            )
            let expectedSorted = enParsed.specifiers.sorted()
            if enParsed.specifiers.contains(where: { $0.hasSuffix("@") }) { stringArgKeys += 1 }
            if enParsed.specifiers.contains(where: { $0.hasSuffix("lld") }) { intArgKeys += 1 }
            if enParsed.specifiers.count >= 2 { multiArgKeys += 1 }

            for locale in Self.requiredLocales {
                let value = try XCTUnwrap(localizations[locale]?.stringUnit?.value)
                let parsed = parseFormatSpecifiers(in: value)
                XCTAssertTrue(
                    parsed.invalidTokens.isEmpty,
                    "Key '\(key)' [\(locale)] has invalid format tokens \(parsed.invalidTokens) in '\(value)'"
                )
                XCTAssertEqual(
                    parsed.specifiers.sorted(),
                    expectedSorted,
                    "Key '\(key)' [\(locale)] format specifiers \(parsed.specifiers) do not match [en] \(enParsed.specifiers)"
                )
            }
        }

        XCTAssertGreaterThan(stringArgKeys, 0, "Catalog must exercise %@ string format specifiers")
        XCTAssertGreaterThan(intArgKeys, 0, "Catalog must exercise %lld integer format specifiers")
        XCTAssertGreaterThan(multiArgKeys, 0, "Catalog must exercise multi-argument positional specifiers")
    }
}
