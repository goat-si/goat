import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// Build 25 lane I1: Appearance and notifications (AP-01, AP-02, AP-06, AP-08, AP-15, AS-05).
@MainActor
final class Build25AppearanceNotifTests: XCTestCase {
    private var savedPreferences: Any?

    override func setUp() async throws {
        savedPreferences = UserDefaults.standard.object(forKey: UserDefaultsPreferenceStorage.key)
    }

    override func tearDown() async throws {
        if let savedPreferences {
            UserDefaults.standard.set(savedPreferences, forKey: UserDefaultsPreferenceStorage.key)
        } else {
            UserDefaults.standard.removeObject(forKey: UserDefaultsPreferenceStorage.key)
        }
    }

    // MARK: - AP-02

    #if canImport(AppKit)

    // MARK: - AP-08

    func testANewInstallIsAskedOnceAfterTheFirstConnection() async throws {
        let suite = "b25-i1-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let system = FakeNotifications(permission: .undetermined)
        let (client, _, _) = await Self.connectedClient()

        let first = Self.window(GoatAppRootView(
            client: client, identity: .preview, firstNotificationPrompt: FirstNotificationPrompt(notifications: system, defaults: defaults)
        ))
        await waitUntilPolled("the permission request") { system.requests == 1 }
        first.close()

        // The next launch: even if the system still has no answer, the app does not ask by itself again.
        system.permission = .undetermined
        await FirstNotificationPrompt(notifications: system, defaults: defaults).askOnce()
        XCTAssertEqual(system.requests, 1)
    }

    // MARK: - Host look rules

    func testAReadThatWasOvertakenByAChangeIsDropped() async {
        let store = HostThemeStore(retryDelays: [.zero])
        await store.follow(.init(machineID: "mac", isConnected: true, follows: true)) { _ in
            store.ingest(HostAppearanceUpdatedEvent(
                environmentID: "mac", themeID: nil, themeMode: nil, rawJSON: Self.theme(canvas: "#0a7a20", type: "appearance_updated")
            ))
            return Self.theme(canvas: "#c01090")
        }
        XCTAssertEqual(store.palette(for: .dark, document: SettingsPreferenceDocument())?.screen, GoatHexColor(hex: 0x0A7A20))
    }

    private static func review(expiresAt: Date, generation: Int = 3) -> String {
        let stamp = expiresAt.ISO8601Format(.iso8601(timeZone: .gmt, includingFractionalSeconds: true))
        return #","themeReview":{"generation":\#(generation),"snapshotId":"s","expiresAt":"\#(stamp)","applied":{"themeId":"agent-look"}}"#
    }

    func testNumbersTooLargeForAColorAreRefused() {
        let huge = String(repeating: "9", count: 400)
        for bad in ["hsl(\(huge), 100%, 25%)", "oklch(0.5 0.1 \(huge))", "oklch(0.5 \(huge) 20)", "rgb(\(huge) 0 0)"] {
            XCTAssertNil(HostThemeColors.color(bad, over: GoatHexColor(red: 0, green: 0, blue: 0)), String(bad.prefix(8)))
        }
    }

    func testHexDigitsOutsideASCIIAreRefused() {
        XCTAssertNil(HostThemeColors.color("#ｆｆｆ", over: GoatHexColor(red: 0, green: 0, blue: 0)))
    }

    func testAPhoneWithoutSettingsWriteCannotAnswer() async {
        let (client, bridge, envID) = await Self.connectedClient(scopes: ["orchestration:read"])
        do {
            _ = try await client.answerHostThemeReview(environmentID: envID, generation: 1, keep: true)
            XCTFail("expected a refusal")
        } catch {
            XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "update_appearance" })
        }
    }

    private static func window(_ root: some View) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: -4000, y: -4000, width: 393, height: 852), styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: root.environment(\.scenePhase, .active))
        window.orderBack(nil)
        return window
    }
    #endif

    // MARK: - Helpers

    nonisolated static func theme(canvas: String, type: String? = nil, review: String = "") -> String {
        let colors = "{\"canvas\":\"\(canvas)\",\"surface\":\"\(canvas)\",\"surfaceRaised\":\"\(canvas)\"}"
        let head = type.map { "\"type\":\"\($0)\"," } ?? ""
        return "{\(head)\"appearance\":{\"themeMode\":\"system\",\"themeId\":\"agent-look\",\"customThemes\":[],"
            + "\"environmentTheme\":{\"id\":\"agent-look\",\"label\":\"Agent look\",\"appearance\":\"light\",\"colors\":{},"
            + "\"variants\":{\"light\":\(colors),\"dark\":\(colors)},\"updatedAt\":\"2026-12-23T00:00:00Z\"}\(review)}}"
    }

    static func connectedClient(
        scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"]
    ) async -> (LiveGoatCoreClient, FakeNativeClientBridge, String) {
        let envID = "env-b25-i1-\(UUID().uuidString)"
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b25i1.\(UUID().uuidString)")
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: envID, nodeID: "ab23cd45ef67gh23ij45kl67mn", displayName: "Mac Studio",
            remoteNoisePubB64: "bm9pc2VwdWI=", relays: ["https://relay.example"], direct: [],
            hostAddress: "studio.local", routeKindRaw: "penRelay"
        )])
        let client = LiveGoatCoreClient(
            bridge: bridge, machineStore: store,
            botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000, enableNetworkMonitor: false
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: envID, socketID: "sock-1", state: "connected", detail: nil)], hasMore: false
        ))
        await client.waitForDrainIdle()
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "environmentId": envID, "label": "Mac Studio", "trustLevel": "owner",
            "scopes": scopes, "capabilities": ["phone_alerts/1"], "hello": ["capabilities": ["phone_alerts/1"]],
        ] as [String: Any]))
        await client.waitForDrainIdle()
        return (client, bridge, envID)
    }
}

@MainActor
final class FakeNotifications: LocalNotificationControlling {
    var permission: SettingsNotificationPermission
    var answer: LocalNotificationRequestOutcome = .granted
    private(set) var requests = 0

    init(permission: SettingsNotificationPermission) { self.permission = permission }

    func currentPermission() async -> SettingsNotificationPermission { permission }
    func requestPermission() async -> LocalNotificationRequestOutcome {
        requests += 1
        if permission == .undetermined { permission = answer == .granted ? .enabled : .disabled }
        return permission == .enabled ? .granted : .denied
    }
    func sendTestNotification() async -> Bool { true }
}
