import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory Configure sections (M-d)")
@MainActor
struct SettingsMemoryConfigureSectionsTests {
    private let envID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"

    @Test func generationSettingsSubscribeAndUpdateConversationFlags() async {
        // MemoryGenerationSettings.tsx:36-115
        let client = PreviewGoatCoreClient()
        let vm = SettingsMemoryGenerationViewModel(environmentID: envID, allowed: true, client: client)
        await vm.start()
        defer { vm.stop() }

        #expect(vm.settings != nil)
        let ok = await vm.update(conversationMemoryEnabled: false)
        #expect(ok == true)
        #expect(vm.notice == "Memory settings updated.")
        #expect(vm.paused == true)

        // When not allowed, update refuses without mutating.
        vm.allowed = false
        let denied = await vm.update(memoryEnabled: false)
        #expect(denied == false)
    }

    @Test func syncDiagnosticsPresentsHoldsAndReconcilesWhenEligible() async throws {
        // MemorySyncDiagnostics.tsx:18-167
        let client = PreviewGoatCoreClient()
        let syncStatus = try await client.loadLegacyMemorySyncStatus(environmentID: envID, input: .init())
        var refreshed = false
        let vm = SettingsMemorySyncDiagnosticsViewModel(
            environmentID: envID,
            status: syncStatus,
            capable: true,
            allowed: true,
            canWrite: true,
            client: client,
            onRefresh: { refreshed = true }
        )

        await vm.load()
        #expect(vm.diagnostics?.version == 7)
        #expect(vm.presentation?.label == "Hub disconnected")
        #expect(vm.presentation?.publicationLabel == "Showing last valid sync state")
        #expect(vm.presentation?.recoverableHolds == ["availability"])
        #expect(vm.canReconcile == true)

        await vm.reconcile()
        #expect(refreshed == true)
        #expect(vm.notice == "Sync retry accepted. Synchronization may still be pending.")

        // Without write permission, diagnostics stay readable while Reconcile hides.
        vm.canWrite = false
        #expect(vm.diagnostics != nil)
        #expect(vm.canReconcile == false)

        // Without capability, load clears diagnostics instead of dispatching.
        vm.capable = false
        await vm.load()
        #expect(vm.diagnostics == nil)
    }

    @Test func projectSettingsLoadsAndUpdatesExplicitAndRepositoryBindings() async {
        // MemoryProjectSettings.tsx:23-192
        let client = PreviewGoatCoreClient()
        let project = GoatCoreLegacyMemoryProjectRef(environmentId: envID, projectId: "synthetic-project")
        let vm = SettingsMemoryProjectSettingsViewModel(
            environmentID: envID,
            memorySpaceID: spaceID,
            project: project,
            allowed: true,
            client: client
        )
        await vm.load()
        #expect(vm.binding != nil)

        await vm.saveExplicit()
        #expect(vm.statusLabel == "Using a shared project binding")
        #expect(vm.notice == "Project binding updated for future memories. Existing scopes stay unchanged.")

        await vm.saveUseRepository()
        #expect(vm.notice == "Project binding updated for future memories. Existing scopes stay unchanged.")
    }

    @Test func sharingSettingsLoadsHubConfiguresModeAndValidatesLoopback() async {
        // MemorySharingSettings.tsx:48-700
        #expect(SettingsMemorySharingViewModel.isLoopbackAddress("http://localhost:8080") == true)
        #expect(SettingsMemorySharingViewModel.isLoopbackAddress("https://hub.example.com") == false)
        #expect(SettingsMemorySharingViewModel.isValidHubEndpoint("https://hub.example.com") == true)
        #expect(SettingsMemorySharingViewModel.isValidHubEndpoint("http://hub.example.com") == false)

        let client = PreviewGoatCoreClient()
        let vm = SettingsMemorySharingViewModel(
            environmentID: envID,
            environments: [
                .init(environmentID: envID, label: "Test hub", isConnected: true, supportsMemory: true, canWriteHub: true),
                .init(environmentID: "synthetic-device", label: "Second Mac", isConnected: true, supportsMemory: true, canWriteHub: true),
            ],
            canHub: true,
            canOwner: true,
            client: client
        )
        await vm.load()
        #expect(vm.hub != nil)

        // Rejects loopback hub address before calling host.
        vm.selectedDeviceID = "synthetic-device"
        vm.endpoint = "http://localhost:3773"
        await vm.submitDeviceSetup(rotate: false)
        #expect(vm.error == "Localhost points to the device itself. Enter a hub address reachable from the other device.")

        // Provisions, installs credential, and acknowledges member with valid HTTPS hub endpoint.
        vm.endpoint = "https://hub.example.com"
        await vm.submitDeviceSetup(rotate: false)
        #expect(vm.error == nil)
        #expect(vm.hub?.members.contains(where: { $0.environmentId == "synthetic-device" && $0.status == .active }) == true)

        // Toggles owner conversation access requester.
        await vm.toggleOwnerRequester("synthetic-device")
        #expect(vm.error == nil)

        // Stops sharing and re-enables hub mode.
        await vm.confirmStopSharing()
        #expect(vm.isDisabledMode == true)
        await vm.makeThisDeviceHub()
        #expect(vm.isHubMode == true)
    }

    @Test func importSettingsRequiresTwoDeliberateActionsBeforeApply() async {
        // MemoryImportSettings.tsx:59-563
        let client = PreviewGoatCoreClient()
        let vm = SettingsMemoryImportViewModel(
            environmentID: envID,
            environmentLabel: "Test hub",
            memorySpaceID: spaceID,
            scope: .user,
            allowed: true,
            canCompare: true,
            enabled: true,
            supportsAsideImport: true,
            client: client
        )

        #expect(vm.formats == ["codex", "claude", "omo", "aside"])
        await vm.discover(format: "codex")
        let source = try? #require(vm.discoveredSources?.first)
        if let source {
            await vm.preview(sourceID: source.sourceId)
            #expect(vm.previewItems != nil)
            if let first = vm.previewItems?.first(where: { $0.item.issue == nil && $0.item.sourceFingerprint != nil }) {
                vm.toggleItem(sourceItemKey: first.item.sourceItemKey)
                // Cannot confirm until destination is explicitly confirmed.
                #expect(vm.canConfirmSelection == false)
                vm.destinationConfirmed = true
                #expect(vm.canConfirmSelection == true)
                #expect(vm.canApplySelection == false)

                vm.confirmSelection()
                #expect(vm.phase == .previewed)
                #expect(vm.canApplySelection == true)

                await vm.applySelection()
                #expect(vm.phase == .completed || vm.phase == .partial)
                #expect(vm.latestReceipt != nil)
            }
        }
    }
}
