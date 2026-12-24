import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 31: the model picker has one tab per provider, and one menu that switches between its accounts.
final class Build31AccountMenuTests: XCTestCase {
    private func model(_ id: String, _ label: String, _ instance: String?, driver: String?, accent: String? = nil, signIn: String? = nil) -> ComposerModelOption {
        ComposerModelOption(id: id, displayName: id.uppercased(), providerLabel: label, providerInstanceID: instance,
                            providerDriver: driver, providerAccentColor: accent, providerAccountLabel: signIn)
    }

    /// The accounts of the screenshot: Antigravity twice, then Claude and Codex once.
    private var models: [ComposerModelOption] {
        [
            model("gemini-4", "Antigravity", "antigravity", driver: "antigravity", signIn: "j•••@gmail.com"),
            model("gemini-4-flash", "Antigravity", "antigravity", driver: "antigravity", signIn: "j•••@gmail.com"),
            model("gemini-4", "work", "antigravity_work", driver: "antigravity", accent: "#DB2777", signIn: "w•••@gmail.com"),
            model("opus", "Claude", "claudeAgent", driver: "claudeAgent"),
            model("gpt-6", "Codex", "codex", driver: "codex"),
        ]
    }

    private func picker(_ model: String = "gemini-4", _ instance: String = "antigravity") -> ComposerPickerState {
        ComposerPickerState(models: models, config: ComposerConfiguration(modelID: model, modelLabel: model, providerInstanceID: instance), stage: .models)
    }

    // MARK: The dock

    func testAProviderWithTwoAccountsHasOneTab() throws {
        var picker = picker()
        XCTAssertEqual(picker.dockTabs, [.favorites, .provider("antigravity"), .provider("claudeAgent"), .provider("codex")])
        picker.switchAccount(to: try XCTUnwrap(picker.account(for: .provider("antigravity_work"))))
        XCTAssertEqual(picker.dockTabs, [.favorites, .provider("antigravity_work"), .provider("claudeAgent"), .provider("codex")],
                       "the tab stands for the account in use, in the same place")
        XCTAssertEqual(picker.visibleModels.map(\.providerInstanceID), ["antigravity_work"], "the list shows that account's models")
        XCTAssertTrue(picker.dockTabs.contains(picker.activeTab))
    }

    func testTheTabComesBackToTheAccountThatWasOpen() throws {
        var picker = picker("opus", "claudeAgent")
        picker.switchAccount(to: try XCTUnwrap(picker.account(for: .provider("antigravity_work"))))
        picker.selectTab(.provider("claudeAgent"))
        XCTAssertEqual(picker.dockTabs[1], .provider("antigravity_work"))
    }

    /// Browsing one account and then choosing the other one's model from Favorites leaves the dock on the chosen one.
    func testAModelChosenFromFavoritesMovesTheTabToItsAccount() throws {
        var picker = picker("opus", "claudeAgent")
        picker.selectTab(.provider("antigravity"))
        picker.selectTab(.favorites)
        picker.selectModel(id: "gemini-4", providerInstanceID: "antigravity_work")
        XCTAssertEqual(picker.dockTabs[1], .provider("antigravity_work"))
    }

    func testRegistryAgentsKeepATabEach() {
        let agents = [model("m", "Kimi", "acpRegistry_kimi", driver: "acpRegistry"), model("m", "Qwen", "acpRegistry_qwen", driver: "acpRegistry")]
        let picker = ComposerPickerState(models: agents, config: ComposerConfiguration(modelID: "m", modelLabel: "m", providerInstanceID: "acpRegistry_kimi"))
        XCTAssertEqual(picker.dockTabs.count, 3)
    }

    // MARK: The menu

    func testOnlyAProviderWithSeveralAccountsHasTheMenu() {
        var picker = picker()
        XCTAssertEqual(picker.headerAccount?.id, "antigravity")
        picker.selectTab(.provider("claudeAgent"))
        XCTAssertNil(picker.headerAccount)
        let alone = ComposerPickerState(
            models: [model("gpt-6", "work", "codex_work", driver: "codex", accent: "#DB2777")],
            config: ComposerConfiguration(modelID: "gpt-6", modelLabel: "gpt-6", providerInstanceID: "codex_work"), stage: .models
        )
        XCTAssertNil(alone.headerAccount, "one added account has nothing to switch to")
        XCTAssertEqual(alone.account(for: alone.activeTab)?.dockName, "Codex")
        XCTAssertNotNil(alone.account(for: alone.activeTab)?.accentColor, "its tab still has the dot")
    }

