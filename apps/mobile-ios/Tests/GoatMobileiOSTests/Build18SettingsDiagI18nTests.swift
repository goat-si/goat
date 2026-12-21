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
// 4. B18-I18N-01 Wave 1 (P0): Consolidated 811+ `Resources/Localizable.xcstrings`, 5 `adaptive_copy_*` KO keys,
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
    private(set) var recordedChanges: [[HostModelFavoriteChange]] = []

    init(snapshot: HostModelFavoritesSnapshot) {
        self.snapshot = snapshot
    }

    func loadFavorites() async throws -> HostModelFavoritesSnapshot {
        snapshot
    }

    func updateFavorites(changes: [HostModelFavoriteChange]) async throws -> [HostModelFavorite] {
        recordedChanges.append(changes)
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

private func makeLiveClientForB18Tests(
    envID: String = "env-b18-1",
    socketID: String = "sock-b18-1",
    scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"],
    rpcHandler: @escaping @Sendable (_ method: String, _ paramsJSON: String) -> (ok: Bool, resultJSON: String?, error: String?)
) async -> (LiveGoatCoreClient, FakeNativeClientBridge) {
    let bridge = FakeNativeClientBridge()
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
    bridge.rpcResponder = rpcHandler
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
    let settingsJSON = #"{"type":"settings","settings":{"notifications":{"turnCompleteMode":"unfocused","phoneOnlyWhenAway":true,"awayAfterSecs":60,"heldEscalationSecs":30,"muteExemptNeedsYou":true,"hidePreviews":false}}}"#
    bridge.triggerWake(with: NativeChangeBatch(
        changes: [
            .socketStateChanged(environmentID: envID, socketID: socketID, state: "connected", detail: nil),
        ],
        hasMore: false
    ))
    await client.waitForDrainIdle()
    bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: helloJSON)
    bridge.emitInboundFrame(environmentID: envID, socketID: socketID, rawJSON: settingsJSON)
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

        // Turning it back off clears it cleanly.
        settings.hidePreviews = false
        let offPayload = store.buildHostNotificationPayload(environmentID: envID, settings: settings)
        #expect(offPayload["hidePreviews"] as? Bool == false)
        store.hydrateConfirmedHostNotificationSettings(environmentID: envID, settings: settings)
        let snapOff = try store.snapshotSectionJSON(environmentID: envID, section: .notifications)
        let decodedOff = try #require(RustSettingsSuiteStore.decodeHostNotificationSettings(fromSectionPayloadJSON: snapOff.payloadJSON))
        #expect(decodedOff.hidePreviews == false)
    }

    @Test func notificationsViewModelExposesHidePreviewsAndPersistsOrRollsBack() async throws {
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

        // Toggling sends hidePreviews=true and updates state.
        await vm.perform("hide-previews")
        #expect(host.updates.last?.hidePreviews == true)
        #expect(vm.sections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" }?.kind == .toggle(isOn: true))

        // Failed update rolls back to previous value and surfaces error.
        host.nextUpdate = .failed(message: "Permission denied")
        await vm.perform("hide-previews")
        #expect(vm.sections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" }?.kind == .toggle(isOn: true))
        #expect(vm.sections.first { $0.id == "privacy" }?.banner == "Permission denied"
            || vm.sections.first { $0.id == "delivery" }?.banner == "Permission denied")

        // Korean localization resolves natural Korean title & subtitle.
        let koSections = vm.sections(locale: Locale(identifier: "ko"))
        let koRow = try #require(koSections.first { $0.id == "privacy" }?.rows.first { $0.id == "hide-previews" })
        #expect(koRow.title == "알림 미리보기 숨기기")
        #expect(koRow.subtitle?.contains("푸시") == true)
    }

    @Test func liveClientUpdateSettingsRoundTripsHidePreviewsOverRPC() async throws {
        final class Captured: @unchecked Sendable {
            let lock = NSLock()
            var methods: [String] = []
            var payloads: [[String: Any]] = []
        }
        let captured = Captured()
        let (client, _) = await makeLiveClientForB18Tests { method, paramsJSON in
            let parsed = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any]) ?? [:]
            captured.lock.withLock {
                captured.methods.append(method)
                captured.payloads.append(parsed)
            }
            let notif = (parsed["notifications"] as? [String: Any]) ?? [:]
            let hide = (notif["hidePreviews"] as? Bool) ?? false
            let reply = #"{"ok":true,"settings":{"notifications":{"turnCompleteMode":"unfocused","phoneOnlyWhenAway":true,"awayAfterSecs":60,"heldEscalationSecs":30,"muteExemptNeedsYou":true,"hidePreviews":\#(hide ? "true" : "false")}}}"#
            return (true, reply, nil)
        }

        var next = HostNotificationSettings()
        next.hidePreviews = true
        let saved = try await client.updateHostNotificationSettings(environmentID: "env-b18-1", settings: next)
        #expect(saved.hidePreviews == true)

        let reloaded = try await client.loadHostNotificationSettings(environmentID: "env-b18-1")
        #expect(reloaded.settings.hidePreviews == true)
        #expect(captured.lock.withLock { captured.methods } == ["update_settings"])
        let sentNotif = captured.lock.withLock { captured.payloads.first?["notifications"] as? [String: Any] }
        #expect(sentNotif?["hidePreviews"] as? Bool == true)

        // Toggle back to false round-trips cleanly.
        var off = saved
        off.hidePreviews = false
        let savedOff = try await client.updateHostNotificationSettings(environmentID: "env-b18-1", settings: off)
        #expect(savedOff.hidePreviews == false)
        let reloadedOff = try await client.loadHostNotificationSettings(environmentID: "env-b18-1")
        #expect(reloadedOff.settings.hidePreviews == false)
    }
}

