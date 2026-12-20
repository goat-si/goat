import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings Wave 2A RN 1:1 parity")
struct SettingsW2AParityTests {
    private struct FixedPermission: SettingsNotificationPermissionReading {
        let value: SettingsNotificationPermission
        func currentPermission() async -> SettingsNotificationPermission { value }
    }

    @Test func checklistRecoveryDetectsInterruptedAndEscapeHatchCheckpoints() {
        #expect(SettingsChecklistRecoveryAction.derive(checkpointJSON: nil) == .none)
        #expect(SettingsChecklistRecoveryAction.derive(checkpointJSON: #"{"completed":true,"currentStep":"pair"}"#) == .none)
        #expect(SettingsChecklistRecoveryAction.derive(checkpointJSON: #"{"currentStep":"verify_connection","restartCount":1}"#) == .resume)
        #expect(SettingsChecklistRecoveryAction.derive(checkpointJSON: #"{"currentStep":"verify_connection","restartCount":3}"#) == .escapeHatch)

        let storage = MemoryPreferenceStorage()
        let prefs = SettingsPreferences(storage: storage)
        prefs.update { $0.onboardingCheckpointJson = #"{"currentStep":"pair_machine"}"# }
        let hub = SettingsHubViewModel(
            loadMachines: { [] },
            preferences: prefs,
            permissionReader: FixedPermission(value: .undetermined),
            onOpen: { _ in }
        )
        #expect(hub.checklistRecoveryMessage != nil)
        hub.resetChecklistRecovery()
        #expect(hub.checklistRecoveryMessage == nil)
        #expect(prefs.document.onboardingCheckpointJson == nil)
    }

    @Test func usageLimitsMessageAppearsWhenFreshnessDropsStaleLimitsAndScopeStaysAllOnLimits() {
        let now = Date(timeIntervalSince1970: 1_797_694_440)
        let expiredWindow = UsageLimitWindow(
            id: "w",
            label: "5h",
            usedPercent: 40,
            resetsAt: now.addingTimeInterval(-60),
            observedAt: now.addingTimeInterval(-600)
        )
        let env = UsageEnvironmentRecord(
            id: "demo",
            label: "Demo Mac",
            enabled: true,
            connected: true,
            limits: [
                UsageLimitAccount(
                    id: "acct",
                    provider: .codex,
                    name: "ada@trygoat.ai",
                    status: .ready,
                    windows: [expiredWindow],
                    checkedAt: now.addingTimeInterval(-600)
                ),
            ]
        )
        let vm = UsageViewModel(service: nil, now: now, initialSnapshot: UsageSnapshot(
            environments: [env],
            peers: [UsagePeer(id: "p1", name: "Mini", viaEnvironmentID: "demo", online: true)]
        ))
        vm.selectAllMachines()
        vm.selectTab(.limits)
        #expect(vm.allEnvironmentsSelected)
        #expect(vm.limitAccounts.first?.windows.isEmpty == true)
    }

    @Test func clientUsageServiceLoadsPairedMachinesAndRegistersUsageRoutes() async throws {
        let client = PreviewGoatCoreClient()
        let service = ClientUsageService(client: client)
        let snapshot = try await service.loadUsage(window: usageRangeWindow(.sevenDays, now: Date(), timeZone: .current))
        #expect(!snapshot.environments.isEmpty)
        let destinations = SettingsPageDestinations.live(SettingsPageContext(
            client: client,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview,
            machines: { [] }
        ))
        #expect(destinations.canOpen(.settingsUsage))
        #expect(destinations.canOpen(.settingsUsageAccount))
        #expect(destinations.canOpen(.settingsHubNodes))
    }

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

    @Test func hubNodesViewModelLoadsDefaultFallbackAndTogglesAutoJoin() async {
        let machine = SettingsMachineRecord(id: "demo", label: "Demo Mac", status: .online)
        var opened: [SettingsRouteRequest] = []
        let service = DefaultSettingsHubNodesService(machines: { [machine] })
        let vm = SettingsHubNodesViewModel(service: service, canOpen: { _ in true }, onOpen: { opened.append($0) })
        await vm.load()
        #expect(vm.selectedTarget?.label == "Demo Mac")
        #expect(vm.snapshot?.accessNotice == .updateHub)
        #expect(vm.snapshot?.supportsDeviceList == false)
        #expect(vm.snapshot?.openCodexLinkError?.contains("server.getHostStatus") == true)
        await vm.setAutoJoinCloudMachines(true)
        #expect(vm.snapshot?.autoJoinCloudMachines == true)
        vm.scanNewQR()
        #expect(opened == [SettingsRouteRequest(.settingsEnvironmentNew, params: ["routeFor": "demo", "preferRoute": "true"])])
    }

    @Test func machineDetailDirectConnectionAddressesSetAsHubAndPenCloudSymbol() async {
        final class DetailMachines: SettingsMachinesClienting {
            var list: [SettingsMachineRecord]
            init(_ list: [SettingsMachineRecord]) { self.list = list }
            func loadMachines() async throws -> [SettingsMachineRecord] { list }
            func removeMachine(id: String) async throws {}
            func reconnectMachine(id: String) async throws -> SettingsMachineRecord { list[0] }
        }
        let direct = SettingsDirectConnectionInfo(
            symbol: "cloud",
            title: "Through a relay",
            detail: "Demo Mac gave this phone no direct address.",
            zeroDirectExplanation: "This phone did not find Demo Mac on this network.",
            causeCode: "mdns_not_found",
            activePathLabel: "Relay",
            directMode: .lanAndTailnet,
            directModeNotes: ["The direct listener failed: bind: address already in use"]
        )
        let hub = SettingsMachineRecord(id: "hub", label: "Demo Mac", status: .online, routeKind: .penRelay, directConnection: direct)
        let secondary = SettingsMachineRecord(id: "mini", label: "Mac mini", status: .online, routeKind: .penRelay)
        var hubChosen: [String] = []
        let detail = SettingsMachineDetailViewModel(
            environmentID: "mini",
            client: DetailMachines([hub, secondary]),
            canOpen: { _ in true },
            onSetAsHub: { hubChosen.append($0) },
            memoryReachable: true
        )
        await detail.load()
        #expect(detail.routes.first?.symbol == "cloud")
        #expect(detail.showsMemoryEntry)
        #expect(detail.hubRole?.showsSetAsHubButton == true)
        detail.requestSetAsHub()
        #expect(detail.setAsHubPrompt != nil)
        await detail.confirmSetAsHub()
        #expect(hubChosen == ["mini"])
        #expect(detail.notice == "Mac mini is now your Hub.")

        let relayDetail = SettingsMachineDetailViewModel(environmentID: "hub", client: DetailMachines([hub]))
        await relayDetail.load()
        #expect(relayDetail.showsDirectConnection)
        relayDetail.directAddressInput = "bad scheme://host"
        relayDetail.addDirectAddress()
        #expect(relayDetail.directAddressError != nil)
        relayDetail.directAddressInput = "demo-mac.tail.ts.net:47022"
        relayDetail.addDirectAddress()
        #expect(relayDetail.directAddressError == nil)
        #expect(relayDetail.allDirectAddresses.count == 1)
        #expect(relayDetail.allDirectAddresses.first?.subtitle == "MagicDNS · Added on this phone")
        relayDetail.removeDirectAddress(relayDetail.allDirectAddresses[0].id)
        #expect(relayDetail.allDirectAddresses.isEmpty)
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

    @Test func notificationsPrefersHomeMachineRefreshesPermissionAndPromptsOnHostSave() async {
        final class SpyNotifications: LocalNotificationControlling {
            var current: SettingsNotificationPermission = .undetermined
            var requested = 0
            func currentPermission() async -> SettingsNotificationPermission { current }
            func requestPermission() async -> LocalNotificationRequestOutcome {
                requested += 1
                current = .enabled
                return .granted
            }
            func sendTestNotification() async -> Bool { true }
        }
        final class StubHostNotifications: HostNotificationSettingsServing {
            var snapshot = HostNotificationSettingsSnapshot(settings: HostNotificationSettings(), canWrite: true)
            func read() async -> HostNotificationSettingsSnapshot? { snapshot }
            func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
                snapshot.settings = settings
                return .saved(settings)
            }
        }

        let machines = [
            SettingsMachineRecord(id: "first", label: "First", status: .online),
            SettingsMachineRecord(id: "home", label: "Home", status: .online),
        ]
        #expect(ClientHostNotificationSettings.target(in: machines, preferredID: "home") == "home")
        #expect(ClientHostNotificationSettings.target(in: machines, preferredID: "missing") == "first")

        let spy = SpyNotifications()
        let vm = SettingsNotificationsViewModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            notifications: spy,
            hostSettings: StubHostNotifications(),
            onOpenSystemSettings: {}
        )
        await vm.load()
        #expect(vm.permission == .undetermined)
        await vm.perform("phone-away")
        #expect(spy.requested == 1)
        #expect(vm.permission == .enabled)
        spy.current = .disabled
        await vm.refreshPermission()
        #expect(vm.permission == .disabled)
    }

    @Test func microphoneVoiceEnvironmentAndBundledLicensesWork() {
        let storage = MemoryPreferenceStorage()
        let prefs = SettingsPreferences(storage: storage)
        let mic = SettingsMicrophonePageModel(
            preferences: prefs,
            voiceEnvironments: [SettingsVoiceEnvironmentOption(id: "studio", label: "Studio")]
        )
        #expect(mic.selectedVoiceEnvironmentID == nil)
        #expect(mic.voiceInputDetail == "Selected")
        mic.selectVoiceEnvironment("studio")
        #expect(mic.selectedVoiceEnvironmentID == "studio")
        #expect(mic.voiceInputDetail == nil)
        #expect(SettingsPreferences(storage: storage).document.voiceTranscriptionEnvironmentId == "studio")

        let bundled = BundledOpenSourceLicenseProvider().loadManifest()
        #expect(bundled != nil)
        #expect(bundled?.entries.isEmpty == false)
    }
}
