import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S8cPass11ParityTests: XCTestCase {
    private func extractThreadChromeDestinations(from value: Any, depth: Int = 0) -> ThreadChromeDestinations? {
        guard depth < 12 else { return nil }
        if let destinations = value as? ThreadChromeDestinations {
            return destinations
        }
        let mirror = Mirror(reflecting: value)
        for child in mirror.children {
            if let found = extractThreadChromeDestinations(from: child.value, depth: depth + 1) {
                return found
            }
        }
        return nil
    }

    /// P11N-01: After `GoatAppDestinations.register`, existing threads must keep `workspace.threadChromeDestinations(for:)`
    /// (Git pull, Git quick action, View PR, and iPad Files inspector).
    func testP11N01ExistingThreadKeepsWorkspaceThreadChromeDestinations() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        navigator.usesColumns = true
        let suite = "S8cPass11ParityTests.p11n01.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .preview,
            navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        workspace.inspectorViewportWidth = 1024
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        _ = navigator.selectDetail(.thread(.existing(ref)))

        let expected = workspace.threadChromeDestinations(for: ref)
        XCTAssertNotNil(expected.pullBranch)
        XCTAssertNotNil(expected.runGitAction)
        XCTAssertNotNil(expected.openChangeRequestInProject)
        XCTAssertNotNil(expected.openFiles)

        let built = try XCTUnwrap(navigator.registry.view(for: .thread(.existing(ref))))
        let actual = try XCTUnwrap(extractThreadChromeDestinations(from: built))
        XCTAssertNotNil(actual.pullBranch, "P11N-01: existing thread must offer Git pull")
        XCTAssertNotNil(actual.runGitAction, "P11N-01: existing thread must offer Git quick action")
        XCTAssertNotNil(actual.openChangeRequestInProject, "P11N-01: existing thread must offer View PR")
        XCTAssertEqual(actual.available, expected.available)

        actual.perform(.openFiles)
        XCTAssertTrue(workspace.isFilesInspectorPresented, "P11N-01: Files must open the iPad inspector when supported")
        XCTAssertEqual(navigator.path, [.thread(.existing(ref))], "P11N-01: Files must not push .threadFiles when inspector is supported")
    }

    /// P11N-03: Threads empty-state `newThread` and thread chrome `startNewTask` must call `workspace.startNewTask()`
    /// gated on `workspace.canStartNewTask`, honoring `.newTaskProject` and iPad `selectDetail`.
    func testP11N03ThreadsAndThreadChromeStartNewTaskUseWorkspaceStartNewTask() throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        navigator.usesColumns = true
        let suite = "S8cPass11ParityTests.p11n03.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .preview,
            navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        // Register `.thread` (including drafts) without `.newTaskProject` and with `newTaskDestination == nil`:
        // `canStartNewTask` is false, so neither entry point may be offered.
        navigator.registry.register(.thread) { _ in Text("thread") }
        XCTAssertFalse(workspace.canStartNewTask)
        XCTAssertNil(
            ThreadsTabDestinations.workspaceDefaults(workspace).newThread,
            "P11N-03: Threads empty-state newThread must be gated on workspace.canStartNewTask"
        )
        XCTAssertNil(
            workspace.threadChromeDestinations(for: ref).startNewTask,
            "P11N-03: Thread chrome startNewTask must be gated on workspace.canStartNewTask"
        )

        // Now register `.newTaskProject` and configure `newTaskDestination` to pick `.newTaskProject`.
        navigator.registry.register(.newTaskProject) { _ in Text("choose project") }
        workspace.newTaskDestination = { .newTaskProject(defaultMachine: true) }
        XCTAssertTrue(workspace.canStartNewTask)

        try XCTUnwrap(ThreadsTabDestinations.workspaceDefaults(workspace).newThread)()
        XCTAssertEqual(
            navigator.path.last,
            .newTaskProject(defaultMachine: true),
            "P11N-03: Threads empty-state newThread must open .newTaskProject when newTaskDestination returns it"
        )

        _ = navigator.selectDetail(.thread(.existing(ref)))
        workspace.threadChromeDestinations(for: ref).perform(.startNewTask)
        XCTAssertEqual(
            navigator.path.last,
            .newTaskProject(defaultMachine: true),
            "P11N-03: Thread chrome startNewTask must open .newTaskProject when newTaskDestination returns it"
        )

        // On iPad, when `newTaskDestination` returns a draft, empty-state newThread must use `selectDetail`
        // (replacing the existing thread detail instead of stacking on top of it).
        let targetDraft = GoatRoute.thread(.draft(GoatThreadDraft(requestId: "p11n03", environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: true)))
        workspace.newTaskDestination = { targetDraft }
        _ = navigator.selectDetail(.thread(.existing(ref)))
        try XCTUnwrap(ThreadsTabDestinations.workspaceDefaults(workspace).newThread)()
        XCTAssertEqual(
            navigator.path,
            [targetDraft],
            "P11N-03: Threads empty-state newThread must use workspace.startNewTask() (selectDetail on iPad)"
        )
    }

    private func makeCutoverGate(unlocked: Bool) -> BootstrapCutoverGate {
        let provider = FakeProtectedDataProvider(available: unlocked)
        let protectedData = ProtectedDataGate(provider: provider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: protectedData
        )
        return BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: protectedData)
        )
    }

    /// P11N-02: `CutoverGatedGoatCoreClient` must forward `GoatCoreNewTaskClient`, `projectsManagerClient`,
    /// and `GoatCoreNewTaskFleetClient` through its cutover gate.
    func testP11N02CutoverGatedClientForwardsNewTaskProjectsAndFleetCalls() async throws {
        let preview = PreviewGoatCoreClient()
        let openClient = CutoverGatedGoatCoreClient(underlying: preview, cutoverGate: makeCutoverGate(unlocked: true))

        let context = try await openClient.loadNewTaskContext()
        XCTAssertFalse(context.projects.isEmpty, "P11N-02: open gate must forward loadNewTaskContext")
        XCTAssertEqual(preview.newTaskContextLoadCount, 1)

        let scratch = try await openClient.openScratchLocation(environmentId: "mac-studio")
        XCTAssertEqual(scratch.environmentId, "mac-studio")

        let branches = try await openClient.loadNewTaskBranches(
            environmentId: "mac-studio",
            cwd: "/Users/jun/Developer/goat",
            query: "",
            refKind: .local,
            cursor: nil,
            refresh: false
        )
        XCTAssertFalse(branches.refs.isEmpty, "P11N-02: open gate must forward loadNewTaskBranches")

        let switched = try await openClient.switchNewTaskBranch(
            environmentId: "mac-studio",
            cwd: "/Users/jun/Developer/goat",
            refName: "goat2"
        )
        XCTAssertEqual(switched, "goat2")
        XCTAssertEqual(preview.switchedNewTaskBranches, ["goat2"])

        let request = NewTaskEnqueueRequest(
            threadId: "thr-p11n02",
            commandId: "cmd-p11n02",
            messageId: "msg-p11n02",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            environmentId: "mac-studio",
            projectId: "proj-goat",
            cwd: "/Users/jun/Developer/goat",
            workspace: NewTaskWorkspaceSelection(),
            currentCheckoutBranch: "goat2",
            configuration: ComposerConfiguration(),
            text: "Hello from cutover gated client",
            attachments: []
        )
        let enqueued = try await openClient.enqueueNewThread(request)
        XCTAssertEqual(enqueued.threadId, "thr-p11n02")
        let status = try await openClient.newThreadEnqueueStatus(messageId: "msg-p11n02")
        XCTAssertEqual(status, enqueued)

        let projectsClient = try XCTUnwrap(
            openClient.projectsManagerClient,
            "P11N-02: CutoverGatedGoatCoreClient must forward projectsManagerClient"
        )
        let envs = try await projectsClient.loadEnvironments()
        XCTAssertFalse(envs.isEmpty)

        let fleet = try XCTUnwrap(
            (openClient as any GoatCoreClientProtocol) as? any GoatCoreNewTaskFleetClient,
            "P11N-02: CutoverGatedGoatCoreClient must conform to GoatCoreNewTaskFleetClient"
        )
        let target = try XCTUnwrap(fleet.fleetTarget(environmentId: "cc-linux-01"))
        XCTAssertEqual(target.transportEnvironmentId, "mac-studio")
        let attachment = ComposerAttachmentItem(
            id: "att-p11n02",
            fileName: "note.txt",
            mimeType: "text/plain",
            sizeLabel: "4 B",
            localURI: "/tmp/note.txt"
        )
        let uploaded = try await fleet.uploadDraftAttachment(
            transportEnvironmentId: target.transportEnvironmentId,
            attachment: attachment,
            progress: { _ in }
        )
        XCTAssertEqual(uploaded.transportEnvironmentId, "mac-studio")
        let fleetStart = NewTaskFleetStartRequest(
            threadId: "thr-fleet-p11n02",
            commandId: "cmd-fleet-p11n02",
            messageId: "msg-fleet-p11n02",
            createdAt: Date(timeIntervalSince1970: 1_700_000_000),
            environmentId: target.environmentId,
            transportEnvironmentId: target.transportEnvironmentId,
            machineLabel: target.machineLabel,
            projectId: "proj-fleet",
            cwd: "/srv/fleet",
            workspace: NewTaskWorkspaceSelection(),
            configuration: ComposerConfiguration(),
            text: "Hello fleet",
            uploadedAttachments: [uploaded]
        )
        let fleetRef = try await fleet.startFleetThread(fleetStart)
        XCTAssertEqual(fleetRef.environmentId, "mac-studio")

        // Locked cutover gate must block new-task, projects, and fleet calls before touching preview.
        let lockedPreview = PreviewGoatCoreClient()
        let lockedClient = CutoverGatedGoatCoreClient(underlying: lockedPreview, cutoverGate: makeCutoverGate(unlocked: false))
        do {
            _ = try await lockedClient.loadNewTaskContext()
            XCTFail("P11N-02: locked cutover gate must block loadNewTaskContext")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"))
        }
        XCTAssertEqual(lockedPreview.newTaskContextLoadCount, 0)
        if let lockedProjects = lockedClient.projectsManagerClient {
            do {
                _ = try await lockedProjects.loadEnvironments()
                XCTFail("P11N-02: locked cutover gate must block projectsManagerClient calls")
            } catch {
                XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"))
            }
        }
        if let lockedFleet = (lockedClient as any GoatCoreClientProtocol) as? any GoatCoreNewTaskFleetClient {
            do {
                _ = try await lockedFleet.startFleetThread(fleetStart)
                XCTFail("P11N-02: locked cutover gate must block startFleetThread")
            } catch {
                XCTAssertTrue(error.localizedDescription.contains("Unlock your iPhone"))
            }
        }
    }

    /// P11N-04: Draft header Files button opens `.newTaskFiles` when the draft has a non-empty `cwd`,
    /// and tapping an attachment chip's body opens `.newTaskAttachment(attachmentId:)`.
    func testP11N04DraftFilesButtonAndAttachmentChipOpenRoutes() async {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-p11n04-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = NewTaskDraftStore(fileURL: dir.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let client = PreviewGoatCoreClient()
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()

        let draftId = flow.activate(
            GoatThreadDraft(requestId: "p11n04", environmentId: "mac-studio", projectId: "proj-goat")
        )
        let vm = NewTaskDraftViewModel(draftId: draftId, flow: flow, onOpenThread: { _ in })
        XCTAssertEqual(vm.workspaceCwd, "/Users/jun/Developer/goat")
        XCTAssertTrue(vm.canOpenFiles, "P11N-04: draft with non-empty cwd must offer Files")

        var navigated: [GoatRoute] = []
        let screen = NewTaskDraftScreen(viewModel: vm) { navigated.append($0) }
        screen.openFiles()
        XCTAssertEqual(navigated, [.newTaskFiles], "P11N-04: Files button must open .newTaskFiles")

        // Attachment chip body tap opens `.newTaskAttachment(attachmentId:)`.
        let item = ComposerAttachmentItem(
            id: "att-p11n04",
            fileName: "spec.md",
            mimeType: "text/markdown",
            sizeLabel: "2 KB",
            localURI: "/tmp/spec.md"
        )
        vm.addAttachment(item)
        let chipPresentation = NewTaskDraftPresentation.attachmentChip(
            NewTaskDraftAttachment(item: item, uploadState: .idle)
        )
        XCTAssertEqual(chipPresentation.openAccessibilityLabel, "Open spec.md")

        var openedAttachments: [String] = []
        _ = NewTaskDraftAttachmentChips(
            attachments: vm.draftAttachments,
            isLocked: false,
            onOpen: { openedAttachments.append($0) },
            onRetry: { _ in },
            onRemove: { _ in }
        )
        let composer = NewTaskDraftComposer(viewModel: vm) { navigated.append($0) }
        composer.openAttachment(id: item.id)
        XCTAssertEqual(
            navigated.last,
            .newTaskAttachment(attachmentId: "att-p11n04"),
            "P11N-04: attachment chip tap must open .newTaskAttachment(attachmentId:)"
        )
        XCTAssertTrue(openedAttachments.isEmpty)

        // Empty cwd hides Files and refuses openFiles().
        var emptyCwdContext = client.newTaskContext
        emptyCwdContext.projects[0].workspaceRoot = "   "
        client.newTaskContext = emptyCwdContext
        await flow.refreshContext()
        XCTAssertNil(vm.workspaceCwd)
        XCTAssertFalse(vm.canOpenFiles)
        let beforeCount = navigated.count
        screen.openFiles()
        XCTAssertEqual(navigated.count, beforeCount)
    }

    /// P11N-05: Toggling "Start from remote" on `NewTaskBranchListModel` must trigger `@Observable` invalidation
    /// so SwiftUI's `Toggle` updates instead of snapping back.
    func testP11N05StartFromOriginNotifiesObservationTracking() async {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-p11n05-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = NewTaskDraftStore(fileURL: dir.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: PreviewGoatCoreClient(), store: store)
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "p11n05", environmentId: "mac-studio", projectId: "proj-goat"))
        flow.store.update(draftId) { $0.workspace.mode = .worktree }
        let model = NewTaskBranchListModel(flow: flow, draftId: draftId, debounceScheduler: { _, work in work() })

        XCTAssertFalse(model.startFromOrigin)
        let changed = Pass11ObservationFlag()
        withObservationTracking {
            _ = model.startFromOrigin
        } onChange: {
            changed.mark()
        }
        model.setStartFromOrigin(true)
        XCTAssertTrue(model.startFromOrigin)
        XCTAssertTrue(changed.value, "P11N-05: toggling Start from remote must fire @Observable change tracking")
    }
}

private final class Pass11ObservationFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false
    var value: Bool { lock.withLock { flag } }
    func mark() { lock.withLock { flag = true } }
}
