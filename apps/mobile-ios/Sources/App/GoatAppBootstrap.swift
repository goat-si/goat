import Foundation
#if canImport(SwiftUI)
import SwiftUI
#endif

/// Platform-independent mirror of SwiftUI `ScenePhase` so `GoatAppBootstrap` routes `scenePhase`
/// and `UIApplication` background/foreground transitions through one deduplicated lifecycle path.
public enum AppSceneLifecyclePhase: String, Sendable, Equatable {
    case active
    case inactive
    case background
}

/// Explicit cross-platform startup cutover state mirroring Android `GoatNativeApplication.kt`
/// and M1-C `MigrationPhase`.
public enum CutoverMigrationState: Sendable, Equatable {
    case pending
    case running
    case noLegacyData
    case completed(KeychainCutoverReport)
    case incomplete(KeychainCutoverReport)
    case failed(String)

    public var allowsClientStartup: Bool {
        switch self {
        case .noLegacyData, .completed:
            return true
        case .pending, .running, .incomplete, .failed:
            return false
        }
    }

    public init(from state: KeychainCutoverMigrationState) {
        switch state {
        case .idle:
            self = .pending
        case .migrating:
            self = .running
        case .waitingForDeviceUnlock:
            self = .incomplete(
                KeychainCutoverReport(
                    migratedKeys: [],
                    preservedExistingNativeKeys: [],
                    postponedKeys: [],
                    skippedNotPresentCount: 0,
                    protectedDataReady: false
                )
            )
        case .completed(let report):
            self = report.isCleanInstall ? .noLegacyData : .completed(report)
        case .postponed(let report):
            self = .incomplete(report)
        case .failed(let message):
            self = .failed(message)
        }
    }
}

