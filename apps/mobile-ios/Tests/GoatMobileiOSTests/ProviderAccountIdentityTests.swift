import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Brand, colour and order of provider accounts read from the host's providers frame.
@Suite("Provider account identity")
struct ProviderAccountIdentityTests {
    private func store() -> ProviderAccentStore {
        ProviderAccentStore(defaults: UserDefaults(suiteName: "accent-\(UUID().uuidString)")!)
    }

    private func entry(_ id: String, _ driver: String, name: String? = nil, enabled: Bool = true, extra: [String: Any] = [:]) -> [String: Any] {
        var value: [String: Any] = [
            "instanceId": id, "driver": driver, "enabled": enabled,
            "probe": ["installed": true, "status": "ready", "auth": ["status": "authenticated"],
                      "models": [["slug": "gpt-6", "name": "GPT 6"]]] as [String: Any],
        ]
        value["displayName"] = name
        return value.merging(extra) { _, new in new }
    }

    private func models(_ catalog: LiveHostCatalogStore, _ environment: String = "mac") -> [ComposerModelOption] {
        catalog.liveModelsByEnvironment()[environment]?.models ?? []
    }

    @MainActor @Test func aCodexAccountNamedWorkKeepsTheCodexMark() throws {
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": [
            entry("codex", "codex", name: "Codex"),
            entry("work", "codex", name: "work", extra: [
                "accentColor": "#db2777", "accountName": "bob@example.org", "usage": ["accountLabel": "b•••@gmail.com"],
            ]),
        ]], environmentID: "mac")
        let work = try #require(models(catalog).first { $0.providerInstanceID == "work" })
        #expect(work.providerDriver == "codex")
        #expect(work.providerAccentColor == "#DB2777")
        #expect(work.providerAccountLabel == "b•••@gmail.com")
        #expect(work.providerLabel == "work", "a typed displayName wins over accountName")
        let mark = ComposerProviderMark(account: ComposerProviderAccount(model: work))
        #expect(mark.resolvedProvider == .codex)
        #expect(ProviderAccountMark(kind: mark.resolvedProvider, accentColor: mark.accentColor).accent != nil)
        // The label alone is what the picker used before, and it says nothing about the brand.
        #expect(ComposerProviderMark(providerLabel: "work").resolvedProvider == .generic)
    }

    @Test func theDriverDecidesTheMarkForEveryDriver() {
        let marks: [(String, GoatProviderKind)] = [
            ("codex", .codex), ("claudeAgent", .claude), ("antigravity", .antigravity), ("grok", .grok), ("cursor", .cursor),
            ("pi", .pi), ("opencode", .opencode), ("devinCloud", .devin), ("acpRegistry", .acp),
        ]
        for (driver, kind) in marks {
            #expect(ProviderAccountIdentity.kind(driver: driver, instanceID: "company", label: "company") == kind, "\(driver)")
        }
        #expect(ProviderAccountIdentity.kind(driver: "antigravity", instanceID: "x", label: "Claude at work") == .antigravity)
        #expect(ProviderAccountIdentity.kind(driver: nil, instanceID: "codex_work", label: "work") == .codex)
        #expect(ProviderAccountIdentity.kind(driver: "acpRegistry", instanceID: "acpRegistry_gemini", label: "Gemini CLI") == .gemini)
        #expect(ProviderAccountIdentity.kind(driver: nil, instanceID: "mystery", label: "mystery") == .generic)
    }

    @Test func addressesAreMaskedAndPlansAreNot() {
        func label(_ auth: [String: Any], usage: [String: Any]? = nil) -> String? {
            var entry: [String: Any] = ["probe": ["auth": auth]]
            entry["usage"] = usage
            return ProviderAccountIdentity.accountLabel(entry: entry)
        }
        #expect(label(["email": "bob@example.org", "label": "ChatGPT Pro"]) == "b•••@example.org")
        #expect(label(["label": "Google account"], usage: ["accountLabel": "b•••@gmail.com"]) == "b•••@gmail.com")
        #expect(label(["label": "ChatGPT Pro"]) == "ChatGPT Pro")
        #expect(label(["label": "Signed in as bob@example.org"])?.contains("bob") == false)
        #expect(label([:]) == nil)
    }

    @Test func onlyAddedAccountsGetAColourAndItNeverChanges() throws {
        let store = store()
        let personal = ProviderAccentStore.Account(instanceID: "codex", driver: "codex", hostAccent: nil)
        let work = ProviderAccentStore.Account(instanceID: "codex_work", driver: "codex", hostAccent: nil)
        let first = store.accents(environmentID: "mac", accounts: [personal, work])
        #expect(first["codex"] == nil)
        let color = try #require(first["codex_work"])
        let more = (0..<6).map { ProviderAccentStore.Account(instanceID: "codex_a\($0)", driver: "codex", hostAccent: nil) }
        let all = store.accents(environmentID: "mac", accounts: more + [work, personal])
        #expect(all["codex_work"] == color, "a new account must not recolour an old one")
        #expect(Set(all.values).count == 7, "accounts of one provider do not share a colour while there are enough")
        let agent = ProviderAccentStore.Account(instanceID: "acpRegistry_x", driver: "acpRegistry", hostAccent: nil)
        #expect(store.accents(environmentID: "mac", accounts: [agent]).isEmpty)
    }

    @Test func theHostsColourWinsThenTheChosenOne() {
        let store = store()
        var work = ProviderAccentStore.Account(instanceID: "codex_work", driver: "codex", hostAccent: nil)
        let assigned = store.accents(environmentID: "mac", accounts: [work])["codex_work"]
        store.choose("#112233", environmentID: "mac", instanceID: "codex_work")
        #expect(store.accents(environmentID: "mac", accounts: [work])["codex_work"] == "#112233")
        #expect(store.accents(environmentID: "other", accounts: [work])["codex_work"] != "#112233", "another machine is another account")
        work.hostAccent = "#ABCDEF"
        #expect(store.accents(environmentID: "mac", accounts: [work])["codex_work"] == "#ABCDEF")
        work.hostAccent = nil
        store.choose(nil, environmentID: "mac", instanceID: "codex_work")
        #expect(store.accents(environmentID: "mac", accounts: [work])["codex_work"] == assigned)
        #expect(ProviderAccentPalette.normalized("red") == nil)
        #expect(ProviderAccentPalette.normalized("#12345") == nil)
    }

    @Test func thePersonsOrderMovesTabsButNotTheStartAccount() throws {
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": [
            entry("codex", "codex", name: "Codex"), entry("grok", "grok", name: "Grok"), entry("codex_work", "codex", name: "work"),
        ]], environmentID: "mac")
        let before = models(catalog).map(\.providerInstanceID)
        func tabs() -> [String] { ComposerPickerState(models: models(catalog), config: ComposerConfiguration(modelID: "none")).providers }
        #expect(tabs() == ["codex", "codex_work", "grok"], "accounts of one provider stay together")
        #expect(catalog.updateAccountSettings(from: ["settings": [
            "providerOrder": ["grok", "codex_work", "codex"], "driverDefaultAccounts": ["codex": "codex_work"],
        ]], environmentID: "mac"))
        #expect(tabs() == ["grok", "codex_work", "codex"])
        #expect(models(catalog).map(\.providerInstanceID) == before, "the list new tasks read keeps the host's order")
        #expect(catalog.providerInstanceID(forModelID: "gpt-6", environmentID: "mac") == "codex")
        #expect(ComposerModelOption.resolve(in: models(catalog), modelID: "gpt-6")?.providerInstanceID == "codex")
    }

    @Test func anotherMachinesSettingsDoNotReorderThisOne() {
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": [entry("codex", "codex"), entry("grok", "grok")]], environmentID: "hub")
        #expect(!catalog.updateAccountSettings(from: ["machine": ["nodeId": "peer"], "settings": ["providerOrder": ["grok"]]], environmentID: "hub"))
        #expect(ComposerPickerState(models: models(catalog, "hub"), config: ComposerConfiguration(modelID: "none")).providers == ["codex", "grok"])
    }

    @Test func aPausedAccountIsLeftOutUnlessItRuns() {
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": [entry("codex", "codex"), entry("codex_work", "codex")]], environmentID: "mac")
        catalog.updateAccountSettings(from: ["settings": ["pausedAccounts": ["codex": ["codex_work"]]]], environmentID: "mac")
        func providers(_ instance: String) -> [String] {
            ComposerPickerState(models: models(catalog), config: ComposerConfiguration(modelID: "gpt-6", providerInstanceID: instance)).providers
        }
        #expect(providers("codex") == ["codex"])
        #expect(providers("codex_work") == ["codex", "codex_work"])
        #expect(models(catalog).map(\.canStartWork) == [true, false], "a new task must not start on a paused account")
    }

    @Test func anUnnamedAccountGoesByItsSignInInEveryModelPicker() {
        let accounts = [
            entry("codex", "codex", extra: ["accountName": "Team Pro"]),
            entry("codex-2", "codex", extra: ["accountName": "bob@example.org"]),
            entry("codex-3", "codex", name: "Office", extra: ["accountName": "c•••@example.org"]),
        ]
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": accounts], environmentID: "mac")
        #expect(models(catalog).map(\.providerLabel) == ["Team Pro", "b•••@example.org", "Office"])
        #expect(LiveGoatCoreClientBotSettingsStore.parseBotModelChoices(from: accounts).map(\.providerLabel) == ["Team Pro", "b•••@example.org", "Office"])
    }

    /// The host leaves `displayName` out until the person names an account.
    @Test func unnamedAccountsReadLikeInSettings() {
        let catalog = LiveHostCatalogStore(accents: store())
        catalog.updateProviders(from: ["providers": [
            entry("claudeAgent", "claudeAgent"), entry("codex", "codex"), entry("codex-2", "codex"), entry("codex-3", "codex", name: "Codex"),
        ]], environmentID: "mac")
        #expect(models(catalog).map(\.providerLabel) == ["Claude", "Codex", "Codex 2", "Codex 3"])

        func linked(_ provider: String) -> [String?] { NewTaskFlowStore.linkedModels(models(catalog), provider: provider).map(\.providerInstanceID) }
        #expect(linked("claudeAgent") == ["claudeAgent"], "a link that names the driver still finds the renamed account")
        #expect(linked("claude") == ["claudeAgent"])
        #expect(linked("codex-2") == ["codex-2"])
        #expect(linked("codex") == ["codex"], "the account with that id comes before others of the driver")
        catalog.updateAccountSettings(from: ["settings": ["pausedAccounts": ["codex": ["codex"]]]], environmentID: "mac")
        #expect(linked("codex") == ["codex-2", "codex-3"], "a link never starts work on a paused account")
    }
}
