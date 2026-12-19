import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S8cPass11ParityMoreTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8c-pass11-more-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeStore(_ name: String = "drafts.json") -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: directory.appendingPathComponent(name), scheduler: { _, work in work() })
    }

    /// P11N-13: `NewTaskDraftScreen` waits while initial `loadContext()` is in flight instead of flashing
    /// `noModelStateView`, and Preview enables `supportsAttachmentImport`.
    func testP11N13InitialContextWaitAndPreviewAttachmentImport() async {
        let client = PreviewGoatCoreClient()
        XCTAssertTrue(
            client.newTaskContext.supportsAttachmentImport,
            "P11N-13: PreviewNewTaskBacking.sampleContext must enable supportsAttachmentImport"
        )

        let gate = AsyncLoadGate()
        client.setProjectsManagerClient(SuspendingProjectsManagerClient(gate: gate))
        let flow = NewTaskFlowStore(client: client, store: makeStore("p11n13.json"))
        let draftId = flow.activate(
            GoatThreadDraft(requestId: "p11n13", environmentId: "mac-studio", projectId: "proj-goat")
        )
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in })

        let loadTask = Task { await flow.loadContext() }
        await gate.waitUntilEntered()

        XCTAssertNil(flow.context)
        XCTAssertTrue(flow.isLoadingContext)
        XCTAssertTrue(
            vm.isWaitingForInitialContext,
            "P11N-13: draft must wait while flow.context == nil && flow.isLoadingContext instead of flashing noModelStateView"
        )

        gate.release()
        await loadTask.value

        XCTAssertNotNil(flow.context)
        XCTAssertFalse(vm.isWaitingForInitialContext)
        XCTAssertTrue(vm.supportsAttachmentImport)
    }

    /// P11N-14: `retry(attachmentId:)` must check `canOperate` on the relaying host before restarting upload
    /// (RN `composer-attachment-uploads.ts:72-76`).
    func testP11N14RetryFleetUploadRefusesWhenRelayingHostLacksCanOperate() async {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects.append(
            NewTaskProjectOption(
                id: "proj-fleet",
                environmentId: "cc-linux-01",
                title: "fleet-app",
                workspaceRoot: "/srv/fleet-app",
                repositoryIdentity: "goat-si/fleet-app"
            )
        )
        client.newTaskContext = ctx
        client.fleetUploadHandler = { _, _, _ in
            throw GoatCoreError.rpcFailure(message: "Upload failed")
        }

        let flow = NewTaskFlowStore(client: client, store: makeStore("p11n14.json"))
        await flow.loadContext()
        let draftId = flow.activate(
            GoatThreadDraft(requestId: "p11n14", environmentId: "cc-linux-01", projectId: "proj-fleet")
        )
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in })
        let attachment = ComposerAttachmentItem(
            id: "att-p11n14",
            fileName: "log.txt",
            mimeType: "text/plain",
            sizeLabel: "1 KB",
            localURI: "/tmp/log.txt"
        )
        vm.addAttachment(attachment)
        await waitUntilPolled("initial upload failure") {
            if case .failed = vm.uploadState(for: "att-p11n14") { return true }
            return false
        }
        let uploadsBeforeRetry = client.recordedFleetUploadRequests.count
        XCTAssertEqual(uploadsBeforeRetry, 1)

        // Revoke canOperate on the relaying paired host ("mac-studio").
        var updated = client.newTaskContext
        for idx in updated.environments.indices where updated.environments[idx].id == "mac-studio" {
            updated.environments[idx].canOperate = false
        }
        client.newTaskContext = updated
        await flow.refreshContext()
        XCTAssertFalse(vm.canOperate)

        vm.retry(attachmentId: "att-p11n14")
        await Task.yield()
        if case .uploading = vm.uploadState(for: "att-p11n14") {
            XCTFail("P11N-14: retry must not restart upload when relaying host lacks canOperate")
        }
        XCTAssertEqual(
            client.recordedFleetUploadRequests.count,
            uploadsBeforeRetry,
            "P11N-14: retry must not call uploadDraftAttachment when relaying host lacks canOperate"
        )
    }

    /// P11N-11: Starting a scratch ("No project") thread must not overwrite `lastThreadProject`, and starting
    /// a thread on project B after previously viewing project A must make project B the next destination.
    func testP11N11LastThreadProjectIgnoresScratchAndUpdatesPreferencesOnNewThreadStart() async {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
        let suite = "S8cPass11ParityMoreTests.p11n11.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .preview,
            navigator: navigator,
            fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()

        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        preferences.update {
            $0.lastThreadProject = SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-goat")
            $0.useLastProjectForNewThreads = true
        }
        let store = makeStore("p11n11.json")
        let flow = NewTaskDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            store: store,
            preferences: preferences,
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()

        // Part 1: Starting a scratch ("No project") thread must NOT overwrite lastThreadProject.
        let scratchDraftId = flow.activate(
            GoatThreadDraft(requestId: "scratch-1", environmentId: "mac-studio", projectId: newTaskNoProjectStartLocationID)
        )
        let scratchVM = NewTaskDraftViewModel(draftId: scratchDraftId, flow: flow, onOpenThread: { _ in })
        scratchVM.text = "Quick scratch note"
        let scratchRef = await scratchVM.send()
        XCTAssertNotNil(scratchRef)
        XCTAssertNil(
            flow.store.lastThreadProject,
            "P11N-11: starting a scratch thread must not record a scratch project as lastThreadProject"
        )
        XCTAssertEqual(
            preferences.document.lastThreadProject,
            SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-goat")
        )

        // Part 2: Starting a non-scratch thread on proj-kim-wiki after previously viewing proj-goat
        // must make NewTaskDestinations.destination pick proj-kim-wiki.
        let projectBDraftId = flow.activate(
            GoatThreadDraft(requestId: "proj-b", environmentId: "mac-studio", projectId: "proj-kim-wiki")
        )
        let projectBVM = NewTaskDraftViewModel(draftId: projectBDraftId, flow: flow, onOpenThread: { _ in })
        projectBVM.text = "Start on project B"
        let projectBRef = await projectBVM.send()
        XCTAssertNotNil(projectBRef)

        let nextRoute = NewTaskDestinations.destination(
            workspace: workspace,
            flow: flow,
            preferences: preferences,
            listPreferences: ThreadListPreferencesStore(defaults: defaults)
        )
        guard case .thread(.draft(let nextDraft)) = nextRoute else {
            return XCTFail("Expected a draft route, got \(nextRoute)")
        }
        XCTAssertEqual(
            nextDraft.projectId,
            "proj-kim-wiki",
            "P11N-11: newly started project B must win over stale preferences lastThreadProject (project A)"
        )
    }

    /// P11N-08: `canStartNewTask` requires both `.thread(.draft)` drawable and `.newTaskProject` registered when
    /// `newTaskDestination != nil`, and `NewTaskDestinations.destination` resolves `listPreferences.projectKey`
    /// into `filteredScope`.
    func testP11N08CanStartNewTaskGatingAndFilteredProjectScope() async {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
        let suite = "S8cPass11ParityMoreTests.p11n08.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .preview,
            navigator: navigator,
            fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()

        // Case 1: Only `.thread(.existing)` is registered and `newTaskDestination != nil` -> must be false.
        workspace.newTaskDestination = { .newTaskProject(defaultMachine: true) }
        XCTAssertTrue(navigator.canOpen(.thread)) // WorkspaceRouteRegistrations registered partial `.thread` for `.existing`
        XCTAssertFalse(
            workspace.canStartNewTask,
            "P11N-08: canStartNewTask must be false when only .thread(.existing) is drawable or .newTaskProject is unregistered"
        )

        // Case 2: `.thread(.draft)` is drawable, but `.newTaskProject` is still unregistered -> must be false.
        navigator.registry.register(.thread) { _ in EmptyView() }
        XCTAssertFalse(
            workspace.canStartNewTask,
            "P11N-08: canStartNewTask must be false when .newTaskProject is unregistered"
        )

        // Case 3: Both `.thread(.draft)` and `.newTaskProject` registered -> true.
        navigator.registry.register(.newTaskProject) { _ in EmptyView() }
        XCTAssertTrue(workspace.canStartNewTask)

        // Case 4: `listPreferences.projectKey` resolves into `filteredScope` (winning over `lastThreadProject`).
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        preferences.update {
            $0.lastThreadProject = SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-goat")
            $0.useLastProjectForNewThreads = true
        }
        let listPrefs = ThreadListPreferencesStore(defaults: defaults)
        listPrefs.projectKey = "mac-studio:proj-kim-wiki"
        let flow = NewTaskDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            store: makeStore("p11n08.json"),
            preferences: preferences,
            listPreferences: { listPrefs }
        )
        await flow.loadContext()

        let route = NewTaskDestinations.destination(
            workspace: workspace,
            flow: flow,
            preferences: preferences,
            listPreferences: listPrefs
        )
        guard case .thread(.draft(let draft)) = route else {
            return XCTFail("Expected draft route, got \(route)")
        }
        XCTAssertEqual(
            draft.projectId,
            "proj-kim-wiki",
            "P11N-08: active Threads project filter must resolve into filteredScope"
        )
    }

    /// P11N-07: Fleet rows show `"via <host>"` and disable unselectable offline/switched-off/update-needed machines;
    /// paired offline rows offer reconnect; switching to a machine without a matching project redirects to
    /// `.newTaskProject` instead of clearing `projectId` to `nil`.
    func testP11N07EnvironmentPickerFleetRowsReconnectAndNoMatchRedirect() async {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects.append(
            NewTaskProjectOption(
                id: "proj-goat-fleet",
                environmentId: "cc-linux-01",
                title: "goat",
                workspaceRoot: "/srv/goat",
                repositoryIdentity: "goat-si/goat"
            )
        )
        client.newTaskContext = ctx

        let flow = NewTaskFlowStore(client: client, store: makeStore("p11n07.json"))
        var openedRoutes: [GoatRoute] = []
        flow.openRoute = { openedRoutes.append($0) }
        await flow.loadContext()

        let draftId = flow.activate(
            GoatThreadDraft(requestId: "p11n07", environmentId: "mac-studio", projectId: "proj-goat")
        )

        // Fleet machine `cc-linux-01` is offline and relayed via `mac-studio`.
        let rows = NewTaskEnvironmentPickerModel.buildRows(
            context: flow.context,
            activeRecord: flow.activeRecord,
            switchingToEnvironmentId: nil,
            fleetClient: client
        )
        guard let fleetRow = rows.first(where: { $0.id == "cc-linux-01" }) else {
            return XCTFail("Expected fleet row cc-linux-01")
        }
        XCTAssertTrue(fleetRow.isFleet)
        XCTAssertEqual(fleetRow.statusLabel, "Offline · via mac-studio")
        XCTAssertTrue(fleetRow.isDisabled, "P11N-07: offline fleet row must be disabled")
        XCTAssertFalse(fleetRow.canReconnect, "P11N-07: fleet row does not offer paired Reconnect now")

        // When the fleet machine comes online, it becomes selectable and keeps "via mac-studio".
        var onlineCtx = client.newTaskContext
        for i in onlineCtx.environments.indices where onlineCtx.environments[i].id == "cc-linux-01" {
            onlineCtx.environments[i].phase = .connected
            onlineCtx.environments[i].canOperate = true
        }
        // Also make paired `macbookpro2` offline to verify paired `canReconnect == true`.
        for i in onlineCtx.environments.indices where onlineCtx.environments[i].id == "macbookpro2" {
            onlineCtx.environments[i].phase = .offline
        }
        client.newTaskContext = onlineCtx
        await flow.refreshContext()

        let updatedRows = NewTaskEnvironmentPickerModel.buildRows(
            context: flow.context,
            activeRecord: flow.activeRecord,
            switchingToEnvironmentId: nil,
            fleetClient: client
        )
        let onlineFleet = updatedRows.first(where: { $0.id == "cc-linux-01" })
        XCTAssertEqual(onlineFleet?.statusLabel, "Online · via mac-studio")
        XCTAssertEqual(onlineFleet?.isDisabled, false)

        let offlinePaired = updatedRows.first(where: { $0.id == "macbookpro2" })
        XCTAssertEqual(offlinePaired?.isFleet, false)
        XCTAssertEqual(offlinePaired?.canReconnect, true)

        // Switching to a target machine with no matching project must NOT set `projectId = nil`,
        // and must redirect to `.newTaskProject(defaultMachine: false)`.
        var noProjectCtx = client.newTaskContext
        noProjectCtx.projects.removeAll { $0.environmentId == "macbookpro2" }
        client.newTaskContext = noProjectCtx
        await flow.refreshContext()

        let switched = await flow.selectEnvironment(environmentId: "macbookpro2", draftId: draftId)
        XCTAssertFalse(switched, "P11N-07: switching to a machine without a matching project must not return switched")
        XCTAssertEqual(
            flow.store.record(draftId)?.projectId,
            "proj-goat",
            "P11N-07: draft projectId must not be cleared to nil when target machine has no match"
        )
        XCTAssertEqual(openedRoutes.last, .newTaskProject(defaultMachine: false))
    }
}

