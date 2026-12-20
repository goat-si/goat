import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// S8c integration: the New thread draft and every NewTask route reach the screen through the navigator, and the
/// shell's New thread entry opens RN's destination (AdaptiveWorkspaceLayout.tsx:504-566).
@MainActor
final class S8cNewTaskIntegrationTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-integration-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private struct Harness {
        let workspace: WorkspaceViewModel
        let flow: NewTaskFlowStore
        let preferences: SettingsPreferences
    }

    private func makeHarness(lastProject: SettingsThreadProjectRef? = nil, useLastProject: Bool? = nil) async -> Harness {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let suite = "S8cNewTaskIntegrationTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        preferences.update {
            $0.lastThreadProject = lastProject
            $0.useLastProjectForNewThreads = useLastProject
        }
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            store: store,
            preferences: preferences,
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()
        return Harness(workspace: workspace, flow: flow, preferences: preferences)
    }

    func testDraftsAndExistingThreadsBothDrawAndEveryNewTaskRouteIsRegistered() async {
        let harness = await makeHarness()
        let registry = harness.workspace.navigator.registry
        let draft = GoatRoute.thread(.draft(GoatThreadDraft(
            requestId: "req-1", environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: true
        )))
        XCTAssertTrue(registry.canDraw(draft))
        XCTAssertTrue(registry.canDraw(.thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")))))
        let names: [GoatRouteName] = [
            .newTaskProject, .newTaskEnvironment, .newTaskBranch, .newTaskFiles, .newTaskFile, .newTaskAttachment,
            .newTaskThreadSettings, .newTaskModelPicker,
        ]
        for name in names { XCTAssertTrue(registry.isRegistered(name), "\(name.rawValue) is not registered") }
    }

    func testNewThreadAppearsOnTheDockAndOpensTheLastProjectsDraft() async {
        let harness = await makeHarness(lastProject: SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-kim-wiki"))
        let workspace = harness.workspace
        workspace.selectedTab = .threads
        XCTAssertTrue(workspace.canStartNewTask)
        XCTAssertEqual(workspace.dockComposerPlaceholder, "New thread")
        workspace.startNewTask()
        guard case .thread(.draft(let draft))? = workspace.navigator.path.last else {
            return XCTFail("New thread opened \(String(describing: workspace.navigator.path.last))")
        }
        XCTAssertEqual(draft.environmentId, "mac-studio")
        XCTAssertEqual(draft.projectId, "proj-kim-wiki")
        XCTAssertTrue(draft.defaultMachine)
    }

    func testWithLastProjectOffNewThreadOpensChooseProject() async {
        let harness = await makeHarness(
            lastProject: SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-kim-wiki"),
            useLastProject: false
        )
        harness.workspace.selectedTab = .threads
        harness.workspace.startNewTask()
        XCTAssertEqual(harness.workspace.navigator.path.last, .newTaskProject(defaultMachine: true))
    }

    func testOpeningAnExistingThreadRemembersItsProject() async {
        let harness = await makeHarness()
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        NewTaskDestinations.rememberProject(of: ref, workspace: harness.workspace, flow: harness.flow, preferences: harness.preferences)
        XCTAssertEqual(harness.preferences.document.lastThreadProject, SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-goat"))
    }

    func testTheShownThreadsProjectWinsOverTheLastProject() async {
        let harness = await makeHarness(lastProject: SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-kim-wiki"))
        let workspace = harness.workspace
        _ = workspace.navigator.selectDetail(.thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain"))))
        guard case .thread(.draft(let draft)) = NewTaskDestinations.destination(
            workspace: workspace, flow: harness.flow, preferences: harness.preferences,
            listPreferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "S8cNewTaskIntegrationTests.empty.\(UUID().uuidString)")!)
        ) else { return XCTFail("expected a draft") }
        XCTAssertEqual(draft.projectId, "proj-goat")
    }

    func testTheAddProjectHandOffOpensACloningDraftForThatProject() async {
        let harness = await makeHarness()
        let open = try? XCTUnwrap(harness.workspace.openNewTaskDraft)
        open?(NewTaskDraftHandoff(environmentID: "mac-studio", projectID: "proj-new", title: "new-repo", cloning: true))
        guard case .thread(.draft(let draft))? = harness.workspace.navigator.path.last else {
            return XCTFail("hand-off opened \(String(describing: harness.workspace.navigator.path.last))")
        }
        XCTAssertEqual(draft.projectId, "proj-new")
        XCTAssertEqual(draft.extras["cloning"], "1")
        XCTAssertEqual(harness.flow.activeDraftId, draft.extras["draftId"])
    }

    func testAPromptLinkOpenedBeforeRegistrationReachesTheFlow() async {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
        let link = NewThreadLink.new(
            prompt: PromptLinksResolver.sanitize("Fix the build"),
            repository: PromptLinkRepository(owner: "goat-si", name: "goat"),
            provider: nil,
            model: nil
        )
        navigator.openPromptLink(.success(link))
        XCTAssertNotNil(navigator.pendingPromptLink)
        let suite = "S8cNewTaskIntegrationTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator,
            fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!)
        )
        let flow = NewTaskDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            store: NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() }),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        XCTAssertNil(navigator.pendingPromptLink)
        XCTAssertEqual(flow.pendingPromptLink, .success(link), "the link waits for the projects snapshot")
        await flow.loadContext()
        guard case .thread(.draft(let draft))? = navigator.path.last else {
            return XCTFail("the link opened \(String(describing: navigator.path.last))")
        }
        XCTAssertEqual(flow.store.record(NewTaskFlowStore.draftID(for: draft))?.text, "Fix the build")
        XCTAssertEqual(draft.projectId, "proj-goat")
    }

    /// Other lanes open a bare draft (thread chrome and Threads list New thread) or one with a prompt (Work on PR).
    func testABareDraftTakesTheNewThreadProjectAndAPromptFillsTheText() async {
        let harness = await makeHarness(lastProject: SettingsThreadProjectRef(environmentId: "mac-studio", projectId: "proj-kim-wiki"))
        let models = NewTaskDraftModelCache(flow: harness.flow)
        models.initialDestination = {
            NewTaskDestinations.destination(
                workspace: harness.workspace, flow: harness.flow, preferences: harness.preferences,
                listPreferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: "S8cNewTaskIntegrationTests.bare.\(UUID().uuidString)")!)
            )
        }
        let bare = models.model(for: GoatThreadDraft(requestId: "bare-1"))
        XCTAssertEqual(harness.flow.store.record(bare.draftId)?.projectId, "proj-kim-wiki")
        XCTAssertEqual(harness.flow.store.record(bare.draftId)?.environmentId, "mac-studio")

        let workOnPR = models.model(for: GoatThreadDraft(
            requestId: "pr-1", environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: false,
            extras: ["prompt": "Review pull request #42", "pullRequestNumber": "42"]
        ))
        XCTAssertEqual(harness.flow.store.record(workOnPR.draftId)?.text, "Review pull request #42")
        // Coming back to the same draft keeps what the person typed since.
        harness.flow.store.update(workOnPR.draftId) { $0.text = "Edited" }
        _ = models.model(for: GoatThreadDraft(
            requestId: "pr-1", environmentId: "mac-studio", projectId: "proj-goat", defaultMachine: false,
            extras: ["prompt": "Review pull request #42"]
        ))
        XCTAssertEqual(harness.flow.store.record(workOnPR.draftId)?.text, "Edited")
    }
}
