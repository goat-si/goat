import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S13aLiveBrowserFloatFeederTests: XCTestCase {
    private func waitFor(_ predicate: @MainActor () async -> Bool) async -> Bool {
        return await waitUntilPolled("browser feeder condition", predicate)
    }

    /// P0-4: the float shows agent tabs only, one card at a time, and the card's frames come from that tab alone.
    func testTabsFramesDisconnectReconnectAndRelease() async {
        let service = PreviewRemoteBrowserService(tabs: [
            .init(id: "a", owner: .agent), .init(id: "b", owner: .agent), .init(id: "p", owner: .person),
        ])
        let feeder = LiveBrowserFloatFeeder(service: service, threadId: "thread", dismissals: RemoteBrowserFloatDismissals())
        feeder.start()
        let initial = await waitFor { feeder.model.cards.map(\.tabId) == ["a", "b"] && feeder.model.visibleCard?.frame != nil }
        XCTAssertTrue(initial)
        XCTAssertEqual(feeder.model.overflowCount, 1)
        XCTAssertNil(feeder.model.cards.first(where: { $0.tabId == "b" })?.frame, "a counted tab streams nothing")
        await service.pushFrame(tabId: "a", seq: 100)
        let high = await waitFor { feeder.model.cards.first(where: { $0.tabId == "a" })?.frame?.seq == 100 }
        XCTAssertTrue(high)
        await service.setOffline(true)
        let disconnected = await waitFor { feeder.model.cards.isEmpty }
        XCTAssertTrue(disconnected)
        await service.setOffline(false)
        let reconnected = await waitFor { feeder.model.cards.count == 2 }
        XCTAssertTrue(reconnected)
        let reset = await waitFor { feeder.model.cards.first(where: { $0.tabId == "a" })?.frame?.seq == 1 }
        XCTAssertTrue(reset, "the new session's first frame (seq 1) shows although the old session reached 100")
        await feeder.release(tabId: "a")
        let releases = await service.releaseCount()
        XCTAssertEqual(releases, 1)
        await service.hostClosedTab("a")
        let closed = await waitFor { feeder.model.cards.map(\.tabId) == ["b"] && feeder.model.visibleCard?.frame != nil }
        XCTAssertTrue(closed, "the next agent tab takes the card and starts streaming")
        XCTAssertEqual(feeder.model.overflowCount, 0)
        feeder.stop()
    }

    /// RN switches streams on every session change (liveViewCommands.ts:342-360): a disconnect ends the old frame
    /// subscription and a new session generation subscribes again. Only the card on screen streams (P0-4): the person's
    /// tab and the counted agent tab never do, and a hidden card hands its stream to the next agent tab.
    func testNewSessionGenerationResubscribesTheVisibleTab() async {
        let service = PreviewRemoteBrowserService(tabs: [
            .init(id: "a", owner: .agent), .init(id: "p", owner: .person), .init(id: "c", owner: .agent),
        ])
        let feeder = LiveBrowserFloatFeeder(service: service, threadId: "thread", dismissals: RemoteBrowserFloatDismissals())
        feeder.start()
        let initial = await waitFor { await service.frameSubscriberCount() == 1 }
        XCTAssertTrue(initial)
        XCTAssertEqual(service.recordedSurfaces()["frames"]?.count, 1)
        await service.setOffline(true)
        let dropped = await waitFor { await service.frameSubscriberCount() == 0 }
        XCTAssertTrue(dropped, "a disconnect ends the old session's frame subscriptions")
        await service.setOffline(false)
        let resubscribed = await waitFor { await service.frameSubscriberCount() == 1 }
        XCTAssertTrue(resubscribed, "the new generation subscribes the visible tab again")
        XCTAssertEqual(service.recordedSurfaces()["frames"]?.count, 2)

        feeder.hide(tabId: "a")
        let handedOver = await waitFor {
            await service.frameSubscriberCount() == 1 && feeder.model.visibleCard?.tabId == "c" && feeder.model.visibleCard?.frame != nil
        }
        XCTAssertTrue(handedOver, "hiding the card moves the one stream to the next agent tab")
        XCTAssertEqual(service.recordedSurfaces()["frames"]?.count, 3)

        feeder.setForeground(false)
        let paused = await waitFor { await service.frameSubscriberCount() == 0 }
        XCTAssertTrue(paused, "a backgrounded app streams nothing")
        feeder.setForeground(true)
        let resumed = await waitFor {
            await service.frameSubscriberCount() == 1 && feeder.model.visibleCard?.tabId == "c" && feeder.model.visibleCard?.frame != nil
        }
        XCTAssertTrue(resumed, "back in front, the card streams again and shows a fresh frame")
        let closed = await service.closedTabIDs()
        XCTAssertEqual(closed, [], "hiding never closes the tab on the computer")
        feeder.stop()
    }

    func testPermissionAndVisibility() async {
        let service = PreviewRemoteBrowserService(liveAccess: .off)
        let feeder = LiveBrowserFloatFeeder(service: service, threadId: "thread")
        feeder.start()
        let loaded = await waitFor { await service.capabilityCallCount() > 0 }
        XCTAssertTrue(loaded)
        XCTAssertTrue(feeder.model.cards.isEmpty)
        feeder.stop()
        let allowed = LiveBrowserFloatFeeder(service: PreviewRemoteBrowserService(), threadId: "thread")
        allowed.start()
        let shown = await waitFor { !allowed.model.cards.isEmpty }
        XCTAssertTrue(shown)
        allowed.setFocused(false)
        XCTAssertTrue(allowed.model.cards.isEmpty)
        allowed.setFocused(true)
        allowed.setForeground(false)
        XCTAssertTrue(allowed.model.cards.isEmpty)
        allowed.stop()
    }
}
