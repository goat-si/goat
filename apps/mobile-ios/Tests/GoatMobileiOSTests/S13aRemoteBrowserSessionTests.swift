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
        for _ in 0..<100 { await Task.yield() }
        let count = await probe.count()
        XCTAssertEqual(count, 0, "failed loads must wait for a session change, not a timer")
        model.teardown()
    }

    func testDisconnectDropsFrameAndOnlyNewGenerationReloads() async {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        for _ in 0..<10_000 {
            if model.frame != nil { break }
            await Task.yield()
        }
        XCTAssertNotNil(model.frame)
        await service.setOffline(true)
        for _ in 0..<10_000 {
            if model.unavailableReason == .disconnected { break }
            await Task.yield()
        }
        XCTAssertEqual(model.unavailableReason, .disconnected)
        XCTAssertNil(model.frame)
        await service.setOffline(false)
        for _ in 0..<10_000 {
            if model.frame != nil { break }
            await Task.yield()
        }
        XCTAssertNotNil(model.frame)
        let reconnectedCalls = await service.capabilityCallCount()
        XCTAssertEqual(reconnectedCalls, 2)
        await service.pushSessionState(.connected(generation: 1))
        for _ in 0..<100 { await Task.yield() }
        let duplicateCalls = await service.capabilityCallCount()
        XCTAssertEqual(duplicateCalls, 2)
        model.teardown()
        await service.pushSessionState(.connected(generation: 2))
        for _ in 0..<100 { await Task.yield() }
        let afterTeardown = await service.capabilityCallCount()
        XCTAssertEqual(afterTeardown, 2)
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
