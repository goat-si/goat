import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavioral tests for Round-2 independent review fixes (P1-A..P1-E, P2).
@Suite("Settings Memory round-2 review fixes")
@MainActor
struct SettingsMemoryRound2ReviewFixesTests {
    private let legacyEnvID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"
    private let memoryID = "00000000-0000-4000-8000-000000000002"

    private var legacyMachine: SettingsMachineRecord {
        SettingsMachineRecord(id: legacyEnvID, label: "Legacy Mac", status: .online)
    }

    private func makeLegacyItem(
        memoryID: String,
        scope: GoatCoreLegacyMemoryScope,
        text: String
    ) -> GoatCoreLegacyMemoryItem {
        let rev = GoatCoreLegacyMemoryRevision(
            memorySpaceId: spaceID,
            memoryId: memoryID,
            revisionId: "rev-\(memoryID)",
            operationId: "op-\(memoryID)",
            parents: [],
            scope: scope,
            payloadRef: "ref-\(memoryID)",
            assertionKind: "fact",
            provenance: GoatCoreLegacyMemoryProvenance(
                environmentId: legacyEnvID,
                unverified: nil,
                originThreadId: nil,
                upsertRequestDigest: nil,
                providerInstanceId: nil,
                provider: nil,
                requestedModelSelection: nil,
                effectiveModel: nil,
                sourceThread: nil,
                sourceWatermark: nil,
                importSource: nil
            ),
            createdAtUtc: "2026-12-19T00:00:00Z"
        )
        return GoatCoreLegacyMemoryItem(
            scopeVersion: 1,
            memorySpaceId: spaceID,
            memoryId: memoryID,
            pendingSync: false,
            localAvailability: GoatCoreLegacyMemoryAvailability(
                exposure: "visible",
                reasons: [],
                deferred: [],
                cleanupPending: false
            ),
            status: "active",
            scope: scope,
            revision: rev,
            payload: GoatCoreLegacyMemoryPayload(
                text: text,
                evidence: [.init(origin: "user", messageIds: [])],
                derivedFromMemoryRevisions: []
            )
        )
    }

    /// P2: SettingsMemoryRouteScreen.tsx:661-664 reads the environment's project collection,
    /// including projects that have no threads yet.
    @Test func legacyProjectsIncludeProjectsWithoutThreadsFromProjectCollection() async throws {
        let emptyThreadsSnapshot = WorkspaceSnapshot(
            accountInitials: "G",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [],
            inboxItems: [],
            librarySections: []
        )

        // 1. Projects from loadNewTaskContext (RN environmentProjects) appear even with zero threads.
        let client = ControlledMemoryTestClient()
        client.workspaceSnapshotOverride = emptyThreadsSnapshot
        client.newTaskContextOverride = NewTaskContextSnapshot(
            environments: [],
            projects: [
                NewTaskProjectOption(
                    id: "proj-no-threads",
                    environmentId: legacyEnvID,
                    title: "Empty Repo",
                    workspaceRoot: "/tmp/empty-repo"
                ),
                NewTaskProjectOption(
                    id: "proj-other-env",
                    environmentId: "other-env",
                    title: "Other Machine Repo",
                    workspaceRoot: "/tmp/other"
                ),
                NewTaskProjectOption(
                    id: newTaskNoProjectStartLocationID,
                    environmentId: legacyEnvID,
                    title: "No project",
                    workspaceRoot: "~",
                    isGitRepository: false,
                    isScratch: true
                ),
            ]
        )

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

        let legacy = try #require(route.legacy)
        #expect(legacy.threads.isEmpty == true)
        #expect(legacy.projects.map(\.id) == ["proj-no-threads"])
        #expect(legacy.projectPicker.projects.map(\.id) == ["proj-no-threads"])
        #expect(legacy.detail?.projects.map(\.id) == ["proj-no-threads"])

        // 2. Projects from projectsManagerClient also appear when loadNewTaskContext is unattached.
        let managedClient = ControlledMemoryTestClient()
        managedClient.workspaceSnapshotOverride = emptyThreadsSnapshot
        managedClient.failNewTaskContext = true
        managedClient.projectsManagerClientOverride = PreviewProjectsManagerClient(
            projects: [
                ManagedProjectGroup(
                    id: "grp-1",
                    displayName: "Managed Empty",
                    members: [
                        ManagedProjectMember(
                            projectId: "proj-managed-only",
                            environmentId: legacyEnvID,
                            title: "Managed Empty",
                            workspaceRoot: "/tmp/managed-empty",
                            isOnline: true
                        ),
                    ],
                    groupMemberCount: 1,
                    hasOtherMembers: false,
                    isPinned: false,
                    isArchived: false,
                    canOrganize: true,
                    canOperate: true,
                    threadCount: 0
                ),
            ]
        )
        let managedRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: managedClient
        )
        await managedRoute.load()
        defer { managedRoute.stop() }

