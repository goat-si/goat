import XCTest
@testable import GoatMobileiOSCore

/// Build 27: Stop, the empty dock, closing tabs and taking a device out of a thread.
@MainActor
final class Build27UseControlsTests: XCTestCase {
    private func loaded(
        _ service: PreviewRemoteBrowserService, surface: RemoteBrowserSurface = .browser
    ) async -> RemoteBrowserViewModel {
        let model = RemoteBrowserViewModel(service: service, threadId: "thread", surface: surface)
        await model.load()
        await waitUntilPolled("the agent's state") { model.agentActivity.emergencyStopped != nil }
        return model
    }

    func testStopNeedsALiveItemAndARunningStep() async {
        let service = PreviewRemoteBrowserService()
        let model = await loaded(service)
        await waitUntilPolled("the picture") { model.frame != nil }
        XCTAssertTrue(model.showsStop)
        await service.pushUnavailable(tabId: "tab-agent-1", reason: "private")
        await waitUntilPolled("the curtain") { model.frame == nil }
        XCTAssertTrue(model.showsStop, "the page is still live behind the curtain")
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: false))
        await waitUntilPolled("the step ends") { !model.agentActivity.stepRunning }
        XCTAssertFalse(model.showsStop)
        model.teardown()
    }

    func testAnEmergencyStopIsReportedByTheComputer() async {
        let service = PreviewRemoteBrowserService()
        let model = await loaded(service, surface: .desktop)
        await waitUntilPolled("the picture") { model.frame != nil }
        await service.setAgentActivity(.init(stepRunning: true, emergencyStopped: true))
        await service.pushUnavailable(tabId: "tab-agent-1", reason: "paused")
        await waitUntilPolled("the stop") { model.unavailableReason == .stopped }
        XCTAssertTrue(model.isStopped)
        XCTAssertFalse(model.showsStop)
        model.teardown()
    }

    /// A desktop that restarted keeps the record of a tab that is gone (audit B2).
    func testATabClosedHereStaysClosedUntilTheHostAgrees() async throws {
        let stack = try await Build27LiveStack.make(["env"])
        func host(_ root: [String: Any]) { stack.emit("env", root) }
        let tab: [String: Any] = [
            "type": "browser_tab_owner", "subId": "s", "threadId": "thr", "tabId": "a", "owner": "agent", "sequence": 3, "closed": false,
        ]
        host(tab)
        stack.bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let service = LiveRemoteBrowserService(client: stack.client, environmentID: "env")
        let before = try await service.listTabs(threadId: "thr")
        XCTAssertEqual(before.map(\.id), ["a"])
        try await service.closeTab(threadId: "thr", tabId: "a")
        host(tab)
        host(["type": "browser_tab_owners_caught_up", "subId": "s", "threadId": "thr", "tabsComplete": true])
        let stale = try await service.listTabs(threadId: "thr")
        XCTAssertTrue(stale.isEmpty)
        host(["type": "browser_tab_owners_caught_up", "subId": "s", "threadId": "thr", "tabsComplete": true])
        host(tab)
        let reopened = try await service.listTabs(threadId: "thr")
        XCTAssertEqual(reopened.map(\.id), ["a"], "the host listed the thread without it, so the name is free again")
    }

    // MARK: Devices

    private func device(_ client: PreviewDevicePreviewClient) async -> DevicePreviewViewModel {
        let timer = ManualTimer()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client, sleeper: { _ in try await timer.park() }
        )
        await model.load()
        return model
    }

    func testRemoveFromThreadLeavesTheDeviceOnAndMovesOn() async throws {
        let client = PreviewDevicePreviewClient()
        let model = await device(client)
        let first = try XCTUnwrap(model.selectedPreview?.key)
        XCTAssertTrue(model.canRemoveFromThread)
        await model.removeFromThread()
        let calls = await client.calls
        XCTAssertTrue(calls.contains(.remove(first, threadId: DeviceServiceSnapshot.previewThreadId)))
        XCTAssertFalse(calls.contains(.shutdown(first)))
        XCTAssertNotEqual(model.selectedPreview?.key, first)
        model.stop()
    }

    func testTheLiveClientProbesBeforeItOffersRemove() async throws {
        let stack = try await Build27LiveStack.make(["env"])
        let client = LiveDevicePreviewClient(client: stack.client, environmentID: "env")
        let key = ThreadDevicePreviews.key(hostId: "local", deviceId: "SIM")
        for (probe, post, offered) in [(404, 404, false), (405, 200, true)] {
            stack.bridge.penHttpRequestHandler = { request in
                XCTAssertEqual(request.path, "/api/device/close")
                return PenHttpUploadResponse(status: request.method == "GET" ? probe : post, body: "{}")
            }
            let can = await client.canRemoveDevices()
            XCTAssertEqual(can, offered)
            do {
                try await client.removeFromThread(threadId: "thr", deviceKey: key)
                XCTAssertTrue(offered)
            } catch {
                XCTAssertEqual(error as? DevicePreviewError, .unsupported)
                XCTAssertFalse(offered)
            }
        }
        let sent = try XCTUnwrap(stack.bridge.recordedPenHttpRequests.last { $0.method == "POST" }?.bodyText)
        let body = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent))
        XCTAssertEqual(body["threadId"] as? String, "thr")
        XCTAssertEqual(body["hostId"] as? String, "local")
        XCTAssertEqual(body["deviceId"] as? String, "SIM")
        XCTAssertNil(body["shutdown"])
    }
}
