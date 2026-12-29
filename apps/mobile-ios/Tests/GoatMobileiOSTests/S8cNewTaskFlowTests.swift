import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// NewTaskFlowStore against RN's new-task flow provider, branch checkout and prompt-link resolver.
@MainActor
final class S8cNewTaskFlowTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-flow-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func makeFlow(_ client: PreviewGoatCoreClient = PreviewGoatCoreClient()) -> (NewTaskFlowStore, PreviewGoatCoreClient, [GoatRoute]) {
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        var counter = 0
        let flow = NewTaskFlowStore(client: client, store: store, makeID: {
            // Deterministic ids are unnecessary across tasks; uniqueness is enough here.
            UUID().uuidString.lowercased()
        })
        _ = counter
        counter += 1
        return (flow, client, [])
    }

    // MARK: Branches

    func testALocalCheckoutFinishesAndIsSavedEvenWhenItsScreenGoesAway() async {
        let (flow, client, _) = makeFlow()
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "r", environmentId: "mac-studio", projectId: "proj-goat"))
        // The branch screen's task is cancelled (screen closed) right after the pick.
        let screen = Task { await flow.selectBranch(NewTaskBranchRef(name: "feature/ios-07"), draftId: draftId) }
        screen.cancel()
        _ = await screen.value
        XCTAssertEqual(client.switchedNewTaskBranches, ["feature/ios-07"])
        XCTAssertEqual(flow.store.record(draftId)?.workspace.branch?.name, "feature/ios-07")
        XCTAssertFalse(flow.isCheckingOut(draftId))
    }

    func testNoSourceControlWriteScopeRefusesACheckoutSilently() async {
        let client = PreviewGoatCoreClient()
        var context = client.newTaskContext
        context.environments = context.environments.map { option in
            var option = option
            option.canWriteSourceControl = false
            return option
        }
        client.newTaskContext = context
        let (flow, _, _) = makeFlow(client)
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "r", environmentId: "mac-studio", projectId: "proj-goat"))
        let ok = await flow.selectBranch(NewTaskBranchRef(name: "feature/ios-02"), draftId: draftId)
        XCTAssertFalse(ok)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
        XCTAssertTrue(client.newTaskBranchReads.isEmpty, "refused before any Git call (RN NewTaskContextPickerScreens.tsx:417-419)")
        XCTAssertNil(flow.checkoutErrors[draftId], "silent, no error message")
    }

    // MARK: Crash reconciliation

    func testCommittedSubmissionsAreClearedAndUncommittedOnesKept() async throws {
        let (flow, client, _) = makeFlow()
        flow.store.update("committed") { $0.text = "sent before the crash" }
        flow.store.update("lost") { $0.text = "never reached the outbox" }
        let committed = try flow.store.beginSubmission("committed", threadId: "t-1", commandId: "c-1", messageId: "m-1", createdAt: Date())
        _ = try flow.store.beginSubmission("lost", threadId: "t-2", commandId: "c-2", messageId: "m-2", createdAt: Date())
        _ = try await client.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: committed.threadId, commandId: committed.commandId, messageId: committed.messageId,
            createdAt: committed.createdAt, environmentId: "mac-studio", projectId: "proj-goat", cwd: nil,
            workspace: NewTaskWorkspaceSelection(), currentCheckoutBranch: nil,
            configuration: ComposerConfiguration(), text: "sent before the crash", attachments: []
        ))
        await flow.reconcilePendingSubmissions()
        XCTAssertNil(flow.store.record("committed"))
        XCTAssertEqual(flow.store.record("lost")?.pendingSubmission?.messageId, "m-2", "the next send reuses the same ids")
    }

    // MARK: Prompt links

    private func link(_ query: String) -> Result<NewThreadLink, PromptLinkError> {
        PromptLinksResolver.parseNewThreadLink(query: query)
    }

    func testAPromptLinkWaitsForTheSnapshotThenOpensADraftWithTheNotice() async {
        let (flow, _, _) = makeFlow()
        var opened: [GoatRoute] = []
        flow.openRoute = { opened.append($0) }
        flow.receivePromptLink(link("prompt=Fix%20the%20build&repo=goat-si/goat"))
        XCTAssertTrue(opened.isEmpty, "nothing opens before the projects are known")
        await flow.loadContext()
        guard case .thread(.draft(let draft))? = opened.last else { return XCTFail("expected a draft") }
        XCTAssertEqual(draft.projectId, "proj-goat")
        let draftId = NewTaskFlowStore.draftID(for: draft)
        XCTAssertEqual(flow.store.record(draftId)?.text, "Fix the build")
        XCTAssertEqual(flow.draftNotices[draftId], "This prompt came from a link. Read it before you send.")
    }
}
