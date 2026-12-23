import XCTest
@testable import GoatMobileiOSCore

/// Build 28: the headers of the `@` menu in threads and new tasks speak the language of the app.
@MainActor
final class Build28ComposerHeaderTests: XCTestCase {
    private func headers(_ query: String, _ kinds: [ComposerTriggerRowKind], language: String) -> [String?] {
        let original = GoatL10n.activeLocale
        GoatL10n.setActiveLocale(Locale(identifier: language))
        defer { GoatL10n.setActiveLocale(original) }
        let candidates = kinds.map {
            ComposerTriggerCandidate(id: $0.rawValue, kind: $0, title: "alpha", subtitle: nil, symbol: "", aliases: [], action: .insert("alpha"))
        }
        let trigger = ComposerTrigger(kind: .path, query: query, rangeStart: 0, rangeEnd: query.utf16.count + 1)
        return rankComposerTriggerRows(trigger: trigger, candidates: candidates).map(\.section)
    }

    func testEveryRowOfTheMentionMenuHasAHeaderInTheLanguageOfTheApp() {
        let kinds: [ComposerTriggerRowKind] = [.capability, .skill, .app, .thread, .file, .model]
        let expected: [String: Set<String>] = [
            "en": ["Capabilities", "Skills", "Apps", "Threads", "Files & folders", "Models"],
            "de": ["Funktionen", "Skills", "Apps", "Threads", "Dateien und Ordner", "Modelle"],
            "es": ["Funciones", "Habilidades", "Aplicaciones", "Hilos", "Archivos y carpetas", "Modelos"],
            "fr": ["Fonctionnalités", "Compétences", "Applications", "Fils", "Fichiers et dossiers", "Modèles"],
            "ja": ["機能", "スキル", "アプリ", "スレッド", "ファイルとフォルダー", "モデル"],
            "ko": ["기능", "스킬", "앱", "스레드", "파일 및 폴더", "모델"],
            "pt-BR": ["Recursos", "Habilidades", "Aplicativos", "Conversas", "Arquivos e pastas", "Modelos"],
            "ru": ["Возможности", "Навыки", "Приложения", "Треды", "Файлы и папки", "Модели"],
            "zh": ["功能", "技能", "应用", "线程", "文件和文件夹", "模型"],
        ]
        XCTAssertEqual(expected.count, GoatSupportedLocale.allCases.count)
        for (language, words) in expected {
            XCTAssertEqual(Set(headers("alpha", kinds, language: language).compactMap { $0 }), words, language)
        }
    }

    func testTheEmptyMentionMenuTranslatesItsCategories() {
        XCTAssertEqual(headers("", [.capability], language: "ko"), ["기능"] + Array(repeating: "카테고리", count: 4))
        XCTAssertEqual(headers("", [.capability], language: "de"), ["Funktionen"] + Array(repeating: "Kategorien", count: 4))
    }

    func testSharedHeadersReadAsInTheBotChat() {
        for language in GoatSupportedLocale.allCases {
            let locale = Locale(identifier: language.rawValue)
            XCTAssertEqual(ComposerTriggerHeader.bots.title(locale), GoatBotSuggestTray.sectionTitle(for: .bot, locale: locale))
            XCTAssertEqual(ComposerTriggerHeader.threads.title(locale), GoatBotSuggestTray.sectionTitle(for: .thread, locale: locale))
            XCTAssertEqual(ComposerTriggerHeader.skills.title(locale), GoatBotSuggestTray.sectionTitle(for: .skill, locale: locale))
            XCTAssertEqual(ComposerTriggerHeader.commands.title(locale), GoatBotSuggestTray.sectionTitle(for: .command, locale: locale))
            XCTAssertEqual(ComposerTriggerHeader.suggestions.title(locale), BotL10n.suggestions(locale))
        }
    }

    func testTheSlashMenuOfAThreadTranslatesTheHeaderOfItsSkills() {
        var context = ComposerSlashContext()
        context.skills = [ComposerSkillEntry(name: "review", path: "/skills/review")]
        let expected = [
            "en": "Skills", "de": "Skills", "es": "Habilidades", "fr": "Compétences", "ja": "スキル",
            "ko": "스킬", "pt-BR": "Habilidades", "ru": "Навыки", "zh": "技能",
        ]
        XCTAssertEqual(expected.count, GoatSupportedLocale.allCases.count)
        for (language, word) in expected {
            let rows = ComposerSlashCommandCatalog.triggerRows(context, query: "skill:rev", locale: Locale(identifier: language))
            XCTAssertEqual(rows.map(\.section), [word], language)
        }
    }

    func testAMenuWithoutRowsKeepsATranslatedHeader() {
        let ko = Locale(identifier: "ko")
        XCTAssertEqual(ComposerTriggerMenuView.fallbackHeader(for: .path)?.title(ko), "멘션")
        XCTAssertEqual(ComposerTriggerMenuView.fallbackHeader(for: .skill)?.title(ko), "스킬")
        XCTAssertEqual(ComposerTriggerMenuView.fallbackHeader(for: .slashCommand)?.title(ko), "명령어")
        XCTAssertEqual(ComposerTriggerMenuView.fallbackHeader(for: .pullRequest)?.title(ko), "풀 리퀘스트")
        XCTAssertNil(ComposerTriggerMenuView.fallbackHeader(for: nil))
    }

    func testTheCatalogHasTheNewHeadersAndNineLanguagesForEveryText() throws {
        let texts = try Build27LiveStack.catalog()
        XCTAssertGreaterThanOrEqual(texts.count, 2_167, "2,161 of the Build 28 base and 6 headers")
        let languages = Set(GoatSupportedLocale.allCases.map(\.rawValue))
        for (key, found) in texts { XCTAssertEqual(Set(found), languages, key) }
        for header in ["Capabilities", "Apps", "Files & folders", "Models", "Categories", "Mentions"] {
            XCTAssertNotNil(texts["source:" + header], header)
        }
    }
}
