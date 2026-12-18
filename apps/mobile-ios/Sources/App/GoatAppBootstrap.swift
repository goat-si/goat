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

private actor BootstrapCutoverGate {
    private let migrator: LegacyExpoSecureStoreMigrator
    private var state: CutoverMigrationState = .pending

    init(migrator: LegacyExpoSecureStoreMigrator) {
        self.migrator = migrator
    }

    func currentState() -> CutoverMigrationState {
        state
    }

    func awaitMigration(waitForUnlock: Bool) async -> CutoverMigrationState {
        switch state {
        case .noLegacyData, .completed:
            return state
        case .pending, .running, .incomplete, .failed:
            state = .running
            let outcome = await migrator.runMigration(waitForUnlock: waitForUnlock)
            let mapped = CutoverMigrationState(from: outcome)
            state = mapped
            return mapped
        }
    }
}

/// Runtime bootstrap container wiring `GoatAppIdentity` (including explicit `penChannel`),
/// `ProtectedDataGate`, `LegacyExpoSecureStoreReader`, `LegacyExpoSecureStoreMigrator`,
/// `CutoverMigrationState` startup gate, and `GoatSuspensionDriver`.
public final class GoatAppBootstrap: Sendable {
    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate
    public let legacySecureStoreReader: LegacyExpoSecureStoreReader
    public let legacySecureStoreMigrator: LegacyExpoSecureStoreMigrator
    public let suspensionCoordinator: SerialSuspensionCoordinator
    public let suspensionDriver: GoatSuspensionDriver
    private let cutoverGate: BootstrapCutoverGate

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
        await cutoverGate.awaitMigration(waitForUnlock: waitForUnlock)
    }

    /// Registers a SQLite / native file-holding participant (e.g. Rust `ConversationCache`) for `0xdead10cc` quiesce.
    @discardableResult
    public func registerSuspensionParticipant(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        suspensionCoordinator.register(participant)
    }
}
