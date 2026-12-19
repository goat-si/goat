import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave8FLocalizationCompletenessTests: XCTestCase {
    private static let requiredLocales: [String] = [
        "de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh",
    ]

    private static let requiredDomainPrefixes: [String] = [
        "tab_",
        "threads_",
        "bots_",
        "inbox_",
        "library_",
        "pairing_",
        "composer_",
        "model_",
        "usage_",
        "diff_",
        "files_",
        "terminal_",
        "pr_",
        "gitwrite_",
        "notes_",
        "memory_",
        "media_studio_",
        "settings_",
        "machines_",
        "fleet_",
        "notifications_",
        "diagnostics_",
        "action_",
        "common_",
        "error_",
    ]

    private static let baselineRequiredKeys: [String: String] = [
        "tab_bots": "Bots",
        "tab_threads": "Threads",
        "tab_inbox": "Inbox",
        "tab_library": "Library",
        "action_new_thread": "New thread",
        "action_pair_machine": "Pair machine",
        "action_open_account": "Account and connections",
        "action_back": "Back",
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

    func testStringCatalogSchemaAndAllNineLocalesHaveZeroMissingOrEmptyValues() throws {
        let catalog = try loadCatalog()
        XCTAssertEqual(catalog.sourceLanguage, "en")
        XCTAssertEqual(catalog.version, "1.0")
        XCTAssertGreaterThanOrEqual(catalog.strings.count, 180)

        let templateLeakPattern = try NSRegularExpression(pattern: #"\{[A-Za-z0-9_#]+\}"#)

        for (key, entry) in catalog.strings.sorted(by: { $0.key < $1.key }) {
            let localizations = try XCTUnwrap(
                entry.localizations,
                "Key '\(key)' is missing localizations block"
            )
            XCTAssertEqual(
                Set(localizations.keys),
                Set(Self.requiredLocales),
                "Key '\(key)' must define exact 9 locales"
            )
            for locale in Self.requiredLocales {
                let unit = try XCTUnwrap(
                    localizations[locale]?.stringUnit,
                    "Key '\(key)' locale '\(locale)' is missing stringUnit"
                )
                XCTAssertEqual(
                    unit.state,
                    "translated",
                    "Key '\(key)' locale '\(locale)' must be translated"
                )
                let trimmed = unit.value.trimmingCharacters(in: .whitespacesAndNewlines)
                XCTAssertFalse(
                    trimmed.isEmpty,
                    "Key '\(key)' locale '\(locale)' has empty value"
                )
                let range = NSRange(unit.value.startIndex..<unit.value.endIndex, in: unit.value)
                XCTAssertNil(
                    templateLeakPattern.firstMatch(in: unit.value, range: range),
                    "Key '\(key)' locale '\(locale)' leaked untranslated template placeholder: \(unit.value)"
                )
            }
        }
    }

    func testExactParityBetweenCatalogAndGoatL10nKeysAcrossAllDomains() throws {
        let catalog = try loadCatalog()
        let catalogKeys = Set(catalog.strings.keys)
        let typedKeys = Set(GoatL10nKey.allCases.map(\.rawValue))

        XCTAssertEqual(
            catalogKeys,
            typedKeys,
            "Localizable.xcstrings keys and GoatL10nKey.allCases must match 1:1"
        )

        for (baselineKey, baselineEnglish) in Self.baselineRequiredKeys {
            XCTAssertEqual(
                catalog.strings[baselineKey]?.localizations?["en"]?.stringUnit?.value,
                baselineEnglish,
                "Baseline key '\(baselineKey)' must preserve English value '\(baselineEnglish)'"
            )
        }

        for prefix in Self.requiredDomainPrefixes {
            XCTAssertTrue(
                catalogKeys.contains(where: { $0.hasPrefix(prefix) }),
                "Expected catalog keys for domain prefix '\(prefix)'"
            )
        }

        for key in GoatL10nKey.allCases {
            let enValue = catalog.strings[key.rawValue]?.localizations?["en"]?.stringUnit?.value
            XCTAssertEqual(
                key.defaultValue,
                enValue,
                "GoatL10nKey.\(key) defaultValue must match Localizable.xcstrings en value"
            )
        }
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

    func testGoatL10nKoreanTypographyWeightAndReadingFloorPerDesignMD() {
        let koKR = Locale(identifier: "ko_KR")
        let koBare = Locale(identifier: "ko")
        let enUS = Locale(identifier: "en_US")
        let jaJP = Locale(identifier: "ja_JP")

        XCTAssertTrue(GoatL10n.isKoreanLocale(koKR))
        XCTAssertTrue(GoatL10n.isKoreanLocale(koBare))
        XCTAssertFalse(GoatL10n.isKoreanLocale(enUS))
        XCTAssertFalse(GoatL10n.isKoreanLocale(jaJP))

        // DESIGN.md: Korean bold/emphasis MUST be >= 600 (.semibold), with 400/500/600 discipline.
        XCTAssertEqual(GoatL10n.emphasisWeight(for: koKR), .semibold)
        XCTAssertEqual(GoatL10n.boldWeight(for: koKR), .semibold)
        XCTAssertEqual(GoatL10n.fontWeight(for: .medium, locale: koKR), .semibold)
        XCTAssertEqual(GoatL10n.fontWeight(for: .semibold, locale: koKR), .semibold)
        XCTAssertEqual(GoatL10n.fontWeight(for: .bold, locale: koKR), .semibold)
        XCTAssertEqual(GoatL10n.fontWeight(for: .regular, locale: koKR), .regular)

        XCTAssertGreaterThanOrEqual(GoatL10n.numericFontWeight(for: .medium, locale: koKR), 600)
        XCTAssertGreaterThanOrEqual(GoatL10n.numericFontWeight(for: .semibold, locale: koKR), 600)
        XCTAssertGreaterThanOrEqual(GoatL10n.numericFontWeight(for: .bold, locale: koKR), 600)
        XCTAssertEqual(GoatL10n.numericFontWeight(for: .regular, locale: koKR), 400)

        // Non-Korean keeps 400 / 500 / 600 distinctions.
        XCTAssertEqual(GoatL10n.emphasisWeight(for: enUS), .medium)
        XCTAssertEqual(GoatL10n.fontWeight(for: .medium, locale: enUS), .medium)
        XCTAssertEqual(GoatL10n.numericFontWeight(for: .medium, locale: enUS), 500)
        XCTAssertEqual(GoatL10n.numericFontWeight(for: .semibold, locale: enUS), 600)

        // DESIGN.md: letter-spacing: 0 on Korean copy, and >= 12pt reading floor.
        XCTAssertEqual(GoatL10n.tracking(for: 0.4, locale: koKR), 0)
        XCTAssertEqual(GoatL10n.tracking(for: 0.4, locale: enUS), 0.4)
        XCTAssertEqual(GoatL10n.clampedFontSize(10), 12)
        XCTAssertEqual(GoatL10n.clampedFontSize(15), 15)
    }

    func testGoatL10nLocaleResolutionAndFallbackSafeLookup() {
        XCTAssertEqual(GoatSupportedLocale.allCases.map(\.rawValue), Self.requiredLocales)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "ko-KR"), .ko)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "ko_KR"), .ko)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "pt-BR"), .ptBR)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "pt_BR"), .ptBR)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "zh-Hans-CN"), .zh)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "de-DE"), .de)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "es-MX"), .es)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "fr-CA"), .fr)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "ja-JP"), .ja)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "ru-RU"), .ru)
        XCTAssertEqual(GoatSupportedLocale.resolve(identifier: "zz-ZZ"), .en)

        // Fallback-safe typed and raw lookups never return empty or raw key when bundle lacks table.
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: .main), "Bots")
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: .main, fallback: "   "), "Bots")
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: .main, fallback: ""), "Bots")
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: .main, fallback: "tab_bots"), "Bots")
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: .main, fallback: "Custom Bots"), "Custom Bots")
        XCTAssertEqual(GoatL10n.string(.actionOpenAccount, bundle: .main), "Account and connections")
        XCTAssertEqual(
            GoatL10n.string(forKey: "nonexistent_wave8f_probe_key", defaultValue: "Safe fallback", bundle: .main),
            "Safe fallback"
        )
        XCTAssertEqual(
            GoatL10n.string(forKey: "nonexistent_wave8f_probe_key", defaultValue: "   ", bundle: .main),
            "nonexistent_wave8f_probe_key"
        )
        XCTAssertEqual(
            GoatL10n.format(.threadsOnHost, locale: Locale(identifier: "en_US"), bundle: .main, "Mac Studio"),
            "Thread on Mac Studio"
        )
        XCTAssertEqual(
            GoatL10n.format(.threadsArchivedCount, locale: Locale(identifier: "en_US"), bundle: .main, Int64(7)),
            "Archived (7)"
        )
        XCTAssertEqual(
            GoatL10n.format(
                .diagnosticsDeleteVersionsConfirm,
                locale: Locale(identifier: "en_US"),
                bundle: .main,
                "Spec",
                Int64(3)
            ),
            "Delete Spec and its 3 versions?"
        )
    }

    func testGoatL10nResolvesRealBundleEntriesAndFallsBackOnEmptyEntries() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("Wave8FBundle-\(UUID().uuidString).bundle")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let stringsContent = """
        "tab_bots" = "봇";
        "tab_threads" = "";
        "threads_on_host" = "%@의 스레드";
        """
        let stringsURL = tempDir.appendingPathComponent("Localizable.strings")
        try stringsContent.write(to: stringsURL, atomically: true, encoding: .utf8)

        let bundle = try XCTUnwrap(Bundle(url: tempDir))
        XCTAssertEqual(GoatL10n.string(.tabBots, bundle: bundle), "봇")
        XCTAssertEqual(GoatL10n.string(.tabThreads, bundle: bundle), "Threads")
        XCTAssertEqual(GoatL10n.string(.tabInbox, bundle: bundle), "Inbox")
        XCTAssertEqual(
            GoatL10n.format(.threadsOnHost, locale: Locale(identifier: "ko_KR"), bundle: bundle, "Mac Studio"),
            "Mac Studio의 스레드"
        )
    }

    func testCrossPlatformKeyAndFormatSignatureParityWithAndroidCatalog() throws {
        let androidStringsURL = Self.xcstringsURL()
            .deletingLastPathComponent() // Resources
            .deletingLastPathComponent() // mobile-ios
            .deletingLastPathComponent() // apps
            .appendingPathComponent("mobile-android/app/src/main/res/values/strings.xml")

        XCTAssertTrue(
            FileManager.default.fileExists(atPath: androidStringsURL.path),
            "Expected sibling Android values/strings.xml at \(androidStringsURL.path)"
        )

        final class AndroidStringsXMLCollector: NSObject, XMLParserDelegate {
            var entries: [String: String] = [:]
            private var currentKey: String?
            private var currentText = ""

            func parser(
                _ parser: XMLParser,
                didStartElement elementName: String,
                namespaceURI: String?,
                qualifiedName qName: String?,
                attributes attributeDict: [String: String] = [:]
            ) {
                if elementName == "string", let name = attributeDict["name"] {
                    currentKey = name
                    currentText = ""
                }
            }

            func parser(_ parser: XMLParser, foundCharacters string: String) {
                if currentKey != nil {
                    currentText.append(string)
                }
            }

            func parser(
                _ parser: XMLParser,
                didEndElement elementName: String,
                namespaceURI: String?,
                qualifiedName qName: String?
            ) {
                if elementName == "string", let key = currentKey {
                    entries[key] = currentText
                    currentKey = nil
                    currentText = ""
                }
            }
        }

        let xmlData = try Data(contentsOf: androidStringsURL)
        let collector = AndroidStringsXMLCollector()
        let parser = XMLParser(data: xmlData)
        parser.delegate = collector
        XCTAssertTrue(parser.parse(), "Failed to parse Android values/strings.xml")

        let catalog = try loadCatalog()
        // Android still owns its M4B Live View strings; iOS retired that surface.
        let androidOnlyKeys: Set<String> = [
            "live_view_access_on_machine", "live_view_badge_live", "live_view_controlling_target",
            "live_view_emergency_stop", "live_view_forward", "live_view_not_enabled",
            "live_view_redacted_input", "live_view_release", "live_view_take_control", "live_view_title",
        ]
        XCTAssertTrue(androidOnlyKeys.isSubset(of: Set(collector.entries.keys)))
        XCTAssertEqual(
            Set(catalog.strings.keys),
            Set(collector.entries.keys).subtracting(androidOnlyKeys),
            "Shared iOS and Android localization keys must match"
        )

        let androidSpecRegex = try NSRegularExpression(pattern: #"%(\d+)\$([sd])"#)
        for (key, entry) in catalog.strings.sorted(by: { $0.key < $1.key }) {
            let iosEn = try XCTUnwrap(entry.localizations?["en"]?.stringUnit?.value)
            let androidEn = try XCTUnwrap(collector.entries[key])

            let iosSpecs = parseFormatSpecifiers(in: iosEn).specifiers.map { spec -> String in
                spec.hasSuffix("@") ? "s" : "d"
            }.sorted()

            let cleanedAndroid = androidEn.replacingOccurrences(of: "%%", with: "")
            let range = NSRange(cleanedAndroid.startIndex..<cleanedAndroid.endIndex, in: cleanedAndroid)
            let androidSpecs = androidSpecRegex.matches(in: cleanedAndroid, range: range).compactMap { match -> String? in
                guard let kindRange = Range(match.range(at: 2), in: cleanedAndroid) else { return nil }
                return String(cleanedAndroid[kindRange])
            }.sorted()

            XCTAssertEqual(
                iosSpecs,
                androidSpecs,
                "Cross-platform format signature mismatch for '\(key)': iOS=\(iosSpecs) Android=\(androidSpecs)"
            )
        }
    }
}
