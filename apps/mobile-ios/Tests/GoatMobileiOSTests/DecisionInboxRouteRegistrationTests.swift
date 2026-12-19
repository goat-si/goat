import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// A client that provides the decision list.
extension TestGoatCoreClient: DecisionHistoryClientCalls {
    func decisionHistoryItems(environmentID: String, includeClosed: Bool, limit: Int) async throws -> DecisionHistoryPage {
        throw GoatCoreError.rpcFailure(message: "forwarded \(environmentID) \(limit)")
    }
}

/// U1-31 / U2-27: the app registers SettingsDecisionInbox, so the Inbox clock pushes it (InboxTabScreen.tsx:384-387).
@MainActor
final class DecisionInboxRouteRegistrationTests: XCTestCase {
    private func appWorkspace(client: any GoatCoreClientProtocol = PreviewGoatCoreClient()) -> WorkspaceViewModel {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        return workspace
    }

    func testAppRegistersDecisionInboxAndTheClockPushesIt() throws {
        let workspace = appWorkspace()
        XCTAssertTrue(workspace.navigator.canOpen(.settingsDecisionInbox))
        InboxRoutes.workspaceDefault(workspace).openDecisionInbox?()
        let route = try XCTUnwrap(GoatRoute.settingsPageRoute(.settingsDecisionInbox))
        XCTAssertEqual(workspace.navigator.path, [route])
        XCTAssertNotNil(workspace.navigator.registry.view(for: route))
    }

    func testServiceFollowsTheWorkspaceClient() {
        XCTAssertTrue(DecisionInboxRouteScreen.service(for: appWorkspace()) is PreviewDecisionHistoryService)
        XCTAssertTrue(DecisionInboxRouteScreen.service(for: appWorkspace(client: UnconfiguredGoatCoreClient())) is ClientDecisionHistoryService)
    }

    /// RN lists saved connections locally (SettingsDecisionInboxRouteScreen.tsx:62-71), so it never says "pair a
    /// machine" while the network is down. Natively the known machines come from the workspace snapshot, so the
    /// history only opens once that snapshot is loaded: loading waits, and a failed load shows its error with Retry.
    func testHistoryOpensOnlyOnALoadedWorkspace() async throws {
        XCTAssertEqual(DecisionInboxRouteScreen.content(for: .idle), .waiting)
        XCTAssertEqual(DecisionInboxRouteScreen.content(for: .loading), .waiting)
        XCTAssertEqual(DecisionInboxRouteScreen.content(for: .failed("Host unreachable")), .failed("Host unreachable"))
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        XCTAssertEqual(DecisionInboxRouteScreen.content(for: workspace.loadState), .history)
    }

    /// Targets are the machines the workspace knows, so a network failure never reads as unpaired; the list call
    /// forwards to the client when it provides one and fails closed otherwise.
    func testShippingServiceUsesKnownMachinesAndForwards() async throws {
        let workspace = WorkspaceViewModel(client: TestGoatCoreClient(), identity: .preview)
        await workspace.refresh()
        let known = try XCTUnwrap(workspace.snapshot?.machines)
        let service = ClientDecisionHistoryService(client: workspace.client) { [weak workspace] in
            workspace?.snapshot?.machines ?? []
        }
        let targets = await service.loadTargets()
        XCTAssertEqual(targets.environments.map(\.id), known.map(\.id))
        XCTAssertEqual(targets.hasPairedMachines, !known.isEmpty)
        do {
            _ = try await service.loadDecisions(environmentID: "mac-studio", includeClosed: false, limit: 100)
            XCTFail("Expected the forwarded call to answer")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .rpcFailure(message: "forwarded mac-studio 100"))
        }
        let closed = ClientDecisionHistoryService(client: UnconfiguredGoatCoreClient()) { [] }
        do {
            _ = try await closed.loadDecisions(environmentID: "m", includeClosed: false, limit: 100)
            XCTFail("No decision call: must fail closed")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "loadDecisions(m)"))
        }
    }
}