private final class AsyncLoadGate: @unchecked Sendable {
    private let lock = NSLock()
    private var entered = false
    private var released = false
    private var enterWaiter: CheckedContinuation<Void, Never>?
    private var releaseWaiter: CheckedContinuation<Void, Never>?

    func enterAndWait() async {
        let enterContinuation = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            entered = true
            let w = enterWaiter
            enterWaiter = nil
            return w
        }
        enterContinuation?.resume()
        await withCheckedContinuation { continuation in
            let alreadyReleased = lock.withLock { () -> Bool in
                if released { return true }
                releaseWaiter = continuation
                return false
            }
            if alreadyReleased { continuation.resume() }
        }
    }

    func waitUntilEntered() async {
        await withCheckedContinuation { continuation in
            let alreadyEntered = lock.withLock { () -> Bool in
                if entered { return true }
                enterWaiter = continuation
                return false
            }
            if alreadyEntered { continuation.resume() }
        }
    }

    func release() {
        let waiter = lock.withLock { () -> CheckedContinuation<Void, Never>? in
            released = true
            let w = releaseWaiter
            releaseWaiter = nil
            return w
        }
        waiter?.resume()
    }
}

private final class SuspendingProjectsManagerClient: ProjectsManagerClient, Sendable {
    private let inner = PreviewProjectsManagerClient(projects: [], environments: [])
    private let gate: AsyncLoadGate

