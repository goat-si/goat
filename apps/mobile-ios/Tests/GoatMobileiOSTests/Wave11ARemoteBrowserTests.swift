import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Wave 11A native remote browser: view-model, service fixture and safety tests. Parity tables for the
/// coordinate mapper, address parser and gesture interpreter live in Wave11AParityGeometryTests and
/// Wave11AParityAddressGestureTests (written independently from the RN source on origin/goat2).
@MainActor
final class Wave11ARemoteBrowserTests: XCTestCase {
    private func makeViewModel(
        service: PreviewRemoteBrowserService = PreviewRemoteBrowserService()
    ) -> (RemoteBrowserViewModel, PreviewRemoteBrowserService) {
        let viewModel = RemoteBrowserViewModel(
            service: service,
            threadId: "thr-remote-browser",
            sleep: { _ in await Task.yield() }
        )
        return (viewModel, service)
    }

    private func waitUntil(
        _ message: String = "condition",
        _ condition: () async -> Bool
    ) async throws {
        for _ in 0..<100_000 {
            if await condition() { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for \(message)")
    }

    private func waitForFixture(
        _ message: String,
        service: PreviewRemoteBrowserService,
        _ condition: @escaping @MainActor () async -> Bool
    ) async throws {
        let events = await service.testEvents()
        var matched = false
        let waiter = Task { @MainActor in
            if await condition() { matched = true; return }
            for await _ in events {
                if await condition() { matched = true; return }
            }
        }
        for _ in 0..<100_000 {
            if matched { waiter.cancel(); return }
            await Task.yield()
        }
        waiter.cancel()
        XCTFail("Timed out waiting for \(message)")
    }

    private func loadLive(_ viewModel: RemoteBrowserViewModel) async throws {
        await viewModel.load()
        try await waitUntil("first frame") { viewModel.frame != nil }
    }

    private let container = CGSize(width: 390, height: 300)

    // MARK: Load, tabs, frames

    func testLoadSortsAgentTabsFirstAndShowsOnlyBrowserNumbers() async throws {
        let (viewModel, _) = makeViewModel()
        try await loadLive(viewModel)
        XCTAssertEqual(viewModel.loadState, .live)
        XCTAssertEqual(viewModel.tabs.map(\.owner), [.agent, .agent, .person])
        XCTAssertEqual(viewModel.activeTabId, viewModel.tabs.first?.id)
        XCTAssertEqual(viewModel.tabs.indices.map { viewModel.tabLabel(at: $0) }, ["Browser 1", "Browser 2", "Browser 3"])
        XCTAssertNotNil(viewModel.frameImage, "fixture JPEG must decode")
        XCTAssertTrue(viewModel.addressDraft.isEmpty, "address never mirrors the page URL (Rule 6)")
    }

    func testFramesAreMonotonicWithinOneSubscription() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let tab = try XCTUnwrap(viewModel.activeTabId)
        let first = try XCTUnwrap(viewModel.frame?.seq)
        await service.pushFrame(tabId: tab, seq: first + 5)
        try await waitUntil("newer frame") { viewModel.frame?.seq == first + 5 }
        await service.pushFrame(tabId: tab, seq: first + 2)
        await service.pushFrame(tabId: tab, seq: first + 6)
        try await waitUntil("frame after stale") { viewModel.frame?.seq == first + 6 }
        XCTAssertEqual(viewModel.droppedStaleFrameCount, 1)
    }

    func testTabSwitchClearsFrameInSameUpdateAndIgnoresOldSubscription() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let oldTab = try XCTUnwrap(viewModel.activeTabId)
        let newTab = viewModel.tabs[1].id
        viewModel.selectTab(newTab)
        XCTAssertNil(viewModel.frame, "no 1-frame flash of the previous tab")
        XCTAssertEqual(viewModel.activeTabId, newTab)
        await service.pushFrame(tabId: oldTab, seq: 999)
        try await waitUntil("new tab frame") { viewModel.frame?.tabId == newTab }
        XCTAssertNotEqual(viewModel.frame?.seq, 999)
        XCTAssertEqual(viewModel.frame?.tabId, newTab)
    }

