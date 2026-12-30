import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings Wave 2A RN 1:1 parity")
struct SettingsW2AParityTests {

    @Test func diagnosticsLocalSourceReturnsEmptyKeptAndRedactsCrashSecrets() async {
        let missingURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("nonexistent-\(UUID().uuidString).json")
        let localSource = LocalCrashLogSource(fileURL: missingURL)
        let snap = await localSource.load()
        #expect(snap.records.isEmpty)
        #expect(snap.recordedLog)
        #expect(snap.startupLog == .kept)

        final class SecretCrashes: CrashLogSource {
            func load() async -> CrashLogSnapshot {
                CrashLogSnapshot(
                    records: [
                        StartupCrashRecord(
                            timestamp: Date(timeIntervalSince1970: 100),
                            description: "Auth failed Authorization: Bearer sk-secret-token-12345678901234567890",
                            frames: ["at fetch (Authorization: Bearer sk-secret-token-12345678901234567890)"],
                            detail: "token=ghp_abcdefghijklmnopqrstuvwxyz1234567890"
                        ),
                    ],
                    startupLog: .kept,
                    recordedLog: true
                )
            }
        }
        final class RecordingCopier: SettingsReportCopying {
            var last: String?
            func copy(_ text: String) -> Bool { last = text; return true }
        }
        let copier = RecordingCopier()
        let streams = LiveStreamDiagnosticsStore()
        streams.record("Thread thr_1 Authorization: Bearer sk-secret-token-12345678901234567890")
        #expect(!streams.currentReport().contains("sk-secret-token"))

        let vm = SettingsDiagnosticsViewModel(crashes: SecretCrashes(), streams: streams, copier: copier)
        await vm.load()
        if case let .records(rows) = vm.crashSection {
            #expect(rows.count == 1)
            #expect(!rows[0].message.contains("sk-secret-token"))
            #expect(!rows[0].frames.joined().contains("sk-secret-token"))
        } else {
            Issue.record("Expected redacted crash records")
        }
        await vm.perform("copy-crash")
        #expect(copier.last?.contains("ghp_abcdefgh") == false)
    }

    @Test func accountPreservesProfileOnSignOutErrorFixesClockAndRegistersDeleteRoute() async {
        final class FailingSignOutAccount: SettingsAccountServing {
            let signedIn = SettingsAccountStatus(
                authenticated: true,
                account: SettingsAccountIdentity(accountID: "acct_1234567890", email: "ada@trygoat.ai", displayName: "Ada", provider: "github"),
                earlyAccessTier: "pro",
                meshBound: true,
                deletionPending: false,
                pendingDeletionEmail: nil,
                pendingDeletionAccountID: nil,
                deletionHold: false,
                activeRunsCount: 0
            )
            func loadStatus(machineID: String) async throws -> SettingsAccountStatus { signedIn }
            func logout(machineID: String) async throws -> SettingsAccountStatus { throw GoatCoreError.rpcFailure(message: "host unreachable") }
            func unbind(machineID: String) async throws -> SettingsAccountStatus { throw GoatCoreError.rpcFailure(message: "unbind refused") }
            func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
                SettingsAccountDeleteOutcome(deleted: false, inFlight: false, message: nil, steps: [], partialWarnings: [], status: signedIn)
            }
            func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState { .init() }
            func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
            func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
            func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { [] }
            func revokeMeshDevice(machineID: String, deviceID: String) async throws {}
        }
        final class DummyCopier: SettingsTextCopying { func copy(_ value: String) {} }

        let service = FailingSignOutAccount()
        let vm = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "studio", label: "Studio", status: .online),
            service: service,
            copier: DummyCopier(),
            onOpen: { _ in }
        )
        await vm.load()
        #expect(vm.showsProfile)
        #expect(vm.profileInitial == "A")
        vm.requestSignOut()
        await vm.confirmSignOut()
        #expect(vm.showsProfile)
        #expect(vm.actionError == "host unreachable")

        let now = Date(timeIntervalSince1970: 1_000)
        #expect(SettingsWebSessionClock.label(expiresAt: now.addingTimeInterval(-30), now: now) == "Expired")
        #expect(SettingsWebSessionClock.label(expiresAt: now.addingTimeInterval(61), now: now) == "2m left")

        let destinations = SettingsPageDestinations.live(SettingsPageContext(
            client: PreviewGoatCoreClient(),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [] },
            accountService: service
        ))
        #expect(destinations.canOpen(.settingsAccount))
        #expect(destinations.canOpen(.settingsAccountDelete))
    }
}
