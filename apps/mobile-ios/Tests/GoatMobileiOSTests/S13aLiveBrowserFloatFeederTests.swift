import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S13aLiveBrowserFloatFeederTests: XCTestCase {
    private func waitFor(_ predicate: @MainActor () async -> Bool) async -> Bool {
        return await waitUntilPolled("browser feeder condition", predicate)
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
