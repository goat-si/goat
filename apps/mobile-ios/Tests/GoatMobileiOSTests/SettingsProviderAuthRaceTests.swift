import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class ProviderAuthRaceSource: SettingsProviderAuthServing {
    private var continuation: AsyncThrowingStream<SettingsProviderAuthState, any Error>.Continuation?
    private var streamReady = false
    private var streamWaiter: CheckedContinuation<Void, Never>?
    private var commandReady = false
    private var commandWaiter: CheckedContinuation<Void, Never>?
    private var commandRelease: CheckedContinuation<Void, Never>?
    func waitForStream() async { if streamReady { return }; await withCheckedContinuation { streamWaiter = $0 } }
    func waitForCommand() async { if commandReady { return }; await withCheckedContinuation { commandWaiter = $0 } }
    func releaseCommand() { commandRelease?.resume(); commandRelease = nil }
    func emit(_ state: SettingsProviderAuthState) { continuation?.yield(state) }
    func watch(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let (stream, continuation) = AsyncThrowingStream<SettingsProviderAuthState, any Error>.makeStream()
        self.continuation = continuation; streamReady = true
        streamWaiter?.resume(); streamWaiter = nil
        return stream
    }
    func start(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        commandReady = true; commandWaiter?.resume(); commandWaiter = nil
        await withCheckedContinuation { commandRelease = $0 }
        return .init(instanceID: instanceID, phase: "waiting", flowID: "flow", authorizationURL: nil, message: nil, methods: [], interaction: nil)
    }
    func logout(environmentID: String, instanceID: String) async throws {}
}
@MainActor
private final class ProviderAuthRefreshSignal {
    private var signaled = false
    private var waiter: CheckedContinuation<Void, Never>?
    func wait() async { if signaled { return }; await withCheckedContinuation { waiter = $0 } }
    func signal() { signaled = true; waiter?.resume(); waiter = nil }
}

/// The subscription is the displayed authority (SettingsProviderAccountsRouteScreen.tsx:236-253).
@MainActor
@Suite("Provider auth state races")
struct SettingsProviderAuthRaceTests {
    /// The view stops asking the moment the sign-in begins; the request must still run to its answer.
    @Test func theSignInOfANewAccountOpensOnceAndSurvivesTheViewsTrigger() async {
        let source = ProviderAuthRaceSource()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: source, canManage: { true })
        let watcher = Task { await model.watch() }
        await source.waitForStream()
        source.emit(.init(instanceID: "p", phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil))
        while model.state == nil { await Task.yield() }
        var finished = 0
        let opening = model.openSignInOnce(status: "unauthenticated") { finished += 1 }
        await source.waitForCommand()
        #expect(finished == 0, "the page keeps its trigger until the computer answered")
        #expect(model.openSignInOnce(status: "unauthenticated") { finished += 1 } == nil)
        source.releaseCommand()
        await opening?.value
        #expect(model.state?.flowID == "flow")
        #expect(finished == 1)
        watcher.cancel(); await watcher.value
    }

    @Test func olderCommandResponseCannotOverwriteNewerStreamState() async {
        let source = ProviderAuthRaceSource()
        let refreshed = ProviderAuthRefreshSignal()
        let model = SettingsProviderAccountViewModel(environmentID: "e", instanceID: "p", auth: source,
                                                     canManage: { true }, onChange: { refreshed.signal() })
        let watcher = Task { await model.watch() }
        await source.waitForStream()
        let command = Task { await model.start(methodID: nil) }
        await source.waitForCommand()
        source.emit(.init(instanceID: "p", phase: "succeeded", flowID: "flow", authorizationURL: nil, message: nil, methods: [], interaction: nil))
        await refreshed.wait()
        source.releaseCommand(); await command.value
        #expect(model.state?.phase == "succeeded")
        watcher.cancel(); await watcher.value
    }
}
