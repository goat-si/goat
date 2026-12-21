import Foundation
import SwiftUI
import Testing
import XCTest
@testable import GoatMobileiOSCore

// MARK: - Build 18 Lane iOS-18C-E+F1 Regression & Parity Suite
// Covers:
// 1. B18-SET-01 (P0 #6886): Host `hidePreviews` push/desktop notification privacy setting
// 2. B18-SET-02 (P0 #6344): Host-synced `modelFavorites` (`update_settings.setModelFavorites`)
// 3. B18-DIAG-01 (P0): Real `CrashCaptureManager` wiring in `Settings > Diagnostics` (+ legacy fallback)
// 4. B18-I18N-01 Wave 1 (P0): Consolidated 847-key `Resources/Localizable.xcstrings`, 5 `adaptive_copy_*` KO keys,
//    and Settings KO sweep

@MainActor
private final class B18AllowedNotifications: LocalNotificationControlling {
    func currentPermission() async -> SettingsNotificationPermission { .enabled }
    func requestPermission() async -> LocalNotificationRequestOutcome { .granted }
    func sendTestNotification() async -> Bool { true }
}

@MainActor
private final class B18RecordingHostNotifications: HostNotificationSettingsServing {
    var snapshot: HostNotificationSettingsSnapshot?
    var nextUpdate: HostNotificationSettingsUpdate?
    private(set) var updates: [HostNotificationSettings] = []

    init(snapshot: HostNotificationSettingsSnapshot?) {
        self.snapshot = snapshot
    }

    func read() async -> HostNotificationSettingsSnapshot? { snapshot }

    func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
        updates.append(settings)
        if let nextUpdate { return nextUpdate }
        snapshot?.settings = settings
        return .saved(settings)
    }
}

@MainActor
private final class B18FakeModelFavoritesService: SettingsHostModelFavoritesServing {
    var snapshot: HostModelFavoritesSnapshot
    var failUpdateMessage: String?
    var onBeforeUpdate: (@MainActor () async -> Void)?
    var onBeforeLoad: (@MainActor () async -> HostModelFavoritesSnapshot?)?
    private(set) var recordedCalls: [(environmentID: String, changes: [HostModelFavoriteChange])] = []

    init(snapshot: HostModelFavoritesSnapshot) {
        self.snapshot = snapshot
    }

    func loadFavorites() async throws -> HostModelFavoritesSnapshot {
        if let onBeforeLoad, let custom = await onBeforeLoad() {
            return custom
        }
        return snapshot
    }

    func updateFavorites(environmentID: String, changes: [HostModelFavoriteChange]) async throws -> [HostModelFavorite] {
        if let onBeforeUpdate { await onBeforeUpdate() }
        recordedCalls.append((environmentID, changes))
        if let failUpdateMessage {
            throw GoatCoreError.rpcFailure(message: failUpdateMessage)
        }
        let next = try HostModelFavorite.applyChanges(changes, to: snapshot.favorites)
        snapshot.favorites = next
        return next
    }
}

@MainActor
private final class B18MemoryCopier: SettingsReportCopying {
    var ok = true
    private(set) var lastCopied: String?

    func copy(_ text: String) -> Bool {
        if ok { lastCopied = text }
        return ok
    }
}

/// Forwarding bridge over `FakeNativeClientBridge` that deterministically answers one-shot
/// `subscribe_settings` frames with the simulated host's live `HostSettings` JSON (matching the
/// real Rust WS server's `feeds_inbox.rs` behavior).
private final class B18SettingsFeedBridge: NativeClientBridgeProtocol, @unchecked Sendable {
    let inner = FakeNativeClientBridge()
    private let lock = NSLock()
    private var envID: String
    private var settingsBodyJSON: String

    init(envID: String, initialSettingsBodyJSON: String) {
        self.envID = envID
        self.settingsBodyJSON = initialSettingsBodyJSON
    }

    func setHostSettingsBodyJSON(_ json: String) {
        lock.withLock { settingsBodyJSON = json }
    }

    func sendRawText(socketID: String, text: String) throws {
        try inner.sendRawText(socketID: socketID, text: text)
        if let obj = LiveGoatCoreClientProjections.parseJSONObject(text),
           obj["type"] as? String == "subscribe_settings",
           let subID = obj["subId"] as? String {
            let (targetEnv, body) = lock.withLock { (envID, settingsBodyJSON) }
            let frame = #"{"type":"settings","subId":"\#(subID)","settings":\#(body)}"#
            Task { [inner] in
                inner.emitInboundFrame(environmentID: targetEnv, socketID: socketID, rawJSON: frame)
            }
        }
    }

