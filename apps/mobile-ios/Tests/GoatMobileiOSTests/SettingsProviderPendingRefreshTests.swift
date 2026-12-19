import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderPendingRefreshSource: SettingsProviderAuthServing {
    let idle = SettingsProviderAuthState(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let idle = idle
        return AsyncThrowingStream { $0.yield(idle); $0.finish() }
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        .init(instanceID: instanceID, phase: "succeeded", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}
@MainActor
private final class ProviderRefreshDoor {
    private var entered = false
    private var waiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?
    func waitUntilEntered() async { if entered { return }; await withCheckedContinuation { waiter = $0 } }
    func block() async {
        entered = true; waiter?.resume(); waiter = nil
        await withCheckedContinuation { releaseWaiter = $0 }
    }
    func release() { releaseWaiter?.resume(); releaseWaiter = nil }
}

@MainActor
private final class ProviderTwoCommandSource: SettingsProviderAuthServing {
    let first = SettingsProviderAuthState(instanceID: "p", phase: "succeeded", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    let secondDoor: ProviderRefreshDoor
    var count = 0
    init(secondDoor: ProviderRefreshDoor) { self.secondDoor = secondDoor }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        count += 1
        if count == 2 { await secondDoor.block() }
        return first
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}

@MainActor
@Suite("Provider command pending state")
struct SettingsProviderPendingRefreshTests {
    @Test func successfulCommandStopsBeingPendingBeforePresentationReloadFinishes() async {
        let door = ProviderRefreshDoor()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: ProviderPendingRefreshSource(),
                                                     canManage: { true }, onChange: { await door.block() })
        await model.watch()
        let command = Task { await model.chooseSignIn() }
        await door.waitUntilEntered()
        #expect(!model.pending)
        door.release(); await command.value
    }
    @Test func anOlderRefreshCannotClearANewerCommandPendingState() async {
        let refreshDoor = ProviderRefreshDoor()
        let secondDoor = ProviderRefreshDoor()
        let source = ProviderTwoCommandSource(secondDoor: secondDoor)
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: source,
                                                     canManage: { true }, onChange: { if source.count == 1 { await refreshDoor.block() } })
        let first = Task { await model.start(methodID: nil) }
        await refreshDoor.waitUntilEntered()
        guard !model.pending else {
            Issue.record("First command remained pending during refresh")
            refreshDoor.release(); await first.value
            return
        }
        let second = Task { await model.start(methodID: nil) }
        await secondDoor.waitUntilEntered()
        refreshDoor.release(); await first.value
        #expect(model.pending)
        secondDoor.release(); await second.value
        #expect(!model.pending)
    }

}
