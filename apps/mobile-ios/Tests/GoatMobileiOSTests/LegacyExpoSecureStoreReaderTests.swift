import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

private final class FakeProtectedDataProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var available: Bool
    private var handlers: [UUID: @Sendable () -> Void] = [:]

    private final class Token: @unchecked Sendable {
        let onCancel: () -> Void
        init(_ onCancel: @escaping () -> Void) { self.onCancel = onCancel }
        deinit { onCancel() }
    }

    init(available: Bool) {
        self.available = available
    }

    var isProtectedDataAvailable: Bool {
        lock.withLock { available }
    }

    func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        let id = UUID()
        lock.withLock { handlers[id] = handler }
        return Token { [weak self] in
            self?.lock.withLock { _ = self?.handlers.removeValue(forKey: id) }
        }
    }

    func unlock() {
        let callbacks = lock.withLock { () -> [@Sendable () -> Void] in
            available = true
            let list = Array(handlers.values)
            handlers.removeAll()
            return list
        }
        for callback in callbacks {
            callback()
        }
    }
}

private final class InMemoryKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
    struct EntryKey: Hashable {
        let service: String
        let accountData: Data
        let genericData: Data
        let accessGroup: String?
    }

    struct StoredRecord {
        let data: Data
        let accessibility: KeychainAccessibility
    }

    private let lock = NSLock()
    private var store: [EntryKey: StoredRecord] = [:]
    private(set) var recordedQueries: [LegacyKeychainLookupQuery] = []
    private(set) var recordedWrites: [NativeKeychainWriteItem] = []
    var simulateInteractionNotAllowed: Bool = false
    var corruptNextReadBackForService: String?

    func seedLegacy(
        service: String,
        logicalKey: String,
        value: String,
        accessGroup: String? = nil,
        accessibility: KeychainAccessibility = .whenUnlocked
    ) {
        let keyBytes = Data(logicalKey.utf8)
        let entryKey = EntryKey(
            service: service,
            accountData: keyBytes,
            genericData: keyBytes,
            accessGroup: accessGroup
        )
        lock.withLock {
            store[entryKey] = StoredRecord(data: Data(value.utf8), accessibility: accessibility)
        }
    }

    func storedRecord(service: String, logicalKey: String, accessGroup: String? = nil) -> StoredRecord? {
        let keyBytes = Data(logicalKey.utf8)
        let entryKey = EntryKey(
            service: service,
            accountData: keyBytes,
            genericData: keyBytes,
            accessGroup: accessGroup
        )
        return lock.withLock { store[entryKey] }
    }

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        lock.withLock {
            recordedQueries.append(query)
            if simulateInteractionNotAllowed {
                return .interactionNotAllowed
            }
            let key = EntryKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            guard let record = store[key] else {
                return .notFound
            }
            if corruptNextReadBackForService == query.service {
                corruptNextReadBackForService = nil
                return .found(Data("corrupted".utf8))
            }
            return .found(record.data)
        }
    }

    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            recordedWrites.append(item)
            if simulateInteractionNotAllowed {
                return errSecInteractionNotAllowed
            }
            let key = EntryKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            store[key] = StoredRecord(data: item.valueData, accessibility: item.accessibility)
            return errSecSuccess
        }
    }
}

final class LegacyExpoSecureStoreReaderTests: XCTestCase {
    func testSynchronousReadBeforeUnlockThrowsNeverReturnsNil() {
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[\"node-1\"]")

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)

