import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class IndependentEnvironmentSource: SettingsProviderEnvironmentServing {
    var holdFirst = false
    var failFirst = false
    private var entered = false
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    func waitForFirst() async { if !entered { await withCheckedContinuation { enteredWaiter = $0 } } }
    func releaseFirst() { releaseWaiter?.resume(); releaseWaiter = nil }
    func value(_ id: String, allowed: Bool = true) -> SettingsProviderEnvironment {
        .init(id: id, label: id, canManageProviders: allowed, canMutateProviderInstance: allowed,
              canRefreshProviders: allowed, canRemoveAuthMethod: allowed, supportsProviderInstancePreconditions: true,
              providerInstances: [:], providers: [])
    }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        if environmentID == "a" && holdFirst {
            entered = true; enteredWaiter?.resume(); enteredWaiter = nil
            await withCheckedContinuation { releaseWaiter = $0 }
        }
        if environmentID == "a" && failFirst { throw GoatCoreError.rpcFailure(message: "offline") }
        return value(environmentID)
    }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let update = value(environmentID, allowed: false)
        return AsyncThrowingStream { $0.yield(update); $0.finish() }
    }
}

@MainActor
@Suite("Independent provider environment loading")
struct SettingsProviderIndependentLoadsTests {
    @Test func heldFirstRequestDoesNotBlockAnotherEnvironment() async throws {
        let source = IndependentEnvironmentSource(); source.holdFirst = true
        let model = SettingsProviderAccountsPageModel(available: ["a", "b"], selected: ["a", "b"], requested: nil, source: source)
        let load = Task { await model.load() }
        await source.waitForFirst()
        let clock = ContinuousClock(); let deadline = clock.now.advanced(by: .seconds(2))
        while !model.environments.contains(where: { $0.id == "b" }) && clock.now < deadline {
            // discipline-allow: test-fixed-sleep bounded polling for independent publication; no child process
            try await Task.sleep(for: .milliseconds(10))
        }
        let secondWasVisible = model.environments.contains(where: { $0.id == "b" })
        source.releaseFirst(); await load.value
        #expect(secondWasVisible)
    }
    @Test func failedReloadKeepsDataAndWatcherCanStillUpdateIt() async {
        let source = IndependentEnvironmentSource()
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: source)
        await model.load(); source.failFirst = true
        await model.load()
        #expect(model.environments.map(\.id) == ["a"])
        #expect(model.errorMessage != nil)
        await model.watch(environmentID: "a")
        #expect(model.environments.first?.canManageProviders == false)
    }
}
