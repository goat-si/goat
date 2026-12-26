import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S8cNewTaskPickerProjectTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8c-picker-\(UUID().uuidString)", isDirectory: true)

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeFlow(
        _ client: PreviewGoatCoreClient = PreviewGoatCoreClient()
    ) -> (NewTaskFlowStore, PreviewGoatCoreClient) {
        let store = NewTaskDraftStore(
            fileURL: directory.appendingPathComponent("drafts.json"),
            scheduler: { _, work in work() }
        )
        let flow = NewTaskFlowStore(client: client, store: store)
        return (flow, client)
    }

    // MARK: - Project Grouping, Ordering & Worktree Exclusion

    func testProjectPickerGroupsByRepositoryAndOrdersPinnedFirstExcludingManagedWorktrees() {
        let environments = [
            NewTaskEnvironmentOption(id: "mac-studio", label: "mac-studio", kind: .desktop, phase: .connected, isDefault: true),
            NewTaskEnvironmentOption(id: "macbookpro2", label: "macbookpro2", kind: .laptop, phase: .connected),
            NewTaskEnvironmentOption(id: "linux-box", label: "linux-box", kind: .server, phase: .offline),
        ]
        let projects = [
            NewTaskProjectOption(
                id: "p-wiki", environmentId: "mac-studio", title: "kim_wiki",
                workspaceRoot: "/Users/jun/kim_wiki", repositoryIdentity: "jun/kim_wiki", isPinned: false
            ),
            NewTaskProjectOption(
                id: "p-goat-wt", environmentId: "mac-studio", title: "goat-wt",
                workspaceRoot: "/Users/jun/.goat2/worktrees/goat/feature-x", repositoryIdentity: nil
            ),
            NewTaskProjectOption(
                id: "p-goat-studio", environmentId: "mac-studio", title: "goat",
                workspaceRoot: "/Users/jun/Developer/goat", repositoryIdentity: "goat-si/goat", isPinned: false
            ),
            NewTaskProjectOption(
                id: "p-goat-mbp", environmentId: "macbookpro2", title: "goat",
                workspaceRoot: "/Users/jun/src/goat", repositoryIdentity: "GOAT-SI/GOAT", isPinned: true
            ),
            NewTaskProjectOption(
                id: "p-archived", environmentId: "mac-studio", title: "old-repo",
                workspaceRoot: "/Users/jun/old-repo", isArchived: true
            ),
            NewTaskProjectOption(
                id: newTaskNoProjectStartLocationID, environmentId: "mac-studio", title: "No project",
                workspaceRoot: "~", isGitRepository: false, isScratch: true
            ),
            NewTaskProjectOption(
                id: "p-notes-studio", environmentId: "mac-studio", title: "notes",
                workspaceRoot: "/Users/jun/work/notes", repositoryIdentity: nil
            ),
            NewTaskProjectOption(
                id: "p-notes-mbp", environmentId: "macbookpro2", title: "notes",
                workspaceRoot: "/Users/jun/code/notes", repositoryIdentity: nil
            ),
        ]
        let snapshot = NewTaskContextSnapshot(environments: environments, projects: projects)

        let rows = NewTaskProjectPickerModel.buildRows(
            context: snapshot,
            preferredEnvironmentId: "macbookpro2"
        )

        // Managed worktree, archived, and scratch are excluded; goat is pinned (from mbp checkout) so it comes first.
        XCTAssertEqual(rows.map(\.title), ["goat", "kim_wiki", "notes"])
        XCTAssertTrue(rows[0].isPinned)
        XCTAssertEqual(rows[0].selectionTarget.id, "p-goat-mbp", "preferred connected machine wins")
        XCTAssertEqual(rows[0].machines, ["macbookpro2", "mac-studio"])
        XCTAssertEqual(rows[0].subtitle, "macbookpro2, mac-studio")

        XCTAssertEqual(rows[1].subtitle, "mac-studio · ~/kim_wiki")
        XCTAssertEqual(rows[2].machines, ["macbookpro2", "mac-studio"], "unidentified same-folder checkouts on different machines merge")
        XCTAssertEqual(rows[2].subtitle, "macbookpro2, mac-studio")
    }

    func testUnidentifiedAmbiguousFoldersOnSameMachineStaySeparate() {
        let environments = [
            NewTaskEnvironmentOption(id: "mac-studio", label: "mac-studio", phase: .connected),
        ]
        let projects = [
            NewTaskProjectOption(id: "p1", environmentId: "mac-studio", title: "app", workspaceRoot: "/Users/jun/a/app"),
            NewTaskProjectOption(id: "p2", environmentId: "mac-studio", title: "app", workspaceRoot: "/Users/jun/b/app"),
        ]
        let snapshot = NewTaskContextSnapshot(environments: environments, projects: projects)

        let rows = NewTaskProjectPickerModel.buildRows(context: snapshot, preferredEnvironmentId: "mac-studio")
        XCTAssertEqual(rows.count, 2)
        XCTAssertEqual(rows.map(\.subtitle), ["mac-studio · ~/a/app", "mac-studio · ~/b/app"])
    }

    func testSelectionTargetPrefersConnectedOverOfflinePreferredEnvironment() {
        let environments = [
            NewTaskEnvironmentOption(id: "offline-mac", label: "offline-mac", phase: .offline),
            NewTaskEnvironmentOption(id: "online-mac", label: "online-mac", phase: .connected),
        ]
        let projects = [
            NewTaskProjectOption(id: "p-off", environmentId: "offline-mac", title: "goat", workspaceRoot: "/Users/jun/goat", repositoryIdentity: "goat-si/goat"),
            NewTaskProjectOption(id: "p-on", environmentId: "online-mac", title: "goat", workspaceRoot: "/Users/jun/goat", repositoryIdentity: "goat-si/goat"),
        ]
        let snapshot = NewTaskContextSnapshot(environments: environments, projects: projects)
        let rows = NewTaskProjectPickerModel.buildRows(context: snapshot, preferredEnvironmentId: "offline-mac")

        XCTAssertEqual(rows.count, 1)
        XCTAssertEqual(rows[0].selectionTarget.environmentId, "online-mac")
        XCTAssertEqual(rows[0].subtitle, "online-mac, offline-mac")
    }

    func testFourMachineSubtitleUsesPlusMoreSuffix() {
        let environments = (1...4).map {
            NewTaskEnvironmentOption(id: "m\($0)", label: "Machine \($0)", phase: .connected)
        }
        let projects = (1...4).map {
            NewTaskProjectOption(
                id: "p\($0)", environmentId: "m\($0)", title: "mono",
                workspaceRoot: "/Users/jun/mono", repositoryIdentity: "org/mono"
            )
        }
        let snapshot = NewTaskContextSnapshot(environments: environments, projects: projects)
        let rows = NewTaskProjectPickerModel.buildRows(context: snapshot, preferredEnvironmentId: "m1")

        XCTAssertEqual(rows.first?.subtitle, "Machine 1, Machine 2, Machine 3 +1")
    }

    // MARK: - Search Matching

    func testSearchMatchesNameFolderDisplayPathAndMachineCaseInsensitively() {
        let snapshot = PreviewGoatCoreClient().newTaskContext
        let rows = NewTaskProjectPickerModel.buildRows(context: snapshot, preferredEnvironmentId: "mac-studio")

        XCTAssertEqual(NewTaskProjectPickerModel.filterRows(rows, searchText: "   ").count, rows.count)
        XCTAssertEqual(NewTaskProjectPickerModel.filterRows(rows, searchText: "KIM").map(\.title), ["kim_wiki"])
        XCTAssertEqual(NewTaskProjectPickerModel.filterRows(rows, searchText: "~/Developer/goat").map(\.title), ["goat"])
        XCTAssertEqual(NewTaskProjectPickerModel.filterRows(rows, searchText: "/users/jun/src/goat").map(\.title), ["goat"])
        XCTAssertEqual(NewTaskProjectPickerModel.filterRows(rows, searchText: "MACBOOKPRO2").map(\.title), ["goat"])
        XCTAssertTrue(NewTaskProjectPickerModel.filterRows(rows, searchText: "nonexistent-xyz").isEmpty)
    }

    // MARK: - Empty-State Matrix & Add Project Visibility

    func testProjectEmptyStateMatrixMatchesRN() {
        // 1. Loading environments (no snapshot yet)
        let loading = NewTaskProjectPickerModel.buildState(
            context: nil, isLoadingContext: true, contextLoadError: nil,
            activeEnvironmentId: nil, defaultMachine: true, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(loading.emptyState, NewTaskProjectEmptyState(
            title: "Loading environments",
            detail: "Checking saved environments on this device.",
            isLoading: true
        ))
        XCTAssertFalse(loading.showsAddProject)

        // 2. Load error (no snapshot)
        let failed = NewTaskProjectPickerModel.buildState(
            context: nil, isLoadingContext: false, contextLoadError: "Relay unreachable",
            activeEnvironmentId: nil, defaultMachine: false, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(failed.emptyState, NewTaskProjectEmptyState(
            title: "Environment unavailable",
            detail: "Relay unreachable",
            isLoading: false
        ))

        // 3. No saved connections
        let noConnections = NewTaskProjectPickerModel.buildState(
            context: NewTaskContextSnapshot(environments: [], projects: []),
            isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: nil, defaultMachine: false, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(noConnections.emptyState, NewTaskProjectEmptyState(
            title: "Pair your computer",
            detail: "Pair your computer before creating a task.",
            isLoading: false
        ))

        // 4. Connecting environment, no connected one yet
        let connecting = NewTaskProjectPickerModel.buildState(
            context: NewTaskContextSnapshot(
                environments: [NewTaskEnvironmentOption(id: "m1", label: "Mac", phase: .connecting)],
                projects: []
            ),
            isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: nil, defaultMachine: false, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(connecting.emptyState, NewTaskProjectEmptyState(
            title: "Connecting to environment",
            detail: "Loading projects from the saved environment.",
            isLoading: true
        ))

        // 5. Offline environment, no connected one
        let offline = NewTaskProjectPickerModel.buildState(
            context: NewTaskContextSnapshot(
                environments: [NewTaskEnvironmentOption(id: "m1", label: "Mac", phase: .offline)],
                projects: []
            ),
            isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: nil, defaultMachine: false, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(offline.emptyState, NewTaskProjectEmptyState(
            title: "Environment unavailable",
            detail: "The saved environment is offline. Check the URL or start the environment, then retry.",
            isLoading: false
        ))

        // 6. Connected machine with zero projects
        let emptyMachine = NewTaskProjectPickerModel.buildState(
            context: NewTaskContextSnapshot(
                environments: [NewTaskEnvironmentOption(id: "m1", label: "mac-studio", phase: .connected)],
                projects: []
            ),
            isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: nil, defaultMachine: false, searchText: "", hasAddProjectHandler: true
        )
        XCTAssertEqual(emptyMachine.emptyState, NewTaskProjectEmptyState(
            title: "No projects on mac-studio",
            detail: "Start with No project or a folder path, or add a project.",
            isLoading: false
        ))
        XCTAssertTrue(emptyMachine.showsAddProject)

        // 7. No matching projects for search query
        let noSearchMatch = NewTaskProjectPickerModel.buildState(
            context: PreviewGoatCoreClient().newTaskContext,
            isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: "mac-studio", defaultMachine: false, searchText: "zzzzz", hasAddProjectHandler: false
        )
        XCTAssertEqual(noSearchMatch.emptyState, NewTaskProjectEmptyState(
            title: "No matching projects",
            detail: "Try a project name, folder or machine.",
            isLoading: false
        ))
        XCTAssertFalse(noSearchMatch.showsAddProject, "Add new project hidden when onAddProject == nil")
    }

    // MARK: - Folder Path Validation & Start Locations

    func testFolderPathNormalizationAndValidationAlerts() {
        XCTAssertEqual(normalizeNewTaskStartFolderPath(""), .failure(.empty))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("   \n\t "), .failure(.empty))
        XCTAssertEqual(NewTaskFolderPathValidationError.empty.alertTitle, "Enter a folder path")
        XCTAssertEqual(NewTaskFolderPathValidationError.empty.alertMessage, "The folder path cannot be empty.")

        XCTAssertEqual(normalizeNewTaskStartFolderPath("relative/dir"), .failure(.notAbsolute))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("./local"), .failure(.notAbsolute))
        XCTAssertEqual(NewTaskFolderPathValidationError.notAbsolute.alertTitle, "Enter a full folder path")
        XCTAssertEqual(NewTaskFolderPathValidationError.notAbsolute.alertMessage, "Start with /, ~ or a drive letter such as C:\\.")

        XCTAssertEqual(normalizeNewTaskStartFolderPath("  /Users/jun/app/  "), .success("/Users/jun/app"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("/"), .success("/"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("///"), .success("/"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("~"), .success("~"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("~/project/"), .success("~/project"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("C:\\\\\\"), .success("C:\\"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("C:/Users/jun/app/"), .success("C:/Users/jun/app"))
        XCTAssertEqual(normalizeNewTaskStartFolderPath("\\\\server\\share\\dir\\"), .success("\\\\server\\share\\dir"))
    }

    func testStartFromFolderValidatesAndRetargetsOrOpensNewDraft() async {
        let (flow, _) = makeFlow()
        await flow.loadContext()

        // Invalid path raises RN alert and leaves no draft.
        let emptyResult = await flow.startFromFolder(path: "   ", environmentId: "mac-studio")
        XCTAssertEqual(emptyResult, .failed)
        XCTAssertEqual(flow.alert?.title, "Enter a folder path")
        XCTAssertEqual(flow.alert?.message, "The folder path cannot be empty.")

        let relativeResult = await flow.startFromFolder(path: "src/app", environmentId: "mac-studio")
        XCTAssertEqual(relativeResult, .failed)
        XCTAssertEqual(flow.alert?.title, "Enter a full folder path")
        XCTAssertEqual(flow.alert?.message, "Start with /, ~ or a drive letter such as C:\\.")

        // No active draft -> opens a new draft route with folder start location id.
        flow.alert = nil
        let openResult = await flow.startFromFolder(path: "~/project/", environmentId: "mac-studio")
        guard case .opened(.thread(.draft(let created))) = openResult else {
            return XCTFail("expected a new draft route, got \(openResult)")
        }
        XCTAssertEqual(created.environmentId, "mac-studio")
        XCTAssertEqual(created.projectId, "goat2-folder:~/project")
        XCTAssertEqual(created.extras["title"], "project")

        // With an active draft -> retargets it in place keeping text.
        let draftId = NewTaskFlowStore.draftID(for: created)
        flow.store.update(draftId) { $0.text = "keep prompt" }
        let retargetResult = await flow.startFromFolder(path: "/tmp/work", environmentId: "macbookpro2")
        XCTAssertEqual(retargetResult, .retargeted)
        XCTAssertEqual(flow.store.record(draftId)?.environmentId, "macbookpro2")
        XCTAssertEqual(flow.store.record(draftId)?.projectId, "goat2-folder:/tmp/work")
        XCTAssertEqual(flow.store.record(draftId)?.text, "keep prompt")
    }

    func testStartWithoutProjectCallsOpenScratchAndHandlesRetargetVsNewDraft() async {
        let (flow, _) = makeFlow()
        await flow.loadContext()

        let opened = await flow.startWithoutProject(environmentId: "mac-studio")
        guard case .opened(.thread(.draft(let draft))) = opened else {
            return XCTFail("expected opened draft route, got \(opened)")
        }
        XCTAssertEqual(draft.environmentId, "mac-studio")
        XCTAssertEqual(draft.projectId, newTaskNoProjectStartLocationID)

        let draftId = NewTaskFlowStore.draftID(for: draft)
        flow.store.update(draftId) { $0.text = "scratch prompt" }
        let retargeted = await flow.startWithoutProject(environmentId: "macbookpro2")
        XCTAssertEqual(retargeted, .retargeted)
        XCTAssertEqual(flow.store.record(draftId)?.environmentId, "macbookpro2")
        XCTAssertEqual(flow.store.record(draftId)?.projectId, newTaskNoProjectStartLocationID)
        XCTAssertEqual(flow.store.record(draftId)?.text, "scratch prompt")
    }

    // MARK: - Environment Options, Status Labels & Switching

    func testEnvironmentStatusLabelsMatchRN() {
        XCTAssertEqual(NewTaskEnvironmentStatus.online.label, "Online")
        XCTAssertEqual(NewTaskEnvironmentStatus.connecting.label, "Connecting")
        XCTAssertEqual(NewTaskEnvironmentStatus.offline.label, "Offline")
        XCTAssertEqual(NewTaskEnvironmentStatus.switchedOff.label, "Switched off")
        XCTAssertEqual(NewTaskEnvironmentStatus.updateNeeded.label, "Needs a GOAT 2 update")

        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .connected, canOperate: true)),
            .online
        )
        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .connected, canOperate: false)),
            .switchedOff
        )
        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .connecting)),
            .connecting
        )
        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .reconnecting)),
            .connecting
        )
        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .offline)),
            .offline
        )
        XCTAssertEqual(
            NewTaskEnvironmentStatus(environment: NewTaskEnvironmentOption(id: "a", label: "A", phase: .refused)),
            .updateNeeded
        )
    }

    func testEnvironmentOptionsFilterByRepositoryAndScratchDraftAndDisableWhileSwitching() {
        let snapshot = PreviewGoatCoreClient().newTaskContext

        // Project draft for goat-si/goat -> only mac-studio and macbookpro2 host it.
        let projectDraft = NewTaskDraftRecord(
            draftId: "d1", text: "hi", attachments: [],
            environmentId: "mac-studio", projectId: "proj-goat",
            workspace: .init(), configuration: nil, revision: 1, pendingSubmission: nil, updatedAt: Date()
        )
        let projectRows = NewTaskEnvironmentPickerModel.buildRows(
            context: snapshot,
            activeRecord: projectDraft,
            switchingToEnvironmentId: nil
        )
        XCTAssertEqual(projectRows.map(\.id), ["mac-studio", "macbookpro2"])
        XCTAssertEqual(projectRows.map(\.isSelected), [true, false])
        XCTAssertEqual(projectRows.map(\.isDisabled), [false, false])

        // While switching, ALL rows are disabled and the target row shows switching.
        let switchingRows = NewTaskEnvironmentPickerModel.buildRows(
            context: snapshot,
            activeRecord: projectDraft,
            switchingToEnvironmentId: "macbookpro2"
        )
        XCTAssertEqual(switchingRows.map(\.isDisabled), [true, true])
        XCTAssertEqual(switchingRows.map(\.isSwitching), [false, true])

        // Scratch draft -> all connected paired machines (excludes offline cc-linux-01).
        let scratchDraft = NewTaskDraftRecord(
            draftId: "d2", text: "", attachments: [],
            environmentId: "mac-studio", projectId: newTaskNoProjectStartLocationID,
            workspace: .init(), configuration: nil, revision: 1, pendingSubmission: nil, updatedAt: Date()
        )
        let scratchRows = NewTaskEnvironmentPickerModel.buildRows(
            context: snapshot,
            activeRecord: scratchDraft,
            switchingToEnvironmentId: nil
        )
        XCTAssertEqual(scratchRows.map(\.id), ["mac-studio", "macbookpro2"])
    }

    func testSelectEnvironmentKeepsDraftAndMatchesCheckoutByRepositoryIdentityOrTitleFallback() async {
        let client = PreviewGoatCoreClient()
        var ctx = client.newTaskContext
        ctx.projects.append(contentsOf: [
            NewTaskProjectOption(
                id: "proj-local-studio", environmentId: "mac-studio", title: "My Notes",
                workspaceRoot: "/Users/jun/alpha", repositoryIdentity: nil
            ),
            NewTaskProjectOption(
                id: "proj-local-mbp", environmentId: "macbookpro2", title: "My Notes",
                workspaceRoot: "/Users/jun/beta", repositoryIdentity: nil
            ),
            NewTaskProjectOption(
                id: "proj-different-repo", environmentId: "macbookpro2", title: "kim_wiki",
                workspaceRoot: "/Users/jun/kim_wiki", repositoryIdentity: "other/kim_wiki"
            ),
            NewTaskProjectOption(
                id: "proj-fallback", environmentId: "macbookpro2", title: "other",
                workspaceRoot: "/Users/jun/other", repositoryIdentity: "other/other"
            ),
        ])
        client.newTaskContext = ctx

        let (flow, _) = makeFlow(client)
        await flow.loadContext()

        // 1. Match by repositoryIdentity keeps draft text and switches projectId.
        let draftId = flow.activate(GoatThreadDraft(requestId: "r1", environmentId: "mac-studio", projectId: "proj-goat"))
        flow.store.update(draftId) {
            $0.text = "keep this draft text"
            $0.workspace.branch = NewTaskBranchRef(name: "feature/old")
        }
        let switchedRepo = await flow.selectEnvironment(environmentId: "macbookpro2", draftId: draftId)
        XCTAssertTrue(switchedRepo)
        let updatedRepo = flow.store.record(draftId)
        XCTAssertEqual(updatedRepo?.draftId, draftId)
        XCTAssertEqual(updatedRepo?.text, "keep this draft text")
        XCTAssertEqual(updatedRepo?.environmentId, "macbookpro2")
        XCTAssertEqual(updatedRepo?.projectId, "proj-goat-mbp")
        XCTAssertNil(updatedRepo?.workspace.branch, "workspace resets on machine switch")

        // 2. Title fallback when repositoryIdentity is absent and folder basename differs.
        let titleDraftId = flow.activate(GoatThreadDraft(requestId: "r2", environmentId: "mac-studio", projectId: "proj-local-studio"))
        flow.store.update(titleDraftId) { $0.text = "notes draft" }
        let switchedTitle = await flow.selectEnvironment(environmentId: "macbookpro2", draftId: titleDraftId)
        XCTAssertTrue(switchedTitle)
        XCTAssertEqual(flow.store.record(titleDraftId)?.projectId, "proj-local-mbp")
        XCTAssertEqual(flow.store.record(titleDraftId)?.text, "notes draft")

        // 3. Known different repositoryIdentity never matches by title/basename.
        let targetProjects = ctx.projects.filter { $0.environmentId == "macbookpro2" }
        let kimWiki = ctx.project(environmentId: "mac-studio", projectId: "proj-kim-wiki")
        let resolvedMismatch = resolveNewTaskEnvironmentProjectMatch(
            projectsOnTarget: targetProjects,
            selectedProject: kimWiki
        )
        XCTAssertNotEqual(resolvedMismatch?.id, "proj-different-repo", "known different repository must not match by title or folder name")
    }

    func testChooseProjectRetargetsActiveDraftOrOpensNewDraft() async {
        let (flow, _) = makeFlow()
        await flow.loadContext()

        // Without an active draft, choosing a project opens a new draft route.
        guard case .thread(.draft(let fresh))? = flow.chooseProject(
            environmentId: "mac-studio",
            projectId: "proj-goat"
        ) else {
            return XCTFail("expected a new draft route when no draft is active")
        }
        let draftId = NewTaskFlowStore.draftID(for: fresh)
        XCTAssertEqual(flow.activeDraftId, draftId)
        flow.store.update(draftId) { $0.text = "in progress prompt" }

        // With an active draft, choosing a project retargets it in place and returns nil (-> onBack).
        let retargeted = flow.chooseProject(environmentId: "mac-studio", projectId: "proj-kim-wiki")
        XCTAssertNil(retargeted)
        XCTAssertEqual(flow.store.record(draftId)?.projectId, "proj-kim-wiki")
        XCTAssertEqual(flow.store.record(draftId)?.text, "in progress prompt")
    }

    func testPublicScreenInitializersCompile() {
        let (flow, _) = makeFlow()
        let projectScreen = NewTaskProjectScreen(
            flow: flow,
            defaultMachine: true,
            onBack: {},
            onOpenDraft: { _ in },
            onAddProject: nil
        )
        let environmentScreen = NewTaskEnvironmentScreen(
            flow: flow,
            onBack: {}
        )
        _ = projectScreen
        _ = environmentScreen
    }
}