/// Shared, serialized startup & retry cutover gate owned by `GoatAppBootstrap` and consumed by
/// `GoatAppRootView` and `WorkspaceViewModel` so startup never bypasses cutover or forks state.
public actor BootstrapCutoverGate {
    private final class GateStateBox: @unchecked Sendable {
        private let lock = NSLock()
        private var state: CutoverMigrationState = .pending
        private var firstFrameReady: Bool = false

        var current: CutoverMigrationState { lock.withLock { state } }
        func set(_ next: CutoverMigrationState) { lock.withLock { state = next } }
        var isFirstFrameReady: Bool { lock.withLock { firstFrameReady } }
        func markFirstFrameReady() { lock.withLock { firstFrameReady = true } }
    }

    public nonisolated let migrator: LegacyExpoSecureStoreMigrator
    /// Canonical hot-shell store owned by `GoatAppBootstrap` so `GoatAppRootView` / `WorkspaceViewModel`
    /// always read the exact same file URL written by `LiveGoatCoreClient` (`B18-PERF-01`).
    public nonisolated let hotShellStore: NativeHotShellSnapshotStore?
    private nonisolated let stateBox = GateStateBox()
    private var state: CutoverMigrationState = .pending
    private var uiState: KeychainCutoverMigrationState = .idle
    private var inFlightMigration: Task<(CutoverMigrationState, KeychainCutoverMigrationState), Never>?
    /// Runs after each `.completed` commit (the RN preferences cutover); it never changes the gate state.
    private let onCompleted: (@Sendable (CutoverMigrationState) async -> Void)?

    public init(
        migrator: LegacyExpoSecureStoreMigrator,
        hotShellStore: NativeHotShellSnapshotStore? = nil,
        onCompleted: (@Sendable (CutoverMigrationState) async -> Void)? = nil
    ) {
        self.migrator = migrator
        self.hotShellStore = hotShellStore
        self.onCompleted = onCompleted
    }

    /// Lock-backed synchronous snapshot of the cutover gate state for synchronous capability getters
    /// (`CutoverGatedGoatCoreClient`, `DeferredLiveGoatCoreClient`, `GoatAppBootstrap`) so pre-cutover
    /// reads fail closed without touching SQLite, Keychain, or `LiveGoatCoreClient`.
    public nonisolated var currentStateSync: CutoverMigrationState {
        stateBox.current
    }

    public nonisolated var allowsClientStartupSync: Bool { stateBox.current.allowsClientStartup }
    public nonisolated var isFirstFrameReadySync: Bool { stateBox.isFirstFrameReady }
    public nonisolated func markFirstFrameReady() { stateBox.markFirstFrameReady() }
    public func currentState() -> CutoverMigrationState { state }
    public func currentUIState() -> KeychainCutoverMigrationState { uiState }

    private func commitMigrationResult(
        mapped: CutoverMigrationState,
        outcome: KeychainCutoverMigrationState
    ) {
        inFlightMigration = nil
        state = mapped
        uiState = outcome
        stateBox.set(mapped)
        Self.logOutcome(mapped: mapped, uiState: outcome)
        if case .completed = mapped, let onCompleted {
            Task { await onCompleted(mapped) }
        }
    }

    public func awaitMigration(waitForUnlock: Bool) async -> (bootstrapState: CutoverMigrationState, uiState: KeychainCutoverMigrationState) {
        while true {
            if state.allowsClientStartup {
                return (state, uiState)
            }
            if let existing = inFlightMigration {
                let result = await existing.value
                if waitForUnlock,
                   !Task.isCancelled,
                   case .incomplete(let report) = result.0,
                   !report.protectedDataReady,
                   !migrator.isProtectedDataAvailableNow {
                    continue
                }
                return result
            }
            if !migrator.isProtectedDataAvailableNow {
                let waitingOutcome = KeychainCutoverMigrationState.waitingForDeviceUnlock
                let waitingMapped = CutoverMigrationState(from: waitingOutcome)
                state = waitingMapped
                uiState = waitingOutcome
                stateBox.set(waitingMapped)
                if !waitForUnlock {
                    Self.logOutcome(mapped: waitingMapped, uiState: waitingOutcome)
                    return (waitingMapped, waitingOutcome)
                }
                do {
                    try await migrator.protectedDataGate.waitUntilAvailable()
                } catch {
                    return (state, uiState)
                }
                guard !Task.isCancelled, migrator.isProtectedDataAvailableNow else {
                    return (state, uiState)
                }
                continue
            }
            state = .running
            uiState = .migrating
            stateBox.set(.running)
            GoatCoreLog.info("Keychain cutover starting (waitForUnlock=\(waitForUnlock), protectedDataAvailable=\(migrator.isProtectedDataAvailableNow))")
            let migrator = self.migrator
            let task = Task<(CutoverMigrationState, KeychainCutoverMigrationState), Never> {
                let outcome = await migrator.runMigration(waitForUnlock: false)
                let mapped = CutoverMigrationState(from: outcome)
                self.commitMigrationResult(mapped: mapped, outcome: outcome)
                return (mapped, outcome)
            }
            inFlightMigration = task
            let result = await task.value
            if waitForUnlock,
               !Task.isCancelled,
               case .incomplete(let report) = result.0,
               !report.protectedDataReady,
               !migrator.isProtectedDataAvailableNow {
                continue
            }
            return result
        }
    }

    private static func logOutcome(mapped: CutoverMigrationState, uiState: KeychainCutoverMigrationState) {
        switch uiState {
        case .completed(let report):
            let label = mapped == .noLegacyData ? "no_legacy_data" : "completed"
            GoatCoreLog.info(
                "Keychain cutover outcome=\(label) migrated=\(report.migratedKeys.count) preserved=\(report.preservedExistingNativeKeys.count) skipped=\(report.skippedNotPresentCount) postponed=\(report.postponedKeys.count)"
            )
        case .postponed(let report):
            GoatCoreLog.warning(
                "Keychain cutover outcome=postponed migrated=\(report.migratedKeys.count) preserved=\(report.preservedExistingNativeKeys.count) postponed=\(report.postponedKeys.count) protectedDataReady=\(report.protectedDataReady)"
            )
        case .waitingForDeviceUnlock:
            GoatCoreLog.warning("Keychain cutover outcome=waiting_for_device_unlock")
        case .failed(let message):
            GoatCoreLog.error("Keychain cutover outcome=failed reason=\(message)")
        case .idle, .migrating:
            break
        }
    }
}

/// Runtime bootstrap container wiring `GoatAppIdentity` (including explicit `penChannel`),
/// `ProtectedDataGate`, `LegacyExpoSecureStoreReader`, `LegacyExpoSecureStoreMigrator`,
/// shared `BootstrapCutoverGate`, `GoatSuspensionDriver`, and memoized post-cutover `coreClient`.
public final class GoatAppBootstrap: @unchecked Sendable {
    public typealias NativeBridgeFactory = @Sendable (
        _ conversationsDBPath: String,
        _ shellStorePath: String,
        _ penChannel: GoatPenChannel
    ) throws -> any NativeClientBridgeProtocol

    public typealias LegacyShellImportRunner = @Sendable (
        _ bridge: any NativeClientBridgeProtocol,
        _ descriptor: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor
    ) -> Bool

