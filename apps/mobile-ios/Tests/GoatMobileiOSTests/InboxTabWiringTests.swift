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

    /// Secret values never render as plain text (RN SecretTextInput / secureTextEntry, SecretRequestCard.tsx:170-226).
    func testSecretInputsUseSecureFields() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox/InboxRowBodies.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        let start = try XCTUnwrap(source.range(of: "private func secretFields"))
        let secretSection = String(source[start.lowerBound...])
        XCTAssertFalse(secretSection.contains("InboxCustomAnswerField("), "Secret fields must not use the plain answer field")
        XCTAssertTrue(secretSection.contains("isSecure: true"), "Secret values must use SecureField")
        let components = try String(
            contentsOf: file.deletingLastPathComponent().appendingPathComponent("InboxComponents.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(components.contains("SecureField(placeholder, text: $text)"))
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