        XCTAssertThrowsError(
            try reader.readStringIfProtectedDataAvailable(forKey: LegacyExpoSecureStoreKeys.penMachinesIndex)
        ) { error in
            XCTAssertEqual(error as? LegacySecureStoreError, .protectedDataUnavailable)
        }
        XCTAssertTrue(backend.recordedQueries.isEmpty, "Pre-unlock gate must block Keychain query before unlock")
    }

    func testAsyncReadWaitsForProtectedDataUnlockThenDecodesLegacyMachines() async throws {
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            value: "[\"node-alpha\",\"node-beta\"]",
            accessGroup: "U9ATA49N28.si.goat.goat2.mobile"
        )
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: "U9ATA49N28.si.goat.goat2.mobile",
            backend: backend,
            protectedDataGate: gate
        )

        let readTask = Task {
            try await reader.readPenMachineIDs()
        }

        // Yield once and verify the read is still gated before unlock.
        await Task.yield()
        XCTAssertTrue(backend.recordedQueries.isEmpty)

        provider.unlock()
        let ids = try await readTask.value
        XCTAssertEqual(ids, ["node-alpha", "node-beta"])
        XCTAssertEqual(backend.recordedQueries.count, 1)
        let query = try XCTUnwrap(backend.recordedQueries.first)
        XCTAssertEqual(query.service, "app:no-auth")
        XCTAssertEqual(query.accountData, Data(LegacyExpoSecureStoreKeys.penMachinesIndex.utf8))
        XCTAssertEqual(query.genericData, Data(LegacyExpoSecureStoreKeys.penMachinesIndex.utf8))
        XCTAssertEqual(query.accessGroup, "U9ATA49N28.si.goat.goat2.mobile")
    }

    func testServiceSearchOrderFallsBackFromNoAuthToUnsuffixedApp() async throws {
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        let key = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: "pk_abc123")
        backend.seedLegacy(service: "app", logicalKey: key, value: "raw-noise-secret")

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        let value = try await reader.readString(forKey: key)

        XCTAssertEqual(value, "raw-noise-secret")
        XCTAssertEqual(backend.recordedQueries.map(\.service), ["app:no-auth", "app"])
    }

    func testAuthModeServiceSuffixesMatchExpoSecureStore58() {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: gate)

        XCTAssertEqual(reader.candidateServices(authMode: .noAuth), ["app:no-auth", "app"])
        XCTAssertEqual(reader.candidateServices(authMode: .biometricAuth), ["app:auth", "app"])
        XCTAssertEqual(
            reader.candidateServices(authMode: .deviceCredentialsAuth),
            ["app:auth-deviceCredentials", "app"]
        )
    }

    func testInteractionNotAllowedPostponesMigrationAndNeverTreatsAsMissing() throws {
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        backend.simulateInteractionNotAllowed = true

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)

        XCTAssertThrowsError(
            try reader.readStringIfProtectedDataAvailable(forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)
        ) { error in
            XCTAssertEqual(error as? LegacySecureStoreError, .interactionNotAllowed)
        }

        let migrationOutcome = try reader.migrateKeyToNativeStorage(forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)
        XCTAssertEqual(migrationOutcome, .postponedInteractionNotAllowed)
        XCTAssertTrue(backend.recordedWrites.isEmpty)
    }

    func testMigrateStandardKeyUsesAfterFirstUnlockVerifiesReadBackAndPreservesExpoItem() throws {
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        let dekKey = LegacyExpoSecureStoreKeys.offlineOutboxDekKey(encodedEnvironmentID: "env-1")
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: dekKey,
            value: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        )

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        let outcome = try reader.migrateKeyToNativeStorage(forKey: dekKey)

        XCTAssertEqual(outcome, .migrated(matchedService: "app:no-auth", accessibility: .afterFirstUnlock))

        // Native item exists with kSecAttrAccessibleAfterFirstUnlock and exact bytes
        let migrated = try XCTUnwrap(
            backend.storedRecord(service: LegacyExpoSecureStoreReader.defaultNativeService, logicalKey: dekKey)
        )
        XCTAssertEqual(migrated.accessibility, .afterFirstUnlock)
        XCTAssertEqual(
            String(data: migrated.data, encoding: .utf8),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        )

        // Legacy Expo item MUST remain intact during preview/rollout
        let legacyStillPresent = backend.storedRecord(service: "app:no-auth", logicalKey: dekKey)
        XCTAssertNotNil(legacyStillPresent)
    }

    func testMigrateDeviceOnlyKeysPreservesWhenUnlockedThisDeviceOnly() throws {
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()

        for deviceOnlyKey in [
            LegacyExpoSecureStoreKeys.displayCacheKeyV1,
            LegacyExpoSecureStoreKeys.voiceEnvironmentGrantV1,
        ] {
            XCTAssertEqual(
                LegacyExpoSecureStoreReader.legacyAccessibility(for: deviceOnlyKey),
                .whenUnlockedThisDeviceOnly
            )
            XCTAssertEqual(
                LegacyExpoSecureStoreReader.migratedAccessibility(for: deviceOnlyKey),
                .whenUnlockedThisDeviceOnly
            )
            backend.seedLegacy(
                service: "app:no-auth",
                logicalKey: deviceOnlyKey,
                value: "device-only-secret",
                accessibility: .whenUnlockedThisDeviceOnly
            )
            let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
            let outcome = try reader.migrateKeyToNativeStorage(forKey: deviceOnlyKey)
            XCTAssertEqual(
                outcome,
                .migrated(matchedService: "app:no-auth", accessibility: .whenUnlockedThisDeviceOnly)
            )
        }
    }

    func testMigrationThrowsOnReadBackVerificationMismatch() {
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let backend = InMemoryKeychainBackend()
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.homeTokenV1, value: "tok-123")
        backend.corruptNextReadBackForService = LegacyExpoSecureStoreReader.defaultNativeService

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        XCTAssertThrowsError(
            try reader.migrateKeyToNativeStorage(forKey: LegacyExpoSecureStoreKeys.homeTokenV1)
        ) { error in
            XCTAssertEqual(
                error as? LegacySecureStoreError,
                .migrationVerificationMismatch(key: LegacyExpoSecureStoreKeys.homeTokenV1)
            )
        }
    }
}
