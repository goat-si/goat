import XCTest
@testable import GoatMobileiOSCore

/// Two accounts of one provider in the model picker, the effort sheet and the composer rail.
final class ComposerMultiAccountTests: XCTestCase {
    private func model(_ id: String, _ label: String, _ instance: String, driver: String, accent: String? = nil, signIn: String? = nil,
                       unavailable: Bool = false) -> ComposerModelOption {
        ComposerModelOption(id: id, displayName: id.uppercased(), providerLabel: label, providerInstanceID: instance, isUnavailable: unavailable,
                            providerDriver: driver, providerAccentColor: accent, providerAccountLabel: signIn)
    }

    /// Both Codex accounts carry the same label on purpose: that is what used to merge their tabs.
    private var sameLabel: [ComposerModelOption] {
        [model("gpt-6", "Codex", "codex", driver: "codex"), model("gpt-6", "Codex", "codex-2", driver: "codex", accent: "#DB2777")]
    }

    private var accounts: [ComposerModelOption] {
        [
            model("gpt-6", "Codex", "codex", driver: "codex", signIn: "a•••@gmail.com"),
            model("gpt-5", "Codex", "codex", driver: "codex", signIn: "a•••@gmail.com"),
            model("gpt-6", "work", "work", driver: "codex", accent: "#DB2777", signIn: "b•••@gmail.com"),
            model("opus", "Claude", "claudeAgent", driver: "claudeAgent"),
        ]
    }

    private func state(_ models: [ComposerModelOption], model: String = "gpt-6", instance: String = "codex") -> ComposerPickerState {
        ComposerPickerState(models: models, config: ComposerConfiguration(modelID: model, modelLabel: model, providerInstanceID: instance), stage: .models)
    }

    func testEachAccountHasItsOwnModels() {
        var picker = state(sameLabel)
        XCTAssertEqual(picker.providers, ["codex", "codex-2"])
        picker.selectTab(.provider("codex-2"))
        XCTAssertEqual(picker.visibleModels.map(\.providerInstanceID), ["codex-2"])
        XCTAssertEqual(picker.searchPlaceholder(locale: Locale(identifier: "en")), "Search Codex models", "the tab key is never shown")
    }

    func testTheHeaderNamesTheAccountAndItsSiblings() throws {
        var picker = state(accounts)
        let header = try XCTUnwrap(picker.headerAccount)
        XCTAssertEqual(header.fullLabel, "Codex · a•••@gmail.com")
        XCTAssertEqual(picker.siblings(of: header).map(\.name), ["Codex", "work"])
        picker.selectTab(.provider("work"))
        XCTAssertEqual(picker.headerAccount?.fullLabel, "Codex · work · b•••@gmail.com")
        XCTAssertEqual(picker.headerAccount?.kind, .codex)
        picker.selectTab(.provider("claudeAgent"))
        XCTAssertNil(picker.headerAccount, "one account of a provider needs no header")
    }

    func testFavoritesAndSearchSayWhichAccountARowRunsOn() {
        var picker = state(accounts)
        picker.toggleFavorite(modelID: "gpt-6")
        picker.toggleFavorite(modelID: "opus")
        picker.selectTab(.favorites)
        XCTAssertEqual(picker.visibleModels.map { picker.rowAccount(for: $0)?.name }, ["Codex", "work", nil])
        picker.searchQuery = "work"
        XCTAssertEqual(picker.visibleModels.map(\.providerInstanceID), ["work"])
        picker.searchQuery = "codex"
        XCTAssertEqual(Set(picker.visibleModels.compactMap(\.providerInstanceID)), ["codex", "work"], "the provider's name finds an account called work")
        picker.searchQuery = "b•••@gmail"
        XCTAssertEqual(picker.visibleModels.map(\.providerInstanceID), ["work"])
        picker.selectTab(.provider("work"))
        XCTAssertNil(picker.rowAccount(for: accounts[2]), "inside one account's tab the header already says it")
    }

    func testAnAccountPillRunsTheSameModelThere() throws {
        var picker = state(accounts)
        let work = try XCTUnwrap(picker.account(for: .provider("work")))
        picker.switchAccount(to: work)
        XCTAssertEqual(picker.activeTab, .provider("work"))
        XCTAssertEqual([picker.config.modelID, picker.config.providerInstanceID], ["gpt-6", "work"])
        picker.switchAccount(to: try XCTUnwrap(picker.account(for: .provider("codex"))))
        XCTAssertEqual(picker.config.providerInstanceID, "codex")
    }

