import XCTest
@testable import GoatMobileiOSCore

private actor RetrySleepProbe {
    private var calls = 0
    func record() { calls += 1 }
    func count() -> Int { calls }
}

@MainActor
final class S13aRemoteBrowserSessionTests: XCTestCase {
    func testFailedLoadDoesNotScheduleTimerRetry() async {
        let service = PreviewRemoteBrowserService()
        await service.setOffline(true)
        let probe = RetrySleepProbe()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", sleep: { _ in
            await probe.record()
        })
        await model.load()
        // load() returns after the failed attempt has settled, and the model has no timer-retry path that calls
        // `sleep`; the probe is checked right away instead of after an arbitrary number of yields.
        XCTAssertNotEqual(model.loadState, .live)
        let count = await probe.count()
        XCTAssertEqual(count, 0, "failed loads must wait for a session change, not a timer")
        model.teardown()
    }

    func testDisconnectDropsFrameAndOnlyNewGenerationReloads() async {
        let probe = SessionEndProbeService()
        let service = probe.base
        let model = RemoteBrowserViewModel(service: probe, threadId: "thread")
        await model.load()
        guard await waitUntilObserved("first frame", { model.frame != nil }) else { return model.teardown() }
        await service.setOffline(true)
        guard await waitUntilObserved("disconnect", { model.unavailableReason == .disconnected }) else { return model.teardown() }
        XCTAssertNil(model.frame)
        await service.setOffline(false)
        guard await waitUntilObserved("frame after reconnect", { model.frame != nil }) else { return model.teardown() }
        let reconnectedCalls = await service.capabilityCallCount()
        XCTAssertEqual(reconnectedCalls, 2)
        // A repeat of the current generation must not reload. The session stream is ordered, so a disconnect sent
        // after it is a marker: once the model shows the disconnect it has already handled the duplicate.
        await service.pushSessionState(.connected(generation: 1))
        await service.pushSessionState(.disconnected)
        guard await waitUntilObserved("marker after the duplicate generation", { model.unavailableReason == .disconnected }) else {
            return model.teardown()
        }
        let duplicateCalls = await service.capabilityCallCount()
        XCTAssertEqual(duplicateCalls, 2)
        // Teardown ends the model's session subscription; wait for that event, then a new generation cannot reach it.
        model.teardown()
        guard await probe.waitForSessionEnd() else { return }
        await service.pushSessionState(.connected(generation: 2))
        let afterTeardown = await service.capabilityCallCount()
        XCTAssertEqual(afterTeardown, 2)
    }
}

/// Forwards to the preview service and reports when a subscriber's session stream ends (teardown cancelled it).
private actor SessionEndProbeService: RemoteBrowserServiceProtocol {
    nonisolated let base = PreviewRemoteBrowserService()
    private nonisolated let ended = AsyncStream<Void>.makeStream()

    nonisolated func sessionStates() -> AsyncStream<RemoteBrowserSessionState> {
        let upstream = base.sessionStates()
        let endedContinuation = ended.continuation
        return AsyncStream { continuation in
            let relay = Task {
                for await state in upstream { continuation.yield(state) }
                continuation.finish()
            }
            continuation.onTermination = { _ in
                relay.cancel()
                endedContinuation.yield(())
            }
        }
    }

    /// True once a session stream has ended; XCTFail and false if none ends within the timeout.
    nonisolated func waitForSessionEnd(
        timeout: Duration = .seconds(10), file: StaticString = #filePath, line: UInt = #line
    ) async -> Bool {
        let events = ended.stream
        let arrived = await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                for await _ in events { return true }
                return false
            }
            group.addTask {
                // discipline-allow: test-fixed-sleep bounded safety deadline only; the wait ends on the termination event
                try? await Task.sleep(for: timeout)
                return false
            }
            let first = await group.next() ?? false
            group.cancelAll()
            return first
        }
        if !arrived { XCTFail("the model's session stream did not end after teardown", file: file, line: line) }
        return arrived
    }

    func capabilities() async throws -> RemoteBrowserCapabilities { try await base.capabilities() }
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        try await base.liveAccess(surface: surface)
    }
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab] { try await base.listTabs(threadId: threadId) }
    nonisolated func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> { base.tabUpdates(threadId: threadId) }
    nonisolated func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        base.frames(surface: surface, threadId: threadId, tabId: tabId)
    }
    nonisolated func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?> {
        base.controlUpdates(surface: surface, threadId: threadId, tabId: tabId)
    }
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.takeControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.releaseControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 {
        try await base.sendInput(surface: surface, threadId: threadId, tabId: tabId, event: event, session: session)
    }
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? {
        try await base.navigate(threadId: threadId, tabId: tabId, url: url)
    }
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {
        try await base.stopBrowserControl(surface: surface, reason: reason)
    }
}

private actor OverlappingLoadsService: RemoteBrowserServiceProtocol {
    nonisolated let base = PreviewRemoteBrowserService()
    private var calls = 0
    private var held: CheckedContinuation<Void, Never>?

    nonisolated func sessionStates() -> AsyncStream<RemoteBrowserSessionState> { base.sessionStates() }
    func capabilities() async throws -> RemoteBrowserCapabilities {
        calls += 1
        if calls == 1 {
            await withCheckedContinuation { held = $0 }
            return RemoteBrowserCapabilities(wire: [])
        }
        return .all
    }
    func hasHeldLoad() -> Bool { held != nil }
    func releaseOldLoad() { held?.resume(); held = nil }
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess { .watchAndControl }
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab] { try await base.listTabs(threadId: threadId) }
    nonisolated func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> { base.tabUpdates(threadId: threadId) }
    nonisolated func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        base.frames(surface: surface, threadId: threadId, tabId: tabId)
    }
    nonisolated func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?> {
        base.controlUpdates(surface: surface, threadId: threadId, tabId: tabId)
    }
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.takeControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.releaseControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 {
        try await base.sendInput(surface: surface, threadId: threadId, tabId: tabId, event: event, session: session)
    }
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? {
        try await base.navigate(threadId: threadId, tabId: tabId, url: url)
    }
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {
        try await base.stopBrowserControl(surface: surface, reason: reason)
    }
}

extension S13aRemoteBrowserSessionTests {
    func testOlderLoadCannotOverwriteNewGeneration() async {
        let service = OverlappingLoadsService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        let oldLoad = Task { await model.load() }
        for _ in 0..<10_000 {
            if await service.hasHeldLoad() { break }
            await Task.yield()
        }
        let held = await service.hasHeldLoad()
        XCTAssertTrue(held)
        await service.base.pushSessionState(.connected(generation: 2))
        for _ in 0..<10_000 {
            if model.loadState == .live { break }
            await Task.yield()
        }
        XCTAssertEqual(model.loadState, .live)
        XCTAssertEqual(model.capabilities, .all)
        await service.releaseOldLoad()
        await oldLoad.value
        XCTAssertEqual(model.loadState, .live)
        XCTAssertEqual(model.capabilities, .all, "older generation must not overwrite the new load")
        model.teardown()
    }
}
