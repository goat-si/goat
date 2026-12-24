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

        await waitUntilPolled("the app drawn in the computer's magenta") { Self.isMagenta(window) }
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
        // Where the banner draws Undo and Keep in a 393 point wide window, from the top left.
        for (point, kind) in [(CGPoint(x: 339, y: 46), "keep"), (CGPoint(x: 270, y: 46), "revert")] {
            let (client, bridge, envID) = await Self.connectedClient()
            bridge.rpcResponder = { method, _ in
                method == "read_appearance" ? (true, Self.theme(canvas: "#c01090"), nil) : (true, "{}", nil)
            }
            let window = Self.window(GoatAppRootView(client: client, identity: .preview))
            defer { window.close() }
            await waitUntilPolled("the app drawn in the computer's magenta") { Self.isMagenta(window) }
            XCTAssertFalse(Self.showsReview(window), "nothing is under review yet")

            let deadline = Date.now.addingTimeInterval(15).ISO8601Format(.iso8601(timeZone: .gmt, includingFractionalSeconds: true))
            bridge.emitInboundFrame(environmentID: envID, socketID: "sock-1", rawJSON: Self.theme(
                canvas: "#0a7a20", type: "appearance_updated",
                review: #","themeReview":{"generation":7,"snapshotId":"s1","expiresAt":"\#(deadline)","applied":{"themeId":"agent-look"}}"#
            ))
            await waitUntilPolled("the banner") { Self.showsReview(window) }
            try Self.click(point, in: window)
            await waitUntilPolled("the \(kind) answer") { bridge.recordedRPCs.contains { $0.method == "update_appearance" } }

            let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "update_appearance" })
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
            XCTAssertEqual(Array(params.keys), ["themeAction"], "a phone may send this field and nothing else")
            let action = try XCTUnwrap(params["themeAction"] as? [String: Any])
            XCTAssertEqual(action["kind"] as? String, kind)
            XCTAssertEqual(action["generation"] as? Int, 7)
            await waitUntilPolled("the banner leaving") { !Self.showsReview(window) }
        }
    }

    /// The Keep button is neutral ink, so it stands out from the green the whole window is drawn in.
    private static func showsReview(_ window: NSWindow) -> Bool {
        guard let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return false }
        view.layoutSubtreeIfNeeded()
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let scale = Double(bitmap.pixelsWide) / view.bounds.width
        guard let color = bitmap.colorAt(x: Int(318 * scale), y: Int(46 * scale))?.usingColorSpace(.sRGB) else { return false }
        let channels = [color.redComponent, color.greenComponent, color.blueComponent]
        return (channels.max() ?? 0) - (channels.min() ?? 0) < 0.1
    }

    private static func click(_ point: CGPoint, in window: NSWindow) throws {
        let height = try XCTUnwrap(window.contentView).bounds.height
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            window.sendEvent(try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: NSPoint(x: point.x, y: height - point.y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
            )))
        }
    }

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

    /// The first computer connects while GOAT's face hops. The alert would cut that off.
    func testTheQuestionWaitsForTheGreetingAndIsNotLost() async throws {
        let suite = "b25-i1-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let system = FakeNotifications(permission: .undetermined), face = UUID()
        FirstPairingGreeting.shared.set(true, for: face)
        defer { FirstPairingGreeting.shared.set(false, for: face) }
        let (client, _, _) = await Self.connectedClient()
        let app = Self.window(GoatAppRootView(
            client: client, identity: .preview, firstNotificationPrompt: FirstNotificationPrompt(notifications: system, defaults: defaults)
        ))
        // discipline-allow: test-fixed-sleep nothing may happen meanwhile
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(system.requests, 0)
        FirstPairingGreeting.shared.set(false, for: face)
        await waitUntilPolled("the permission request") { system.requests == 1 }
        app.close()
    }

    func testThePromptLeavesAnAnsweredPermissionAlone() async throws {
        let suite = "b25-i1-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        for permission in [SettingsNotificationPermission.enabled, .disabled] {
            let system = FakeNotifications(permission: permission)
            await FirstNotificationPrompt(notifications: system, defaults: defaults).askOnce()
            XCTAssertEqual(system.requests, 0)
        }
    }

    // MARK: - Host look rules

    private static func following(_ json: String, retry: [Duration] = [.zero]) async -> HostThemeStore {
        let store = HostThemeStore(retryDelays: retry)
        await store.follow(.init(machineID: "mac", isConnected: true, follows: true)) { _ in json }
        return store
    }

    func testSyncSwitchAndThePhonesOwnThemeDecideWhatIsDrawn() async {
        let custom = await Self.following(Self.theme(canvas: "#c01090"))
        var document = SettingsPreferenceDocument()
        document.themeId = "grove"
        XCTAssertEqual(custom.palette(for: .dark, document: document)?.screen, GoatHexColor(hex: 0xC01090))
        document.syncHostTheme = false
        XCTAssertNil(custom.palette(for: .dark, document: document), "sync off shows the phone's own theme")

        let builtIn = await Self.following(#"{"appearance":{"themeMode":"dark","themeId":"ocean"}}"#)
        document = SettingsPreferenceDocument()
        XCTAssertEqual(builtIn.palette(for: .light, document: document), GoatThemePaletteID.ocean.lightPalette)
        document.themeId = "goat-code"
        XCTAssertNil(builtIn.palette(for: .light, document: document), "a theme picked on the phone stays, the stock one too")
    }

    func testACustomThemeAppliesOnlyForAnAppearanceItHasColorsFor() throws {
        let json = ##"{"appearance":{"themeMode":"system","themeId":"a","environmentTheme":{"id":"a","label":"A","appearance":"dark","colors":{"canvas":"#101820"}}}}"##
        let look = try XCTUnwrap(HostLook(json: json))
        XCTAssertNil(look.light)
        XCTAssertEqual(look.dark?.screen, GoatHexColor(hex: 0x101820))
        let unselected = try XCTUnwrap(HostLook(json: json.replacingOccurrences(of: #""themeId":"a""#, with: #""themeId":"iris""#)))
        XCTAssertNil(unselected.dark)
    }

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

    func testReviewCountsDownAndSurvivesAClockThatDisagrees() throws {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func seconds(_ offset: TimeInterval) throws -> Int {
            let look = try XCTUnwrap(HostLook(json: Self.theme(canvas: "#c01090", review: Self.review(expiresAt: now + offset)), receivedAt: now))
            XCTAssertEqual(look.review?.themeName, "Agent look")
            return try XCTUnwrap(look.review).secondsLeft(at: now)
        }
        XCTAssertEqual(try seconds(9), 9)
        XCTAssertEqual(try seconds(-120), 15, "a phone clock that runs ahead still shows the banner")
        XCTAssertEqual(try seconds(300), 15)
        let look = try XCTUnwrap(HostLook(json: Self.theme(canvas: "#c01090", review: Self.review(expiresAt: now + 9)), receivedAt: now))
        XCTAssertEqual(look.review?.secondsLeft(at: now + 10), 0)
    }

    func testARefusedAnswerKeepsTheReviewAndALostConnectionDropsIt() async {
        let store = await Self.following(Self.theme(canvas: "#c01090", review: Self.review(expiresAt: .now + 12)))
        await store.answer(keep: true) { _, _, _ in throw GoatCoreError.rpcFailure(message: "No permission") }
        XCTAssertEqual(store.answerError, "No permission")
        XCTAssertEqual(store.review?.generation, 3)
        XCTAssertFalse(store.isAnswering)

        await store.follow(.init(machineID: "mac", isConnected: false, follows: true)) { _ in nil }
        XCTAssertNil(store.review)
        XCTAssertNotNil(store.palette(for: .dark, document: SettingsPreferenceDocument()), "the last look stays while the computer is away")
    }

    func testAnAnswerThatFailsAfterSwitchingComputersStaysWithItsOwnComputer() async {
        let json = Self.theme(canvas: "#c01090", review: Self.review(expiresAt: .now + 12))
        let store = HostThemeStore(retryDelays: [.zero])
        await store.follow(.init(machineID: "a", isConnected: true, follows: true)) { _ in json }
        await store.answer(keep: true) { _, _, _ in
            await store.follow(.init(machineID: "b", isConnected: true, follows: true)) { _ in json }
            await MainActor.run { XCTAssertFalse(store.isAnswering, "the other computer's buttons stay usable") }
            throw GoatCoreError.rpcFailure(message: "No permission")
        }
        XCTAssertNotNil(store.review)
        XCTAssertNil(store.answerError)
        await store.follow(.init(machineID: "a", isConnected: true, follows: true)) { _ in json }
        XCTAssertEqual(store.answerError, "No permission")
    }

    func testSurfacesNoTextCanBeReadOnFallBackToTheStockOnes() {
        for isDark in [true, false] {
            let palette = HostThemeColors.palette(
                roles: ["canvas": "#ffffff", "surface": "#ffffff", "text": "#000000", "surfaceRaised": "#000000"], isDark: isDark
            )
            for surface in [palette.screen, palette.card, palette.groupedCard, palette.rowSelected] {
                for ink in [palette.foreground, palette.foregroundMuted, palette.danger, palette.primary] {
                    XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: surface), 4.5)
                }
            }
        }
    }

    func testAStrongBorderKeepsTheThemesOwnSurfaces() {
        for (isDark, surface, border) in [(false, "#ffffff", "#000000"), (true, "#000000", "#ffffff"), (true, "#0a1a4a", "#ffffff")] {
            let palette = HostThemeColors.palette(
                roles: ["canvas": surface, "surface": surface, "surfaceRaised": surface, "border": border], isDark: isDark
            )
            let stock = GoatHexColor(red: 0, green: 0, blue: 0)
            XCTAssertEqual(palette.screen, HostThemeColors.color(surface, over: stock))
            XCTAssertEqual(palette.card, HostThemeColors.color(surface, over: stock))
            XCTAssertEqual(palette.border, HostThemeColors.color(border, over: stock))
            XCTAssertNotEqual(palette.rowSelected, palette.card, "a selected row still stands out")
            for surface in [palette.screen, palette.card, palette.groupedCard, palette.rowSelected] {
                for ink in [palette.foreground, palette.foregroundMuted, palette.danger, palette.primary] {
                    XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: surface), 4.5)
                }
            }
        }
    }

    func testAThemeThatSetsOnlyTheRaisedSurfaceKeepsIt() {
        XCTAssertEqual(HostThemeColors.palette(roles: ["surfaceRaised": "#402040"], isDark: true).groupedCard, GoatHexColor(hex: 0x402040))
        XCTAssertEqual(HostThemeColors.palette(roles: ["surfaceRaised": "#ffe0ff"], isDark: false).card, GoatHexColor(hex: 0xFFE0FF))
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

    func testThemeColorsStayReadableAndUnsafeValuesAreRefused() {
        let black = GoatHexColor(red: 0, green: 0, blue: 0)
        XCTAssertEqual(HostThemeColors.color("#fff", over: black), GoatHexColor(hex: 0xFFFFFF))
        XCTAssertEqual(HostThemeColors.color("#ffffff80", over: black), GoatHexColor(hex: 0x808080))
        XCTAssertEqual(HostThemeColors.color("rgb(255 0 0 / 50%)", over: black), GoatHexColor(hex: 0x800000))
        XCTAssertEqual(HostThemeColors.color("hsl(120, 100%, 25%)", over: black), GoatHexColor(hex: 0x008000))
        XCTAssertEqual(HostThemeColors.color("oklch(1 0 0)", over: black), GoatHexColor(hex: 0xFFFFFF))
        XCTAssertEqual(HostThemeColors.color("oklch(62.8% 0.2577 29.23)", over: black)?.red, 255)
        for bad in ["", "red", "var(--x)", "rgb(var(--x) 0 0)", "#12345", "url(x)", "rgb(1,2)", "calc(1 2 3)", "rgb(nan 0 0)", "rgb(1e999 0 0)"] {
            XCTAssertNil(HostThemeColors.color(bad, over: black), bad)
        }
        for isDark in [true, false] {
            let palette = HostThemeColors.palette(
                roles: ["canvas": "#808080", "surface": "#808080", "surfaceRaised": "#808080", "border": "#808080", "text": "#818181", "error": "#7f7f7f"],
                isDark: isDark
            )
            for ink in [palette.foreground, palette.foregroundMuted, palette.danger, palette.primary, palette.focus, palette.iconMuted] {
                XCTAssertGreaterThanOrEqual(ink.contrastRatio(against: palette.card), 4.5)
            }
            XCTAssertGreaterThanOrEqual(palette.primaryForeground.contrastRatio(against: palette.primary), 4.5)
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

    private static func isMagenta(_ window: NSWindow) -> Bool {
        share(of: window) { $0.redComponent > 0.6 && $0.greenComponent < 0.35 && $0.blueComponent > 0.4 } > 0.3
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
