import Foundation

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

        var current: CutoverMigrationState {
            lock.withLock { state }
        }

        func set(_ next: CutoverMigrationState) {
            lock.withLock { state = next }
        }
    }

    public nonisolated let migrator: LegacyExpoSecureStoreMigrator
    private nonisolated let stateBox = GateStateBox()
    private var state: CutoverMigrationState = .pending
    private var uiState: KeychainCutoverMigrationState = .idle
    private var inFlightMigration: Task<(CutoverMigrationState, KeychainCutoverMigrationState), Never>?
    /// Runs after each `.completed` commit (the RN preferences cutover); it never changes the gate state.
    private let onCompleted: (@Sendable (CutoverMigrationState) async -> Void)?

    public init(
        migrator: LegacyExpoSecureStoreMigrator,
        onCompleted: (@Sendable (CutoverMigrationState) async -> Void)? = nil
    ) {
        self.migrator = migrator
        self.onCompleted = onCompleted
    }

    /// Lock-backed synchronous snapshot of the cutover gate state for synchronous capability getters
    /// (`CutoverGatedGoatCoreClient`, `DeferredLiveGoatCoreClient`, `GoatAppBootstrap`) so pre-cutover
    /// reads fail closed without touching SQLite, Keychain, or `LiveGoatCoreClient`.
    public nonisolated var currentStateSync: CutoverMigrationState {
        stateBox.current
    }

    /// Whether the cutover gate has reached a completed terminal state (`.completed` or `.noLegacyData`).
    public nonisolated var allowsClientStartupSync: Bool {
        stateBox.current.allowsClientStartup
    }

    public func currentState() -> CutoverMigrationState {
        state
    }

    public func currentUIState() -> KeychainCutoverMigrationState {
        uiState
    }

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

    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate
    public let legacySecureStoreReader: LegacyExpoSecureStoreReader
    public let legacySecureStoreMigrator: LegacyExpoSecureStoreMigrator
    public let cutoverGate: BootstrapCutoverGate
    public let suspensionCoordinator: SerialSuspensionCoordinator
    public let suspensionDriver: GoatSuspensionDriver

    private let keychainBackend: any KeychainStorageBackend
    private let localCatalogMetadataProvider: any LocalCatalogMetadataProvider
    private let cacheDirectoryOverride: URL?
    private let bridgeFactory: NativeBridgeFactory?
    /// Guards fast pointer/string reads (`memoizedCoreClient`, `resolvedPostCutoverClient`,
    /// `startupStatusLine`). Never held across SQLite/FFI startup so `@MainActor` callers
    /// such as `cancelActivePenPairing()` never block on cold-start initialization.
    private let clientLock = NSLock()
    /// Serializes one-time post-cutover SQLite/FFI initialization off the fast state lock.
    private let initLock = NSLock()
    private var memoizedCoreClient: (any GoatCoreClientProtocol)?
    private var resolvedPostCutoverClient: (any GoatCoreClientProtocol)?
    private var startupStatusLine: String = "pending"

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
        postCutoverHook: PostCutoverHook? = nil
    ) {
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        self.keychainBackend = keychainBackend
        let catalogProvider = localCatalogMetadataProvider ?? SQLiteHotShellCatalogMetadataProvider()
        self.localCatalogMetadataProvider = catalogProvider
        self.cacheDirectoryOverride = cacheDirectoryOverride
        self.bridgeFactory = bridgeFactory
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: identity.keychainAccessGroup,
            backend: keychainBackend,
            protectedDataGate: protectedDataGate
        )
        self.legacySecureStoreReader = reader
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedDataGate,
            localCatalogMetadataProvider: catalogProvider
        )
        self.legacySecureStoreMigrator = migrator
        var onCompleted: (@Sendable (CutoverMigrationState) async -> Void)?
        if let postCutoverHook {
            onCompleted = { state in await postCutoverHook(state, reader) }
        }
        self.cutoverGate = BootstrapCutoverGate(migrator: migrator, onCompleted: onCompleted)
        self.suspensionCoordinator = suspensionCoordinator
        self.suspensionDriver = GoatSuspensionDriver(
            target: suspensionCoordinator,
            taskRunner: taskRunner
        )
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
        return initLock.withLock {
            let lockedGateState = cutoverGate.currentStateSync
            guard lockedGateState.allowsClientStartup else {
                return UnconfiguredGoatCoreClient()
            }
            if let existing = clientLock.withLock({ resolvedPostCutoverClient }) {
                return existing
            }
            guard bridgeFactory != nil || UniFFINativeClientBridge.isAvailable else {
                let status = "Active core client: UnconfiguredGoatCoreClient (penChannel=\(identity.penChannel.rawValue), reason=GoatClientCore UniFFI module not linked)"
                GoatCoreLog.warning(status)
                let unconfigured = UnconfiguredGoatCoreClient()
                clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = unconfigured
                }
                return unconfigured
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
                let store = NativePairedMachineStore(
                    backend: keychainBackend,
                    accessGroup: identity.keychainAccessGroup
                )
                let live = LiveGoatCoreClient(
                    bridge: bridge,
                    identity: identity,
                    machineStore: store,
                    localCatalogMetadataProvider: localCatalogMetadataProvider,
                    cutoverState: lockedGateState,
                    goatBotSelection: { GoatBotDeviceSelection.read(from: UserDefaultsPreferenceStorage()) }
                )
                live.botPreferences = { .app }
                _ = suspensionCoordinator.register(live.suspensionParticipant)
                let status = "Active core client: LiveGoatCoreClient (penChannel=\(identity.penChannel.rawValue), bundle=\(identity.bundleIdentifier))"
                GoatCoreLog.info(status)
                clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = live
                }
                return live
            } catch {
                let status = "Active core client: UnconfiguredGoatCoreClient (penChannel=\(identity.penChannel.rawValue), reason=\(type(of: error)): \(error.localizedDescription))"
                GoatCoreLog.error(status)
                let unconfigured = UnconfiguredGoatCoreClient()
                clientLock.withLock {
                    startupStatusLine = status
                    resolvedPostCutoverClient = unconfigured
                }
                return unconfigured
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