        let managedLegacy = try #require(managedRoute.legacy)
        #expect(managedLegacy.projects.map(\.id) == ["proj-managed-only"])
    }

    /// P1-E: SettingsMemoryRouteScreen.tsx:930-955 keys page and batch state to scope, search,
    /// cursor, origin, quarantine, and permissions, dropping stale responses from superseded inputs.
    @Test func latePageResponseAfterScopeChangeIsDroppedAndBatchResets() async throws {
        let client = ControlledMemoryTestClient()
        let userItem = makeLegacyItem(memoryID: "user-mem-1", scope: .user, text: "User fact")
        let staleUserItem = makeLegacyItem(memoryID: "stale-user-mem", scope: .user, text: "Stale user fact")
        let projectScope = GoatCoreLegacyMemoryScope.project(projectKey: .repository(groupingKey: "repo-key"))
        let projectItem = makeLegacyItem(memoryID: "proj-mem-1", scope: projectScope, text: "Project fact")

        final class Gate: @unchecked Sendable {
            private let lock = NSLock()
            var userCalls = 0
            var continuation: CheckedContinuation<GoatCoreLegacyMemoryPage, any Error>?
            var reachedSlowUser = false

            func nextUserCall() -> Int {
                lock.withLock {
                    userCalls += 1
                    return userCalls
                }
            }

            func store(_ cont: CheckedContinuation<GoatCoreLegacyMemoryPage, any Error>) {
                lock.withLock {
                    continuation = cont
                    reachedSlowUser = true
                }
            }

            func isWaiting() -> Bool {
                lock.withLock { reachedSlowUser }
            }

            func release(_ page: GoatCoreLegacyMemoryPage) {
                let cont = lock.withLock { () -> CheckedContinuation<GoatCoreLegacyMemoryPage, any Error>? in
                    let current = continuation
                    continuation = nil
                    return current
                }
                cont?.resume(returning: page)
            }
        }

        let gate = Gate()
        client.listLegacyMemoryHandler = { _, input in
            if input.scope == .user {
                let count = gate.nextUserCall()
                if count == 1 {
                    return GoatCoreLegacyMemoryPage(items: [userItem], projectionWatermark: 1, nextCursor: nil)
                }
                return try await withCheckedThrowingContinuation { cont in
                    gate.store(cont)
                }
            }
            return GoatCoreLegacyMemoryPage(items: [projectItem], projectionWatermark: 2, nextCursor: nil)
        }

        let route = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: client
        )
        await route.load()
        defer {
            gate.release(GoatCoreLegacyMemoryPage(items: [staleUserItem], projectionWatermark: 1, nextCursor: nil))
            route.stop()
        }

        let legacy = try #require(route.legacy)
        #expect(legacy.page?.items.map(\.memoryId) == ["user-mem-1"])

        // Enter batch selection under user scope.
        let batch = try #require(legacy.batch)
        batch.toggleSelecting()
        batch.toggleSelection(memoryID: userItem.memoryId, item: userItem)
        #expect(batch.selecting == true)
        #expect(batch.selectedCount == 1)

        // Trigger a slow user-scope page fetch, then switch scope to project before it resolves.
        let slowUserLoad = Task { @MainActor in
            await legacy.loadPage()
        }
        let waitDeadline = ContinuousClock.now.advanced(by: .seconds(2))
        while !gate.isWaiting() && ContinuousClock.now < waitDeadline {
            // discipline-allow: test-fixed-sleep Bounded polling for in-process continuation arming; no child process.
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(gate.isWaiting() == true)

        await legacy.chooseScope(.project("synthetic-project"))
        #expect(legacy.page?.items.map(\.memoryId) == ["proj-mem-1"])
        #expect(batch.selecting == false)
        #expect(batch.selectedCount == 0)

        // Release the older user-scope response AFTER the scope change; it must be dropped.
        gate.release(GoatCoreLegacyMemoryPage(items: [staleUserItem], projectionWatermark: 1, nextCursor: nil))
        await slowUserLoad.value

        #expect(legacy.page?.items.map(\.memoryId) == ["proj-mem-1"])
    }

    /// P1-D: SettingsMemoryRouteScreen.tsx:260-271,599-607 clears page, detail, and history
    /// when read permission is revoked while write/admin remain, and gates rendering on read.
    @Test func revokingReadAccessClearsPageDetailHistoryAndGatesRendering() async throws {
        let client = ControlledMemoryTestClient(legacyMemoryFixture: .resolutionHistory)
        client.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true,
            permissions: ["memory:read", "memory:write", "settings:write"],
            proxiedByHub: false,
            isGoat2Pen: false
        )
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

        let legacy = try #require(route.legacy)
        let detailBeforeRevoke = try #require(legacy.detail)
        #expect(legacy.showsBrowser == true)
        #expect(legacy.page != nil)
        #expect(detailBeforeRevoke.item != nil)
        #expect(detailBeforeRevoke.history != nil)

        // Revoke read permission while keeping write + admin.
        client.emitAccess(
            GoatCoreLegacyMemoryAccessSnapshot(
                authenticated: true,
                permissions: ["memory:write", "settings:write"],
                proxiedByHub: false,
                isGoat2Pen: false
            ),
            for: legacyEnvID
        )
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while legacy.permissions.canRead && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounded polling of an in-process access stream; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }

        #expect(route.state == .legacyConnected)
        #expect(legacy.permissions.canRead == false)
        #expect(legacy.showsBrowser == false)
        #expect(legacy.page == nil)
        #expect(legacy.detail == nil)
        #expect(legacy.selectedMemoryID == nil)
        #expect(detailBeforeRevoke.item == nil)
        #expect(detailBeforeRevoke.history == nil)
    }

    /// P1-C: Legacy status, deep links, and live permission updates must not stall
    /// on a conversation-settings stream that never emits or a slow legacy load.
    @Test func silentLegacyConversationSettingsStreamDoesNotStallLoadDeepLinksOrPermissions() async throws {
        let client = ControlledMemoryTestClient()
        client.silentLegacyConversationSettingsStream = true
        client.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true,
            permissions: ["memory:read", "memory:write", "settings:write"],
            proxiedByHub: false,
            isGoat2Pen: false
        )
        let route = SettingsMemoryRouteViewModel(
            params: [
                "environmentId": legacyEnvID,
                "memorySpaceId": spaceID,
                "memoryId": memoryID,
            ],
            machines: [legacyMachine],
            client: client
        )
        defer { route.stop() }

        var finished = false
        let loadTask = Task { @MainActor in
            await route.load()
            finished = true
        }
        let deadline = ContinuousClock.now.advanced(by: .milliseconds(500))
        while !finished && ContinuousClock.now < deadline {
            // discipline-allow: test-fixed-sleep Bounds in-process hang check on a silent settings stream; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        let completed = finished
        loadTask.cancel()

        #expect(completed, "Legacy route load() must not stall when conversation settings never emit")
        #expect(route.state == .legacyConnected)
        #expect(route.legacy?.status != nil)
        #expect(route.legacy?.detail?.memoryID == memoryID)
        #expect(route.legacy?.detail?.item?.payload?.text == "Synthetic memory body")

        // Even while a legacy status load is in flight, permission updates on the access stream are consumed immediately.
        final class StatusGate: @unchecked Sendable {
            private let lock = NSLock()
            var continuation: CheckedContinuation<GoatCoreLegacyMemorySyncStatus, any Error>?
            var waiting = false

            func suspend(_ cont: CheckedContinuation<GoatCoreLegacyMemorySyncStatus, any Error>) {
                lock.withLock {
                    continuation = cont
                    waiting = true
                }
            }

            func isWaiting() -> Bool { lock.withLock { waiting } }

            func cancel() {
                let cont = lock.withLock { () -> CheckedContinuation<GoatCoreLegacyMemorySyncStatus, any Error>? in
                    let current = continuation
                    continuation = nil
                    return current
                }
                cont?.resume(throwing: CancellationError())
            }
        }

        let slowClient = ControlledMemoryTestClient()
        slowClient.silentLegacyConversationSettingsStream = true
        slowClient.accessSnapshotOverride[legacyEnvID] = GoatCoreLegacyMemoryAccessSnapshot(
            authenticated: true,
            permissions: ["memory:read", "memory:write", "settings:write"],
            proxiedByHub: false,
            isGoat2Pen: false
        )
        let statusGate = StatusGate()
        slowClient.syncStatusHandler = { _, _ in
            try await withCheckedThrowingContinuation { cont in
                statusGate.suspend(cont)
            }
        }

        let slowRoute = SettingsMemoryRouteViewModel(
            params: ["environmentId": legacyEnvID],
            machines: [legacyMachine],
            client: slowClient
        )
        let slowLoadTask = Task { @MainActor in
            await slowRoute.load()
        }
        defer {
            statusGate.cancel()
            slowLoadTask.cancel()
            slowRoute.stop()
        }

        let waitStatus = ContinuousClock.now.advanced(by: .seconds(2))
        while !statusGate.isWaiting() && ContinuousClock.now < waitStatus {
            // discipline-allow: test-fixed-sleep Bounded polling for in-process status RPC suspension; no child process.
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(statusGate.isWaiting() == true)

        slowClient.emitAccess(
            GoatCoreLegacyMemoryAccessSnapshot(
                authenticated: true,
                permissions: [],
                proxiedByHub: false,
                isGoat2Pen: false
            ),
            for: legacyEnvID
        )
        let revokeDeadline = ContinuousClock.now.advanced(by: .milliseconds(500))
        while slowRoute.state != .noPermission && ContinuousClock.now < revokeDeadline {
            // discipline-allow: test-fixed-sleep Bounded polling of an in-process access stream; no child process.
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(slowRoute.state == .noPermission)
        #expect(slowRoute.legacy == nil)
    }
}