    func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
    func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
    func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
    func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
    func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
    func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
    func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
        try inner.openManagedSocket(environmentID: environmentID, request: request)
    }
    func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
    func sendRpcRequest(
        socketID: String, environmentID: String, method: String,
        paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
    ) throws -> String {
        try inner.sendRpcRequest(
            socketID: socketID, environmentID: environmentID, method: method,
            paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
        )
    }
    func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
    func subscribeTopic(
        socketID: String, environmentID: String, topic: String,
        paramsJSON: String?, cursor: String?
    ) throws {
        try inner.subscribeTopic(
            socketID: socketID, environmentID: environmentID, topic: topic,
            paramsJSON: paramsJSON, cursor: cursor
        )
    }
    func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
    func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
        try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
    }
    func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
    func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
        try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
    }
    func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
    func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
        try inner.queryShellCards(environmentID: environmentID, limit: limit)
    }
    func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
        try inner.listActivityItems(environmentID: environmentID)
    }
    func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
        inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
    }
    func enqueueOutbox(
        entryID: String, clientRequestID: String, environmentID: String,
        scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
    ) throws -> NativeOutboxEntryRecord {
        try inner.enqueueOutbox(
            entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
            scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
        )
    }
    func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
        try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
    }
    func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
    func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
    func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
    func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
    func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
        try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
    }
    func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
    func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
    func trimMemory() -> NativeTrimReport { inner.trimMemory() }
    func compiledRelays() -> [String] { inner.compiledRelays() }
    func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
    func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
        inner.setInboundFrameHandler(handler)
    }
    func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
        inner.setSocketCloseDetailHandler(handler)
    }
}

private func makeLiveClientForB18Tests(
    envID: String = "env-b18-1",
    socketID: String = "sock-b18-1",
    scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"],
    initialSettingsBodyJSON: String = #"{"notifications":{"turnCompleteMode":"unfocused","phoneOnlyWhenAway":true,"awayAfterSecs":60,"heldEscalationSecs":30,"muteExemptNeedsYou":true,"hidePreviews":false}}"#,
    rpcHandler: @escaping @Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?)
) async -> (LiveGoatCoreClient, B18SettingsFeedBridge) {
    let bridge = B18SettingsFeedBridge(envID: envID, initialSettingsBodyJSON: initialSettingsBodyJSON)
    let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
    store.savePairedMachines([
        PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: "node-b18-1",
            displayName: "Studio B18",
            remoteNoisePubB64: Data(repeating: 9, count: 32).base64EncodedString(),
            relays: ["https://relay.example"],
            direct: [],
            hostAddress: "100.64.0.18",
            routeKindRaw: "pen_relay"
        ),
    ])
    bridge.inner.rpcResponder = rpcHandler
    let client = LiveGoatCoreClient(
        bridge: bridge,
        identity: .preview,
        machineStore: store,
        reconnectBaseDelaySeconds: 30,
        reconnectMaxDelaySeconds: 60,
        enableNetworkMonitor: false,
        hotShellStore: NativeHotShellSnapshotStore.inMemory()
    )
    client.workspaceBurstCoalesceNanoseconds = 0
    let scopesJSON = scopes.map { "\"\($0)\"" }.joined(separator: ",")
    let helloJSON = #"{"type":"phone_hello","environmentId":"\#(envID)","label":"Studio B18","scopes":[\#(scopesJSON)],"capabilities":["model_favorites"]}"#
    let settingsJSON = #"{"type":"settings","settings":\#(initialSettingsBodyJSON)}"#
    bridge.inner.triggerWake(with: NativeChangeBatch(
        changes: [
            .socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil),
        ],
        hasMore: false
    ))
    await client.waitForDrainIdle()
    bridge.inner.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: helloJSON)
    bridge.inner.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: settingsJSON)
    await client.waitForDrainIdle()
    return (client, bridge)
}

// MARK: - 1. B18-SET-01: Host hidePreviews (#6886)

@MainActor
@Suite("B18-SET-01: Host Notification hidePreviews (#6886)")
struct B18HidePreviewsTests {
    @Test func rustSettingsSuiteRoundTripsHidePreviews() throws {
        let store = RustSettingsSuiteStore()
        let envID = "env-b18-hide-previews"
        var settings = HostNotificationSettings()
        #expect(settings.hidePreviews == false)

        settings.hidePreviews = true
        let payload = store.buildHostNotificationPayload(environmentID: envID, settings: settings)
        #expect(payload["hidePreviews"] as? Bool == true)

        store.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: settings)
        let snap = try store.snapshotSectionJSON(environmentID: envID, section: .notifications)
        let decoded = try #require(RustSettingsSuiteStore.decodeHostNotificationSettings(fromSectionPayloadJSON: snap.payloadJSON))
        #expect(decoded.hidePreviews == true)