    @MainActor func testTheTabSaysTheProviderAndTheMenuTheAccount() throws {
        var picker = picker()
        picker.switchAccount(to: try XCTUnwrap(picker.account(for: .provider("antigravity_work"))))
        let account = try XCTUnwrap(picker.headerAccount)
        XCTAssertEqual(account.dockName, "Antigravity")
        XCTAssertEqual(account.accentColor, "#DB2777")
        XCTAssertEqual(account.menuLabel, "work · w•••@gmail.com")
        XCTAssertEqual(ComposerAccountMenu.items(account: account, siblings: picker.siblings(of: account)), [
            .init(id: "antigravity", title: "Antigravity", detail: "j•••@gmail.com", isActive: false),
            .init(id: "antigravity_work", title: "work", detail: "w•••@gmail.com", isActive: true),
        ])
    }

    @MainActor func testAccountsThatReadTheSameAreToldApart() throws {
        let same = [model("gpt-6", "Codex", "codex", driver: "codex"), model("gpt-6", "Codex", "codex-2", driver: "codex", accent: "#DB2777")]
        let picker = ComposerPickerState(models: same, config: ComposerConfiguration(modelID: "gpt-6", modelLabel: "gpt-6", providerInstanceID: "codex"), stage: .models)
        let account = try XCTUnwrap(picker.headerAccount)
        XCTAssertEqual(ComposerAccountMenu.items(account: account, siblings: picker.siblings(of: account)).map(\.detail), ["codex", "codex-2"])
    }

    /// The tab keeps its identity, so it neither moves nor is made anew while its account changes.
    func testTheTabKeepsItsIdentity() throws {
        var picker = picker()
        let before = picker.dockTabs.map(picker.dockID(of:))
        picker.switchAccount(to: try XCTUnwrap(picker.account(for: .provider("antigravity_work"))))
        XCTAssertEqual(picker.dockTabs.map(picker.dockID(of:)), before)
        XCTAssertEqual(Set(before).count, before.count)
    }

    // MARK: A catalog that changes while the picker is open

    func testAnAccountThatGoesAwayGivesWayToAnotherOfItsProvider() throws {
        let config = ComposerConfiguration(modelID: "opus", modelLabel: "opus", providerInstanceID: "claudeAgent")
        var session = ComposerPickerSession(models: models, config: config, stage: .models)
        var next = session.state
        next.switchAccount(to: try XCTUnwrap(next.account(for: .provider("antigravity_work"))))
        next.searchQuery = "gem"
        session.update(next)
        session.reconcile(models: models, config: config, traits: [:], extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.activeTab, .provider("antigravity_work"), "a refresh keeps the open account")
        session.reconcile(models: models.filter { $0.providerInstanceID != "antigravity_work" }, config: config, traits: [:], extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.activeTab, .provider("antigravity"))
        XCTAssertEqual(session.state.searchQuery, "gem")
        session.reconcile(models: models.filter { $0.providerDriver != "antigravity" }, config: config, traits: [:], extras: ComposerPickerExtras())
        XCTAssertEqual(session.state.activeTab, .provider("claudeAgent"))
    }

    // MARK: Text

    func testThePickerIsInTheLanguageOfTheApp() {
        let ko = Locale(identifier: "ko_KR")
        XCTAssertEqual(ComposerPickerL10n.title(ko), "모델 및 추론")
        XCTAssertEqual(picker().searchPlaceholder(locale: ko), "Antigravity 모델 검색")
        XCTAssertEqual(picker().searchPlaceholder(locale: Locale(identifier: "en")), "Search Antigravity models")
        for language in ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
            let locale = Locale(identifier: language)
            XCTAssertNotEqual(ComposerPickerL10n.title(locale), "Model & reasoning", language)
            let search = ComposerPickerL10n.search("Codex", locale)
            XCTAssertNotEqual(search, "Search Codex models", language)
            XCTAssertTrue(search.contains("Codex"), language)
        }
    }
}