    private final class LegacyImportForegroundParticipant: SuspensionQuiesceParticipant, @unchecked Sendable {
        private weak var bootstrap: GoatAppBootstrap?

        init(bootstrap: GoatAppBootstrap) {
            self.bootstrap = bootstrap
        }

        var openConnectionCount: Int { 0 }
        func pauseWrites() {}
        func quiesceAndClose(generation: UInt64, deadlineMs: Int) {}
        func willEnterForeground() {}
        func didBecomeActive() {
            bootstrap?.schedulePendingLegacyShellImportIfActive()
        }
    }

    /// Default bounded `URLCache.shared` capacities applied on launch (Cat 7 P0).
    public static let defaultURLCacheMemoryCapacity = 16 * 1024 * 1024
    public static let defaultURLCacheDiskCapacity = 64 * 1024 * 1024

    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate
    public let hotShellStore: NativeHotShellSnapshotStore
    public let legacySecureStoreReader: LegacyExpoSecureStoreReader
    public let legacySecureStoreMigrator: LegacyExpoSecureStoreMigrator
    public let cutoverGate: BootstrapCutoverGate
    public let suspensionCoordinator: SerialSuspensionCoordinator
    public let suspensionDriver: GoatSuspensionDriver
    public let crashCaptureManager: CrashCaptureManager
    public private(set) var memoryPressureHandler: GoatMemoryPressureHandler!
    public private(set) var agentActivityRuntime: BootstrapAgentActivityRuntime!