        settings.hidePreviews = false
        let offPayload = store.buildHostNotificationPayload(environmentID: envID, settings: settings)
        #expect(offPayload["hidePreviews"] as? Bool == false)
        store.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: settings)
        let snapOff = try store.snapshotSectionJSON(environmentID: envID, section: .notifications)
        let decodedOff = try #require(RustSettingsSuiteStore.decodeHostNotificationSettings(fromSectionPayloadJSON: snapOff.payloadJSON))
        #expect(decodedOff.hidePreviews == false)
    }

    @Test func notificationsViewModelExposesHidePreviewsHandlesReadOnlyAndLocalizesKo() async throws {
        // Read-only host disables hide-previews and refuses mutations.
        let readOnlyHost = B18RecordingHostNotifications(
            snapshot: HostNotificationSettingsSnapshot(settings: HostNotificationSettings(hidePreviews: true), canWrite: false)
        )
        let readOnlyVM = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: B18AllowedNotifications(),
            hostSettings: readOnlyHost,
            onOpenSystemSettings: {}
        )
        await readOnlyVM.load()
        let roRow = try #require(readOnlyVM.sections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" })
        #expect(roRow.isDisabled == true)
        #expect(roRow.kind == .toggle(isOn: true))
        await readOnlyVM.perform("hide-previews")
        #expect(readOnlyHost.updates.isEmpty)

        // Writable host toggles, rolls back on error, and localizes KO.
        let host = B18RecordingHostNotifications(
            snapshot: HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
        )
        let vm = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: B18AllowedNotifications(),
            hostSettings: host,
            onOpenSystemSettings: {}
        )
        await vm.load()

        let privacySection = try #require(vm.sections.first { $0.id == "privacy" })
        let hideRow = try #require(privacySection.rows.first { $0.id == "hide-previews" })
        #expect(hideRow.title == "Hide notification previews")
        #expect(hideRow.kind == .toggle(isOn: false))
        #expect(!hideRow.isDisabled)

        await vm.perform("hide-previews")
        #expect(host.updates.last?.hidePreviews == true)
        #expect(vm.sections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" }?.kind == .toggle(isOn: true))

        host.nextUpdate = .failed(message: "Permission denied")
        await vm.perform("hide-previews")
        #expect(vm.sections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" }?.kind == .toggle(isOn: true))
        #expect(vm.sections.first { $0.id == "delivery" }?.banner == "Permission denied")

        let koSections = vm.sections(locale: Locale(identifier: "ko"))
        let koRow = try #require(koSections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" })
        #expect(koRow.title == "알림 미리보기 숨기기")
        #expect(koRow.subtitle?.contains("푸시") == true)
    }

    @Test func liveClientReadsColdStartHidePreviewsTrueReflectsRemoteTrueToFalseAndRoundTripsRPC() async throws {
        final class Captured: @unchecked Sendable {
            let lock = NSLock()
            var methods: [String] = []
            var payloads: [[String: Any]] = []
        }
        let captured = Captured()
        let hostWithHideOn = #"{"notifications":{"turnCompleteMode":"unfocused","phoneOnlyWhenAway":true,"awayAfterSecs":60,"heldEscalationSecs":30,"muteExemptNeedsYou":true,"hidePreviews":true}}"#
        let hostWithHideOff = #"{"notifications":{"turnCompleteMode":"unfocused","phoneOnlyWhenAway":true,"awayAfterSecs":60,"heldEscalationSecs":30,"muteExemptNeedsYou":true,"hidePreviews":false}}"#

        let (client, bridge) = await makeLiveClientForB18Tests(
            envID: "env-b18-hide-live",
            initialSettingsBodyJSON: hostWithHideOn
        ) { method, paramsJSON in
            let parsed = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any]) ?? [:]
            captured.lock.withLock {
                captured.methods.append(method)
                captured.payloads.append(parsed)
            }
            // Real Rust host returns empty `CommandValue::default()` (`{}`) and updates live settings feed.
            return (true, "{}", nil)
        }

        // 1. Cold start where host already has `hidePreviews: true` MUST read `true` (never wiped to false!).
        let coldLoaded = try await client.loadHostNotificationSettings(environmentID: "env-b18-hide-live")
        #expect(coldLoaded.settings.hidePreviews == true)

        // 2. Remote Desktop/Web flips host `hidePreviews` from `true -> false`: iOS MUST reflect `false` (no sticky cache!).
        bridge.setHostSettingsBodyJSON(hostWithHideOff)
        let afterRemoteFlip = try await client.loadHostNotificationSettings(environmentID: "env-b18-hide-live")
        #expect(afterRemoteFlip.settings.hidePreviews == false)

        // 3. Phone enables `hidePreviews` -> sends canonical `update_settings.notifications.hidePreviews = true` and reads back `true`.
        bridge.setHostSettingsBodyJSON(hostWithHideOn)
        var next = afterRemoteFlip.settings
        next.hidePreviews = true
        let saved = try await client.updateHostNotificationSettings(environmentID: "env-b18-hide-live", settings: next)
        #expect(saved.hidePreviews == true)
        #expect(captured.lock.withLock { captured.methods } == ["update_settings"])
        let sentNotif = captured.lock.withLock { captured.payloads.first?["notifications"] as? [String: Any] }
        #expect(sentNotif?["hidePreviews"] as? Bool == true)
    }
}

// MARK: - 2. B18-SET-02: Host modelFavorites Sync (#6344)

