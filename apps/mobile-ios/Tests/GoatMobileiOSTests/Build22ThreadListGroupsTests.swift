import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Build 22 lane B: thread groups and live attention mounting, the first group, moving a thread under a parent,
/// Arrange threads and New thread on branch.
@MainActor
final class Build22ThreadListGroupsTests: XCTestCase {
    nonisolated static let envID = "env-b22-hub"
    nonisolated static let nodeID = "node-b22-hub"
    private typealias F = ThreadListFixtures

    // MARK: Support

    final class OrchestrationBox: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [(method: String, params: [String: Any])] = []
        var calls: [(method: String, params: [String: Any])] { lock.withLock { stored } }
        func append(_ method: String, _ params: [String: Any]) { lock.withLock { stored.append((method, params)) } }
        func inputs(op: String) -> [[String: Any]] {
            calls.compactMap { call in
                guard call.method == "orchestration_change", let request = call.params["request"] as? [String: Any],
                      request["op"] as? String == op else { return nil }
                return request["input"] as? [String: Any]
            }
        }
    }

    func makeConnectedClient() async throws -> (client: LiveGoatCoreClient, fake: FakeNativeClientBridge, socketID: String, box: OrchestrationBox) {
        let fake = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.envID, nodeID: Self.nodeID, displayName: "Studio Hub",
                remoteNoisePubB64: Data(repeating: 0x55, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: fake, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = fake.openedSockets.first(where: { $0.nodeID == Self.nodeID })?.socketID ?? "sock-\(Self.envID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        fake.emitInboundFrame(environmentID: Self.envID, socketID: socketID, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "host": ["id": Self.nodeID, "name": "Studio Hub"],
            "scopes": ["orchestration:read", "orchestration:operate", "diagnostics:read", "settings:write"],
        ]))
        await client.waitForDrainIdle()
        let box = OrchestrationBox()
        fake.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            box.append(method, params)
            guard method == "orchestration_change", let request = params["request"] as? [String: Any],
                  let input = request["input"] as? [String: Any] else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["threadGroup": [
                "groupId": input["groupId"] as? String ?? "tg_new", "title": input["title"] as? String ?? "Release",
                "ownerMachine": Self.nodeID, "members": [], "createdBy": "person", "rollbackOnEmpty": false,
                "position": 0, "revision": 1, "createdAt": "2026-12-22T00:00:00Z", "updatedAt": "2026-12-22T00:00:00Z",
            ]]), nil)
        }
        return (client, fake, socketID, box)
    }

    static func sentFrames(_ fake: FakeNativeClientBridge, type: String) -> [[String: Any]] {
        fake.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == type }
    }

    func isolatedWorkspace(_ client: any GoatCoreClientProtocol) -> WorkspaceViewModel {
        let suite = "b22-fleet-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return WorkspaceViewModel(client: client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
    }

    /// Hosts a view in a real window so SwiftUI runs its tasks, and polls until `condition` holds (bounded).
    func host(_ view: some View, until condition: @MainActor () -> Bool) async -> Bool {
        #if canImport(AppKit)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 390, height: 844), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
        window.orderFrontRegardless()
        defer { window.contentView = nil; window.close() }
        #else
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = UIHostingController(rootView: view)
        window.isHidden = false
        defer { window.isHidden = true; window.rootViewController = nil }
        #endif
        for _ in 0..<150 {
            if condition() { return true }
            #if canImport(AppKit)
            window.contentView?.layoutSubtreeIfNeeded()
            #endif
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition()
    }

    // MARK: I-1 mounting

    /// No group exists yet: the tab must still subscribe, or the first group (made here or on a computer) never shows.
    func testThreadsTabSubscribesToGroupsAndAttentionWithNoThreadsAndNoGroups() async throws {
        let (client, fake, _, _) = try await makeConnectedClient()
        let workspace = isolatedWorkspace(client)
        await workspace.refresh()
        XCTAssertEqual(workspace.loadPhase, .loaded)
        XCTAssertTrue(workspace.machines.contains { $0.id == Self.envID && $0.status.countsAsOnline })
        let viewModel = F.viewModel()
        let subscribed = await host(ThreadsTabView(workspace: workspace, viewModel: viewModel)) {
            !Self.sentFrames(fake, type: "subscribe_thread_groups").isEmpty
                && !Self.sentFrames(fake, type: "subscribe_attention").isEmpty
        }
        XCTAssertTrue(subscribed, "The Threads tab never subscribed to thread groups and attention")
        viewModel.groupsAndAttention.stopAll()
    }

    /// The host keeps `machineId` as sent, and the phone's environment ID is not a machine ID other clients know.
    func testDirectThreadJoinsAGroupWithoutThePhonesEnvironmentID() async throws {
        let (client, _, _, box) = try await makeConnectedClient()
        let store = F.viewModel().groupsAndAttention
        let direct = F.thread(HostScopedThreadID.format(environmentID: Self.envID, threadID: "thr-1"), machine: Self.envID)
        _ = await store.createManualGroup(title: "Release", threads: [direct], environmentID: Self.envID, client: client)
        let members = try XCTUnwrap(box.inputs(op: "create_group").first?["members"] as? [[String: Any]])
        XCTAssertEqual(members.count, 1)
        XCTAssertEqual(members[0]["threadId"] as? String, "thr-1")
        XCTAssertNil(members[0]["machineId"], "The host fills in its own machine ID")
    }

    // MARK: I-27 destinations

    func testWorkspaceDefaultsSupplyNewThreadOnBranchOnceADraftCanOpen() {
        let workspace = isolatedWorkspace(PreviewGoatCoreClient())
        XCTAssertNil(ThreadsTabDestinations.workspaceDefaults(workspace).newThreadOnBranch, "no screen draws a draft yet")
        workspace.navigator.registry.register(.thread) { _ in Text("Draft") }
        XCTAssertNotNil(ThreadsTabDestinations.workspaceDefaults(workspace).newThreadOnBranch)
    }
}
