import XCTest
@testable import GoatMobileiOSCore

/// Review of ea1fee4978 (P1) on P11N-07: a fleet machine is offered whatever projects it has, and switching a draft to
/// it carries the draft only to the one copy of its project there; otherwise the draft stays and Choose project lists
/// that machine's projects (RN `new-task-environment-options.ts:78-90`, `new-task-flow-provider.tsx:539-566`,
/// `new-task-project-selection.ts:98-125` matchCarriedFleetProject, `NewTaskContextPickerScreens.tsx:323-334`).
@MainActor
final class S8P11FleetSwitchTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8p11-fleet-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeFlow(fleetProjects: [NewTaskProjectOption]) async -> (NewTaskFlowStore, PreviewGoatCoreClient, String) {
        let client = PreviewGoatCoreClient()
        var context = client.newTaskContext
        for index in context.environments.indices where context.environments[index].id == "cc-linux-01" {
            context.environments[index].phase = .connected
            context.environments[index].canOperate = true
        }
        context.projects.removeAll { $0.environmentId == "cc-linux-01" }
        context.projects += fleetProjects
        client.newTaskContext = context
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts-\(UUID().uuidString).json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: client, store: store)
        flow.openRoute = { _ in }
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "fleet", environmentId: "mac-studio", projectId: "proj-goat"))
        flow.store.update(draftId) { $0.text = "carry me" }
        return (flow, client, draftId)
    }

    private func project(_ id: String, root: String, repository: String?, title: String = "goat") -> NewTaskProjectOption {
        NewTaskProjectOption(id: id, environmentId: "cc-linux-01", title: title, workspaceRoot: root, repositoryIdentity: repository)
    }

    func testAFleetMachineWithoutTheRepositoryIsStillOffered() async {
        let (flow, client, _) = await makeFlow(fleetProjects: [project("p-other", root: "/srv/other", repository: "jun/other", title: "other")])
        let rows = NewTaskEnvironmentPickerModel.buildRows(
            context: flow.context, activeRecord: flow.activeRecord, switchingToEnvironmentId: nil, fleetClient: client
        )
        XCTAssertTrue(rows.contains { $0.id == "cc-linux-01" && $0.isFleet }, "\(rows.map(\.id))")
    }

    func testTheOneCopyOnTheFleetMachineTakesTheDraft() async {
        let (flow, _, draftId) = await makeFlow(fleetProjects: [
            project("p-copy", root: "/srv/goat", repository: "goat-si/goat"),
            project("p-other", root: "/srv/other", repository: "jun/other", title: "other"),
        ])
        let outcome = await flow.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: draftId)
        XCTAssertEqual(outcome, .switched)
        XCTAssertEqual(flow.store.record(draftId)?.environmentId, "cc-linux-01")
        XCTAssertEqual(flow.store.record(draftId)?.projectId, "p-copy")
        XCTAssertEqual(flow.store.record(draftId)?.text, "carry me")
    }

    func testSeveralCopiesOrATitleOnlyMatchAskForAProjectOnThatMachine() async {
        // Two checkouts of the repository, neither in a folder named like the draft's: no single carry.
        let (flow, _, draftId) = await makeFlow(fleetProjects: [
            project("p-a", root: "/srv/goat-a", repository: "goat-si/goat"),
            project("p-b", root: "/srv/goat-b", repository: "goat-si/goat"),
        ])
        let outcome = await flow.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: draftId)
        XCTAssertEqual(outcome, .chooseProject)
        XCTAssertEqual(flow.store.record(draftId)?.environmentId, "mac-studio", "the draft stays until a project is picked")
        XCTAssertEqual(flow.store.record(draftId)?.projectId, "proj-goat")

        let machine = flow.takeProjectPickerMachine()
        XCTAssertEqual(machine, "cc-linux-01", "Choose project opens on the fleet machine")
        XCTAssertNil(flow.takeProjectPickerMachine(), "the picker takes it once")
        let state = NewTaskProjectPickerModel.buildState(
            context: flow.context, isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: flow.activeRecord?.environmentId, defaultMachine: false, searchText: "",
            hasAddProjectHandler: false, machineScope: machine
        )
        XCTAssertEqual(Set(state.allRows.map(\.selectionTarget.environmentId)), ["cc-linux-01"],
                       "only that machine's projects are offered")
        let pick = try? XCTUnwrap(state.allRows.first?.selectionTarget)
        XCTAssertNil(flow.chooseProject(environmentId: pick?.environmentId ?? "", projectId: pick?.id ?? "", retargeting: draftId))
        XCTAssertEqual(flow.store.record(draftId)?.environmentId, "cc-linux-01")

        // A project that only shares the title is never carried (matchCarriedFleetProject: never by title).
        let (titled, _, titledDraft) = await makeFlow(fleetProjects: [project("p-t", root: "/srv/elsewhere", repository: nil)])
        let titledOutcome = await titled.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: titledDraft)
        XCTAssertEqual(titledOutcome, .chooseProject)
        XCTAssertEqual(titled.store.record(titledDraft)?.projectId, "proj-goat")
    }

    /// Review round 2 (P1): a fleet machine's projects load when it is picked (RN \`fleet.open\`); the snapshot may hold
    /// none of them. The match and Choose project use the projects the machine sent.
    func testTheFleetMachineIsOpenedBeforeMatchingAndItsProjectsReachChooseProject() async {
        let (flow, client, draftId) = await makeFlow(fleetProjects: [])
        client.fleetOpenHandler = { environmentId in
            XCTAssertEqual(environmentId, "cc-linux-01")
            return [
                NewTaskProjectOption(id: "p-x", environmentId: "cc-linux-01", title: "goat", workspaceRoot: "/srv/goat-x", repositoryIdentity: "goat-si/goat"),
                NewTaskProjectOption(id: "p-y", environmentId: "cc-linux-01", title: "goat", workspaceRoot: "/srv/goat-y", repositoryIdentity: "goat-si/goat"),
            ]
        }
        let outcome = await flow.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: draftId)
        XCTAssertEqual(outcome, .chooseProject)
        let state = NewTaskProjectPickerModel.buildState(
            context: flow.context, isLoadingContext: false, contextLoadError: nil,
            activeEnvironmentId: flow.activeRecord?.environmentId, defaultMachine: false, searchText: "",
            hasAddProjectHandler: false, machineScope: flow.takeProjectPickerMachine()
        )
        XCTAssertEqual(Set(state.allRows.flatMap { $0.projects.map(\.id) }), ["p-x", "p-y"], "the opened projects are offered")

        // One copy among the opened projects takes the draft.
        let (single, singleClient, singleDraft) = await makeFlow(fleetProjects: [])
        singleClient.fleetOpenHandler = { _ in
            [NewTaskProjectOption(id: "p-one", environmentId: "cc-linux-01", title: "goat", workspaceRoot: "/srv/goat", repositoryIdentity: "goat-si/goat")]
        }
        let switched = await single.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: singleDraft)
        XCTAssertEqual(switched, .switched)
        XCTAssertEqual(single.store.record(singleDraft)?.projectId, "p-one")

        // A machine that cannot be opened leaves the draft where it was and says so.
        let (failing, failingClient, failingDraft) = await makeFlow(fleetProjects: [])
        failingClient.fleetOpenHandler = { _ in throw GoatCoreError.environmentOffline(environmentID: "cc-linux-01") }
        let failed = await failing.selectEnvironmentOutcome(environmentId: "cc-linux-01", draftId: failingDraft)
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(failing.store.record(failingDraft)?.environmentId, "mac-studio")
        XCTAssertNotNil(failing.alert)
    }
}