@MainActor
@Suite("B18-SET-02: Host Model Favorites Sync (#6344)")
struct B18ModelFavoritesTests {
    @Test func modelFavoriteValidationOrderCapSwapAndHeterogeneousParseMatchRustContract() throws {
        #expect(HostModelFavorite.isValidProviderInstanceID("codex"))
        #expect(HostModelFavorite.isValidProviderInstanceID("claudeAgent"))
        #expect(HostModelFavorite.isValidProviderInstanceID("my_provider-1"))
        #expect(!HostModelFavorite.isValidProviderInstanceID("../etc"))
        #expect(!HostModelFavorite.isValidProviderInstanceID("1bad"))
        #expect(!HostModelFavorite.isValidProviderInstanceID(""))
        #expect(!HostModelFavorite.isValidProviderInstanceID(String(repeating: "a", count: 65)))

        #expect(HostModelFavorite.isValidModelID("gpt-5.4"))
        #expect(!HostModelFavorite.isValidModelID(""))
        #expect(!HostModelFavorite.isValidModelID(" padded "))
        #expect(!HostModelFavorite.isValidModelID("bad\nmodel"))
        #expect(!HostModelFavorite.isValidModelID(String(repeating: "m", count: 257)))

        // Star appends in order; repeat star preserves position; unstar removes.
        let afterStars = try HostModelFavorite.applyChanges([
            HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: true),
            HostModelFavoriteChange(provider: "claudeAgent", model: "claude-opus-5-5", favorite: true),
            HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: true),
        ], to: [])
        #expect(afterStars == [
            HostModelFavorite(provider: "codex", model: "gpt-6-luna"),
            HostModelFavorite(provider: "claudeAgent", model: "claude-opus-5-5"),
        ])

        let afterUnstar = try HostModelFavorite.applyChanges([
            HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: false),
        ], to: afterStars)
        #expect(afterUnstar == [
            HostModelFavorite(provider: "claudeAgent", model: "claude-opus-5-5"),
        ])

        // Too many changes (>256) throws .tooManyChanges.
        let tooMany = (0..<257).map { HostModelFavoriteChange(provider: "codex", model: "m\($0)", favorite: true) }
        #expect(throws: HostModelFavoriteValidationError.tooManyChanges) {
            _ = try HostModelFavorite.applyChanges(tooMany, to: [])
        }

        // 256 cap refuses 257th star without mutating list, BUT allows atomic swap `[star("new"), unstar("m0")]`.
        let full = (0..<HostModelFavorite.maxCount).map { HostModelFavorite(provider: "codex", model: "m\($0)") }
        #expect(throws: HostModelFavoriteValidationError.exceedsFavoriteLimit) {
            _ = try HostModelFavorite.applyChanges([
                HostModelFavoriteChange(provider: "codex", model: "one-more", favorite: true),
            ], to: full)
        }
        let swapped = try HostModelFavorite.applyChanges([
            HostModelFavoriteChange(provider: "codex", model: "new-256", favorite: true),
            HostModelFavoriteChange(provider: "codex", model: "m0", favorite: false),
        ], to: full)
        #expect(swapped.count == 256)
        #expect(swapped.last == HostModelFavorite(provider: "codex", model: "new-256"))
        #expect(!swapped.contains(HostModelFavorite(provider: "codex", model: "m0")))

        // Heterogeneous array with malformed elements skips bad entries and retains valid ones (P1-3).
        let mixedRaw: [Any] = [
            "not-a-dict",
            42,
            ["provider": "../evil", "model": "bad"],
            ["provider": "codex", "model": "gpt-6-luna"],
        ]
        #expect(HostModelFavorite.parseList(mixedRaw) == [
            HostModelFavorite(provider: "codex", model: "gpt-6-luna"),
        ])
    }

    @Test func liveClientReadsHostFavoritesSyncsLastUnstarAndPreservesMultiEnvUnionMirror() async throws {
        let suiteName = "B18ModelFavorites-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let localStore = HostModelFavoritesStore(userDefaults: defaults)

        // Seed Env A locally to prove Env B updates preserve Env A's composer stars (P1-1).
        localStore.save([HostModelFavorite(provider: "antigravity", model: "gemini-env-a")], for: "env-a")

        final class Captured: @unchecked Sendable {
            let lock = NSLock()
            var methods: [String] = []
            var payloads: [[String: Any]] = []
        }
        let captured = Captured()
        let hostInitial = #"{"modelFavorites":[{"provider":"codex","model":"gpt-6-luna"}]}"#
        let hostEmptyAfterUnstar = #"{}"#

        let (client, bridge) = await makeLiveClientForB18Tests(
            envID: "env-b",
            initialSettingsBodyJSON: hostInitial
        ) { method, paramsJSON in
            let parsed = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any]) ?? [:]
            captured.lock.withLock {
                captured.methods.append(method)
                captured.payloads.append(parsed)
            }
            return (true, "{}", nil)
        }

        // 1. Load pulls remote Desktop/Web favorites directly from live host `subscribe_settings` (P0-3).
        let loaded = try await client.loadHostModelFavorites(environmentID: "env-b", store: localStore)
        #expect(loaded.favorites == [HostModelFavorite(provider: "codex", model: "gpt-6-luna")])

        // 2. Composer mirror holds the UNION of Env A and Env B (never overwrites Env A!).
        let unionAfterLoad = Set((defaults.string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? "").split(separator: "\n").map(String.init))
        #expect(unionAfterLoad == Set(["gemini-env-a", "gpt-6-luna"]))

        // 3. Unstarring the last favorite on Env B sends `setModelFavorites` (never `modelFavorites`),
        //    and when the host omits `modelFavorites` (Rust `skip_serializing_if = "Vec::is_empty"`),
        //    iOS resolves `[]` while keeping Env A's star in composer mirror!
        bridge.setHostSettingsBodyJSON(hostEmptyAfterUnstar)
        let afterUnstar = try await client.updateHostModelFavorites(
            environmentID: "env-b",
            changes: [HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: false)],
            store: localStore
        )
        #expect(afterUnstar.isEmpty)
        #expect(localStore.load(environmentID: "env-b").isEmpty)
        #expect(captured.lock.withLock { captured.methods } == ["update_settings"])
        let sentPayload = captured.lock.withLock { captured.payloads.first }
        #expect(sentPayload?["modelFavorites"] == nil)
        let sentChanges = sentPayload?["setModelFavorites"] as? [[String: Any]]
        #expect(sentChanges?.first?["favorite"] as? Bool == false)

        let unionAfterUnstar = Set((defaults.string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? "").split(separator: "\n").map(String.init))
        #expect(unionAfterUnstar == Set(["gemini-env-a"]))
    }

    @Test func modelFavoritesViewModelPinsEnvGuardsConcurrentLoadHandlesReadOnlyAndFailsClosed() async {
        // Unconfigured client fails closed (never fakes success).
        let unconfiguredService = LiveSettingsHostModelFavoritesService(
            client: UnconfiguredGoatCoreClient(),
            machines: { [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)] }
        )
        await #expect(throws: (any Error).self) {
            _ = try await unconfiguredService.loadFavorites()
        }
        await #expect(throws: (any Error).self) {
            _ = try await unconfiguredService.updateFavorites(
                environmentID: "studio",
                changes: [HostModelFavoriteChange(provider: "codex", model: "gpt-5.4", favorite: true)]
            )
        }

        // Read-only snapshot blocks toggle.
        let roService = B18FakeModelFavoritesService(snapshot: HostModelFavoritesSnapshot(
            environmentID: "studio",
            environmentLabel: "Mac Studio",
            canWrite: false,
            favorites: [],
            availableModels: [HostModelFavoriteOption(provider: "codex", providerLabel: "Codex", model: "gpt-5.4", displayName: "GPT-5.4")]
        ))
        let roVM = SettingsModelFavoritesViewModel(service: roService)
        await roVM.load()
        await roVM.toggleFavorite(provider: "codex", model: "gpt-5.4")
        #expect(roService.recordedCalls.isEmpty)

        // Writable VM pins environmentID, defers concurrent load during save, rolls back on error, localizes KO.
        let initial = HostModelFavoritesSnapshot(
            environmentID: "studio",
            environmentLabel: "Mac Studio",
            canWrite: true,
            favorites: [HostModelFavorite(provider: "codex", model: "gpt-5.4")],
            availableModels: [
                HostModelFavoriteOption(provider: "codex", providerLabel: "Codex", model: "gpt-5.4", displayName: "GPT-5.4"),
                HostModelFavoriteOption(provider: "claudeAgent", providerLabel: "Claude", model: "claude-sonnet-4-6", displayName: "Claude Sonnet 4.6"),
            ]
        )
        let service = B18FakeModelFavoritesService(snapshot: initial)
        let vm = SettingsModelFavoritesViewModel(service: service)
        await vm.load()

        // Simulate a concurrent load() firing while toggleFavorite() is in flight (P1-2).
        service.onBeforeUpdate = { [weak vm] in
            await vm?.load()
        }
        await vm.toggleFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6")
        service.onBeforeUpdate = nil
        #expect(vm.isFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6"))
        #expect(service.recordedCalls.last?.environmentID == "studio")
        #expect(service.recordedCalls.last?.changes == [
            HostModelFavoriteChange(provider: "claudeAgent", model: "claude-sonnet-4-6", favorite: true),
        ])

        // Simulate a stale in-flight load() that started before toggleFavorite() and resolves after it finishes (C-Gate R2 P2-1).
        let staleSnapshot = service.snapshot
        #expect(staleSnapshot.favorites.contains(HostModelFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6")))
        var loadGate: CheckedContinuation<HostModelFavoritesSnapshot?, Never>?
        service.onBeforeLoad = {
            await withCheckedContinuation { cont in
                loadGate = cont
            }
        }
        let staleLoadTask = Task { await vm.load() }
        while loadGate == nil { await Task.yield() }
        await vm.toggleFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6")
        #expect(!vm.isFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6"))
        loadGate?.resume(returning: staleSnapshot)
        await staleLoadTask.value
        service.onBeforeLoad = nil
        // Stale load must be discarded so it does not overwrite the confirmed unstar.
        #expect(!vm.isFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6"))

        service.failUpdateMessage = "Host refused update"
        await vm.toggleFavorite(provider: "codex", model: "gpt-5.4")
        #expect(vm.isFavorite(provider: "codex", model: "gpt-5.4"))
        #expect(vm.errorMessage == "Host refused update")

        #expect(SettingsModelFavoritesCopy.sectionTitle(locale: Locale(identifier: "ko")) == "즐겨찾는 모델")
        #expect(SettingsModelFavoritesCopy.sectionTitle(locale: Locale(identifier: "en")) == "Favorite models")
    }
}

