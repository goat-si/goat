import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// S8c C-Gate round 2 findings, each against RN.
@MainActor
final class S8cReviewRound2Tests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-review2-\(UUID().uuidString)")

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: directory.appendingPathComponent("store").path)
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

    // R2 P1-1: when the committed message cannot be cleared, the retry stops instead of reusing its id for new text.
    func testARetryStopsWhenTheCommittedMessageCannotBeCleared() async throws {
        let client = PreviewGoatCoreClient()
        let storeDirectory = directory.appendingPathComponent("store")
        try FileManager.default.createDirectory(at: storeDirectory, withIntermediateDirectories: true)
        let flow = await makeFlow(client, fileURL: storeDirectory.appendingPathComponent("drafts.json"))
        flow.store.update("d1") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat"; $0.text = "First" }
        let ids = IDs()
        let vm = NewTaskDraftViewModel(draftId: "d1", flow: flow, onOpenThread: { _ in }, makeID: { ids.make() })
        client.failNextNewThreadEnqueueAfterCommit()
        _ = await vm.send()
        let first = client.enqueuedNewThreadMessageIDs.first

        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: storeDirectory.path)
        vm.text = "Second"
        vm.dismissAlert()
        let ref = await vm.send()
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: storeDirectory.path)

        XCTAssertNil(ref)
        XCTAssertNotNil(vm.alert)
        XCTAssertEqual(client.enqueuedNewThreadMessageIDs, first.map { [$0] } ?? [], "nothing else is sent")
        XCTAssertEqual(flow.store.record("d1")?.text, "Second", "the newer text is kept")
        XCTAssertEqual(flow.store.record("d1")?.pendingSubmission?.messageId, first, "the committed message stays pending")
    }

    // R2 P1-2 (RN NewTaskRouteScreen.tsx:229-261): a picker the shell or a link opens never retargets the draft below.
    func testAShellOrLinkPickerAboveADraftDoesNotRetargetIt() {
        let draft = GoatThreadDraft(requestId: "r", environmentId: "mac-studio", projectId: "proj-goat", extras: ["draftId": "a"])
        let stack: [GoatRoute] = [.thread(.draft(draft)), .newTaskProject(defaultMachine: true)]
        XCTAssertNil(NewTaskDestinations.pickerRetargetDraftId(defaultMachine: true, stack: stack))
        let fromDraft: [GoatRoute] = [.thread(.draft(draft)), .newTaskProject(defaultMachine: false)]
        XCTAssertEqual(NewTaskDestinations.pickerRetargetDraftId(defaultMachine: false, stack: fromDraft), "a")
    }

    // R2 P1-5 (RN NewTaskContextPickerScreens.tsx:368-371,419): no fresh authority, no checkout.
    func testACheckoutIsRefusedWhenTheFreshScopeCannotBeRead() async {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        flow.store.update("d") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat" }
        client.setNewTaskContextLoadError(.rpcFailure(message: "offline"))
        let ok = await flow.selectBranch(NewTaskBranchRef(name: "feature/ios-02"), draftId: "d")
        XCTAssertFalse(ok)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
    }

    // R2 P1-6 (RN AddProjectScreen.tsx:819-826,1116-1134): the project Add project made can be sent to.
    func testAProjectMadeThroughAddProjectIsSendableAfterTheHandOff() async throws {
        let client = PreviewGoatCoreClient()
        let flow = await makeFlow(client)
        let projects = try XCTUnwrap(client.projectsManagerClient)
        let created = try await projects.createNewProject(environmentID: "mac-studio", name: "fresh")
        let route = flow.openDraft(from: NewTaskDraftHandoff(environmentID: "mac-studio", projectID: created.projectID, title: "fresh"))
        guard case .thread(.draft(let draft)) = route else { return XCTFail("no draft") }
        let draftId = NewTaskFlowStore.draftID(for: draft)
        for _ in 0..<500 {
            if flow.store.record(draftId).flatMap({ flow.project(for: $0) }) != nil { break }
            await Task.yield()
        }
        XCTAssertEqual(flow.store.record(draftId).flatMap { flow.project(for: $0) }?.workspaceRoot, "/Users/jun/src/fresh")
    }

    // R2 P1-7 (plan R2-2): the no-model copy never says saved while it is not, and Retry reads the file again.
    func testUnsavedDraftsAreNotCalledSavedAndRetryReadsTheFileAgain() async throws {
        XCTAssertFalse(NewTaskDraftPresentation.noModelMessage(isConnected: false, hasCatalog: false, machineLabel: "m", isSaved: false).contains("saved"))
        let fileURL = directory.appendingPathComponent("broken/drafts.json")
        try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: fileURL)
        let flow = await makeFlow(fileURL: fileURL)
        let vm = NewTaskDraftViewModel(draftId: "d", flow: flow, onOpenThread: { _ in })
        XCTAssertNotNil(vm.persistenceError)
        try Data(#"{"version":1,"drafts":{}}"#.utf8).write(to: fileURL)
        vm.retryPersistence()
        XCTAssertNil(vm.persistenceError)
        XCTAssertFalse(flow.store.hydrationFailed)
    }
}