// MARK: - 2. B18-SET-02: Host modelFavorites Sync (#6344)

@MainActor
@Suite("B18-SET-02: Host Model Favorites Sync (#6344)")
struct B18ModelFavoritesTests {
    @Test func modelFavoriteValidationAndOrderCapMatchRustContract() throws {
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
        let initial: [HostModelFavorite] = []
        let afterStars = try HostModelFavorite.applyChanges([
            HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: true),
            HostModelFavoriteChange(provider: "claudeAgent", model: "claude-opus-5-5", favorite: true),
            HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: true),
        ], to: initial)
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

        // 256 cap refuses 257th star without mutating list.
        let full = (0..<HostModelFavorite.maxCount).map { HostModelFavorite(provider: "codex", model: "m\($0)") }
        #expect(throws: (any Error).self) {
            _ = try HostModelFavorite.applyChanges([
                HostModelFavoriteChange(provider: "codex", model: "one-more", favorite: true),
            ], to: full)
        }
    }

    @Test func liveClientSyncsModelFavoritesViaSetModelFavoritesRPCAndMirrorsComposerStorage() async throws {
        let suiteName = "B18ModelFavorites-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }
        let localStore = HostModelFavoritesStore(userDefaults: defaults)

        final class Captured: @unchecked Sendable {
            let lock = NSLock()
            var methods: [String] = []
            var payloads: [[String: Any]] = []
        }
        let captured = Captured()
        let (client, _) = await makeLiveClientForB18Tests { method, paramsJSON in
            let parsed = (try? JSONSerialization.jsonObject(with: Data(paramsJSON.utf8)) as? [String: Any]) ?? [:]
            captured.lock.withLock {
                captured.methods.append(method)
                captured.payloads.append(parsed)
            }
            let reply = #"{"ok":true,"settings":{"modelFavorites":[{"provider":"codex","model":"gpt-6-luna"},{"provider":"claudeAgent","model":"claude-opus-5-5"}]}}"#
            return (true, reply, nil)
        }

        let updated = try await client.updateHostModelFavorites(
            environmentID: "env-b18-1",
            changes: [
                HostModelFavoriteChange(provider: "codex", model: "gpt-6-luna", favorite: true),
                HostModelFavoriteChange(provider: "claudeAgent", model: "claude-opus-5-5", favorite: true),
            ],
            store: localStore
        )

        #expect(updated == [
            HostModelFavorite(provider: "codex", model: "gpt-6-luna"),
            HostModelFavorite(provider: "claudeAgent", model: "claude-opus-5-5"),
        ])
        #expect(captured.lock.withLock { captured.methods } == ["update_settings"])
        let sentPayload = captured.lock.withLock { captured.payloads.first }
        // Must send canonical `setModelFavorites`, NEVER raw `modelFavorites`.
        #expect(sentPayload?["modelFavorites"] == nil)
        let sentChanges = sentPayload?["setModelFavorites"] as? [[String: Any]]
        #expect(sentChanges?.count == 2)
        #expect(sentChanges?.first?["provider"] as? String == "codex")
        #expect(sentChanges?.first?["model"] as? String == "gpt-6-luna")
        #expect(sentChanges?.first?["favorite"] as? Bool == true)

        // Mirrored into UserDefaults `goat.composer.favoriteModelIDs` so ComposerModelPickerSheet stays in sync!
        let composerRaw = defaults.string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? ""
        let composerIDs = Set(composerRaw.split(separator: "\n").map(String.init))
        #expect(composerIDs == Set(["gpt-6-luna", "claude-opus-5-5"]))

        // Persisted per environment in HostModelFavoritesStore.
        #expect(localStore.load(environmentID: "env-b18-1") == updated)
    }

    @Test func modelFavoritesViewModelTogglesRollsBackAndLocalizesKorean() async {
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
        #expect(vm.isFavorite(provider: "codex", model: "gpt-5.4"))
        #expect(!vm.isFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6"))

        // Star second model.
        await vm.toggleFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6")
        #expect(vm.isFavorite(provider: "claudeAgent", model: "claude-sonnet-4-6"))
        #expect(service.recordedChanges.last == [
            HostModelFavoriteChange(provider: "claudeAgent", model: "claude-sonnet-4-6", favorite: true),
        ])

        // Error rolls back cleanly.
        service.failUpdateMessage = "Host refused update"
        await vm.toggleFavorite(provider: "codex", model: "gpt-5.4")
        #expect(vm.isFavorite(provider: "codex", model: "gpt-5.4"))
        #expect(vm.errorMessage == "Host refused update")

        // Korean labels.
        #expect(SettingsModelFavoritesCopy.sectionTitle(locale: Locale(identifier: "ko")) == "즐겨찾는 모델")
        #expect(SettingsModelFavoritesCopy.sectionTitle(locale: Locale(identifier: "en")) == "Favorite models")
    }
}

