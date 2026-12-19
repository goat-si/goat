import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite @MainActor
struct UsageAccountRouteTests {
    @Test func accountRequestCarriesSelectedWindowAndEnvironmentScope() {
        let account = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30, kind: "rolling")])
        let request = usageAccountRequest(account: account, environmentIDs: ["a", "b"], canOpen: true)
        #expect(request == SettingsRouteRequest(.settingsUsageAccount, params: [
            "accountKey": "account", "windowId": "week", "windowKind": "rolling", "environmentIds": "a,b",
        ]))
        #expect(usageAccountRequest(account: account, environmentIDs: nil, canOpen: false) == nil)
    }

    @Test func remainingRowInvokesOnlyAnAvailableAccountRoute() throws {
        let account = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30, kind: "rolling")])
        var opened: SettingsRouteRequest?
        let action = try #require(usageAccountAction(account: account, environmentIDs: ["a", "b"], canOpen: true) { opened = $0 })
        action()
        #expect(opened == SettingsRouteRequest(.settingsUsageAccount, params: [
            "accountKey": "account", "windowId": "week", "windowKind": "rolling", "environmentIds": "a,b",
        ]))
        opened = nil
        #expect(usageAccountAction(account: account, environmentIDs: nil, canOpen: false) { opened = $0 } == nil)
        #expect(opened == nil)
    }

    @Test func accountDetailUsesSelectedEnvironmentsAndWindow() {
        let account = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30, kind: "rolling")])
        let snapshot = UsageSnapshot(environments: [
            .init(id: "a", label: "A", enabled: true, connected: true, limits: [account]),
        ])
        let model = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: [
            "accountKey": "account", "windowId": "week", "windowKind": "rolling", "environmentIds": "a",
        ]), initialSnapshot: snapshot)
        #expect(model.account == account)
        #expect(model.window?.id == "week")
        let differentWindow = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: [
            "accountKey": "account", "windowId": "week", "windowKind": "fixed",
        ]), initialSnapshot: snapshot)
        #expect(differentWindow.window == nil)
        let missing = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: [
            "accountKey": "account", "environmentIds": "b",
        ]), initialSnapshot: snapshot)
        #expect(missing.account == nil)
    }

    @Test func accountPoolsSourcesButKeepsOneReadingAcrossSelectedEnvironments() {
        let first = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "day", label: "Day", usedPercent: 20, kind: "rolling")], signedInLabels: ["Studio"])
        let second = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30, kind: "rolling")], signedInLabels: ["Laptop"])
        let snapshot = UsageSnapshot(environments: [
            .init(id: "a", label: "Studio", enabled: true, connected: true, limits: [first]),
            .init(id: "b", label: "Laptop", enabled: true, connected: true, limits: [second]),
        ])
        let model = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: [
            "accountKey": "account", "windowId": "week", "windowKind": "rolling", "environmentIds": "a,b",
        ]), initialSnapshot: snapshot)
        #expect(model.account?.signedInLabels == ["Studio", "Laptop"])
        #expect(model.account?.windows.map(\.id) == ["day"])
        #expect(model.window == nil)
    }

    @Test func redeemUsesTheSelectedAccountAndRefreshes() async {
        let account = UsageLimitAccount(id: "account", provider: .codex, name: "Codex")
        let snapshot = UsageSnapshot(environments: [.init(id: "a", label: "A", enabled: true, connected: true, limits: [account])])
        let service = AccountCreditService(snapshot: snapshot)
        let model = UsageAccountViewModel(request: .init(.settingsUsageAccount, params: ["accountKey": "account"]),
                                          service: service, initialSnapshot: snapshot)
        await model.redeemCredit()
        #expect(await service.redeemed == "account")
        #expect(await service.loadCount == 1)
        #expect(model.creditStatus == UsageFormatting.resetCreditOutcome(.reset))
    }

    @Test func accountCanCarrySpendCapAndPoolRestoreDetails() {
        let account = UsageLimitAccount(id: "account", provider: .codex, name: "Codex",
            windows: [.init(id: "week", label: "Week", usedPercent: 30, kind: "rolling", restoresPercent: 20)],
            zeroSpendCap: true)
        #expect(account.zeroSpendCap == true)
        #expect(account.windows.first?.restoresPercent == 20)
    }
}

private actor AccountCreditService: UsageServiceProtocol {
    let snapshot: UsageSnapshot
    var redeemed: String?
    var loadCount = 0
    init(snapshot: UsageSnapshot) { self.snapshot = snapshot }
    func loadUsage(window: UsageWindow) async throws -> UsageSnapshot { loadCount += 1; return snapshot }
    func consumeResetCredit(accountID: String) async throws -> UsageResetCreditOutcome { redeemed = accountID; return .reset }
}
