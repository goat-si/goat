import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if os(macOS)
@Observable
@MainActor
private final class Build33Scene {
    var phase = ScenePhase.active
    /// The last phase the views were told about.
    @ObservationIgnored var delivered = ScenePhase.active
}

/// Build 33, lane L6: closing one of two iPad windows leaves the other one connected.
@MainActor
final class Build33TwoWindowPresenceTests: XCTestCase {
    private static let env = "env-studio"

    /// The root view fills what the whole app shares.
    override func tearDown() async throws {
        GoatMachineNameDirectory.shared.update([])
        ForegroundPresenceStore.shared.reset()
        try await super.tearDown()
    }

    /// One window of the app, whose scene phase the test sets.
    @MainActor
    private final class Window {
        private struct Root: View {
            let client: LiveGoatCoreClient, drafts: ComposerDraftStore, scene: Build33Scene
            var body: some View {
                GoatAppRootView(
                    client: client, identity: .preview, draftStore: drafts, hotShellStore: .inMemory(),
                    firstNotificationPrompt: FirstNotificationPrompt(notifications: nil)
                )
                .environment(\.scenePhase, scene.phase)
                // Also for a window that is drawn for the first time after its phase was set.
                .onChange(of: scene.phase, initial: true) { _, phase in scene.delivered = phase }
            }
        }

        let scene = Build33Scene()
        private let window: NSWindow

        init(_ client: LiveGoatCoreClient) {
            _ = NSApplication.shared
            let drafts = ComposerDraftStore(fileURL: FileManager.default.temporaryDirectory.appendingPathComponent("b33-\(UUID().uuidString).json"))
            window = NSWindow(contentRect: NSRect(x: -3000, y: -3000, width: 700, height: 500), styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: Root(client: client, drafts: drafts, scene: scene))
            window.orderFrontRegardless()
        }

        func close() {
            window.contentView = nil
            window.close()
        }
    }

    private func connected() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, socket: String) {
        let bridge = FakeNativeClientBridge(), store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.env, nodeID: "node-studio", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(), relays: ["https://relay.example.test"], direct: [],
            hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 30, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first).socketID
        report("connected", socket, bridge)
        await client.waitForDrainIdle()
        return (client, bridge, socket)
    }

    private func report(_ state: String, _ socket: String, _ bridge: FakeNativeClientBridge) {
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.env, socketID: socket, state: state, detail: nil)], hasMore: false
        ))
    }

    private func presences(_ bridge: FakeNativeClientBridge) -> [[String: Any]] {
        bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }.filter { $0["type"] as? String == "set_client_presence" }
    }

    private func waitUntil(_ what: String, line: UInt = #line, _ condition: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(10)
        while !condition(), ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep polls the condition with a deadline; it never reads a result after a fixed wait
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(condition(), what, line: line)
    }

    /// The windows as the app builds them: one goes to the background, then the connection drops.
    func testTheOpenWindowReconnectsAfterTheOtherOneClosed() async throws {
        let (client, bridge, socket) = try await connected()
        let left = Window(client), right = Window(client)
        defer { left.close(); right.close() }
        left.scene.phase = .inactive
        right.scene.phase = .inactive
        await waitUntil("both windows reported") { presences(bridge).last?["focused"] as? Bool == false }
        left.scene.phase = .active
        await waitUntil("the left window is in front") { presences(bridge).last?["focused"] as? Bool == true }

        let before = presences(bridge).count
        right.scene.phase = .background
        await waitUntil("the right window went to the background") { right.scene.delivered == .background }
        XCTAssertFalse(client.isEffectivelyBackgrounded(), "One window is still in front")
        XCTAssertFalse(presences(bridge).dropFirst(before).contains { $0["visible"] as? Bool == false }, "The computer still sees the app")

        let dials = bridge.openedSockets.count
        report("disconnected", socket, bridge)
        await client.waitForDrainIdle()
        // The next try is planned, or a refresh of the open window dialed at once. In the background neither happens.
        await waitUntil("The window that is still open must get its computer back") {
            client.hasPendingReconnectTimerForTesting || bridge.openedSockets.count > dials
        }

        left.scene.phase = .background
        await waitUntil("no window is left on screen") { client.isEffectivelyBackgrounded() }
    }
}
#endif
