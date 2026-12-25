import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The words of the feature, in every language the app ships.
@MainActor
final class LaunchedTextTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Client = ScriptedGroupsClient

    private static let languages = GoatSupportedLocale.allCases

    func testEveryWordIsInTheCatalogInEveryLanguage() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let catalog = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: [String: Any]])
        let counted = LaunchedText.Counted.allCases.flatMap { words in LaunchedText.Form.allCases.map { "\(words.rawValue)_\($0.rawValue)" } }
        for key in LaunchedText.Key.allCases.map(\.rawValue) + counted + ["source:Mark all as read", "source:Artifact", "action_retry", "action_close"] {
            let texts = catalog[key]?["localizations"] as? [String: [String: [String: String]]] ?? [:]
            for language in Self.languages {
                XCTAssertFalse((texts[language.rawValue]?["stringUnit"]?["value"] ?? "").isEmpty, "\(key) in \(language.rawValue)")
            }
        }
    }

    /// The names of the entries are those of the Android app, and so are the words.
    func testBothAppsSayTheSame() throws {
        let resources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("mobile-android/app/src/main/res")
        var compared = 0
        for language in Self.languages {
            let locale = Locale(identifier: language.rawValue)
            let file = resources.appendingPathComponent("\(language.androidResourceDirectory)/strings_launched_threads.xml")
            let words = try AndroidWords(file)
            for key in LaunchedText.Key.allCases {
                guard let android = words.found[key.rawValue] else { continue }
                XCTAssertEqual(LaunchedText.text(key, locale), android, "\(key.rawValue) in \(language.rawValue)")
                compared += 1
            }
            for words in words.found where words.key.contains("/") {
                let parts = words.key.split(separator: "/").map(String.init), key = "\(parts[0])_\(parts[1])"
                XCTAssertEqual(GoatL10n.string(forKey: key, defaultValue: key, locale: locale), words.value, "\(key) in \(language.rawValue)")
                compared += 1
            }
        }
        XCTAssertGreaterThan(compared, 200)
    }

    private final class AndroidWords: NSObject, XMLParserDelegate {
        private(set) var found: [String: String] = [:]
        private var plurals = "", key: String?, text = ""

        init(_ file: URL) throws {
            super.init()
            let parser = XMLParser(data: try Data(contentsOf: file))
            parser.delegate = self
            guard parser.parse() else { throw CocoaError(.fileReadCorruptFile) }
        }

        func parser(_ parser: XMLParser, didStartElement element: String, namespaceURI: String?, qualifiedName: String?, attributes: [String: String]) {
            text = ""
            switch element {
            case "plurals": plurals = attributes["name"] ?? ""
            case "string": key = attributes["name"]
            case "item": key = "\(plurals)/\(attributes["quantity"] ?? "")"
            default: key = nil
            }
        }
        func parser(_ parser: XMLParser, foundCharacters string: String) { text += string }
        func parser(_ parser: XMLParser, didEndElement element: String, namespaceURI: String?, qualifiedName: String?) {
            if let key { found[key] = text.replacingOccurrences(of: "$s", with: "$@").replacingOccurrences(of: "\\'", with: "'") }
            key = nil
        }
    }

    func testCountsTakeTheFormOfTheirNumber() {
        func threads(_ count: Int, _ language: String) -> String { LaunchedText.counted(.threads, count, Locale(identifier: language)) }
        XCTAssertEqual([1, 2, 5, 11, 21, 22, 112].map { threads($0, "ru") }, [
            "1 тред", "2 треда", "5 тредов", "11 тредов", "21 тред", "22 треда", "112 тредов",
        ])
        XCTAssertEqual([0, 1, 2].map { threads($0, "fr") }, ["0 fil", "1 fil", "2 fils"])
        XCTAssertEqual([1, 2].map { threads($0, "de") }, ["1 Thread", "2 Threads"])
        XCTAssertEqual(threads(1_475, "ja"), "スレッド 1,475件")
    }

    func testALineHasNoEnglishInAnotherLanguage() {
        let counts = LaunchedGroupCounts(total: 9, running: 2, needsYou: 1, unread: 4)
        XCTAssertEqual(LaunchedText.summary(counts, isJob: true, Locale(identifier: "es")), "9 hilos · 1 te necesita · 2 en curso · 4 sin leer · Trabajo")
        XCTAssertEqual(LaunchedText.summary(counts, isJob: true, Locale(identifier: "zh")), "9 个线程 · 1 个需要你处理 · 2 个运行中 · 4 个未读 · 任务")
    }
}