// MARK: - 3. B18-DIAG-01: Real CrashCaptureManager Diagnostics

@MainActor
@Suite("B18-DIAG-01: Real CrashCaptureManager in Settings > Diagnostics")
struct B18CrashCaptureDiagnosticsTests {
    @Test func diagnosticsReadsRealCrashCaptureManagerReportsHonorsOptInAndExportsRedacted() async throws {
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

        // Ingest a real crash with sensitive tokens and paths; legacy goat2-fatal-errors.json does NOT exist.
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
        ])
        #expect(saved == 1)

        let missingLegacyURL = tempRoot.appendingPathComponent("goat2-fatal-errors.json")
        let source = LocalCrashLogSource(crashCaptureManager: manager, legacyFileURL: missingLegacyURL)
        let copier = B18MemoryCopier()
        let vm = SettingsDiagnosticsViewModel(crashes: source, streams: nil, copier: copier, version: "1.0.0", build: "18")

        // 1. With optIn == false, Diagnostics STILL displays the real crash metadata (no empty false-negative!),
        //    and does NOT leak unopted-in stack frames or secret tokens.
        await vm.load()
        guard case .records(let metadataRows) = vm.crashSection else {
            Issue.record("Expected real CrashCaptureManager crash record to appear even before opt-in, got \(String(describing: vm.crashSection))")
            return
        }
        #expect(metadataRows.count == 1)
        #expect(metadataRows[0].message.contains("Crash SIG(11)"))
        #expect(metadataRows[0].frames.isEmpty, "Raw stack frames stay gated until crash export opt-in is enabled")
        #expect(vm.supportsCrashExportOptIn == true)
        #expect(vm.isCrashExportOptedIn == false)

        // 2. Enabling opt-in reloads full redacted report & stack frames cleanly.
        await vm.setCrashExportOptIn(true)
        #expect(manager.isOptedIn() == true)
        #expect(vm.isCrashExportOptedIn == true)
        guard case .records(let fullRows) = vm.crashSection else {
            Issue.record("Expected full redacted crash record after opt-in")
            return
        }
        #expect(fullRows.count == 1)
        #expect(!fullRows[0].frames.isEmpty)
        #expect(!fullRows[0].message.contains("ghp_SecretCrashToken123456789"))

        // 3. Copying exports redacted report without leaking secrets or home paths.
        await vm.perform("copy-crash")
        let exported = try #require(copier.lastCopied)
        #expect(exported.contains("GOAT 1.0.0 (18)"))
        #expect(exported.contains("Crash SIG(11)"))
        #expect(!exported.contains("ghp_SecretCrashToken123456789"))
        #expect(!exported.contains("/Users/alice/"))

        // 4. Clearing removes persisted reports from CrashCaptureManager.
        await vm.clearCrashReports()
        #expect(manager.listPendingReports().isEmpty)
        if case .empty = vm.crashSection {
            // Expected empty state after clear.
        } else {
            Issue.record("Expected .empty after clearCrashReports(), got \(String(describing: vm.crashSection))")
        }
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

        // Must contain all 811+ consolidated entries from the previously split Sources/Resources catalog.
        let legacyData = try Data(contentsOf: legacySplitURL)
        let legacy = try JSONDecoder().decode(Catalog.self, from: legacyData)
        let missingFromActive = Set(legacy.strings.keys).subtracting(Set(active.strings.keys))
        XCTAssertTrue(
            missingFromActive.isEmpty,
            "Active Resources/Localizable.xcstrings is missing \(missingFromActive.count) keys from Sources/Resources: \(missingFromActive.sorted().prefix(10))"
        )
        XCTAssertGreaterThanOrEqual(active.strings.count, 811)

        // Every entry in active catalog must define all 9 canonical locales with non-empty translated values.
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

        // All 5 adaptive_copy_* keys must have distinct natural Korean translations (never English or raw keys).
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

        // Diagnostics KO copy
        XCTAssertEqual(CrashLogCopy.crashTitle(locale: ko), "크래시")
        XCTAssertEqual(CrashLogCopy.crashTitle(locale: en), "Crashes")
        XCTAssertEqual(CrashLogCopy.emptyTitle(locale: ko), "기록된 크래시 없음")
        XCTAssertEqual(CrashLogCopy.copyCrashTitle(copied: false, locale: ko), "크래시 보고서 복사")
        XCTAssertEqual(CrashLogCopy.copyCrashTitle(copied: true, locale: ko), "복사됨")
        XCTAssertEqual(CrashLogCopy.threadStreamTitle(locale: ko), "스레드 스트림")

        // Notifications KO copy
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

        // About KO copy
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

        // Thread behavior KO copy
        let threadsVM = SettingsThreadBehaviorPageModel(preferences: SettingsPreferences(storage: MemoryPreferenceStorage()))
        XCTAssertEqual(threadsVM.toolCallChoices(locale: ko).map(\.label), ["모두 표시", "성공한 호출 숨기기", "모두 숨기기", "젠 모드"])
        XCTAssertEqual(threadsVM.toolCallChoices(locale: en).map(\.label), ["Show all", "Hide successful", "Hide all", "Zen"])
    }
}