    func testAnAccountPillOnlyBrowsesWhenTheModelCannotRunThere() throws {
        var missing = state(accounts, model: "gpt-5")
        missing.switchAccount(to: try XCTUnwrap(missing.account(for: .provider("work"))))
        XCTAssertEqual(missing.activeTab, .provider("work"))
        XCTAssertEqual([missing.config.modelID, missing.config.providerInstanceID], ["gpt-5", "codex"])

        // "codex" is a prefix of "codex_b": the loose lookup would have chosen that account.
        let models = [model("gpt-6", "B", "codex_b", driver: "codex"), model("gpt-5", "Codex", "codex", driver: "codex"),
                      model("gpt-6", "C", "codex_c", driver: "codex", unavailable: true)]
        var near = state(models, instance: "codex_b")
        near.switchAccount(to: try XCTUnwrap(near.account(for: .provider("codex"))))
        XCTAssertEqual(near.config.providerInstanceID, "codex_b")
        near.switchAccount(to: try XCTUnwrap(near.account(for: .provider("codex_c"))))
        XCTAssertEqual(near.config.providerInstanceID, "codex_b", "a signed-out account cannot take the model")

        var other = state(accounts, model: "opus", instance: "claudeAgent")
        other.switchAccount(to: try XCTUnwrap(other.account(for: .provider("work"))))
        XCTAssertEqual(other.config.providerInstanceID, "claudeAgent", "another provider's account never takes over a model")
    }

    func testRegistryAgentsAreNotAccountsOfEachOther() throws {
        let models = [model("m", "Kimi", "acpRegistry_kimi", driver: "acpRegistry"), model("m", "Qwen", "acpRegistry_qwen", driver: "acpRegistry")]
        let picker = state(models, model: "m", instance: "acpRegistry_kimi")
        XCTAssertNil(picker.headerAccount)
        XCTAssertEqual(picker.providers.count, 2)
    }

    func testTheRailNamesAnAddedAccount() {
        let work = accounts[2]
        let config = ComposerConfiguration(modelID: "gpt-6", modelLabel: "GPT 6", providerInstanceID: "work")
        let phrase = ComposerRailPhrase(config: config, supportsEffort: false, providerLabel: "work", model: work, models: accounts)
        XCTAssertEqual(ComposerRailPhraseView.slots(for: phrase, iconOnly: false), [.provider, .account("work"), .modelLabel("GPT 6"), .chevron])
        XCTAssertEqual(ComposerRailPhraseView.slots(for: phrase, iconOnly: true), [.provider, .chevron])
        XCTAssertEqual(phrase.account?.kind, .codex)
        XCTAssertEqual(phrase.account?.accentColor, "#DB2777")
        XCTAssertTrue(phrase.accessibilityLabel.contains("Codex · work"))

        let alone = ComposerRailPhrase(config: config, supportsEffort: false, providerLabel: "Claude", model: accounts[3], models: accounts)
        XCTAssertNil(alone.accountName)
    }

    /// `ThreadComposerBarView` passes only the label and the settings.
    func testTheRailReadsTheBrandFromTheIdWithoutAModel() {
        func phrase(_ instance: String, _ label: String) -> ComposerRailPhrase {
            ComposerRailPhrase(config: ComposerConfiguration(modelID: "m", modelLabel: "M", providerInstanceID: instance), supportsEffort: false, providerLabel: label)
        }
        XCTAssertEqual(phrase("codex_work", "work").account?.kind, .codex)
        XCTAssertEqual(phrase("codex_work", "work").accountName, "work")
        XCTAssertNotNil(phrase("codex_work", "work").account?.accentColor)
        XCTAssertNil(phrase("codex", "Codex").accountName)
        XCTAssertNil(phrase("codex", "Codex").account?.accentColor)
        XCTAssertNil(phrase("claude", "Claude").accountName)
    }

    @MainActor
    func testGoingBackToTheRunningAccountCancelsTheWaitingSwitch() async {
        let vm = ThreadDetailViewModel(threadID: "thr-pen-route", machineID: "macbookpro2", client: PreviewGoatCoreClient())
        await vm.load()
        let running = ComposerConfiguration(modelID: "gpt-6", modelLabel: "GPT 6", providerInstanceID: "codex")
        await vm.updateComposerConfiguration(running)
        vm.applyStreamingDelta("Working", offsetUTF16: 0, itemID: "m1")
        var work = running
        work.providerInstanceID = "codex_work"
        vm.pickedModel(work)
        await vm.updateComposerConfiguration(work)
        XCTAssertEqual(vm.turnControl.heldModel?.providerInstanceID, "codex_work")
        var back = running
        back.effort = .low
        vm.pickedModel(back)
        await vm.updateComposerConfiguration(back)
        XCTAssertNil(vm.turnControl.heldModel, "the thread must not move to the account the person left")
    }
}