// MARK: - 3. B18-DIAG-01: Real CrashCaptureManager Diagnostics

@MainActor
@Suite("B18-DIAG-01: Real CrashCaptureManager in Settings > Diagnostics")
struct B18CrashCaptureDiagnosticsTests {
    @Test func diagnosticsReadsRealCrashCaptureReportsHonorsOptInDedupesIDsAndBoundsOversizedExport() async throws {
        let tempRoot = FileManager.default.temporaryDirectory
            .appendingPathComponent("B18Diag-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let storeDir = tempRoot.appendingPathComponent("CrashReports", isDirectory: true)
        let crashStore = AtomicBoundedCrashStore(storeDirectoryProvider: { storeDir })
        let optInStore = InMemoryCrashOptInStore()
        let manager = CrashCaptureManager(
            store: crashStore,
            optInStore: optInStore,
            appVersion: "1.0.0",
            appBuild: "18",
            clock: { 1_766_300_000_000 }
        )

        // Ingest two real crashes with the SAME timestamp and title to verify distinct ForEach IDs (P2-2).
        let saved = manager.ingestDiagnostics([
            MetricKitDiagnosticEvent(
                kind: .metricKitCrash,
                timestampMs: 1_766_300_000_000,
                title: "Crash SIG(11)",
                message: "EXC_BAD_ACCESS Authorization: Bearer ghp_SecretCrashToken123456789",
                callStackTree: "0 GoatMobileiOSCore 0x10042 /Users/alice/goat/App.swift:42\n1 UIKitCore 0x20000",
                appVersion: "1.0.0",
                appBuild: "18",
                osVersion: "iPhone OS 18.2",
                deviceType: "iPhone16,2",
                signalName: "SIG(11)"
            ),
            MetricKitDiagnosticEvent(
                kind: .metricKitCrash,
                timestampMs: 1_766_300_000_000,
                title: "Crash SIG(11)",
                message: "Second crash at same millisecond",
                callStackTree: "0 GoatMobileiOSCore 0x10099",
                appVersion: "1.0.0",
                appBuild: "18",
                signalName: "SIG(11)"
            ),
        ])
        #expect(saved == 2)

        let missingLegacyURL = tempRoot.appendingPathComponent("goat2-fatal-errors.json")
        let source = LocalCrashLogSource(crashCaptureManager: manager, legacyFileURL: missingLegacyURL)
        let copier = B18MemoryCopier()
        let vm = SettingsDiagnosticsViewModel(crashes: source, streams: nil, copier: copier, version: "1.0.0", build: "18")

        // 1. With optIn == false, real crash metadata appears with distinct IDs, zero frames,
        //    and `copy-crash` exports metadata ONLY (zero stack trace or secret leakage!).
        await vm.load()
        guard case .records(let metadataRows) = vm.crashSection else {
            Issue.record("Expected real CrashCaptureManager crash records before opt-in, got \(String(describing: vm.crashSection))")
            return
        }
        #expect(metadataRows.count == 2)
        #expect(Set(metadataRows.map(\.id)).count == 2, "Duplicate timestamp+title reports must have distinct row IDs")
        #expect(metadataRows.allSatisfy { $0.frames.isEmpty })
        #expect(vm.supportsCrashExportOptIn == true)
        #expect(vm.isCrashExportOptedIn == false)

        await vm.perform("copy-crash")
        let preOptInExport = try #require(copier.lastCopied)
        #expect(preOptInExport.contains("mxcrash-"))
        #expect(!preOptInExport.contains("EXC_BAD_ACCESS"))
        #expect(!preOptInExport.contains("UIKitCore"))
        #expect(!preOptInExport.contains("ghp_SecretCrashToken123456789"))

        // 2. Enabling opt-in reveals full redacted stack frames and redacts secrets/paths on copy.
        await vm.setCrashExportOptIn(true)
        #expect(manager.isOptedIn() == true)
        guard case .records(let fullRows) = vm.crashSection else {
            Issue.record("Expected full redacted crash records after opt-in")
            return
        }
        #expect(fullRows.count == 2)
        #expect(fullRows.contains { !$0.frames.isEmpty })

        await vm.perform("copy-crash")
        let exported = try #require(copier.lastCopied)
        #expect(exported.contains("GOAT 1.0.0 (18)"))
        #expect(exported.contains("Crash SIG(11)"))
        #expect(!exported.contains("ghp_SecretCrashToken123456789"))
        #expect(!exported.contains("/Users/alice/"))

        // 3. Turning opt-in back off (`true -> false`) immediately re-locks stack traces.
        await vm.setCrashExportOptIn(false)
        #expect(manager.isOptedIn() == false)
        if case .records(let relockedRows) = vm.crashSection {
            #expect(relockedRows.allSatisfy { $0.frames.isEmpty })
        } else {
            Issue.record("Expected metadata-only records after disabling opt-in")
        }

        // 4. Clearing removes persisted reports from CrashCaptureManager.
        await vm.clearCrashReports()
        #expect(manager.listPendingReports().isEmpty)
        if case .empty = vm.crashSection {
            // Expected empty state after clear.
        } else {
            Issue.record("Expected .empty after clearCrashReports(), got \(String(describing: vm.crashSection))")
        }
    }

    @Test func diagnosticsOversizedExportOver256KiBTruncatesSafelyAndStillCopies() async throws {
        @MainActor
        final class LargeCrashSource: CrashLogSource {
            func load() async -> CrashLogSnapshot {
                let bigDetail = String(repeating: "frame 0x100000 GoatMobileiOSCore\n", count: 3000)
                let records = (0..<5).map { idx in
                    StartupCrashRecord(
                        reportID: "big-\(idx)",
                        timestamp: Date(timeIntervalSince1970: Double(1_766_300_000 + idx)),
                        description: "Large crash \(idx)",
                        frames: ["frame0"],
                        detail: bigDetail
                    )
                }
                return CrashLogSnapshot(records: records, startupLog: .kept, recordedLog: true)
            }
        }
        let copier = B18MemoryCopier()
        let vm = SettingsDiagnosticsViewModel(crashes: LargeCrashSource(), streams: nil, copier: copier, version: "1.0.0", build: "18")
        await vm.load()
        await vm.perform("copy-crash")
        let copied = try #require(copier.lastCopied)
        #expect(copied.utf8.count <= DiagnosticsRedactor.maxDiagnosticsUTF8Bytes)
        #expect(copied.hasSuffix("...[truncated]"))
        #expect(vm.crashCopied == true)
    }

    @Test func diagnosticsRemainsBackwardCompatibleWithLegacyFatalErrorsFile() async throws {
        let tempRoot = FileManager.default.temporaryDirectory
            .appendingPathComponent("B18DiagLegacy-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempRoot, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempRoot) }

        let emptyStore = AtomicBoundedCrashStore(storeDirectoryProvider: {
            tempRoot.appendingPathComponent("EmptyCrashReports", isDirectory: true)
        })
        let manager = CrashCaptureManager(
            store: emptyStore,
            optInStore: InMemoryCrashOptInStore(),
            appVersion: "1.0.0",
            appBuild: "18"
        )
        let legacyURL = tempRoot.appendingPathComponent("goat2-fatal-errors.json")
        let nowMs = Date().timeIntervalSince1970 * 1000.0
        let legacyJSON = """
        [{"timestampMs":\(nowMs),"description":"Legacy startup fault","frames":["frame0"],"detail":"Legacy detail"}]
        """
        try Data(legacyJSON.utf8).write(to: legacyURL)

        let source = LocalCrashLogSource(crashCaptureManager: manager, legacyFileURL: legacyURL)
        let snap = await source.load()
        #expect(snap.records.count == 1)
        #expect(snap.records.first?.description == "Legacy startup fault")
    }
}

// MARK: - 4. B18-I18N-01 Wave 1: Consolidated xcstrings + 5 adaptive_copy_* KO Keys + Settings KO Sweep

final class B18I18nConsolidationAndSettingsKoTests: XCTestCase {
    private static let requiredLocales: Set<String> = [
        "de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh",
    ]

    private struct Catalog: Decodable {
        let sourceLanguage: String
        let version: String
        let strings: [String: Entry]

        struct Entry: Decodable {
            let localizations: [String: Loc]?
        }

        struct Loc: Decodable {
            let stringUnit: Unit?
        }

        struct Unit: Decodable {
            let state: String
            let value: String
        }
    }

    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    func testConsolidatedResourcesXcstringsIsValidMergedSupersetWithZeroAdaptiveCopyKoLeaks() throws {
        let activeURL = Self.mobileIOSRoot.appendingPathComponent("Resources/Localizable.xcstrings")
        let legacySplitURL = Self.mobileIOSRoot.appendingPathComponent("Sources/Resources/Localizable.xcstrings")

        let activeData = try Data(contentsOf: activeURL)
        let active = try JSONDecoder().decode(Catalog.self, from: activeData)
        XCTAssertEqual(active.sourceLanguage, "en")
        XCTAssertEqual(active.version, "1.0")

        let legacyData = try Data(contentsOf: legacySplitURL)
        let legacy = try JSONDecoder().decode(Catalog.self, from: legacyData)
        let missingFromActive = Set(legacy.strings.keys).subtracting(Set(active.strings.keys))
        XCTAssertTrue(
            missingFromActive.isEmpty,
            "Active Resources/Localizable.xcstrings is missing \(missingFromActive.count) keys from Sources/Resources: \(missingFromActive.sorted().prefix(10))"
        )
        XCTAssertGreaterThanOrEqual(active.strings.count, 811)

        for (key, entry) in active.strings {
            let locs = try XCTUnwrap(entry.localizations, "Missing localizations for \(key)")
            XCTAssertEqual(Set(locs.keys), Self.requiredLocales, "Key '\(key)' must define exact 9 locales (using 'zh', not 'zh-Hans')")
            for locale in Self.requiredLocales {
                let unit = try XCTUnwrap(locs[locale]?.stringUnit, "Missing stringUnit for \(key)[\(locale)]")
                XCTAssertEqual(unit.state, "translated", "State must be translated for \(key)[\(locale)]")
                XCTAssertFalse(unit.value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, "Empty translation for \(key)[\(locale)]")
                XCTAssertNotEqual(unit.value, key, "Raw key leaked for \(key)[\(locale)]")
            }
        }

        let adaptiveKeys: [(GoatL10nKey, String)] = [
            (.adaptiveCopyPrFailure, "PR 링크를 복사하지 못했습니다"),
            (.adaptiveCopyPrSuccess, "PR 링크 복사됨"),
            (.adaptiveCopyThreadFailure, "스레드를 복사하지 못했습니다"),
            (.adaptiveCopyThreadSuccess, "스레드 복사됨"),
            (.adaptiveCopyTryAgain, "다시 시도해 주세요."),
        ]
        let koLocale = Locale(identifier: "ko")
        for (key, expectedKo) in adaptiveKeys {
            let catalogKo = try XCTUnwrap(active.strings[key.rawValue]?.localizations?["ko"]?.stringUnit?.value)
            let catalogEn = try XCTUnwrap(active.strings[key.rawValue]?.localizations?["en"]?.stringUnit?.value)
            XCTAssertNotEqual(catalogKo, catalogEn, "adaptive_copy key \(key.rawValue) must not copy English into KO")
            XCTAssertEqual(catalogKo, expectedKo)
            XCTAssertEqual(GoatL10n.string(key, locale: koLocale), expectedKo)
        }
    }

    @MainActor
    func testSettingsKoreanSweepResolvesNaturalKoreanWhilePreservingEnglish() {
        let ko = Locale(identifier: "ko")
        let en = Locale(identifier: "en")

        XCTAssertEqual(CrashLogCopy.crashTitle(locale: ko), "크래시")
        XCTAssertEqual(CrashLogCopy.crashTitle(locale: en), "Crashes")
        XCTAssertEqual(CrashLogCopy.emptyTitle(locale: ko), "기록된 크래시 없음")
        XCTAssertEqual(CrashLogCopy.copyCrashTitle(copied: false, locale: ko), "크래시 보고서 복사")
        XCTAssertEqual(CrashLogCopy.copyCrashTitle(copied: true, locale: ko), "복사됨")
        XCTAssertEqual(CrashLogCopy.threadStreamTitle(locale: ko), "스레드 스트림")

        XCTAssertEqual(TurnCompleteNotificationMode.off.localizedLabel(locale: ko), "끄기")
        XCTAssertEqual(TurnCompleteNotificationMode.unfocused.localizedLabel(locale: ko), "포커스 없을 때")
        XCTAssertEqual(TurnCompleteNotificationMode.always.localizedLabel(locale: ko), "항상")
        XCTAssertEqual(TurnCompleteNotificationMode.unfocused.localizedLabel(locale: en), "When unfocused")

        let notifVM = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: B18AllowedNotifications(),
            hostSettings: B18RecordingHostNotifications(
                snapshot: HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
            ),
            onOpenSystemSettings: {}
        )
        let koNotifSections = notifVM.sections(locale: ko)
        XCTAssertEqual(koNotifSections.first { $0.id == "goat-bot" }?.rows.first { $0.id == "bot-alerts" }?.title, "이 기기에서 봇 알림")

        let about = SettingsAboutViewModel(
            build: SettingsAboutBuildInfo(version: "1.0.0", build: "18", bundleIdentifier: "si.goat.goat2.native", penChannel: .release),
            onOpen: { _ in },
            onOpenURL: { _ in true }
        )
        let koAboutTitles = about.sections(locale: ko).flatMap(\.rows).map(\.title)
        XCTAssertTrue(koAboutTitles.contains("이 기기의 저장 공간"))
        XCTAssertTrue(koAboutTitles.contains("진단"))
        XCTAssertTrue(koAboutTitles.contains("오픈소스 라이선스"))
        XCTAssertTrue(koAboutTitles.contains("법적 고지"))
        XCTAssertTrue(koAboutTitles.contains("버전"))

        let threadsVM = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()))
        XCTAssertEqual(threadsVM.toolCallChoices(locale: ko).map(\.label), ["모두 표시", "성공한 호출 숨기기", "모두 숨기기", "젠 모드"])
        XCTAssertEqual(threadsVM.toolCallChoices(locale: en).map(\.label), ["Show all", "Hide successful", "Hide all", "Zen"])

        let micVM = SettingsMicrophonePageModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permission: .ask,
            voiceEnvironments: [SettingsVoiceEnvironmentOption(id: "m1", label: "Studio")]
        )
        XCTAssertEqual(micVM.localizedVoiceSectionTitle(locale: ko), "음성 인식")
        XCTAssertEqual(micVM.localizedPermissionActionLabel(locale: ko), "마이크 접근 허용")
        XCTAssertEqual(micVM.localizedVoiceInputLabel(locale: en), "Use existing voice input")
    }
}
