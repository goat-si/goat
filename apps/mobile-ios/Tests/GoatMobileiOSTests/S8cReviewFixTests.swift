import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// S8c C-Gate round 1 findings (P1-1..P1-7 and the reachability P2s), each against RN.
@MainActor
final class S8cReviewFixTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-review-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private final class IDs: @unchecked Sendable {
        private var next = 0
        func make() -> String { next += 1; return "id-\(next)" }
    }

    private func makeFlow(_ client: PreviewGoatCoreClient = PreviewGoatCoreClient(), fileURL: URL? = nil) async -> NewTaskFlowStore {
        let store = NewTaskDraftStore(fileURL: fileURL ?? directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        return flow
    }

    // P1-1 (RN NewTaskDraftScreen.tsx:894-934, plan R2-1): a committed first message whose answer was lost is never
    // re-used for newer text.
    func testARetryAfterALostCommitSendsTheNewTextUnderNewIDs() async {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        flow.store.update("d1") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "First" }
        let ids = IDs()
        var opened: [GoatThreadRef] = []
        let vm = NewTaskDraftViewModel(draftId: "d1", flow: flow, onOpenThread: { opened.append($0) }, makeID: { ids.make() })
        client.failNextNewThreadEnqueueAfterCommit()
        let lost = await vm.send()
        XCTAssertNil(lost)
        XCTAssertNotNil(vm.alert)
        let firstMessage = client.enqueuedNewThreadMessageIDs.first

        vm.text = "Second"
        vm.dismissAlert()
        let ref = await vm.send()
        XCTAssertNotNil(ref)
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs.count, 2, "the newer text goes out as its own message")
        let second = client.enqueuedNewThreadMessageIDs.last
        XCTAssertNotEqual(second, firstMessage)
        XCTAssertEqual(second.flatMap { client.enqueuedNewThreadRequest(messageId: $0)?.text }, "Second")
        XCTAssertNil(flow.store.record("d1"), "the draft clears once the newer text is queued")
    }

    func testARetryIsRefusedWhileTheOutboxCannotSayWhetherTheLastSendCommitted() async {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        flow.store.update("d1") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "First" }
        let ids = IDs()
        let vm = NewTaskDraftViewModel(draftId: "d1", flow: flow, onOpenThread: { _ in }, makeID: { ids.make() })
        client.failNextNewThreadEnqueueAfterCommit()
        _ = await vm.send()
        vm.text = "Second"
        vm.dismissAlert()
        client.setNewThreadEnqueueStatusError(.rpcFailure(message: "offline"))
        let ref = await vm.send()
        XCTAssertNil(ref)
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs.count, 1, "nothing is sent while the last outcome is unknown")
        XCTAssertNotNil(vm.alert)
        XCTAssertEqual(flow.store.record("d1")?.text, "Second")
    }

    // P1-2 (RN NewTaskRouteScreen.tsx:475-514): Choose project opened from the shell never retargets an older draft.
    func testChooseProjectFromTheShellOpensANewDraftAndLeavesTheOldOne() async {
        let flow = await makeFlow()
        flow.store.update("old") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "Unsent" }
        flow.activeDraftId = "old"
        let route = flow.chooseProject(environmentId: "mac-studio", projectId: "proj-kim-wiki", retargeting: nil)
        XCTAssertNotNil(route, "a new draft opens")
        XCTAssertEqual(flow.store.record("old")?.projectId, "proj-goat")
        XCTAssertEqual(flow.store.record("old")?.text, "Unsent")

        XCTAssertNil(flow.chooseProject(environmentId: "mac-studio", projectId: "proj-kim-wiki", retargeting: "old"))
        XCTAssertEqual(flow.store.record("old")?.projectId, "proj-kim-wiki", "from the draft, the same draft moves")
    }

    func testThePickerKnowsTheDraftItWasPushedFrom() {
        let draft = GoatThreadDraft(requestId: "req", environmentId: "mac-studio", projectId: "proj-goat", extras: ["draftId": "d9"])
        XCTAssertEqual(NewTaskDestinations.precedingDraftId(before: .newTaskProject, in: [.thread(.draft(draft)), .newTaskProject(defaultMachine: false)]), "d9")
        XCTAssertNil(NewTaskDestinations.precedingDraftId(before: .newTaskProject, in: [.newTaskProject(defaultMachine: true)]))
    }

    // P1-3 (RN new-task-start-locations.ts:58-68, new-task-flow-provider.tsx:164-172): a folder or No project draft
    // resolves to its start location.
    func testFolderAndNoProjectDraftsResolveToTheirStartLocation() async {
        let flow = await makeFlow()
        flow.store.update("f") { $0.environmentId = "macbookpro2"; $0.projectId = newTaskFolderStartLocationID(path: "/Users/jun/app") }
        let folder = flow.store.record("f").flatMap { flow.project(for: $0) }
        XCTAssertEqual(folder?.workspaceRoot, "/Users/jun/app")
        XCTAssertEqual(folder?.title, "app")
        XCTAssertEqual(folder?.environmentId, "macbookpro2")
        flow.store.update("n") { $0.environmentId = "macbookpro2"; $0.projectId = newTaskNoProjectStartLocationID }
        let none = flow.store.record("n").flatMap { flow.project(for: $0) }
        XCTAssertEqual(none?.title, "No project")
        XCTAssertEqual(none?.isScratch, true)
    }

    // P1-4 (RN checkout-new-task-branch.ts:36-86): a local pick always asks Git again, even when the list said current.
    func testALocalPickAsksGitAgainEvenWhenTheListSaidCurrent() async {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        flow.store.update("d") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat" }
        let stale = NewTaskBranchRef(name: "main", current: true)
        let ok = await flow.selectBranch(stale, draftId: "d")
        XCTAssertTrue(ok)
        XCTAssertFalse(client.newTaskBranchReads.isEmpty, "Git is asked before the pick is saved")
    }

    // RN NewTaskContextPickerScreens.tsx:402-418: a fleet machine never checks out.
    func testAFleetPickNeedingACheckoutIsRefusedWithRNsAlert() async {
        let client = PreviewGoatCoreClient()
        var context = client.newTaskContext
        context.environments = context.environments.map { env in
            var env = env
            if env.id == "cc-linux-01" { env.phase = .connected }
            return env
        }
        context.projects.append(NewTaskProjectOption(id: "proj-fleet", environmentId: "cc-linux-01", title: "fleet-app", workspaceRoot: "/srv/fleet-app"))
        client.newTaskContext = context
        let flow = await makeFlow(client)
        flow.store.update("d") { $0.environmentId = "cc-linux-01"; $0.projectId = "proj-fleet" }
        let ok = await flow.selectBranch(NewTaskBranchRef(name: "feature/x"), draftId: "d")
        XCTAssertFalse(ok)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
        XCTAssertEqual(flow.alert?.title, "cc-linux-01 stays on its branch")
        XCTAssertEqual(flow.alert?.message, "Start in a new worktree from this branch, or switch branches on cc-linux-01 first.")
    }

    // P1-5 (RN NewTaskContextPickerScreens.tsx:368,419): write authority is read fresh before a checkout.
    func testARevokedWriteScopeIsSeenBeforeTheCheckout() async {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        flow.store.update("d") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat" }
        var context = client.newTaskContext
        context.environments = context.environments.map { env in
            var env = env
            if env.id == "mac-studio" { env.canWriteSourceControl = false }
            return env
        }
        client.newTaskContext = context
        let ok = await flow.selectBranch(NewTaskBranchRef(name: "feature/ios-01"), draftId: "d")
        XCTAssertFalse(ok)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty, "the stale snapshot allowed a switch the host revoked")
    }

    // P1-5: the flow reloads when the workspace snapshot changes, so waiting links and cloning drafts move on.
    func testTheFlowReloadsWhenTheWorkspaceChanges() async {
        let client = PreviewGoatCoreClient()
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}), onUnregisteredRoute: { _ in })
        let suite = "S8cReviewFixTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: UserDefaults(suiteName: suite)!))
        let flow = NewTaskDestinations.register(
            into: navigator.registry, workspace: workspace,
            store: NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() }),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        await flow.loadContext()
        let before = client.newTaskContextLoadCount
        await workspace.refresh()
        for _ in 0..<200 where client.newTaskContextLoadCount == before { await Task.yield() }
        XCTAssertGreaterThan(client.newTaskContextLoadCount, before)
        XCTAssertNotNil(navigator.removalGuard, "the branch checkout guard is installed")
        XCTAssertEqual(navigator.removalGuard?(.newTaskBranch), false, "no checkout runs")
    }

    // P1-7 (plan R2-2): a draft file that cannot be read is shown, not silently accepted.
    func testAnUnreadableDraftFileIsShownOnTheDraft() async throws {
        let fileURL = directory.appendingPathComponent("broken/drafts.json")
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: fileURL)
        let flow = await makeFlow(fileURL: fileURL)
        let vm = NewTaskDraftViewModel(draftId: "d", flow: flow, onOpenThread: { _ in })
        XCTAssertNotNil(vm.persistenceError)
    }

    // P2: a missing repository opens Choose project, where the person answers RN's choices.
    func testAMissingRepositoryLinkOpensChooseProjectWithTheChoices() async {
        let flow = await makeFlow()
        var opened: [GoatRoute] = []
        flow.openRoute = { opened.append($0) }
        flow.receivePromptLink(PromptLinksResolver.parseNewThreadLink(query: "prompt=hi&repo=someone/unknown"))
        XCTAssertEqual(flow.alert?.actions, [.cancel, .useWithoutProject])
        XCTAssertEqual(opened.last, .newTaskProject(defaultMachine: true))
    }
}
