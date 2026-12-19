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
    public nonisolated let migrator: LegacyExpoSecureStoreMigrator
    private var state: CutoverMigrationState = .pending
    private var uiState: KeychainCutoverMigrationState = .idle

    public init(migrator: LegacyExpoSecureStoreMigrator) {
        self.migrator = migrator
    }

    public func currentState() -> CutoverMigrationState {
        state
    }

    public func currentUIState() -> KeychainCutoverMigrationState {
        uiState
    }

    public func awaitMigration(waitForUnlock: Bool) async -> (bootstrapState: CutoverMigrationState, uiState: KeychainCutoverMigrationState) {
        switch state {
        case .noLegacyData, .completed:
            return (state, uiState)
        case .pending, .running, .incomplete, .failed:
            state = .running
            uiState = .migrating
            let outcome = await migrator.runMigration(waitForUnlock: waitForUnlock)
            let mapped = CutoverMigrationState(from: outcome)
            state = mapped
            uiState = outcome
            return (mapped, outcome)
        }
    }
}

/// Runtime bootstrap container wiring `GoatAppIdentity` (including explicit `penChannel`),
/// `ProtectedDataGate`, `LegacyExpoSecureStoreReader`, `LegacyExpoSecureStoreMigrator`,
/// shared `BootstrapCutoverGate`, and `GoatSuspensionDriver`.
public final class GoatAppBootstrap: Sendable {
    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate
    public let legacySecureStoreReader: LegacyExpoSecureStoreReader
    public let legacySecureStoreMigrator: LegacyExpoSecureStoreMigrator
    public let cutoverGate: BootstrapCutoverGate
    public let suspensionCoordinator: SerialSuspensionCoordinator
    public let suspensionDriver: GoatSuspensionDriver

    public init(
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate,
        taskRunner: any SuspensionBackgroundTaskRunner,
        keychainBackend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)? = nil,
        suspensionCoordinator: SerialSuspensionCoordinator = SerialSuspensionCoordinator()
    ) {
        self.identity = identity
        self.protectedDataGate = protectedDataGate
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: identity.keychainAccessGroup,
            backend: keychainBackend,
            protectedDataGate: protectedDataGate
        )
        self.legacySecureStoreReader = reader
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedDataGate,
            localCatalogMetadataProvider: localCatalogMetadataProvider
                ?? SQLiteHotShellCatalogMetadataProvider()
        )
        self.legacySecureStoreMigrator = migrator
        self.cutoverGate = BootstrapCutoverGate(migrator: migrator)
        self.suspensionCoordinator = suspensionCoordinator
        self.suspensionDriver = GoatSuspensionDriver(
            target: suspensionCoordinator,
            taskRunner: taskRunner
        )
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