    func testDisconnectedStreamShowsRNCopyAndResumesWhenFramesReturn() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let tab = try XCTUnwrap(viewModel.activeTabId)
        await service.pushUnavailable(tabId: tab, reason: "disconnected")
        try await waitUntil("disconnected") { viewModel.unavailableReason == .disconnected }
        XCTAssertNil(viewModel.frame)
        XCTAssertEqual(viewModel.unavailableReason?.message, "Browser viewer stopped. Reconnect to try again.")
        await service.pushFrame(tabId: tab, seq: 500)
        try await waitUntil("frame after reconnect") { viewModel.frame != nil }
        XCTAssertNil(viewModel.unavailableReason)
    }

    func testLoadFailureRetriesByItselfWhenTheMachineReturns() async throws {
        let service = PreviewRemoteBrowserService()
        await service.setOffline(true)
        let (viewModel, _) = makeViewModel(service: service)
        await viewModel.load()
        XCTAssertEqual(viewModel.loadState, .failed("Machine is not connected."))
        await service.setOffline(false)
        try await waitUntil("live after automatic retry") { viewModel.frame != nil }
        XCTAssertEqual(viewModel.loadState, .live)
    }

    // MARK: Control lease gate

    func testClicksAreBlockedWithoutControlLease() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        XCTAssertFalse(viewModel.hasControlLease)
        XCTAssertFalse(viewModel.handle(.click(x: 195, y: 150, clickCount: 1), containerSize: container))
        viewModel.goBack()
        viewModel.reload()
        viewModel.textDraft = "hello"
        viewModel.sendText()
        await viewModel.drainInputQueue()
        let inputs = await service.recordedInputs()
        XCTAssertTrue(inputs.isEmpty, "nothing reaches the host without a lease: \(inputs)")
        XCTAssertEqual(viewModel.blockedActionCount, 4)
    }

    func testTakeControlThenTapSendsLeftDownUpInViewportPixels() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let granted = await viewModel.takeControl()
        XCTAssertTrue(granted)
        XCTAssertTrue(viewModel.hasControlLease)
        let frame = try XCTUnwrap(viewModel.frame)
        let rect = try XCTUnwrap(RemoteBrowserCoordinateMapper.contentRect(
            containerWidth: container.width, containerHeight: container.height,
            mediaWidth: Double(frame.width), mediaHeight: Double(frame.height)
        ))
        XCTAssertTrue(viewModel.handle(
            .click(x: rect.x + rect.width / 2, y: rect.y + rect.height / 2, clickCount: 1),
            containerSize: container
        ))
        try await waitForFixture("two inputs", service: service) { await service.recordedInputs().count == 2 }
        let viewportWidth = viewModel.control?.viewportWidth ?? frame.viewportWidth ?? frame.width
        let viewportHeight = viewModel.control?.viewportHeight ?? frame.viewportHeight ?? frame.height
        let expectedX = Int((Double(viewportWidth) / 2 + 0.5).rounded(.down))
        let expectedY = Int((Double(viewportHeight) / 2 + 0.5).rounded(.down))
        let events = await service.recordedInputs().map(\.event)
        XCTAssertEqual(events, [
            .mouse(action: .down, x: expectedX, y: expectedY, button: .left, buttons: 1, clickCount: 1, modifiers: 0),
            .mouse(action: .up, x: expectedX, y: expectedY, button: .left, buttons: 0, clickCount: 1, modifiers: 0),
        ])
        XCTAssertEqual(viewModel.lastDispatchedActionSeq, 1, "one click is one action")
    }

    func testPressSendsOneClickAndScrollIsRefused() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        XCTAssertTrue(viewModel.handle(.click(x: 100, y: 100, clickCount: 2), containerSize: container))
        XCTAssertFalse(viewModel.handle(.scroll(x: 100, y: 100, deltaX: 0, deltaY: 10), containerSize: container))
        await viewModel.drainInputQueue()
        let events = await service.recordedInputs().map(\.event)
        XCTAssertEqual(events.count, 2)
        guard events.count == 2 else { return }
        guard case .mouse(.down, _, _, .left, 1, 1, 0) = events[0],
              case .mouse(.up, _, _, .left, 0, 1, 0) = events[1] else {
            return XCTFail("expected one single click")
        }
    }

    func testAgentTakingControlBackRevokesTheLeaseImmediately() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        let tab = try XCTUnwrap(viewModel.activeTabId)
        await service.setController(tabId: tab, controller: .agent)
        try await waitUntil("agent control") { viewModel.control?.controller == .agent }
        XCTAssertFalse(viewModel.hasControlLease)
        XCTAssertFalse(viewModel.handle(.click(x: 10, y: 10, clickCount: 1), containerSize: container))
    }

    func testAnotherViewerBlocksTakeControlWithNotice() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let tab = try XCTUnwrap(viewModel.activeTabId)
        await service.setController(tabId: tab, controller: .anotherViewer)
        try await waitUntil("another viewer") { viewModel.control?.controller == .anotherViewer }
        XCTAssertFalse(viewModel.canTakeControl)
        XCTAssertEqual(viewModel.statusNotice, "Another viewer is in control.")
    }

    func testClickInFlightCompletesOnItsTabAndLaterInputIsDroppedAfterSwitch() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        let oldTab = try XCTUnwrap(viewModel.activeTabId)
        await service.setPausesInput(true)
        XCTAssertTrue(viewModel.handle(.click(x: 50, y: 50, clickCount: 1), containerSize: container))
        XCTAssertTrue(viewModel.handle(.click(x: 120, y: 90, clickCount: 1), containerSize: container))
        try await waitForFixture("mouse-down in flight", service: service) { await service.pausedInputCount() == 1 }
        viewModel.selectTab(viewModel.tabs[1].id)
        await service.setPausesInput(false)
        await service.resumeInputs()
        await viewModel.drainInputQueue()
        let inputs = await service.recordedInputs()
        XCTAssertEqual(inputs.map(\.tabId), [oldTab, oldTab], "the sent down gets its up on the same tab")
        guard inputs.count == 2,
              case .mouse(.down, let downX, let downY, .left, 1, 1, 0) = inputs[0].event,
              case .mouse(.up, let upX, let upY, .left, 0, 1, 0) = inputs[1].event
        else { return XCTFail("expected one complete click: \(inputs)") }
        XCTAssertEqual(downX, upX)
        XCTAssertEqual(downY, upY)
        XCTAssertEqual(viewModel.blockedActionCount, 1, "the second click, queued before the switch, is dropped whole")
    }

    /// A session change means the old channel is gone and the new session never saw the mouse-down, so the rest of
    /// an in-flight click must not reach the replacement session (S13a C-Gate P1).
    func testClickInFlightNeverFinishesOnAReplacementSession() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setPausesInput(true)
        XCTAssertTrue(viewModel.handle(.click(x: 50, y: 50, clickCount: 1), containerSize: container))
        try await waitForFixture("mouse-down in flight", service: service) { await service.pausedInputCount() == 1 }
        await service.setOffline(true)
        try await waitUntil("disconnected") { viewModel.unavailableReason == .disconnected }
        await service.setOffline(false)
        try await waitUntil("new session frame") { viewModel.frame != nil }
        await service.setPausesInput(false)
        await service.resumeInputs()
        await viewModel.drainInputQueue()
        let actions = await service.recordedInputs().compactMap { input -> RemoteBrowserMouseAction? in
            if case let .mouse(action, _, _, _, _, _, _) = input.event { return action }
            return nil
        }
        XCTAssertEqual(actions, [.down], "the mouse-up of the old session's click never reaches the new session")
    }

    /// The service may replace its connection before the view model hears about it. The send itself is bound to
    /// the session its first event went out on, so the mouse-up is refused there (S13a C-Gate round 2 P1).
    func testClickInFlightIsRefusedByTheServiceBeforeTheSessionChangeIsAnnounced() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setPausesInput(true)
        XCTAssertTrue(viewModel.handle(.click(x: 50, y: 50, clickCount: 1), containerSize: container))
        try await waitForFixture("mouse-down in flight", service: service) { await service.pausedInputCount() == 1 }
        await service.replaceConnectionBeforeAnnouncing()
        await service.setPausesInput(false)
        await service.resumeInputs()
        await viewModel.drainInputQueue()
        let actions = await service.recordedInputs().compactMap { input -> RemoteBrowserMouseAction? in
            if case let .mouse(action, _, _, _, _, _, _) = input.event { return action }
            return nil
        }
        XCTAssertEqual(actions, [.down], "the replacement connection never receives the old session's mouse-up")
    }

    func testClickInFlightCompletesWhenStopIsPressed() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setPausesInput(true)
        XCTAssertTrue(viewModel.handle(.click(x: 50, y: 50, clickCount: 1), containerSize: container))
        try await waitForFixture("mouse-down in flight", service: service) { await service.pausedInputCount() == 1 }
        let stop = Task { await viewModel.emergencyStop() }
        await service.setPausesInput(false)
        await service.resumeInputs()
        await stop.value
        await viewModel.drainInputQueue()
        let actions = await service.recordedInputs().compactMap { input -> RemoteBrowserMouseAction? in
            if case let .mouse(action, _, _, _, _, _, _) = input.event { return action }
            return nil
        }
        XCTAssertEqual(actions, [.down, .up], "Stop never leaves the remote button held down")
    }

    // MARK: Stop

    func testEmergencyStopLatchesInputOffKeepsPageAndReleasesLease() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await viewModel.emergencyStop()
        XCTAssertFalse(viewModel.hasControlLease)
        XCTAssertNotNil(viewModel.frame, "a stopped browser keeps showing its page")
        XCTAssertNil(viewModel.unavailableReason)
        XCTAssertEqual(viewModel.browserStoppedNotice, "Browser control stopped. The conversation keeps going. Resume on desktop.")
        let stops = await service.stopReasons()
        XCTAssertEqual(stops, ["Browser control stop requested from mobile live view"])
        try await waitForFixture("release sent", service: service) { await service.releaseCount() >= 1 }
        XCTAssertFalse(viewModel.handle(.click(x: 20, y: 20, clickCount: 1), containerSize: container), "late tap after stop")
        let afterStop = await service.recordedInputs()
        XCTAssertTrue(afterStop.isEmpty)
        let retaken = await viewModel.takeControl()
        XCTAssertTrue(retaken, "a later take re-opens control")
        XCTAssertTrue(viewModel.hasControlLease)
        XCTAssertNil(viewModel.browserStoppedNotice)
    }

    func testStopFailureSurfacesErrorAndStillBlocksInput() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setFailsStop(true)
        await viewModel.emergencyStop()
        XCTAssertEqual(viewModel.errorMessage, "Could not stop browser control.")
        XCTAssertFalse(viewModel.hasControlLease)
    }

    func testFailedReleaseBlocksNextTakeUntilReconciled() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setReleaseFailures(1)
        let released = await viewModel.releaseControl()
        XCTAssertFalse(released)
        XCTAssertEqual(viewModel.errorMessage, "Could not release control.")
        try await waitUntil("background reconcile") { viewModel.pendingReleaseCount == 0 }
        let retaken = await viewModel.takeControl()
        XCTAssertTrue(retaken)
    }

    // MARK: Navigation

    func testNavigateNormalizesAndRefusesUnsupportedSchemes() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        viewModel.addressDraft = "javascript:alert(1)"
        await viewModel.navigate()
        XCTAssertEqual(viewModel.addressError, "Enter an http or https URL.")
        viewModel.addressDraft = "  Example.com/path?q=1  "
        await viewModel.navigate()
        XCTAssertNil(viewModel.addressError)
        XCTAssertEqual(viewModel.addressDraft, "https://example.com/path?q=1")
        let urls = await service.navigations().map(\.url)
        XCTAssertEqual(urls, ["https://example.com/path?q=1"])
    }

    func testNavigateWithoutLeaseIsRefusedLocally() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        viewModel.addressDraft = "example.com"
        await viewModel.navigate()
        let navigations = await service.navigations()
        XCTAssertTrue(navigations.isEmpty)
    }

    func testStaleNavigationReplyIsDroppedAfterTabSwitch() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setPausesNavigation(true, openInNewTab: true)
        viewModel.addressDraft = "example.com"
        let pending = Task { await viewModel.navigate() }
        try await waitForFixture("navigation in flight", service: service) { await service.pausedNavigationCount() == 1 }
        let switched = viewModel.tabs[2].id
        viewModel.selectTab(switched)
        await service.resumeNavigations()
        await pending.value
        XCTAssertEqual(viewModel.activeTabId, switched, "a stale reply never moves the screen to its new tab")
        XCTAssertNil(viewModel.errorMessage)
    }

    func testNavigationReplyOnNewTabIsFollowed() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        await service.setPausesNavigation(false, openInNewTab: true)
        viewModel.addressDraft = "example.org"
        await viewModel.navigate()
        let opened = await service.lastOpenedTabId()
        XCTAssertNotNil(opened)
        XCTAssertEqual(viewModel.activeTabId, opened)
    }

    func testBackForwardReloadSendHistoryEventsWhileInControl() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        viewModel.goBack()
        viewModel.goForward()
        viewModel.reload()
        viewModel.textDraft = "héllo"
        viewModel.sendText()
        try await waitForFixture("four inputs", service: service) { await service.recordedInputs().count == 4 }
        let events = await service.recordedInputs().map(\.event)
        XCTAssertEqual(events, [
            .history(.back), .history(.forward), .reload(ignoreCache: nil), .text("héllo"),
        ])
        XCTAssertEqual(viewModel.textDraft, "")
    }

    func testLongTextIsSentWithoutSplitting() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        let text = String(repeating: "a", count: 10_001)
        viewModel.textDraft = text
        viewModel.sendText()
        await viewModel.drainInputQueue()
        let inputs = await service.recordedInputs()
        XCTAssertEqual(inputs.map(\.event), [.text(text)])
        XCTAssertNil(viewModel.errorMessage)
    }

    // MARK: Tabs

    func testTabMenuAppearsOnlyWithTwoOrMoreTabsAndSwitches() async throws {
        let single = PreviewRemoteBrowserService(tabs: [RemoteBrowserTab(id: "tab-a", owner: .agent)])
        let (lonely, _) = makeViewModel(service: single)
        try await loadLive(lonely)
        XCTAssertFalse(lonely.showsTabMenu)
        let (viewModel, _) = makeViewModel()
        try await loadLive(viewModel)
        XCTAssertTrue(viewModel.showsTabMenu)
        let target = viewModel.tabs[2].id
        viewModel.selectTab(target)
        try await waitUntil("switched frame") { viewModel.frame?.tabId == target }
        XCTAssertEqual(viewModel.activeTabId, target)
    }

    func testClosedActiveTabFallsBackToFirstRemainingTab() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        let closing = viewModel.tabs[1].id
        viewModel.selectTab(closing)
        await service.hostClosedTab(closing)
        try await waitUntil("fallback") { viewModel.activeTabId == viewModel.tabs.first?.id && viewModel.tabs.count == 2 }
        try await waitUntil("fallback frame") { viewModel.frame?.tabId == viewModel.tabs.first?.id }
    }

    func testHostWithoutLiveControlHidesAddressAndExplains() async throws {
        let service = PreviewRemoteBrowserService(capabilities: RemoteBrowserCapabilities(wire: ["browser_preview_frames"], canOperate: true))
        let (viewModel, _) = makeViewModel(service: service)
        try await loadLive(viewModel)
        XCTAssertFalse(viewModel.showsAddressBar)
        XCTAssertFalse(viewModel.canTakeControl)
        XCTAssertEqual(viewModel.statusNotice, "Live control is not enabled on this host.")
        let granted = await viewModel.takeControl()
        XCTAssertFalse(granted)
    }

    // MARK: Privacy curtain (fail closed)

    func testPrivacyCurtainHidesFrameAndBlocksInputUntilClear() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        let tab = try XCTUnwrap(viewModel.activeTabId)
        await service.pushUnavailable(tabId: tab, reason: "private")
        try await waitUntil("curtain") { viewModel.unavailableReason == .privacyCurtain }
        XCTAssertNil(viewModel.frame)
        XCTAssertNil(viewModel.frameImage)
        XCTAssertEqual(viewModel.unavailableReason?.message, "Hidden for privacy while sensitive content is on screen.")
        XCTAssertFalse(viewModel.hasControlLease)
        XCTAssertFalse(viewModel.handle(.click(x: 10, y: 10, clickCount: 1), containerSize: container))
        viewModel.textDraft = "secret"
        viewModel.sendText()
        await viewModel.drainInputQueue()
        let inputs = await service.recordedInputs()
        XCTAssertTrue(inputs.isEmpty)
        await service.pushFrame(tabId: tab, seq: 10_000)
        try await waitUntil("clear") { viewModel.frame != nil }
        XCTAssertNil(viewModel.unavailableReason)
        XCTAssertTrue(viewModel.hasControlLease)
    }

    func testBackgroundingStopsStreamReleasesLeaseAndBlocksInput() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        viewModel.setForeground(false)
        XCTAssertNil(viewModel.frame)
        XCTAssertFalse(viewModel.hasControlLease)
        try await waitForFixture("release on background", service: service) { await service.releaseCount() >= 1 }
        viewModel.setForeground(true)
        try await waitUntil("frame on foreground") { viewModel.frame != nil }
    }

    // MARK: Live access, tab change, stream lifetime

    func testViewOnlyLiveAccessKeepsPictureHidesTakeAndAddress() async throws {
        let service = PreviewRemoteBrowserService(liveAccess: .viewOnly)
        let (viewModel, _) = makeViewModel(service: service)
        try await loadLive(viewModel)
        XCTAssertNil(viewModel.unavailableReason)
        XCTAssertFalse(viewModel.showsTakeControl)
        XCTAssertFalse(viewModel.canTakeControl)
        XCTAssertFalse(viewModel.showsAddressBar)
        XCTAssertEqual(
            viewModel.statusNotice,
            "View only. This machine lets other devices watch its browser tabs but not control them."
        )
        XCTAssertFalse(viewModel.handle(.click(x: 10, y: 10, clickCount: 1), containerSize: container))
    }

    func testLiveAccessOffNeverOpensThePicture() async throws {
        let service = PreviewRemoteBrowserService(liveAccess: .off)
        let (viewModel, _) = makeViewModel(service: service)
        await viewModel.load()
        XCTAssertEqual(viewModel.unavailableReason, .liveAccessOff)
        XCTAssertNil(viewModel.frame)
        let subscribers = await service.frameSubscriberCount()
        XCTAssertEqual(subscribers, 0)
    }

    func testTabChangeClearsTheAddressDraft() async throws {
        let (viewModel, _) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        viewModel.addressDraft = "javascript:alert(1)"
        await viewModel.navigate()
        XCTAssertNotNil(viewModel.addressError)
        viewModel.selectTab(viewModel.tabs[1].id)
        XCTAssertEqual(viewModel.addressDraft, "")
        XCTAssertNil(viewModel.addressError)
    }

    func testSwitchingTabsFinishesThePreviousFrameStream() async throws {
        let (viewModel, service) = makeViewModel()
        try await loadLive(viewModel)
        try await waitForFixture("one subscription", service: service) { await service.frameSubscriberCount() == 1 }
        viewModel.selectTab(viewModel.tabs[1].id)
        viewModel.selectTab(viewModel.tabs[2].id)
        try await waitUntil("new tab frame") { viewModel.frame?.tabId == viewModel.tabs[2].id }
        try await waitForFixture("old streams terminated", service: service) { await service.frameSubscriberCount() == 1 }
        viewModel.teardown()
        try await waitForFixture("teardown terminates the stream", service: service) { await service.frameSubscriberCount() == 0 }
    }

    // MARK: Unavailable copy, redaction, wire limits

    func testUnavailableReasonsUseRNBrowserCopy() {
        let expected: [(String, String)] = [
            ("private", "Hidden for privacy while sensitive content is on screen."),
            ("person_in_control", "A person is in control"),
            ("stopped", "Live view stopped."),
            ("windowGone", "This tab was closed."),
            ("windowUnknown", "Waiting for browser tab..."),
            ("host_unsupported", "Live browser view is not enabled on this host."),
            ("remote_unsupported", "Update the paired host to view live frames from remote machines."),
            ("not_authorized", "This device does not have permission to view live frames."),
            ("live_access_off", "This machine does not share its browser tabs with other devices."),
            ("live_access_view_only", "View only. This machine lets other devices watch its browser tabs but not control them."),
            ("live_access_revoked", "Live access on this machine changed. Open the live view again."),
            ("disconnected", "Browser viewer stopped. Reconnect to try again."),
            ("captureFailed", "Browser viewer could not load. Reconnect to try again."),
        ]
        for (wire, message) in expected {
            XCTAssertEqual(RemoteBrowserUnavailableReason(wireReason: wire).message, message, wire)
        }
    }

    func testRedactorStripsQueryFragmentUserinfoAndTokens() {
        let line = RemoteBrowserRedactor.redact(
            "navigate https://user:pw@Example.com/account/42?session=abc#frag failed Bearer eyJhbGciOiJIUzI1NiJ9.payload token=s3cr3tValue"
        )
        XCTAssertFalse(line.contains("user:pw"))
        XCTAssertFalse(line.contains("session=abc"))
        XCTAssertFalse(line.contains("/account/42"))
        XCTAssertFalse(line.contains("eyJhbGci"))
        XCTAssertFalse(line.contains("s3cr3tValue"))
        XCTAssertTrue(line.contains("https://example.com/"))
    }

    func testDiagnosticsNeverHoldRawURLsOrTypedText() async throws {
        let (viewModel, _) = makeViewModel()
        try await loadLive(viewModel)
        _ = await viewModel.takeControl()
        viewModel.addressDraft = "https://bank.example.com/login?token=abcdef123456"
        await viewModel.navigate()
        viewModel.textDraft = "hunter2-password"
        viewModel.sendText()
        await viewModel.drainInputQueue()
        let joined = viewModel.diagnostics.joined(separator: "\n")
        XCTAssertFalse(joined.contains("token=abcdef123456"))
        XCTAssertFalse(joined.contains("/login"))
        XCTAssertFalse(joined.contains("hunter2"))
        XCTAssertLessThanOrEqual(viewModel.diagnostics.count, RemoteBrowserViewModel.diagnosticsLimit)
    }

    func testInputFactoryClampsToWireRanges() {
        XCTAssertEqual(
            RemoteBrowserInputFactory.wheel(at: RemoteBrowserViewportPoint(x: 20_000, y: -5), deltaX: 90_000.4, deltaY: -0.4),
            .wheel(x: 16_384, y: 0, deltaX: 32_768, deltaY: 0, modifiers: 0)
        )
        XCTAssertNil(RemoteBrowserInputFactory.wheel(at: RemoteBrowserViewportPoint(x: 1, y: 1), deltaX: 0.2, deltaY: -0.3))
        XCTAssertEqual(RemoteBrowserInputFactory.text(""), .failure(.empty))
        XCTAssertEqual(RemoteBrowserInputFactory.text(String(repeating: "é", count: 10_000)), .success(.text(String(repeating: "é", count: 10_000))))
        XCTAssertEqual(RemoteBrowserInputFactory.text(String(repeating: "é", count: 10_001)), .success(.text(String(repeating: "é", count: 10_001))))
    }

    func testControllerNormalizationMatchesRN() {
        XCTAssertEqual(RemoteBrowserController(wire: "you"), .you)
        XCTAssertEqual(RemoteBrowserController(wire: "agent"), .agent)
        XCTAssertEqual(RemoteBrowserController(wire: "another-viewer"), .anotherViewer)
        XCTAssertEqual(RemoteBrowserController(wire: "anotherViewer"), .anotherViewer)
        XCTAssertEqual(RemoteBrowserController(wire: nil), .none)
        XCTAssertEqual(RemoteBrowserController(wire: "someone"), .none)
    }

    func testAgentCursorOverlayFollowsContainRect() {
        let point = RemoteBrowserCoordinateMapper.overlayPosition(
            RemoteBrowserNormalizedPoint(x: 0.5, y: 1),
            containerWidth: 400, containerHeight: 400,
            frameWidth: 800, frameHeight: 400
        )
        XCTAssertEqual(point, CGPoint(x: 200, y: 300))
    }
}
