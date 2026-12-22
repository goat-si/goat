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

    // MARK: - AP-01

    func testOpeningAppearanceKeepsThePhonesOwnModeAndTheme() async {
        let (client, bridge, envID) = await Self.connectedClient()
        bridge.rpcResponder = { method, _ in
            method == "read_appearance"
                ? (true, #"{"appearance":{"themeMode":"system","themeId":"ocean","customThemes":[]}}"#, nil)
                : (true, "{}", nil)
        }
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        let model = SettingsAppearancePageModel(
            preferences: preferences,
            hostAppearanceServing: LiveHostAppearanceService(
                client: client, preferences: preferences,
                machines: { [SettingsMachineRecord(id: envID, label: "Mac Studio", status: .online)] }
            )
        )
        model.setThemeMode(.dark)
        model.selectBoth(.grove)
        XCTAssertTrue(model.syncHostTheme, "sync is on by default")
        let saved = storage.data

        await model.loadHostAppearance()

        XCTAssertNotNil(model.hostAppearance, "the computer was read")
        XCTAssertEqual(model.themeMode, .dark)
        XCTAssertEqual(model.lightThemeID, .grove)
        XCTAssertEqual(model.darkThemeID, .grove)
        XCTAssertEqual(storage.data, saved, "reading the computer's look must not write the phone's preferences")
    }

    // MARK: - AP-06

    func testTurningBotAlertsOffStopsAlertDeliveryAndOnBringsItBack() async {
        let (client, bridge, envID) = await Self.connectedClient()
        let delivered = AlertBox()
        client.onPhoneAlertDeliveredForTesting = { delivered.append($0.identifier) }
        client.phoneAlertAppActiveOverrideForTesting = false
        let posted = AlertBox()
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLivePhoneAlertDidReceive, object: nil, queue: nil
        ) { posted.append(($0.object as? PhoneAlertNotificationPayload)?.identifier ?? "") }
        defer { NotificationCenter.default.removeObserver(observer) }

        let settings = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: UserDefaultsPreferenceStorage()),
            notifications: FakeNotifications(permission: .enabled), onOpenSystemSettings: {}
        )
        await settings.load()

        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: Self.alert("evt-before"))
        XCTAssertEqual(delivered.count, 1, "on by default")

        await settings.perform("bot-alerts")
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: Self.alert("evt-off"))
        XCTAssertEqual(delivered.count, 1, "the switch is off, so nothing may be shown")
        XCTAssertEqual(posted.count, 1)

        await settings.perform("bot-alerts")
        bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: Self.alert("evt-on-again"))
        XCTAssertEqual(delivered.count, 2, "the switch is on again")
    }

    // MARK: - AP-15

    func testSavedFullPreviewIsRestoredWhenPreferencesAreStillLoadingAtStart() async {
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.goatBotLockScreenPreview = .full }
        // The app's own document decodes after the first frame, which is later than the pages are built.
        let preferences = SettingsPreferences(storage: storage, deferInitialDecode: true)
        XCTAssertFalse(preferences.isHydrated)
        var sent: [NotificationPrivacyMode] = []
        let restore = SettingsNotificationPrivacySync.restore(preferences, center: NotificationCenter()) {
            sent.append($0)
            return $0
        }
        await restore?.value
        XCTAssertEqual(sent, [.fullPreview])
    }

    // MARK: - AP-02

    #if canImport(AppKit)
    func testTheAppRootIsDrawnInTheComputersCustomColoursAndFollowsChanges() async throws {
        let (client, bridge, envID) = await Self.connectedClient()
        bridge.rpcResponder = { method, _ in
            method == "read_appearance" ? (true, Self.theme(canvas: "#c01090"), nil) : (true, "{}", nil)
        }
        let window = Self.window(GoatAppRootView(client: client, identity: .preview))
        defer { window.close() }

        await waitUntilPolled("the app drawn in the computer's magenta") {
            Self.share(of: window) { $0.redComponent > 0.6 && $0.greenComponent < 0.35 && $0.blueComponent > 0.4 } > 0.3
        }
        bridge.emitInboundFrame(
            environmentID: envID, socketID: "sock-1",
            rawJSON: Self.theme(canvas: "#0a7a20", type: "appearance_updated")
        )
        await waitUntilPolled("the app following the computer's change to green") {
            Self.share(of: window) { $0.greenComponent > 0.35 && $0.redComponent < 0.35 && $0.blueComponent < 0.35 } > 0.3
        }
    }

    // MARK: - AS-05

    func testKeepAndUndoAnswerTheAgentThemeUnderReview() async throws {
        for (button, kind) in [("Keep", "keep"), ("Undo", "revert")] {
            let (client, bridge, envID) = await Self.connectedClient()
            bridge.rpcResponder = { method, _ in
                method == "read_appearance" ? (true, Self.theme(canvas: "#c01090"), nil) : (true, "{}", nil)
            }
            let window = Self.window(GoatAppRootView(client: client, identity: .preview))
            defer { window.close() }
            await waitUntilPolled("the first read") { bridge.recordedRPCs.contains { $0.method == "read_appearance" } }
            XCTAssertNil(Self.button(button, in: window), "nothing is under review yet")

            let deadline = Date.now.addingTimeInterval(15).ISO8601Format(.iso8601(timeZone: .gmt, includingFractionalSeconds: true))
            bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: Self.theme(
                canvas: "#0a7a20", type: "appearance_updated",
                review: #","themeReview":{"generation":7,"snapshotId":"s1","expiresAt":"\#(deadline)","applied":{"themeId":"agent-look"}}"#
            ))
            await waitUntilPolled("the \(button) button") { Self.button(button, in: window) != nil }
            _ = Self.button(button, in: window)?.accessibilityPerformPress()
            await waitUntilPolled("the \(kind) answer") { bridge.recordedRPCs.contains { $0.method == "update_appearance" } }

            let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "update_appearance" })
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
            XCTAssertEqual(Array(params.keys), ["themeAction"], "a phone may send this field and nothing else")
            let action = try XCTUnwrap(params["themeAction"] as? [String: Any])
            XCTAssertEqual(action["kind"] as? String, kind)
            XCTAssertEqual(action["generation"] as? Int, 7)
            await waitUntilPolled("the banner leaving") { Self.button(button, in: window) == nil }
        }
    }

    private static func button(_ label: String, in window: NSWindow) -> (any NSAccessibilityProtocol)? {
        func find(_ element: Any, depth: Int) -> (any NSAccessibilityProtocol)? {
            guard depth < 60, let node = element as? any NSAccessibilityProtocol else { return nil }
            if node.accessibilityRole() == .button, node.accessibilityLabel() == label || node.accessibilityTitle() == label { return node }
            for child in node.accessibilityChildren() ?? [] {
                if let match = find(child, depth: depth + 1) { return match }
            }
            return nil
        }
        return window.contentView.flatMap { find($0, depth: 0) }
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

    private static func share(of window: NSWindow, where matches: (NSColor) -> Bool) -> Double {
        guard let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return 0 }
        view.layoutSubtreeIfNeeded()
        view.cacheDisplay(in: view.bounds, to: bitmap)
        var hits = 0
        var total = 0
        for x in stride(from: 4, to: bitmap.pixelsWide, by: 24) {
            for y in stride(from: 4, to: bitmap.pixelsHigh, by: 24) {
                total += 1
                if let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), matches(color) { hits += 1 }
            }
        }
        return total == 0 ? 0 : Double(hits) / Double(total)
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

    private static func alert(_ id: String) -> String {
        #"{"type":"phone_alert","eventId":"\#(id)","kind":"turn_completed","threadId":"thr-1","viaPush":false}"#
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

private final class AlertBox: @unchecked Sendable {
    private let lock = NSLock()
    private var ids: [String] = []
    func append(_ id: String) { lock.withLock { ids.append(id) } }
    var count: Int { lock.withLock { ids.count } }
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
