import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private struct StreamingProviderEnvironment: SettingsProviderEnvironmentServing {
    let initial: SettingsProviderEnvironment
    let update: SettingsProviderEnvironment
    func load(environmentID: String) async throws -> SettingsProviderEnvironment { initial }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let update = update
        return AsyncThrowingStream { $0.yield(update); $0.finish() }
    }
}

@MainActor
private final class RacingProviderEnvironment: SettingsProviderEnvironmentServing {
    let initial: SettingsProviderEnvironment
    let update: SettingsProviderEnvironment
    var pauseNext = false
    private var entered = false
    private var waiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    init(initial: SettingsProviderEnvironment, update: SettingsProviderEnvironment) { self.initial = initial; self.update = update }
    func waitUntilEntered() async {
        if entered { return }
        await withCheckedContinuation { waiter = $0 }
    }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        if pauseNext {
            pauseNext = false; entered = true; waiter?.resume(); waiter = nil
            await withCheckedContinuation { releaseWaiter = $0 }
        }
        return initial
    }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let update = update
        return AsyncThrowingStream { $0.yield(update); $0.finish() }
    }
}

@MainActor
private final class RetryingProviderEnvironment: SettingsProviderEnvironmentServing {
    let value: SettingsProviderEnvironment
    var fails = true
    init(_ value: SettingsProviderEnvironment) { self.value = value }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment { value }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        if fails { throw GoatCoreError.rpcFailure(message: "Connection interrupted") }
        let value = value
        return AsyncThrowingStream { $0.yield(value); $0.finish() }
    }
}

@MainActor
private final class MultiProviderRaceSource: SettingsProviderEnvironmentServing {
    let first: SettingsProviderEnvironment
    let second: SettingsProviderEnvironment
    let firstUpdate: SettingsProviderEnvironment
    var pauseSecond = false
    private var entered = false
    private var waiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    init(first: SettingsProviderEnvironment, second: SettingsProviderEnvironment, firstUpdate: SettingsProviderEnvironment) {
        self.first = first; self.second = second; self.firstUpdate = firstUpdate
    }
    func waitUntilEntered() async { if entered { return }; await withCheckedContinuation { waiter = $0 } }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
    func load(environmentID: String) async throws -> SettingsProviderEnvironment {
        if environmentID == "b" && pauseSecond {
            pauseSecond = false; entered = true; waiter?.resume(); waiter = nil
            await withCheckedContinuation { releaseWaiter = $0 }
        }
        return environmentID == "a" ? first : second
    }
    func watch(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let value = firstUpdate
        return AsyncThrowingStream { $0.yield(value); $0.finish() }
    }
}

/// RN providersByEnvironmentAtom updates the screen when a host snapshot changes (SettingsProviderAccountsRouteScreen.tsx:62-64,106-113).
@MainActor
@Suite("Provider environment updates")
struct SettingsProviderEnvironmentUpdatesTests {
    private func environment(_ id: String, permitted: Bool) -> SettingsProviderEnvironment {
        .init(id: id, label: id, canManageProviders: permitted, canMutateProviderInstance: permitted,
              canRefreshProviders: permitted, canRemoveAuthMethod: permitted, supportsProviderInstancePreconditions: true,
              providerInstances: [:], providers: [])
    }
    @Test func hostSnapshotUpdatesPermissionForTheCurrentMachine() async {
        let source = StreamingProviderEnvironment(initial: environment("a", permitted: true), update: environment("a", permitted: false))
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: source)
        await model.load(); await model.watch(environmentID: "a")
        #expect(!model.canManage(environmentID: "a"))
    }
    @Test func updateForDifferentMachineIsRejected() async {
        let source = StreamingProviderEnvironment(initial: environment("a", permitted: true), update: environment("b", permitted: false))
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: source)
        await model.load(); await model.watch(environmentID: "a")
        #expect(model.environments.map(\.id) == ["a"])
        #expect(model.errorMessage != nil)
    }
    @Test func olderLoadCannotOverwriteANewerHostUpdate() async {
        let source = RacingProviderEnvironment(initial: environment("a", permitted: true), update: environment("a", permitted: false))
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: source)
        await model.load(); source.pauseNext = true
        let load = Task { await model.load() }
        await source.waitUntilEntered()
        await model.watch(environmentID: "a")
        source.release(); await load.value
        #expect(!model.canManage(environmentID: "a"))
    }

    @Test func subscriptionErrorRemainsVisibleUntilAResubscriptionSucceeds() async {
        let value = environment("a", permitted: true)
        let source = RetryingProviderEnvironment(value)
        let model = SettingsProviderAccountsPageModel(available: ["a"], selected: ["a"], requested: nil, source: source)
        await model.load(); await model.watch(environmentID: "a")
        #expect(model.errorMessage != nil)
        await model.load()
        #expect(model.errorMessage != nil)
        source.fails = false
        await model.watch(environmentID: "a")
        #expect(model.errorMessage == nil)
    }

    @Test func updateDuringAnotherMachineLoadIsNotOverwritten() async {
        let source = MultiProviderRaceSource(first: environment("a", permitted: true), second: environment("b", permitted: true), firstUpdate: environment("a", permitted: false))
        let model = SettingsProviderAccountsPageModel(available: ["a", "b"], selected: ["a", "b"], requested: nil, source: source)
        await model.load(); source.pauseSecond = true
        let load = Task { await model.load() }
        await source.waitUntilEntered()
        await model.watch(environmentID: "a")
        source.release(); await load.value
        #expect(!model.canManage(environmentID: "a"))
    }

}
