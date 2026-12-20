import Foundation
import Testing
@testable import GoatMobileiOSCore

/// P15C-07. RN localizes "The computer did not save the setting." (one en.json key used by Notifications, the
/// execution machine setting and prompt suggestions). The shared catalog key is settings_host_setting_not_saved,
/// with RN's text in all 9 locales (apps/mobile/src/i18n/translations/*.json at 5f774cf45e, key 15afb6e16885938a).
@Suite("Settings host setting not saved key")
struct SettingsHostSettingNotSavedKeyTests {
    private static let rn: [String: String] = [
        "en": "The computer did not save the setting.",
        "de": "Der Computer hat die Einstellung nicht gespeichert.",
        "es": "La computadora no guardó el ajuste.",
        "fr": "L’ordinateur n’a pas enregistré le paramètre.",
        "ja": "コンピュータが設定を保存しませんでした。",
        "ko": "컴퓨터에 설정을 저장하지 못했어요.",
        "pt-BR": "O computador não salvou a configuração.",
        "ru": "Компьютер не сохранил настройку.",
        "zh": "电脑未能保存该设置。",
    ]

    @Test func theSharedKeyCarriesRNsTextInAllNineLocales() throws {
        let key = try #require(GoatL10nKey(rawValue: "settings_host_setting_not_saved"))
        #expect(key.defaultValue == Self.rn["en"])
        let catalogURL = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Resources/Localizable.xcstrings")
        let catalog = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: catalogURL)) as? [String: Any])
        let strings = try #require(catalog["strings"] as? [String: Any])
        let entry = try #require(strings["settings_host_setting_not_saved"] as? [String: Any])
        let localizations = try #require(entry["localizations"] as? [String: Any])
        for (locale, text) in Self.rn {
            let unit = (localizations[locale] as? [String: Any])?["stringUnit"] as? [String: Any]
            #expect(unit?["value"] as? String == text, "locale \(locale)")
        }
    }
}
