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

    func testNothingOpenLeavesAQuietDock() async {
        let service = PreviewRemoteBrowserService(tabs: [])
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: false))
        let model = await loaded(service)
        await waitUntilPolled("the host's answer") { model.streamUnavailableReason == .tabClosed }
        XCTAssertTrue(model.showsEmptyState)
        XCTAssertTrue(model.showsAddressBar)
        XCTAssertFalse(model.showsDockControls)
        XCTAssertFalse(model.showsStop)
        XCTAssertNil(model.statusNotice)

        await service.setAgentActivity(.init(stepRunning: true, emergencyStopped: false))
        await waitUntilPolled("a step") { model.agentActivity.stepRunning }
        XCTAssertFalse(model.showsStop, "a step elsewhere leaves nothing here to stop")
        model.teardown()

        let desktop = await loaded(PreviewRemoteBrowserService(tabs: []), surface: .desktop)
        await waitUntilPolled("no window") { desktop.showsEmptyState }
        XCTAssertFalse(desktop.showsDock)
        XCTAssertEqual(desktop.unavailableReason?.message(for: .desktop), "No open window")
        desktop.teardown()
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

    func testResumingOnTheComputerEndsTheNoticeHere() async {
        let service = PreviewRemoteBrowserService()
        let model = await loaded(service)
        await waitUntilPolled("the picture") { model.frame != nil }
        await model.emergencyStop()
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: true))
        await waitUntilPolled("the computer agrees") { model.agentActivity.emergencyStopped == true }
        XCTAssertNotNil(model.browserStoppedNotice)
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: false))
        await waitUntilPolled("resumed there") { model.browserStoppedNotice == nil }
        XCTAssertFalse(model.isStopped)
        model.teardown()
    }

    func testStopStaysThroughShortPausesBetweenSteps() {
        var linger = RemoteBrowserStepLinger()
        XCTAssertFalse(linger.isRunning(false))
        XCTAssertEqual([true, false, false, true, false, false, false].map { linger.isRunning($0) }, [true, true, true, true, true, true, false])
    }

    func testClosingTheLastTabReturnsToTheThread() async {
        let service = PreviewRemoteBrowserService(tabs: [.init(id: "a", owner: .agent), .init(id: "b", owner: .agent)])
        let model = await loaded(service)
        let first = await model.closeActiveTab()
        XCTAssertTrue(first)
        XCTAssertFalse(model.closedLastTab)
        XCTAssertEqual(model.activeTabId, "b")
        let second = await model.closeActiveTab()
        XCTAssertTrue(second)
        XCTAssertTrue(model.closedLastTab)
        model.teardown()
    }

    func testATabThatClosesByItselfKeepsTheScreen() async {
        let service = PreviewRemoteBrowserService(tabs: [.init(id: "a", owner: .agent)])
        await service.setAgentActivity(.init(stepRunning: false, emergencyStopped: false))
        let model = await loaded(service)
        await service.hostClosedTab("a")
        await waitUntilPolled("nothing open") { model.showsEmptyState }
        XCTAssertFalse(model.closedLastTab)
        model.teardown()
    }

    func testAnUnknownTabStaysOnlyWhileItIsOnScreen() {
        let tabs = [RemoteBrowserTab(id: "a", owner: .unknown), RemoteBrowserTab(id: "b", owner: .unknown), RemoteBrowserTab(id: "c", owner: .agent)]
        XCTAssertEqual(RemoteBrowserTabs.shown(tabs).map(\.id), ["c"])
        XCTAssertEqual(RemoteBrowserTabs.shown(tabs, keeping: "a").map(\.id), ["a", "c"])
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

    func testTheLiveServiceReadsTheRunningStep() async throws {
        let stack = try await Build27LiveStack.make(["env"])
        stack.emit("env", ["type": "computer_use_state", "emergencyStopped": true])
        let service = LiveRemoteBrowserService(client: stack.client, environmentID: "env")
        var first: RemoteBrowserAgentActivity?
        for await activity in service.agentActivity(threadId: "thr") {
            first = activity
            break
        }
        XCTAssertEqual(first, .init(stepRunning: false, emergencyStopped: true))
    }

    // MARK: Float card

    /// P0-2: the card's close mark hides the preview on this phone and leaves the tab open on the computer, for a phone that
    /// may control the browser and for one that may only watch.
    func testTheCardHidesItsPreviewAndLeavesTheTabOpen() async {
        let service = PreviewRemoteBrowserService(tabs: [.init(id: "a", owner: .agent), .init(id: "u", owner: .unknown)])
        let feeder = LiveBrowserFloatFeeder(service: service, threadId: "thread", dismissals: RemoteBrowserFloatDismissals())
        feeder.start()
        await waitUntilPolled("one card") { feeder.model.cards.map(\.tabId) == ["a"] }
        feeder.hide(tabId: "a")
        XCTAssertTrue(feeder.model.cards.isEmpty)
        let closed = await service.closedTabIDs()
        XCTAssertEqual(closed, [])
        feeder.stop()

        let watched = PreviewRemoteBrowserService(liveAccess: .viewOnly)
        let watcher = LiveBrowserFloatFeeder(service: watched, threadId: "thread", dismissals: RemoteBrowserFloatDismissals())
        watcher.start()
        await waitUntilPolled("cards") { !watcher.model.cards.isEmpty }
        let shown = watcher.model.visibleCard?.tabId
        watcher.hide(tabId: shown ?? "")
        XCTAssertNotEqual(watcher.model.visibleCard?.tabId, shown)
        let watchedClosed = await watched.closedTabIDs()
        XCTAssertEqual(watchedClosed, [])
        watcher.stop()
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

    func testTheOpenScreenFollowsTheDeviceList() async throws {
        let client = PreviewDevicePreviewClient()
        let model = await device(client)
        let first = try XCTUnwrap(model.selectedPreview?.key)
        var rest = DeviceServiceSnapshot.preview
        rest.sessions.removeAll { ThreadDevicePreviews.key(hostId: $0.hostId, deviceId: $0.deviceId) == first }
        await client.setSnapshot(rest)
        await model.recheck()
        XCTAssertNotEqual(model.selectedPreview?.key, first)
        XCTAssertFalse(model.shouldClose)
        await client.setLoadFailure(.transport("offline"))
        await model.recheck()
        XCTAssertEqual(model.loadState, .loaded, "a list that cannot be read says nothing about the devices")
        XCTAssertNotNil(model.selectedPreview)
        model.stop()
    }

    func testTheScreenAsksAgainWhileItIsOpen() async {
        let client = PreviewDevicePreviewClient()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client,
            sleeper: { ms in
                let isRecheck = ms == DevicePreviewViewModel.recheckIntervalMs
                // discipline-allow: test-fixed-sleep the model's injected clock; the test polls for the lists, no child process
                try await Task.sleep(for: isRecheck ? .milliseconds(1) : .seconds(3600))
            }
        )
        await model.load()
        let watch = Task { await model.watchDevices() }
        await waitUntilPolled("more lists") { await client.loadCount > 3 }
        watch.cancel()
        await watch.value
        model.stop()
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

    func testAListAskedForBeforeTheRemovalDoesNotBringTheDeviceBack() async throws {
        let client = PreviewDevicePreviewClient()
        let model = await device(client)
        let first = try XCTUnwrap(model.selectedPreview?.key)
        await client.holdNextLoad()
        let late = Task { await model.recheck() }
        await waitUntilPolled("the held list") { await client.isLoadHeld }
        await model.removeFromThread()
        XCTAssertFalse(model.previews.contains { $0.key == first })
        await client.resumeHeldLoad()
        await late.value
        XCTAssertFalse(model.previews.contains { $0.key == first })
        model.stop()
    }

    func testAnOlderComputerNeverShowsRemove() async {
        let client = PreviewDevicePreviewClient()
        await client.setRemovesDevices(false)
        let model = await device(client)
        XCTAssertFalse(model.offersRemove)
        XCTAssertFalse(model.canRemoveFromThread)
        model.stop()

        let refusing = PreviewDevicePreviewClient()
        let late = await device(refusing)
        await refusing.setActionFailure(.unsupported)
        await late.removeFromThread()
        XCTAssertFalse(late.offersRemove, "hidden once the computer answers that it has no such action")
        XCTAssertNotNil(late.alert)
        late.stop()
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

    // MARK: Words

    func testEveryNewWordIsInNineLanguages() throws {
        let catalog = try Build27LiveStack.catalog()
        let keys = RemoteBrowserL10n.Key.allCases.map(\.rawValue) + DevicePreviewL10n.Key.allCases.map(\.rawValue)
            + LiveVoiceCallServiceL10n.Key.allCases.map(\.rawValue) + TerminalL10n.Key.allCases.map(\.rawValue)
        for key in keys {
            XCTAssertEqual(catalog[key].map { Set($0) }, ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"], key)
        }
        XCTAssertEqual(RemoteBrowserUnavailableReason.disconnected.message(for: .browser, locale: Locale(identifier: "ko")), "다시 연결하는 중…")
        XCTAssertEqual(RemoteBrowserL10n.string(.stopBrowser, locale: Locale(identifier: "ko")), "브라우저 제어 중지")
    }
}
