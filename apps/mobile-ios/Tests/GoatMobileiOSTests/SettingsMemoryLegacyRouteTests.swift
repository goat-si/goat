import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavioral tests for P1-1: host-type/support/permission branching and legacy deep links.
/// RN truth: origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:225-272,506-1639.
@Suite("Settings Memory legacy route and deep links")
@MainActor
struct SettingsMemoryLegacyRouteTests {
    private let legacyEnvID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"
    private let memoryID = "00000000-0000-4000-8000-000000000002"
    private let resolutionID = "00000000-0000-4000-8000-000000000006"

    private var legacyMachine: SettingsMachineRecord {
        SettingsMachineRecord(id: legacyEnvID, label: "Legacy Mac", status: .online)
    }

    @Test func legacyHostBranchesBySupportAndPermissionsAndGoat2StillRendersV2() async throws {
        // 1. Supported legacy host with permissions renders legacy MemoryConnected, NOT V2.
        let legacyClient = ControlledMemoryTestClient()
        let legacyRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: legacyClient
        )
        await legacyRoute.load()
        defer { legacyRoute.stop() }

        #expect(legacyRoute.state == .legacyConnected)
        #expect(legacyRoute.hostKind == .legacy)
        #expect(legacyRoute.showsTabs == false)
        #expect(legacyRoute.v2.snapshot == nil)
        #expect(legacyClient.subscribeMemoryStatusCallCount == 0)
        #expect(legacyRoute.legacy != nil)
        #expect(legacyRoute.legacy?.memorySpaceID == spaceID)
        #expect(legacyRoute.legacy?.page?.items.map(\.memoryId) == [memoryID])

