import Foundation

/// Runtime bootstrap container wiring `GoatAppIdentity` (including explicit `penChannel`),
/// `ProtectedDataGate`, `LegacyExpoSecureStoreReader`, `LegacyExpoSecureStoreMigrator`, and `GoatSuspensionDriver`.
///
/// When `M2-A` (`native/ios/Packages/GoatMobileKit`) and `M1-INT` (`GoatClientCore` UniFFI) land,
/// `GoatPenCore` attaches its `ConversationCache` `SuspensionQuiesceParticipant` to `suspensionCoordinator`
/// and supplies the concrete `GoatCoreClientProtocol` implementation here.
public final class GoatAppBootstrap: Sendable {
    public let identity: GoatAppIdentity
    public let protectedDataGate: ProtectedDataGate
    public let legacySecureStoreReader: LegacyExpoSecureStoreReader
    public let legacySecureStoreMigrator: LegacyExpoSecureStoreMigrator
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
        self.legacySecureStoreMigrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedDataGate,
            localCatalogMetadataProvider: localCatalogMetadataProvider
                ?? UserDefaultsCatalogMetadataProvider(appGroupIdentifier: identity.appGroupIdentifier)
        )
        self.suspensionCoordinator = suspensionCoordinator
        self.suspensionDriver = GoatSuspensionDriver(
            target: suspensionCoordinator,
            taskRunner: taskRunner
        )
    }

    /// Registers a SQLite / native file-holding participant (e.g. Rust `ConversationCache`) for `0xdead10cc` quiesce.
    @discardableResult
    public func registerSuspensionParticipant(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        suspensionCoordinator.register(participant)
    }
}
