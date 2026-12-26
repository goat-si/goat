import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

final class FakeProtectedDataProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    private let lock = NSLock()
    private var available: Bool
    private var handlers: [UUID: @Sendable () -> Void] = [:]

    private final class Token: @unchecked Sendable {
        let onCancel: () -> Void
        init(_ onCancel: @escaping () -> Void) { self.onCancel = onCancel }
        deinit { onCancel() }
    }

    private var observerRegisteredWaiters: [CheckedContinuation<Void, Never>] = []

    init(available: Bool) {
        self.available = available
    }

    var isProtectedDataAvailable: Bool {
        lock.withLock { available }
    }

    func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        let id = UUID()
        let waiters = lock.withLock { () -> [CheckedContinuation<Void, Never>] in
            handlers[id] = handler
            let list = observerRegisteredWaiters
            observerRegisteredWaiters.removeAll()
            return list
        }
        for waiter in waiters {
            waiter.resume()
        }
        return Token { [weak self] in
            self?.lock.withLock { _ = self?.handlers.removeValue(forKey: id) }
        }
    }

    func waitForObserverRegistration() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let alreadyRegistered = lock.withLock { () -> Bool in
                if !handlers.isEmpty { return true }
                observerRegisteredWaiters.append(continuation)
                return false
            }
            if alreadyRegistered {
                continuation.resume()
            }
        }
    }

    func relock() {
        lock.withLock {
            available = false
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

final class InMemoryKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
    var supportsAccessibilityAttributes: Bool { true }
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
    private(set) var recordedAccessibilityUpdates: [(query: LegacyKeychainLookupQuery, accessibility: KeychainAccessibility)] = []
    var simulateInteractionNotAllowed: Bool = false
    var simulateAccessibilityUpdateError: OSStatus?
    var corruptNextReadBackForService: String?
    var onBeforeAddIfAbsent: ((NativeKeychainWriteItem) -> Void)?
    var onBeforeUpdateAccessibility: ((LegacyKeychainLookupQuery, KeychainAccessibility) -> Void)?
    var onBeforeUpdateDataConditional: ((LegacyKeychainLookupQuery, KeychainAccessibility?, KeychainAccessibility?) -> Void)?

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
        switch copyMatchingWithAttributes(query) {
        case .found(let record): return .found(record.data)
        case .notFound: return .notFound
        case .interactionNotAllowed: return .interactionNotAllowed
        case .osError(let status): return .osError(status)
        }
    }

    func copyMatchingWithAttributes(_ query: LegacyKeychainLookupQuery) -> KeychainRecordLookupOutcome {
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
                return .found(KeychainItemRecord(data: Data("corrupted".utf8), accessibility: record.accessibility))
            }
            return .found(KeychainItemRecord(data: record.data, accessibility: record.accessibility))
        }
    }

    func updateAccessibility(
        _ query: LegacyKeychainLookupQuery,
        expectedAccessibility: KeychainAccessibility?,
        to accessibility: KeychainAccessibility
    ) -> OSStatus {
        let hook = lock.withLock { onBeforeUpdateAccessibility }
        hook?(query, accessibility)
        return lock.withLock {
            recordedAccessibilityUpdates.append((query, accessibility))
            if simulateInteractionNotAllowed {
                return errSecInteractionNotAllowed
            }
            if let err = simulateAccessibilityUpdateError {
                return err
            }
            let key = EntryKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            guard let existing = store[key] else {
                return errSecItemNotFound
            }
            if let expectedAccessibility, existing.accessibility != expectedAccessibility {
                return errSecItemNotFound
            }
            store[key] = StoredRecord(data: existing.data, accessibility: accessibility)
            return errSecSuccess
        }
    }

    func updateDataConditional(
        _ query: LegacyKeychainLookupQuery,
        expectedAccessibility: KeychainAccessibility?,
        valueData: Data,
        newAccessibility: KeychainAccessibility?
    ) -> OSStatus {
        let hook = lock.withLock { onBeforeUpdateDataConditional }
        hook?(query, expectedAccessibility, newAccessibility)
        return lock.withLock {
            if simulateInteractionNotAllowed {
                return errSecInteractionNotAllowed
            }
            let key = EntryKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            guard let existing = store[key] else {
                return errSecItemNotFound
            }
            if let expectedAccessibility, existing.accessibility != expectedAccessibility {
                return errSecItemNotFound
            }
            let finalAcc = newAccessibility ?? existing.accessibility
            store[key] = StoredRecord(data: valueData, accessibility: finalAcc)
            recordedWrites.append(NativeKeychainWriteItem(
                service: query.service,
                logicalKey: String(decoding: query.accountData, as: UTF8.self),
                valueData: valueData,
                accessGroup: query.accessGroup,
                accessibility: finalAcc
            ))
            return errSecSuccess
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

    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        let hook = lock.withLock { onBeforeAddIfAbsent }
        hook?(item)
        return lock.withLock {
            if simulateInteractionNotAllowed {
                return errSecInteractionNotAllowed
            }
            let key = EntryKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            if store[key] != nil {
                return errSecDuplicateItem
            }
            recordedWrites.append(item)
            store[key] = StoredRecord(data: item.valueData, accessibility: item.accessibility)
            return errSecSuccess
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        lock.withLock {
            let key = EntryKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            return store.removeValue(forKey: key) != nil ? errSecSuccess : errSecItemNotFound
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

    func testPreCancelledWaitUntilAvailableFailsImmediatelyWithoutHanging() async {
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)

        let task = Task {
            try await gate.waitUntilAvailable()
        }
        task.cancel()

        do {
            try await task.value
            XCTFail("Expected CancellationError for pre-cancelled waiter")
        } catch is CancellationError {
            // Expected: did not suspend waiting for unlock
        } catch {
            XCTFail("Unexpected error: \(error)")
        }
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

    func testMigratingStorageFallsBackToLegacyT3CodeAliasAndMigratesUnderCanonicalKey() async throws {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let backend = InMemoryKeychainBackend()
        // Pre-rename installation retaining ONLY t3code.pen.machines
        backend.seedLegacy(service: "app:no-auth", logicalKey: "t3code.pen.machines", value: "[\"node-legacy\"]")

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        let ids = try await reader.readPenMachineIDs()
        XCTAssertEqual(ids, ["node-legacy"])

        let outcome = try reader.migrateKeyToNativeStorage(
            forKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            namespace: .migratingStorage
        )
        XCTAssertEqual(
            outcome,
            .migrated(
                matchedService: "app:no-auth",
                matchedKey: "t3code.pen.machines",
                accessibility: .whenUnlockedThisDeviceOnly
            )
        )
        // Migrated entry is saved under canonical `goat.pen.machines` while legacy `t3code.pen.machines` stays intact
        XCTAssertNotNil(
            backend.storedRecord(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex
            )
        )
        XCTAssertNotNil(backend.storedRecord(service: "app:no-auth", logicalKey: "t3code.pen.machines"))
    }

    func testMigratingStorageTombstonePreventsResurrectingLegacyT3CodeValue() async throws {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let backend = InMemoryKeychainBackend()
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            value: LegacyExpoSecureStoreKeys.removedStorageTombstone
        )
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: "t3code.pen.machines",
            value: "[\"revoked-node\"]"
        )

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        let ids = try await reader.readPenMachineIDs()
        XCTAssertNil(ids, "Removal tombstone must suppress legacy t3code fallback and never fail JSON decode")

        let outcome = try reader.migrateKeyToNativeStorage(
            forKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            namespace: .migratingStorage
        )
        XCTAssertEqual(outcome, .notPresent)
        XCTAssertTrue(backend.recordedWrites.isEmpty)
    }

    func testNativeSecretStoreDoesNotAdoptLegacyAliasOrTombstone() async throws {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let backend = InMemoryKeychainBackend()
        let key = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: "pk_123")
        backend.seedLegacy(service: "app:no-auth", logicalKey: "t3code.pen.key.pk_123", value: "old-key")

        let reader = LegacyExpoSecureStoreReader(backend: backend, protectedDataGate: gate)
        let value = try await reader.readString(forKey: key, namespace: .nativeSecretStore)
        XCTAssertNil(value, "nativeSecretStore must not adopt t3code.* aliases")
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

    func testAuthModeServiceSuffixesMatchPublishedExpo58AndRejectBiometricDowngrade() {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let reader = LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: gate)

        XCTAssertEqual(reader.candidateServices(authMode: .noAuth), ["app:no-auth", "app"])
        XCTAssertEqual(reader.candidateServices(authMode: .biometricAuth), ["app:auth", "app"])

        XCTAssertThrowsError(
            try reader.migrateKeyToNativeStorage(
                forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
                authMode: .biometricAuth
            )
        ) { error in
            XCTAssertEqual(
                error as? LegacySecureStoreError,
                .authenticatedMigrationUnsupported(key: LegacyExpoSecureStoreKeys.phoneIdentityV1)
            )
        }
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

        XCTAssertEqual(
            outcome,
            .migrated(matchedService: "app:no-auth", matchedKey: dekKey, accessibility: .whenUnlockedThisDeviceOnly)
        )

        let migrated = try XCTUnwrap(
            backend.storedRecord(service: LegacyExpoSecureStoreReader.defaultNativeService, logicalKey: dekKey)
        )
        XCTAssertEqual(migrated.accessibility, .whenUnlockedThisDeviceOnly)

        // Legacy item seeded with `.afterFirstUnlock` upgrades to `.afterFirstUnlockThisDeviceOnly`.
        let afuKey = LegacyExpoSecureStoreKeys.homeTokenV1
        backend.seedLegacy(service: "app:no-auth", logicalKey: afuKey, value: "tok-afu", accessibility: .afterFirstUnlock)
        let afuOutcome = try reader.migrateKeyToNativeStorage(forKey: afuKey)
        XCTAssertEqual(
            afuOutcome,
            .migrated(matchedService: "app:no-auth", matchedKey: afuKey, accessibility: .afterFirstUnlockThisDeviceOnly)
        )
        XCTAssertEqual(
            String(data: migrated.data, encoding: .utf8),
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        )
        XCTAssertNotNil(backend.storedRecord(service: "app:no-auth", logicalKey: dekKey))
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
                .migrated(
                    matchedService: "app:no-auth",
                    matchedKey: deviceOnlyKey,
                    accessibility: .whenUnlockedThisDeviceOnly
                )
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
