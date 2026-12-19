import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN route Decisions (Stack.tsx:708-712, features/decisions/DecisionsRouteScreen.tsx) and its entry row
/// (DecisionInboxRow.tsx, mounted in the split-view thread sidebar, ThreadNavigationSidebar.tsx:775).
@MainActor
final class DecisionsRouteTests: XCTestCase {
    private func appWorkspace(client: any GoatCoreClientProtocol = PreviewGoatCoreClient()) -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        return workspace
    }

    func testDecisionsRouteIsRegisteredAndTheRowOpensIt() {
        let workspace = appWorkspace()
        XCTAssertTrue(workspace.navigator.canOpen(.decisions))
        DecisionInboxRow.open(workspace.navigator)
        XCTAssertEqual(workspace.navigator.path.last, .decisions)
        XCTAssertNotNil(workspace.navigator.registry.view(for: .decisions))
    }

    /// DecisionInboxRow.tsx:9-15.
    func testRowLabelRules() {
        XCTAssertNil(decisionInboxRowLabel(waiting: 0, total: 0))
        XCTAssertEqual(decisionInboxRowLabel(waiting: 1, total: 1), "1 decision waiting")
        XCTAssertEqual(decisionInboxRowLabel(waiting: 2, total: 3), "2 decisions waiting")
        XCTAssertEqual(decisionInboxRowLabel(waiting: 0, total: 2), "2 with agents")
    }

    /// DecisionsRouteScreen.tsx:197-217.
    func testCountAndStatusLines() {
        XCTAssertEqual(decisionsCountLine(isPartial: true, queueCount: 3), "3 loaded")
        XCTAssertEqual(decisionsCountLine(isPartial: false, queueCount: 1), "1 decision waiting")
        XCTAssertEqual(decisionsCountLine(isPartial: false, queueCount: 4), "4 decisions waiting")
        XCTAssertEqual(decisionsStatusLine(environment: "mac-studio", position: 2, total: 3), "mac-studio · 2 of 3")
        XCTAssertEqual(decisionsStatusLine(environment: "mac-studio", position: 0, total: 3), "mac-studio · Checking decision")
    }

    /// Loading waits, a loaded empty queue is RN's empty state, a bridge that is not attached is the not-attached
    /// notice (no Retry), and any other load failure is RN's "Some decisions could not be loaded." with Retry.
    func testContentForEachWorkspaceState() {
        XCTAssertEqual(DecisionsRouteScreen.content(for: .loading, items: []), .loading)
        XCTAssertEqual(DecisionsRouteScreen.content(for: .idle, items: []), .loading)
        let unattached = GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot").localizedDescription
        XCTAssertEqual(DecisionsRouteScreen.content(for: .failed(unattached), items: []), .unattached)
        XCTAssertEqual(DecisionsRouteScreen.content(for: .failed("Host unreachable"), items: []), .failed("Host unreachable"))
        XCTAssertEqual(DecisionsRouteScreen.content(for: .loaded(PreviewGoatCoreFixtures.sampleSnapshot), items: []), .empty)
        let items = PreviewGoatCoreFixtures.sampleSnapshot.inboxItems
        XCTAssertEqual(DecisionsRouteScreen.content(for: .loaded(PreviewGoatCoreFixtures.sampleSnapshot), items: items), .queue)
    }

    /// The "Decision inbox and history" button shows only when SettingsDecisionInbox is registered (:146-150).
    func testHistoryButtonFollowsTheRegistry() {
        XCTAssertTrue(DecisionsRouteScreen.showsHistoryButton(appWorkspace().navigator))
        XCTAssertFalse(DecisionsRouteScreen.showsHistoryButton(GoatNavigator(registry: GoatDestinationRegistry())))
    }

    /// Skip moves to the next request; position and total count the whole queue (:202-217, :262-263).
    func testSkipAdvancesThroughTheQueue() throws {
        let items = PreviewGoatCoreFixtures.sampleSnapshot.inboxItems
        XCTAssertGreaterThan(items.count, 1)
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let first = try XCTUnwrap(model.focusedItem(in: items))
        XCTAssertEqual(first.position, 1)
        model.advanceFocus(in: items)
        let second = try XCTUnwrap(model.focusedItem(in: items))
        XCTAssertEqual(second.position, 2)
        XCTAssertNotEqual(second.item.id, first.item.id)
    }
}