    init(gate: AsyncLoadGate) {
        self.gate = gate
    }

    func loadProjects() async throws -> [ManagedProjectGroup] {
        await gate.enterAndWait()
        return []
    }

    func loadEnvironments() async throws -> [AddProjectEnvironment] { try await inner.loadEnvironments() }
    func setPinned(groupID: String, pinned: Bool) async throws { try await inner.setPinned(groupID: groupID, pinned: pinned) }
    func setArchived(groupID: String, archived: Bool) async throws { try await inner.setArchived(groupID: groupID, archived: archived) }
    func rename(groupID: String, title: String) async throws { try await inner.rename(groupID: groupID, title: title) }
    func remove(groupID: String) async throws { try await inner.remove(groupID: groupID) }
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws { try await inner.removeMembers(groupID: groupID, members: members) }
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws { try await inner.setThreadEnvMode(groupID: groupID, mode: mode) }
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws { try await inner.setSubmoduleMode(groupID: groupID, mode: mode) }
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup { try await inner.addLocalProject(environmentID: environmentID, path: path) }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation { try await inner.createNewProject(environmentID: environmentID, name: name) }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws { try await inner.publishRepository(environmentID: environmentID, cwd: cwd, providerID: providerID, repository: repository) }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? { await inner.waitForProject(environmentID: environmentID, projectID: projectID, timeoutMs: timeoutMs) }
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String { try await inner.startProjectClone(environmentID: environmentID, projectID: projectID, title: title, remoteURL: remoteURL, destinationPath: destinationPath) }
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef { try await inner.lookupRepository(environmentID: environmentID, providerID: providerID, query: query) }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup { try await inner.cloneRepository(environmentID: environmentID, remoteURL: remoteURL, destinationPath: destinationPath) }
}
