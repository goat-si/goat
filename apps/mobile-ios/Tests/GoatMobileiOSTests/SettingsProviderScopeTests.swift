import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderScopeSource: SettingsProviderEnvironmentServing {
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        .init(id: environmentID, label: environmentID, canManageProviders: true, canMutateProviderInstance: true,
              canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
              providerInstances: [:], providers: [])
    }
}

/// RN settings-environment-filter.tsx:113-130 and SettingsProviderAccountsRouteScreen.tsx:62-76.
@MainActor
private final class PausedProviderScopeSource: SettingsProviderEnvironmentServing {
    private var entered = false
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    func waitUntilEntered() async {
        if entered { return }
        await withCheckedContinuation { enteredWaiter = $0 }
    }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        if !entered {
            entered = true; enteredWaiter?.resume(); enteredWaiter = nil
            await withCheckedContinuation { releaseWaiter = $0 }
        }
        return .init(id: environmentID, label: environmentID, canManageProviders: true, canMutateProviderInstance: true,
                     canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
                     providerInstances: [:], providers: [])
    }
}

@MainActor
@Suite("Provider accounts Settings scope")
struct SettingsProviderScopeTests {
    @Test func scopeChangesUpdateTheListWhileRetainingTheRequestedEnvironment() async {
        let model = SettingsProviderAccountsPageModel(available: ["a", "b", "c"], selected: ["a"], requested: "c", source: ProviderScopeSource())
        await model.load()
        #expect(model.environments.map(\.id) == ["c", "a"])
        model.updateTargets(available: ["a", "b", "c"], selected: ["b"])
        await model.load()
        #expect(model.environments.map(\.id) == ["c", "b"])
    }
    @Test func requestedMachineBecomingDisconnectedShowsMissing() async {
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: "a", source: ProviderScopeSource())
        model.updateTargets(available: [], selected: [])
        await model.load()
        #expect(model.environmentMissing)
        #expect(model.environments.isEmpty)
    }
    @Test func aScopeChangeDuringLoadCannotPublishStaleEnvironments() async {
        let source = PausedProviderScopeSource()
        let model = SettingsProviderAccountsPageModel(available: ["a", "b"], selected: ["a"], requested: nil, source: source)
        let first = Task { await model.load() }
        await source.waitUntilEntered()
        model.updateTargets(available: ["a", "b"], selected: ["b"])
        await model.load()
        source.release()
        await first.value
        #expect(model.environments.map(\.id) == ["b"])
    }

}
