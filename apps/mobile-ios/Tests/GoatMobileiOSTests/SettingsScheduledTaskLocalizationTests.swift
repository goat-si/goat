import Foundation
import Testing
@testable import GoatMobileiOSCore

/// R16-17: the 13 routine CRUD & webhook rotation shared strings from RN `apps/mobile/src/i18n/translations/*.json`
/// (at 5f774cf45e) across GoatL10nKey, Localizable.xcstrings (9 locales), and Android res/values*/strings.xml (9 locales).
@Suite("Scheduled task localization parity")
struct SettingsScheduledTaskLocalizationTests {
    private static let requiredLocales = ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]

    private static let expectedEnglish: [(key: String, ios: String, android: String)] = [
        ("scheduled_tasks_webhook_signing_secret_title", "Webhook signing secret", "Webhook signing secret"),
        ("scheduled_tasks_webhook_secret_once_warning", "This secret will not be shown again. Copy it now.", "This secret will not be shown again. Copy it now."),
        ("scheduled_tasks_copy_secret", "Copy secret", "Copy secret"),
        ("scheduled_tasks_rotate_signing_secret", "Rotate signing secret", "Rotate signing secret"),
        ("scheduled_tasks_rotate_signing_secret_title", "Rotate signing secret?", "Rotate signing secret?"),
        ("scheduled_tasks_rotate_signing_secret_detail", "Senders using the current secret are refused immediately.", "Senders using the current secret are refused immediately."),
        ("scheduled_tasks_rotate_signing_secret_failed", "Could not rotate signing secret", "Could not rotate signing secret"),
        ("scheduled_tasks_rotate_signing_secret_already_revealed", "This rotation already happened. Rotate again for a new secret.", "This rotation already happened. Rotate again for a new secret."),
        ("scheduled_tasks_fixed_context_note", "Runs with the bound thread's model and folder, or this machine's default model in the project folder.", "Runs with the bound thread's model and folder, or this machine's default model in the project folder."),
        ("scheduled_tasks_webhook_schedule_read_only", "This host supports rotating this webhook's URL, but not editing its schedule.", "This host supports rotating this webhook's URL, but not editing its schedule."),
        ("goat_bot_routine_delete_title", "Delete routine?", "Delete routine?"),
        ("goat_bot_routine_delete_failed", "Couldn't delete this routine: %@", "Couldn't delete this routine: %1$s"),
        ("goat_bot_routine_rotate_from_edit", "Rotate its signing secret from Edit.", "Rotate its signing secret from Edit."),
    ]

    private static func mobileRoot(filePath: StaticString = #filePath) -> URL {
        URL(fileURLWithPath: "\(filePath)")
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // mobile-ios
            .deletingLastPathComponent() // apps
    }

    @Test func allThirteenKeysExistInGoatL10nWithExpectedEnglishDefaults() throws {
        for item in Self.expectedEnglish {
            let key = try #require(GoatL10nKey(rawValue: item.key), "Missing GoatL10nKey for \(item.key)")
            #expect(key.defaultValue == item.ios)
        }
        let deleteFailedKey = try #require(GoatL10nKey(rawValue: "goat_bot_routine_delete_failed"))
        let formatted = GoatL10n.format(deleteFailedKey, locale: Locale(identifier: "en_US"), bundle: .main, "offline")
        #expect(formatted == "Couldn't delete this routine: offline")
    }

    @Test func allThirteenKeysExistInAndroidNineLocales() throws {
        let resRoot = Self.mobileRoot().appendingPathComponent("mobile-android/app/src/main/res", isDirectory: true)
        for locale in GoatSupportedLocale.allCases {
            let url = resRoot
                .appendingPathComponent(locale.androidResourceDirectory, isDirectory: true)
                .appendingPathComponent("strings.xml")
            let data = try Data(contentsOf: url)
            let parsed = AndroidStringCollector.parse(data: data)
            for item in Self.expectedEnglish {
                let value = try #require(parsed[item.key], "Missing \(item.key) in \(locale.androidResourceDirectory)/strings.xml")
                #expect(!value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                #expect(!value.contains("{error}"), "Untranslated {error} placeholder leaked in \(locale.rawValue)")
                if locale == .en {
                    #expect(value.replacingOccurrences(of: #"\'"#, with: "'") == item.android)
                }
                if item.key == "goat_bot_routine_delete_failed" {
                    #expect(value.contains("%1$s"), "Expected %1$s in \(locale.androidResourceDirectory)/strings.xml")
                }
            }
        }
    }
}

private final class AndroidStringCollector: NSObject, XMLParserDelegate {
    private var entries: [String: String] = [:]
    private var currentKey: String?
    private var currentText = ""

    static func parse(data: Data) -> [String: String] {
        let collector = AndroidStringCollector()
        let parser = XMLParser(data: data)
        parser.delegate = collector
        _ = parser.parse()
        return collector.entries
    }

    func parser(_ parser: XMLParser, didStartElement elementName: String, namespaceURI: String?,
                qualifiedName qName: String?, attributes attributeDict: [String: String] = [:]) {
        if elementName == "string", let name = attributeDict["name"] {
            currentKey = name
            currentText = ""
        }
    }

    func parser(_ parser: XMLParser, foundCharacters string: String) {
        if currentKey != nil { currentText.append(string) }
    }

    func parser(_ parser: XMLParser, didEndElement elementName: String, namespaceURI: String?, qualifiedName qName: String?) {
        if elementName == "string", let key = currentKey {
            entries[key] = currentText
            currentKey = nil
            currentText = ""
        }
    }
}
