import XCTest
@testable import GoatMobileiOSCore

/// Keeper walk of 7e0363f550: sending from a demo draft opened "Could not load thread / Thread <id> not found",
/// because the Preview outbox returned a ref and never started the thread (PreviewGoatCoreClient+NewTask.swift).
final class S8P11PreviewNewThreadTests: XCTestCase {
    private func request(threadId: String, messageId: String, text: String) -> NewTaskEnqueueRequest {
        NewTaskEnqueueRequest(
            threadId: threadId, commandId: "cmd-\(messageId)", messageId: messageId, createdAt: Date(),
            environmentId: "mac-studio", projectId: "proj-goat", cwd: "/Users/jun/Developer/goat",
            workspace: NewTaskWorkspaceSelection(), currentCheckoutBranch: nil,
            configuration: ComposerConfiguration(), text: text, attachments: []
        )
    }

    func testDemoSendStartsAThreadThatOpensWithItsFirstMessage() async throws {
        let client = PreviewGoatCoreClient()
        let threadId = "7d1f0c2e-4b8a-4f61-9d3e-2a5b6c7d8e9f"
        let ref = try await client.enqueueNewThread(request(threadId: threadId, messageId: "m-1", text: "Fix the login race"))
        let detail = try await client.loadThreadDetail(threadID: ref.threadId, machineID: ref.environmentId)
        XCTAssertEqual(detail.summary.title, "Fix the login race")
        XCTAssertEqual(detail.summary.projectName, "goat")
        XCTAssertEqual(detail.messages.map(\.body), ["Fix the login race"])
        XCTAssertEqual(detail.messages.first?.role, .user)
        let listed = try await client.loadWorkspaceSnapshot().threads.map(\.id)
        XCTAssertTrue(listed.contains(threadId), "the started thread is listed on the Threads tab")

        // The outbox is idempotent: a retried enqueue does not start a second thread or repeat the message.
        _ = try await client.enqueueNewThread(request(threadId: threadId, messageId: "m-1", text: "Fix the login race"))
        let again = try await client.loadThreadDetail(threadID: threadId, machineID: "mac-studio")
        XCTAssertEqual(again.messages.count, 1)
        let count = try await client.loadWorkspaceSnapshot().threads.filter { $0.id == threadId }.count
        XCTAssertEqual(count, 1)
    }

    func testMissingThreadErrorNeverPrintsTheThreadId() async {
        let client = PreviewGoatCoreClient()
        let threadId = "f67f60f3-0000-4000-8000-000000000001"
        do {
            _ = try await client.loadThreadDetail(threadID: threadId, machineID: "mac-studio")
            XCTFail("an unknown thread must not load")
        } catch {
            XCTAssertFalse(error.localizedDescription.contains(threadId), "\(error.localizedDescription)")
            XCTAssertFalse(String(describing: error).contains(threadId), "\(error)")
        }
    }
}