    private let keychainBackend: any KeychainStorageBackend
    private let machineOverridesSource: MachineDeviceOverridesSource
    private let machineOverridesQueue: DispatchQueue
    private let localCatalogMetadataProvider: any LocalCatalogMetadataProvider
    private let cacheDirectoryOverride: URL?
    private let bridgeFactory: NativeBridgeFactory?
    private let legacyShellImportRunner: LegacyShellImportRunner?
    private let legacyImportQueue: DispatchQueue
    private let externalQuiesceMarkObserver: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)?
    private let externalLowPowerModeObserver: (@Sendable (_ lowPowerMode: Bool) -> Void)?
    private var overridesObserver: (any NSObjectProtocol)?
    /// Guards fast pointer/string reads (`memoizedCoreClient`, `resolvedPostCutoverClient`,
    /// `startupStatusLine`, pending pre-cutover APNs/presence buffers). Never held across SQLite/FFI
    /// startup so `@MainActor` callers such as `cancelActivePenPairing()` never block on cold start.
    private let clientLock = NSLock()
    /// Serializes one-time post-cutover SQLite/FFI initialization off the fast state lock.
    private let initLock = NSLock()
    private var memoizedCoreClient: (any GoatCoreClientProtocol)?
    private var resolvedPostCutoverClient: (any GoatCoreClientProtocol)?
    private var startupStatusLine: String = "pending"
    private var pendingApnsRegistration: (tokenHex: String, environment: String)?
    private var pendingPresenceState: ClientPresenceState?
    private var pendingLegacyShellImport: (
        bridge: any NativeClientBridgeProtocol,
        descriptor: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor
    )?
    private var legacyShellImportInFlight = false
    private var legacyImportForegroundParticipant: LegacyImportForegroundParticipant?

    /// Human-readable startup status line emitted to `os_log` when the post-cutover client resolves.
    public var lastCoreStartupStatus: String {
        clientLock.withLock { startupStatusLine }
    }

    public init(
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate,
        taskRunner: any SuspensionBackgroundTaskRunner,
        keychainBackend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)? = nil,
        suspensionCoordinator: SerialSuspensionCoordinator = SerialSuspensionCoordinator(),
        cacheDirectoryOverride: URL? = nil,
        bridgeFactory: NativeBridgeFactory? = nil,
        legacyShellImportRunner: LegacyShellImportRunner? = nil,
        legacyImportQueue: DispatchQueue = DispatchQueue(
            label: "si.goat.native.legacy-shell-import",
            qos: .utility
        ),
        postCutoverHook: PostCutoverHook? = nil,
        cutoverSentinelStore: (any CutoverCompletionSentinelStore)? = nil,
        graceScheduler: any SuspensionTimerScheduler = DispatchSuspensionTimerScheduler(queue: .main),
        marksScheduler: any SuspensionTimerScheduler = DispatchSuspensionTimerScheduler(
            queue: DispatchQueue(label: "si.goat.native.background-quiesce", qos: .utility)
        ),
        notificationCenter: NotificationCenter = .default,
        suspensionNotifications: SuspensionLifecycleNotifications? = nil,
        lowPowerModeProvider: @escaping @Sendable () -> Bool = { ProcessInfo.processInfo.isLowPowerModeEnabled },
        onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)? = nil,
        onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)? = nil,
        crashCaptureManager: CrashCaptureManager? = nil,
        threadSessionBridge: RustThreadSessionBridge = .shared,
        memoryWarningNotificationName: Notification.Name? = GoatMemoryPressureHandler.defaultMemoryWarningNotificationName,
        machineOverridesSource: MachineDeviceOverridesSource = .shared,
        machineOverridesQueue: DispatchQueue = DispatchQueue(label: "si.goat.native.machine-overrides", qos: .userInitiated),
        agentActivityRuntime: BootstrapAgentActivityRuntime? = nil
    ) {
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        let canonicalHotShellStore = NativeHotShellSnapshotStore.liveDefault(
            bundleIdentifier: identity.bundleIdentifier,
            directoryOverride: cacheDirectoryOverride
        )
        self.hotShellStore = canonicalHotShellStore
        self.keychainBackend = keychainBackend
        self.machineOverridesSource = machineOverridesSource
        self.machineOverridesQueue = machineOverridesQueue
        let catalogProvider = localCatalogMetadataProvider ?? SQLiteHotShellCatalogMetadataProvider()
        self.localCatalogMetadataProvider = catalogProvider
        self.cacheDirectoryOverride = cacheDirectoryOverride
        self.bridgeFactory = bridgeFactory
        self.legacyShellImportRunner = legacyShellImportRunner
        self.legacyImportQueue = legacyImportQueue
        self.externalQuiesceMarkObserver = onQuiesceMark
        self.externalLowPowerModeObserver = onLowPowerModeChanged
        let resolvedSentinelStore: (any CutoverCompletionSentinelStore)? = cutoverSentinelStore
            ?? (keychainBackend is SecurityFrameworkKeychainBackend
                ? UserDefaultsCutoverCompletionSentinelStore(bundleIdentifier: identity.bundleIdentifier)
                : nil)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: identity.keychainAccessGroup,
            backend: keychainBackend,
            protectedDataGate: protectedDataGate
        )
        self.legacySecureStoreReader = reader
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedDataGate,
            localCatalogMetadataProvider: catalogProvider,
            sentinelStore: resolvedSentinelStore
        )
        self.legacySecureStoreMigrator = migrator
        var onCompleted: (@Sendable (CutoverMigrationState) async -> Void)?
        if let postCutoverHook {
            onCompleted = { state in await postCutoverHook(state, reader) }
        }
        self.cutoverGate = BootstrapCutoverGate(
            migrator: migrator,
            hotShellStore: canonicalHotShellStore,
            onCompleted: onCompleted
        )
        self.suspensionCoordinator = suspensionCoordinator
        self.suspensionDriver = GoatSuspensionDriver(
            target: suspensionCoordinator,
            taskRunner: taskRunner,
            graceScheduler: graceScheduler,
            marksScheduler: marksScheduler,
            notificationCenter: notificationCenter,
            notifications: suspensionNotifications,
            lowPowerModeProvider: lowPowerModeProvider
        )
        self.crashCaptureManager = crashCaptureManager ?? CrashCaptureManager.makeDefault()
        self.suspensionDriver.setQuiesceHandlers(
            onQuiesceMark: { [weak self] markMs, lowPowerMode in
                self?.handleQuiesceMark(markMs: markMs, lowPowerMode: lowPowerMode)
            },
            onLowPowerModeChanged: { [weak self] lowPowerMode in
                self?.handleLowPowerModeChanged(lowPowerMode)
            }
        )
        self.memoryPressureHandler = GoatMemoryPressureHandler(
            threadSessionBridge: threadSessionBridge,
            liveClientTrim: { [weak self] in
                guard let live = self?.existingLiveClientIfInitialized() as? any LiveMemoryTrimClient else {
                    return NativeTrimReport(freedBytes: 0)
                }
                return live.trimMemoryForSystemWarning()
            },
            notificationCenter: notificationCenter,
            memoryWarningNotificationName: memoryWarningNotificationName
        )
        self.agentActivityRuntime = agentActivityRuntime ?? BootstrapAgentActivityRuntime(
            capabilities: .current(),
            lowPowerModeProvider: lowPowerModeProvider,
            notificationCenter: notificationCenter,
            clientProvider: { [weak self] in self?.resolvedLiveClientIfReady() }
        )
        self.overridesObserver = machineOverridesSource.observeChanges(on: machineOverridesQueue) { [weak self] kind, envID in
            guard let live = self?.existingLiveClientIfInitialized() as? LiveGoatCoreClient else { return }
            live.applyMachineDeviceOverrides(changeKind: kind, affectedEnvironmentID: envID)
        }
    }

    deinit {
        if let overridesObserver { machineOverridesSource.notificationCenter.removeObserver(overridesObserver) }
        if let runtime = agentActivityRuntime {
            _ = suspensionCoordinator.unregister(runtime.suspensionParticipant)
            runtime.stop()
        }
    }

    /// Caps `URLCache.shared` memory and disk budgets so HTTP image/asset responses cannot grow
    /// unboundedly on iOS (Cat 7 P0).
    public static func configureSharedURLCache(
        _ cache: URLCache = .shared,
        memoryCapacity: Int = defaultURLCacheMemoryCapacity,
        diskCapacity: Int = defaultURLCacheDiskCapacity
    ) {
        cache.memoryCapacity = memoryCapacity
        cache.diskCapacity = diskCapacity
    }

    /// Buffers an APNs device token that arrived before cutover completed (or forwards immediately
    /// if the live client is already resolved).
    public func recordPendingApnsToken(hex: String, environment: String) {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty, trimmed.allSatisfy({ $0.isHexDigit }) else { return }
        let normalizedEnv = environment == "sandbox" ? "sandbox" : "production"
        let live = clientLock.withLock { () -> (any GoatCoreClientProtocol)? in
            pendingApnsRegistration = (trimmed, normalizedEnv)
            return resolvedPostCutoverClient
        }
        (live as? any LivePresenceAndPushClient)?.registerApnsDeviceTokenHex(trimmed, environment: normalizedEnv)
    }

    /// Buffers the latest client presence state for replay once `LiveGoatCoreClient` resolves.
    public func recordPendingPresence(_ state: ClientPresenceState) {
        let live = clientLock.withLock { () -> (any GoatCoreClientProtocol)? in
            pendingPresenceState = state
            return resolvedPostCutoverClient
        }
        (live as? any LivePresenceAndPushClient)?.updateClientPresence(state)
    }

    public func handleScenePhaseTransition(_ phase: AppSceneLifecyclePhase) {
        switch phase {
        case .active:
            suspensionDriver.handleWillEnterForeground()
            suspensionDriver.handleDidBecomeActive()
        case .inactive:
            suspensionDriver.handleWillResignActive()
        case .background:
            suspensionDriver.handleWillResignActive()
            suspensionDriver.handleDidEnterBackground()
        }
    }

    #if canImport(SwiftUI)
    public func handleScenePhase(_ phase: ScenePhase) {
        switch phase {
        case .active: handleScenePhaseTransition(.active)
        case .inactive: handleScenePhaseTransition(.inactive)
        case .background: handleScenePhaseTransition(.background)
        @unknown default: break
        }
    }
    #endif

    /// Routes OS background task expiration directly to `SerialSuspensionCoordinator` -> Rust
    /// `NativeClientHandle::background_time_expiring` (`deadlineMs = 0`).
    public func handleBackgroundTimeExpiring() {
        suspensionCoordinator.backgroundTimeExpiring()
    }

    /// Schedules an off-`@MainActor`, deduplicated memory-warning trim for UIKit lifecycle callbacks.
    public func scheduleMemoryWarningTrim(urlCache: URLCache = .shared) {
        memoryPressureHandler.scheduleMemoryWarningTrim(urlCache: urlCache)
    }

    /// Responds to iOS `applicationDidReceiveMemoryWarning` (Cat 7 P0):
    /// - Calls `bridge.trimMemory()` + attachment preview eviction ONLY if `LiveGoatCoreClient` is
    ///   already initialized (never opens SQLite pre-cutover).
    /// - Evicts inactive `RustThreadSessionBridge` sessions while preserving the active foreground surface.
    /// - Evicts `URLCache` cached responses, decoded images, volatile markdown/inline/attributed
    ///   parser caches, scrollback caches, and bot avatar / sent attachment caches.
    @discardableResult
    public func handleMemoryWarning(urlCache: URLCache = .shared) -> NativeTrimReport {
        let report = memoryPressureHandler.handleMemoryWarning(urlCache: urlCache)
        return NativeTrimReport(freedBytes: report.nativeTrimFreedBytes)
    }

    /// Clears process-wide volatile markdown and attributed-string parser caches.
    public static func clearVolatileParserCaches() {
        InlineMarkdownParser.trimMemory()
        MarkdownBlockParser.trimMemory()
        ThreadInlineMarkdownRenderer.trimMemory()
        RustRichMarkdownBridge.trimMemory()
        if Thread.isMainThread {
            MainActor.assumeIsolated {
                ThreadMarkdownProseGroupBuilder.trimMemory()
                SelectableMarkdownSizeCache.shared.trimMemory()
                ThreadMessageClassificationCache.shared.trimMemory()
            }
        } else {
            Task { @MainActor in
                ThreadMarkdownProseGroupBuilder.trimMemory()
                SelectableMarkdownSizeCache.shared.trimMemory()
                ThreadMessageClassificationCache.shared.trimMemory()
            }
        }
    }

    private func handleQuiesceMark(markMs: Int, lowPowerMode: Bool) {
        if let live = existingLiveClientIfInitialized() {
            if markMs >= suspensionDriver.policy.directCloseMarkMs {
                (live as? any LiveBackgroundQuiesceClient)?.quiesceBackgroundSockets(
                    keepActiveMachine: false,
                    reason: "background-direct-close"
                )
                _ = (live as? any LiveMemoryTrimClient)?.trimMemoryForSystemWarning()
                Self.clearVolatileParserCaches()
            } else if markMs >= suspensionDriver.policy.peerReleaseMarkMs {
                (live as? any LiveBackgroundQuiesceClient)?.quiesceBackgroundSockets(
                    keepActiveMachine: true,
                    reason: "background-peer-release"
                )
                _ = (live as? any LiveMemoryTrimClient)?.trimMemoryForSystemWarning()
            }
        }
        NotificationCenter.default.post(
            name: .goatBackgroundQuiesceMarkDidFire,
            object: self,
            userInfo: ["markMs": markMs, "lowPowerMode": lowPowerMode]
        )
        externalQuiesceMarkObserver?(markMs, lowPowerMode)
    }

    private func handleLowPowerModeChanged(_ lowPowerMode: Bool) {
        if lowPowerMode, let live = existingLiveClientIfInitialized() {
            _ = (live as? any LiveMemoryTrimClient)?.trimMemoryForSystemWarning()
            if suspensionCoordinator.currentState == .background {
                (live as? any LiveBackgroundQuiesceClient)?.quiesceBackgroundSockets(
                    keepActiveMachine: true,
                    reason: "low-power-background"
                )
            }
        }
        NotificationCenter.default.post(
            name: .goatLowPowerModeDidChange,
            object: self,
            userInfo: ["lowPowerMode": lowPowerMode]
        )
        externalLowPowerModeObserver?(lowPowerMode)
    }

    /// Work that follows a `.completed` secure-store cutover and never gates startup.
    public typealias PostCutoverHook = @Sendable (CutoverMigrationState, LegacyExpoSecureStoreReader) async -> Void

    /// The app's hook: copies RN's goat.preferences into the native document (LegacyPreferencesCutover).
    public static let rnPreferencesCutover: PostCutoverHook = { state, reader in
        let preferences = await MainActor.run { SettingsPreferences.app }
        await LegacyPreferencesCutover.production(reader: reader).run(gateState: state, preferences: preferences)
    }

    /// Memoized cutover-gated core client. Never opens SQLite before Keychain cutover completes;
    /// on first post-cutover call, initializes `LiveGoatCoreClient` when `GoatClientCore` (or a
    /// custom `bridgeFactory`) is attached, or honestly falls back to `UnconfiguredGoatCoreClient`.
    public var coreClient: any GoatCoreClientProtocol {
        clientLock.withLock {
            if let existing = memoizedCoreClient {
                return existing
            }
            let gated = CutoverGatedGoatCoreClient(
                underlying: DeferredLiveGoatCoreClient(bootstrap: self),
                cutoverGate: cutoverGate
            )
            memoizedCoreClient = gated
            return gated
        }
    }

    /// Returns the concrete post-cutover client ONLY if cutover has completed AND the client has
    /// already been resolved, without opening SQLite or reading Keychain.
    func resolvedLiveClientIfReady() -> (any GoatCoreClientProtocol)? {
        guard cutoverGate.allowsClientStartupSync else { return nil }
        return existingLiveClientIfInitialized()
    }

    /// Returns the already-initialized post-cutover client without triggering lazy SQLite startup.
    func existingLiveClientIfInitialized() -> (any GoatCoreClientProtocol)? {
        clientLock.withLock { resolvedPostCutoverClient }
    }

    /// Resolves and caches the concrete `LiveGoatCoreClient` strictly post-cutover, preparing
    /// `Application Support/goat-conversation-cache` with backup exclusion & iOS file protection,
    /// and registering the dual-SQLite `0xdead10cc` suspension participant.
    func resolveLiveClientPostCutover() -> any GoatCoreClientProtocol {
        let gateState = cutoverGate.currentStateSync
        guard gateState.allowsClientStartup else {
            return UnconfiguredGoatCoreClient()
        }
        if let existing = clientLock.withLock({ resolvedPostCutoverClient }) {
            return existing
        }
        let (resolvedClient, shouldScheduleImport): (any GoatCoreClientProtocol, Bool) = initLock.withLock {
            let lockedGateState = cutoverGate.currentStateSync
            guard lockedGateState.allowsClientStartup else {
                return (UnconfiguredGoatCoreClient(), false)
            }
            if let existing = clientLock.withLock({ resolvedPostCutoverClient }) {
                return (existing, false)
            }
            guard bridgeFactory != nil || UniFFINativeClientBridge.isAvailable else {
                let status = "Active core client: UnconfiguredGoatCoreClient (penChannel=\(identity.penChannel.rawValue), reason=GoatClientCore UniFFI module not linked)"
                GoatCoreLog.warning(status)
                let unconfigured = UnconfiguredGoatCoreClient()
                clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = unconfigured
                }
                return (unconfigured, false)
            }
            do {
                let cacheDir = try Self.prepareConversationCacheDirectory(override: cacheDirectoryOverride)
                let conversationsDB = cacheDir.appendingPathComponent("conversations.sqlite").path
                let shellStoreDB = cacheDir.appendingPathComponent("shell-store.sqlite").path
                let bridge: any NativeClientBridgeProtocol
                if let factory = bridgeFactory {
                    bridge = try factory(conversationsDB, shellStoreDB, identity.penChannel)
                } else {
                    bridge = try UniFFINativeClientBridge(
                        conversationsDBPath: conversationsDB,
                        shellStorePath: shellStoreDB,
                        penChannel: identity.penChannel
                    )
                }
                let importDescriptor: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor
                if let sqliteProvider = localCatalogMetadataProvider as? SQLiteHotShellCatalogMetadataProvider {
                    importDescriptor = sqliteProvider.legacyImportDescriptor(
                        conversationsDBPathOverride: conversationsDB
                    )
                } else {
                    importDescriptor = SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor(
                        conversationsDBPath: conversationsDB
                    )
                }
                let store = NativePairedMachineStore(
                    backend: keychainBackend,
                    accessGroup: identity.keychainAccessGroup,
                    overridesSource: machineOverridesSource
                )
                let live = LiveGoatCoreClient(
                    bridge: bridge,
                    identity: identity,
                    machineStore: store,
                    localCatalogMetadataProvider: localCatalogMetadataProvider,
                    cutoverState: lockedGateState,
                    hotShellStore: hotShellStore,
                    goatBotSelection: { GoatBotDeviceSelection.read(from: UserDefaultsPreferenceStorage()) }
                )
                live.botPreferences = { .app }
                live.applyColdStartBotHydrationTuning(
                    hasCachedState: live.cachedHotShellSnapshot != nil,
                    firstFrameReady: cutoverGate.isFirstFrameReadySync
                )
                // Register SQLite 0xdead10cc & adaptive activity lifecycle participants strictly post-cutover.
                _ = suspensionCoordinator.register(live.suspensionParticipant)
                _ = suspensionCoordinator.register(agentActivityRuntime.suspensionParticipant)
                let hasImportWork = (bridge is UniFFINativeClientBridge) || (legacyShellImportRunner != nil)
                if hasImportWork {
                    let fgParticipant = LegacyImportForegroundParticipant(bootstrap: self)
                    _ = suspensionCoordinator.register(fgParticipant)
                    clientLock.withLock {
                        legacyImportForegroundParticipant = fgParticipant
                        pendingLegacyShellImport = (bridge, importDescriptor)
                    }
                }
                let status = "Active core client: LiveGoatCoreClient (penChannel=\(identity.penChannel.rawValue), bundle=\(identity.bundleIdentifier))"
                GoatCoreLog.info(status)
                let (replayedApns, replayedPresence) = clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = live
                    return (pendingApnsRegistration, pendingPresenceState)
                }
                if let replayedPresence {
                    live.updateClientPresence(replayedPresence)
                }
                if let replayedApns {
                    live.registerApnsDeviceTokenHex(replayedApns.tokenHex, environment: replayedApns.environment)
                }
                agentActivityRuntime.startIfNeeded()
                return (live, hasImportWork)
            } catch {
                let status = "Active core client: UnconfiguredGoatCoreClient (penChannel=\(identity.penChannel.rawValue), reason=\(type(of: error)): \(error.localizedDescription))"
                GoatCoreLog.error(status)
                let unconfigured = UnconfiguredGoatCoreClient()
                clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = unconfigured
                }
                return (unconfigured, false)
            }
        }
        if shouldScheduleImport {
            schedulePendingLegacyShellImportIfActive()
        }
        return resolvedClient
    }

    /// Runs any pending one-time legacy SQLite import OFF `initLock` on `legacyImportQueue`,
    /// strictly when foreground active (`0xdead10cc`-safe). Automatically retries on the next
    /// `didBecomeActive` if skipped during background launch or interrupted by suspension.
    func schedulePendingLegacyShellImportIfActive() {
        guard suspensionCoordinator.currentState == .active else {
            return
        }
        let work: (
            bridge: any NativeClientBridgeProtocol,
            descriptor: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor
        )? = clientLock.withLock {
            guard !legacyShellImportInFlight, let pending = pendingLegacyShellImport else {
                return nil
            }
            legacyShellImportInFlight = true
            return pending
        }
        guard let work else { return }
        let runner = legacyShellImportRunner
        legacyImportQueue.async { [weak self] in
            guard let self else { return }
            let completed: Bool
            if self.suspensionCoordinator.currentState != .active {
                completed = false
            } else if let runner {
                completed = runner(work.bridge, work.descriptor)
            } else if let uniFFIBridge = work.bridge as? UniFFINativeClientBridge {
                completed = uniFFIBridge.runLegacyShellImportIfNeeded(sources: work.descriptor)
            } else {
                completed = true
            }
            let finishedParticipant: LegacyImportForegroundParticipant? = self.clientLock.withLock {
                self.legacyShellImportInFlight = false
                if completed {
                    self.pendingLegacyShellImport = nil
                    let participant = self.legacyImportForegroundParticipant
                    self.legacyImportForegroundParticipant = nil
                    return participant
                }
                return nil
            }
            if let finishedParticipant {
                _ = self.suspensionCoordinator.unregister(finishedParticipant)
            }
        }
    }

    static func prepareConversationCacheDirectory(override: URL? = nil, fileManager: FileManager = .default) throws -> URL {
        let dir: URL
        if let override {
            dir = override
        } else {
            dir = try fileManager
                .url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
                .appendingPathComponent("goat-conversation-cache", isDirectory: true)
        }
        #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
        let attrs: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        try fileManager.createDirectory(at: dir, withIntermediateDirectories: true, attributes: attrs)
        try fileManager.setAttributes(attrs, ofItemAtPath: dir.path)
        #else
        try fileManager.createDirectory(at: dir, withIntermediateDirectories: true)
        #endif
        var dirValues = URLResourceValues()
        dirValues.isExcludedFromBackup = true
        var mutableDir = dir
        try mutableDir.setResourceValues(dirValues)

        for base in ["conversations.sqlite", "shell-store.sqlite"] {
            for suffix in ["", "-wal", "-shm"] {
                var fileURL = dir.appendingPathComponent(base + suffix)
                guard fileManager.fileExists(atPath: fileURL.path) else { continue }
                #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
                try fileManager.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: fileURL.path)
                #endif
                var fileValues = URLResourceValues()
                fileValues.isExcludedFromBackup = true
                try fileURL.setResourceValues(fileValues)
            }
        }
        return dir
    }

    /// Current startup cutover migration state (`pending`, `running`, `noLegacyData`, `completed`, `incomplete`, `failed`).
    public func currentCutoverMigrationState() async -> CutoverMigrationState {
        await cutoverGate.currentState()
    }

    /// Startup gate awaiting serialized legacy Keychain cutover migration before initializing native clients.
    @discardableResult
    public func awaitCutoverMigration(waitForUnlock: Bool = true) async -> CutoverMigrationState {
        await cutoverGate.awaitMigration(waitForUnlock: waitForUnlock).bootstrapState
    }

    /// Registers a SQLite / native file-holding participant (e.g. Rust `ConversationCache`) for `0xdead10cc` quiesce.
    @discardableResult
    public func registerSuspensionParticipant(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        suspensionCoordinator.register(participant)
    }
}
