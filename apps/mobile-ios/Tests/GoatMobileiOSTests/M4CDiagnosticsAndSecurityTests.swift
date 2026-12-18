import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct EmptyCatalogMetadataProvider: LocalCatalogMetadataProvider {
    func readCatalogMetadataEnvelopeJSON() throws -> String? { nil }
}

final class M4CDiagnosticsAndSecurityTests: XCTestCase {
    func testDiagnosticsRedactorScrubsTokensCookiesJWTsQueryParamsEncodedUrlsAndTruncatedKeys() throws {
        let rawInput = """
        Authorization: Bearer ghp_SuperSecretToken1234567890
        {"Authorization": "Basic dXNlcjpwYXNzMTIz", "privateKey": "priv_camel_secret", "pairingCode": "PAIR-CAMEL-1", "sessionId": "sess_camel_99"}
        Basic dXNlcjpwYXNz
        Bearer abcd12
        Cookie: session_id=abc123secretcookie; theme=dark
        Set-Cookie: sid=live_cookie_value_999; HttpOnly
        {"access_token": "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJqdW4ifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c", "api_key": "sk-live-secret-9876543210abcdef", "pairing_code": "PAIR-998877"}
        url=https://alice:superpass@relay.goat.si/ws?token=query_secret_xyz&accessToken=camel_tok_88&route=pen_relay
        pairingUrl=https%3A%2F%2Fhost.goat.si%3Ftoken%3Dnested_secret_777&other=ok
        redirect=https%3A%2F%2Fapp.goat.si%2Fcb%3Ftoken%3Dredirect_secret_123%26api_key%3Dredirect_key_456
        encoded=auth=Bearer%20eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ4In0.abcdef123456
        token%3Dghp_PercentPrefixedSecret12345
        -----begin rsa private key-----
        MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtruncatedsecret
        """

        let redacted = try DiagnosticsRedactor.safeRedactedExport(rawInput)
        XCTAssertFalse(DiagnosticsRedactor.containsResidualSecret(redacted))

        let forbiddenSubstrings = [
            "ghp_SuperSecretToken1234567890",
            "dXNlcjpwYXNzMTIz",
            "dXNlcjpwYXNz",
            "abcd12",
            "priv_camel_secret",
            "PAIR-CAMEL-1",
            "sess_camel_99",
            "abc123secretcookie",
            "live_cookie_value_999",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
            "sk-live-secret-9876543210abcdef",
            "PAIR-998877",
            "superpass",
            "query_secret_xyz",
            "camel_tok_88",
            "nested_secret_777",
            "redirect_secret_123",
            "redirect_key_456",
            "eyJhbGciOiJIUzI1NiJ9",
            "ghp_PercentPrefixedSecret12345",
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCtruncatedsecret",
        ]
        for secret in forbiddenSubstrings {
            XCTAssertFalse(redacted.contains(secret), "Raw secret leaked into diagnostics export: \(secret)")
        }
        XCTAssertTrue(redacted.contains("[REDACTED]"))
        XCTAssertTrue(redacted.contains("[REDACTED_PRIVATE_KEY]"))
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename("../../evil/diag-6448.txt"),
            "diag-6448.txt"
        )
        XCTAssertEqual(
            DiagnosticsRedactor.sanitizeFilename(".."),
            DiagnosticsRedactor.defaultExportFilename
        )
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

        // Clear volatile cache requires confirmation, survives SwiftUI dialog dismissal race,
        // and preserves paired credentials
        vm.requestClearVolatileCacheConfirmation()
        let capturedClear = try! XCTUnwrap(vm.pendingConfirmation)
        vm.cancelConfirmation()
        XCTAssertNil(vm.pendingConfirmation)
        XCTAssertGreaterThan(vm.snapshot?.storage.totalVolatileBytes ?? 0, 0)

        await vm.confirmClearVolatileCache(capturedClear)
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

        // Write paths must ALSO fail closed while device is locked
        let writeChecks: [@Sendable () async throws -> Void] = [
            { _ = try await gated.settings.signOut() },
            { _ = try await gated.machines.forgetMachine(id: "host-mac-studio") },
            { _ = try await gated.fleetControl.setAgentPaused(agentID: "bot-goat-lead", paused: true) },
            { _ = try await gated.notifications.setNotificationMuted(id: "notif-mention-1", isMuted: true) },
            { _ = try await gated.diagnostics.clearVolatileCache() },
        ]
        for writeCheck in writeChecks {
            do {
                try await writeCheck()
                XCTFail("Expected write operation to fail closed while locked")
            } catch let error as M4CServiceError {
                if case .cutoverBlocked = error {} else { XCTFail("Unexpected error: \(error)") }
            }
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
