import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct EmptyCatalogMetadataProvider: LocalCatalogMetadataProvider {
    func readCatalogMetadataEnvelopeJSON() throws -> String? { nil }
}

final class M4CDiagnosticsAndSecurityTests: XCTestCase {
    func testDiagnosticsRedactorScrubsTokensCookiesJWTsQueryParamsAndPrivateKeys() throws {
        let rawInput = """
        Authorization: Bearer ghp_SuperSecretToken1234567890
        Cookie: session_id=abc123secretcookie; theme=dark
        Set-Cookie: sid=live_cookie_value_999; HttpOnly
        {"access_token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJqdW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c", "api_key": "sk-live-secret-9876543210abcdef", "pairing_code": "PAIR-998877"}
        url=https://relay.goat.si/ws?token=query_secret_xyz&route=pen_relay
        -----BEGIN PRIVATE KEY-----
        MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtestsecret
        -----END PRIVATE KEY-----
        safe_route=Direct LAN latency_ms=8
        """

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        let forbiddenSubstrings = [
            "ghp_SuperSecretToken1234567890",
            "abc123secretcookie",
            "live_cookie_value_999",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "sk-live-secret-9876543210abcdef",
            "PAIR-998877",
            "query_secret_xyz",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtestsecret",
        ]
        for secret in forbiddenSubstrings {
            XCTAssertFalse(redacted.contains(secret), "Raw secret leaked into diagnostics export: \(secret)")
        }
        XCTAssertTrue(redacted.contains("[REDACTED]"))
        XCTAssertTrue(redacted.contains("[REDACTED_PRIVATE_KEY]"))
        XCTAssertTrue(redacted.contains("safe_route=Direct LAN latency_ms=8"))
    }

    @MainActor
    func testDiagnosticsViewModelExportsRedactedBundleAndClearsVolatileCacheWithConfirmation() async {
        let copiedBox = LockedStringBox()
        let service = PreviewDiagnosticsService()
        let vm = DiagnosticsViewModel(
            service: service,
            identity: .preview,
            copyToClipboard: { text in copiedBox.set(text) }
        )

        await vm.load()
        XCTAssertGreaterThan(vm.snapshot?.storage.totalVolatileBytes ?? 0, 0)
        XCTAssertEqual(vm.snapshot?.storage.pairedMachineCredentialsCount, 4)

        // Logs displayed on screen are already redacted
        for entry in vm.snapshot?.recentLogs ?? [] {
            XCTAssertFalse(entry.message.contains("secret_live_token_abc123456"))
            XCTAssertFalse(entry.message.contains("raw_cookie_xyz987"))
            XCTAssertFalse(entry.message.contains("super_secret_query_token"))
        }

        // Copy & export produce verified redacted bundle
        let copied = await vm.copyRedactedBundle()
        XCTAssertNotNil(copied)
        let clipboardText = copiedBox.get()
        XCTAssertEqual(clipboardText, copied?.payload)
        XCTAssertFalse(clipboardText.contains("secret_live_token_abc123456"))
        XCTAssertFalse(clipboardText.contains("raw_cookie_xyz987"))
        XCTAssertFalse(clipboardText.contains("super_secret_query_token"))
        XCTAssertTrue(clipboardText.contains("[REDACTED]"))

        let exported = await vm.exportRedactedBundle()
        XCTAssertEqual(exported?.filename, "goat2-diagnostics-redacted-6448.txt")
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(exported?.payload ?? ""))

        // Clear volatile cache requires confirmation and preserves paired credentials
        vm.requestClearVolatileCacheConfirmation()
        XCTAssertNotNil(vm.pendingConfirmation)
        vm.cancelConfirmation()
        XCTAssertNil(vm.pendingConfirmation)
        XCTAssertGreaterThan(vm.snapshot?.storage.totalVolatileBytes ?? 0, 0)

        vm.requestClearVolatileCacheConfirmation()
        await vm.confirmClearVolatileCache()
        XCTAssertEqual(vm.snapshot?.storage.totalVolatileBytes, 0)
        XCTAssertEqual(vm.snapshot?.storage.pairedMachineCredentialsCount, 4)
        XCTAssertEqual(vm.snapshot?.storage.durableMetadataCount, 14)
    }

    func testCutoverGatedM4CContainerBlocksAllFiveServicesWhileDeviceLockedThenAllowsAfterUnlock() async throws {
        let backend = InMemoryKeychainBackend()
        let provider = FakeProtectedDataProvider(available: false)
        let protectedGate = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: backend,
            protectedDataGate: protectedGate
        )
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: protectedGate,
            localCatalogMetadataProvider: EmptyCatalogMetadataProvider()
        )
        let cutoverGate = BootstrapCutoverGate(migrator: migrator)
        let gated = M4CServiceContainer.preview().cutoverGated(using: cutoverGate)

        // While locked, EVERY M4-C service must fail closed with cutoverBlocked
        do {
            _ = try await gated.settings.loadSettings()
            XCTFail("Expected settings to block while locked")
        } catch let error as M4CServiceError {
            if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
        }
        do {
            _ = try await gated.machines.loadMachines()
            XCTFail("Expected machines to block while locked")
        } catch let error as M4CServiceError {
            if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
        }
        do {
            _ = try await gated.fleetControl.loadFleetSnapshot()
            XCTFail("Expected fleetControl to block while locked")
        } catch let error as M4CServiceError {
            if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
        }
        do {
            _ = try await gated.notifications.loadNotifications()
            XCTFail("Expected notifications to block while locked")
        } catch let error as M4CServiceError {
            if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
        }
        do {
            _ = try await gated.diagnostics.buildRedactedExport(identity: .preview)
            XCTFail("Expected diagnostics export to block while locked")
        } catch let error as M4CServiceError {
            if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
        }

        // Unlock device -> cutover completes -> all 5 services unblock
        provider.unlock()
        let settings = try await gated.settings.loadSettings()
        let machines = try await gated.machines.loadMachines()
        let fleet = try await gated.fleetControl.loadFleetSnapshot()
        let notifications = try await gated.notifications.loadNotifications()
        let diag = try await gated.diagnostics.buildRedactedExport(identity: .preview)

        XCTAssertEqual(settings.notificationPrivacy, .safeGeneric)
        XCTAssertEqual(machines.hosts.count, 4)
        XCTAssertEqual(fleet.agents.count, 4)
        XCTAssertEqual(notifications.items.count, 4)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(diag.payload))
    }

    func testUnconfiguredM4CServicesFailClosedHonestly() async {
        let unconfigured = M4CServiceContainer.unconfigured(identity: .preview)
        do {
            _ = try await unconfigured.settings.loadSettings()
            XCTFail("Expected unconfigured settings to fail closed")
        } catch let error as M4CServiceError {
            if case .coreBindingNotAttached = error {} else { XCTFail("Unexpected error: \(error)") }
        } catch {
            XCTFail("Unexpected error type: \(error)")
        }

        do {
            _ = try await unconfigured.diagnostics.clearVolatileCache()
            XCTFail("Expected unconfigured diagnostics to fail closed")
        } catch let error as M4CServiceError {
            if case .coreBindingNotAttached = error {} else { XCTFail("Unexpected error: \(error)") }
        } catch {
            XCTFail("Unexpected error type: \(error)")
        }
    }
}

private final class LockedStringBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: String = ""

    func set(_ newValue: String) {
        lock.withLock { value = newValue }
    }

    func get() -> String {
        lock.withLock { value }
    }
}