        // 2. Unsupported legacy host shows update/reconnect help (SettingsMemoryRouteScreen.tsx:253-259).
        let unsupportedClient = ControlledMemoryTestClient()
        unsupportedClient.reachabilityOverride = [legacyEnvID: false]
        let unsupportedRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: unsupportedClient
        )
        await unsupportedRoute.load()
        defer { unsupportedRoute.stop() }

        #expect(unsupportedRoute.state == .unsupported)
        #expect(unsupportedRoute.legacy == nil)
        #expect(unsupportedClient.subscribeMemoryStatusCallCount == 0)

        // 3. Legacy host with no read/admin/write permissions shows noPermission (SettingsMemoryRouteScreen.tsx:260-265).
        let deniedClient = ControlledMemoryTestClient()
        deniedClient.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true, permissions: [], proxiedByHub: false, isGoat2Pen: false
        )
        let deniedRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: deniedClient
        )
        await deniedRoute.load()
        defer { deniedRoute.stop() }

        #expect(deniedRoute.state == .noPermission)
        #expect(deniedRoute.legacy == nil)
        #expect(deniedClient.subscribeMemoryStatusCallCount == 0)

        // 4. Live permission revocation on an active legacy route transitions to noPermission.
        let revokeClient = ControlledMemoryTestClient()
        revokeClient.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true,
            permissions: ["memory:read", "memory:write", "settings:write"],
            proxiedByHub: false,
            isGoat2Pen: false
        )
        let revokeRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: revokeClient
        )
        await revokeRoute.load()
        defer { revokeRoute.stop() }
        #expect(revokeRoute.state == .legacyConnected)

        revokeClient.emitAccess(
            GoatCoreLegacyMemoryAccessSnapshot(authenticated: true, permissions: [], proxiedByHub: false, isGoat2Pen: false),
            for: legacyEnvID
        )
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while revokeRoute.state != .noPermission && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of an in-process access stream; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(revokeRoute.state == .noPermission)
        #expect(revokeRoute.legacy == nil)

        // 5. GOAT 2 Pen host still renders V2 tabs (SettingsMemoryRouteScreen.tsx:252).
        let goat2Client = ControlledMemoryTestClient()
        let goat2Machine = SettingsMachineRecord(id: "goat2-host", label: "Studio", status: .online)
        goat2Client.accessSnapshotOverride[goat2Machine.id] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true
        )
        let goat2Route = SettingsMemoryRouteViewModel(
            params: ["environmentId": goat2Machine.id],
            machines: [goat2Machine],
            client: goat2Client
        )
        await goat2Route.load()
        defer { goat2Route.stop() }

        #expect(goat2Route.state == .connected)
        #expect(goat2Route.hostKind == .goat2)
        #expect(goat2Route.showsTabs == true)
        #expect(goat2Route.v2.snapshot?.files.first?.path == "USER.md")
        #expect(goat2Route.legacy == nil)
    }

    @Test func legacyMemoryIdDeepLinkOpensDetailWithEditorAndMoveControl() async throws {
        let client = ControlledMemoryTestClient()
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "memorySpaceId": spaceID,
                "memoryId": memoryID,
            ],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        #expect(route.state == .legacyConnected)
        let legacy = try #require(route.legacy)
        #expect(legacy.selectedMemoryID == memoryID)
        let detail = try #require(legacy.detail)
        #expect(detail.memoryID == memoryID)
        #expect(detail.item?.payload?.text == "Synthetic memory body")
        #expect(detail.canEdit == true)
        #expect(detail.moveModel?.isVisible == true)

        // Route-level edit session saves through upsertLegacyMemory and refreshes detail.
        detail.beginEdit()
        let editor = try #require(detail.activeEditor)
        #expect(detail.isEditing == true)
        editor.updateText("Updated synthetic memory body")
        await editor.save()
        await detail.waitForPendingRefresh()
        #expect(detail.isEditing == false)
        #expect(detail.item?.payload?.text == "Updated synthetic memory body")

        // Move control is wired on the detail model for active memories.
        let move = try #require(detail.moveModel)
        #expect(move.candidates.map(\.memoryID) == [memoryID])
    }

    @Test func legacyResolutionIdDeepLinkTargetsResolutionInDetailHistory() async throws {
        let client = ControlledMemoryTestClient(legacyMemoryFixture: .resolutionHistory)
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "memorySpaceId": spaceID,
                "memoryId": memoryID,
                "resolutionId": resolutionID,
            ],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        #expect(route.state == .legacyConnected)
        let detail = try #require(route.legacy?.detail)
        #expect(detail.memoryID == memoryID)
        #expect(detail.selectedResolutionID == resolutionID)
        let resolution = try #require(detail.selectedResolution)
        #expect(resolution.resolution.resolutionId == resolutionID)
        #expect(detail.resolutionHeading(for: resolution).hasPrefix("Selected resolution · "))
    }

    @Test func legacyProjectDeepLinkOpensProjectSettingsAndLoadsBinding() async throws {
        let client = ControlledMemoryTestClient()
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "projectKey": "synthetic-project",
                "projectEnvironmentId": legacyEnvID,
            ],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        #expect(route.state == .legacyConnected)
        let legacy = try #require(route.legacy)
        #expect(legacy.projectRef == GoatCoreLegacyMemoryProjectRef(environmentId: legacyEnvID, projectId: "synthetic-project"))
        let projectSettings = try #require(legacy.projectSettings)
        #expect(projectSettings.project.projectId == "synthetic-project")
        #expect(legacy.projectBinding?.project.projectId == "synthetic-project")
        #expect(legacy.projectBinding?.projectKey == .repository(groupingKey: "repo-key"))
        #expect(legacy.canSelectProjectImportScope == true)
    }

    @Test func legacyThreadDeepLinkFiltersByOriginAndEnablesThreadScope() async throws {
        let client = ControlledMemoryTestClient(legacyMemoryFixture: .threadEvidence)
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "threadId": "synthetic-source-thread",
                "threadEnvironmentId": legacyEnvID,
            ],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer { route.stop() }

        #expect(route.state == .legacyConnected)
        let legacy = try #require(route.legacy)
        let expectedThread = GoatCoreLegacyMemoryThreadRef(environmentId: legacyEnvID, threadId: "synthetic-source-thread")
        #expect(legacy.originFilter == expectedThread)
        #expect(legacy.canSelectThreadScope == true)
        #expect(legacy.canSelectThreadImportScope == true)
        #expect(legacy.page?.items.map(\.memoryId) == [memoryID])

        // Switching the Memory scope picker to Thread selects thread scope for the deep-linked thread.
        await legacy.chooseScope(.thread)
        #expect(legacy.browseScope == .thread(thread: expectedThread, projectKey: nil))
    }

    @Test func legacyRouteIntegratesConfigureSectionsAndAdminOnlyReadFallback() async throws {
        // Full permissions mount generation, sync diagnostics, sharing, and import sections.
        let fullClient = ControlledMemoryTestClient()
        let fullRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: fullClient
        )
        await fullRoute.load()
        defer { fullRoute.stop() }

        let fullLegacy = try #require(fullRoute.legacy)
        #expect(fullLegacy.generation.settings != nil)
        #expect(fullLegacy.syncDiagnostics.presentation != nil)
        #expect(fullLegacy.sharing.hub != nil)
        #expect(fullLegacy.importSettings != nil)

        // Admin-only (without memory:read) renders configure sections and RN's read-permission message.
        let adminOnlyClient = ControlledMemoryTestClient()
        adminOnlyClient.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true,
            permissions: ["settings:write"],
            proxiedByHub: false,
            isGoat2Pen: false
        )
        let adminRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: adminOnlyClient
        )
        await adminRoute.load()
        defer { adminRoute.stop() }

        #expect(adminRoute.state == .legacyConnected)
        let adminLegacy = try #require(adminRoute.legacy)
        #expect(adminLegacy.showsBrowser == false)
        #expect(adminLegacy.unavailableMemoriesMessage == "Memory read permission is required to view records.")
        #expect(adminLegacy.sharing.canHub == true)
    }
}
