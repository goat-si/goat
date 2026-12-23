import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// View-model wiring for the two approval paths and the secret inputs (RN `InboxTabScreen.tsx`).
@MainActor
final class InboxTabWiringTests: XCTestCase {
    private func approvalItem() async throws -> InboxDecisionItem {
        let snapshot = try await PreviewGoatCoreClient().loadWorkspaceSnapshot()
        return try XCTUnwrap(snapshot.inboxItems.first { $0.kind == .approval })
    }

    /// Grouped rows stage the decision; nothing reaches the client until the 3.5 s timer fires
    /// (InboxTabScreen.tsx:527-563).
    func testGroupedApprovalReachesClientOnlyWhenTimerFires() async throws {
        let client = PreviewGoatCoreClient()
        let scheduler = ManualInboxUndoScheduler()
        let viewModel = InboxViewModel(scheduler: scheduler)
        let item = try await approvalItem()

        viewModel.stageApproval(item: item, action: .approve, queue: [item], client: client)
        let before = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(before.inboxItems.contains { $0.id == item.id }, "Staged approval must not be sent yet")
        XCTAssertEqual(viewModel.stagedUndoLabels[item.id], "Approved · Undo")

        await scheduler.fireAll()
        await Task.yield()
        let after = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(after.inboxItems.contains { $0.id == item.id }, "Fired timer must resolve the approval")
    }

    /// Focus answers at once through PendingApprovalCard (InboxTabScreen.tsx:1143-1149): no undo row.
    func testFocusApprovalAnswersImmediatelyWithoutUndo() async throws {
        let client = PreviewGoatCoreClient()
        let viewModel = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let item = try await approvalItem()

        let ok = await viewModel.respondApprovalNow(item: item, action: .approveForSession, client: client)

        XCTAssertTrue(ok)
        XCTAssertNil(viewModel.stagedUndoLabels[item.id])
        let after = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(after.inboxItems.contains { $0.id == item.id })
    }

    /// The Inbox takes no secret values: they are typed in the thread, where the site and the connection are checked.
    func testTheInboxHasNoSecretInputs() throws {
        let folder = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox")
        for file in try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) where file.pathExtension == "swift" {
            let source = try String(contentsOf: file, encoding: .utf8)
            XCTAssertFalse(source.contains("SecureField("), file.lastPathComponent)
            XCTAssertFalse(source.contains("declined: false)"), file.lastPathComponent)
            guard file.lastPathComponent != "InboxViewModel.swift" else { continue }
            for store in ["secretValues", "secretPasswords", "secretCardFields", "secretAuthenticators"] {
                XCTAssertFalse(source.contains(store), "\(file.lastPathComponent) binds \(store)")
            }
        }
        let body = try String(contentsOf: folder.appendingPathComponent("InboxRowBodies.swift"), encoding: .utf8)
        XCTAssertTrue(body.contains("SecretInboxThreadNote(openThread: onOpenThread)"))
    }

    /// RN Focus buttons are the app's secondary buttons; a system-tinted bordered style would paint them blue.
    func testFocusButtonsUseAppSecondaryButtons() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox/InboxFocusView.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertFalse(source.contains(".buttonStyle(.bordered)"))
        XCTAssertTrue(source.contains("GoatCardActionButton(\"Open thread\""))
    }
}
