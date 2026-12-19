import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 10 rows for the thread chrome.
final class ThreadChromePass10Tests: XCTestCase {
    /// P10T1-02: View PR uses the loaded thread's project when the chrome snapshot has none
    /// (RN `useOpenPullRequest.ts:66-72` falls back to `thread.projectId`).
    func testPullRequestProjectFallsBackToTheThread() {
        let withSnapshot = ThreadChromeSnapshot(threadID: "t", projectId: "from-chrome")
        XCTAssertEqual(ThreadHeaderLogic.pullRequestProjectID(snapshot: withSnapshot, threadProjectID: "from-thread"), "from-chrome")
        let without = ThreadChromeSnapshot(threadID: "t")
        XCTAssertEqual(ThreadHeaderLogic.pullRequestProjectID(snapshot: without, threadProjectID: "from-thread"), "from-thread")
        XCTAssertNil(ThreadHeaderLogic.pullRequestProjectID(snapshot: without, threadProjectID: ""))
    }

    /// P10T1-06: the subtitle never prints a project id; with no project label it shows the machine alone
    /// (RN `ThreadRouteScreen.tsx:616-623` joins the project record's title and the machine).
    func testSubtitleShowsTheProjectLabelNeverAnID() {
        let snapshot = ThreadChromeSnapshot(threadID: "t")
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: snapshot, projectLabel: "goat", machineName: "mac-studio"), "goat · mac-studio")
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: snapshot, projectLabel: nil, machineName: "cc-linux-01"), "cc-linux-01")
        let uuidNamed = ThreadSummary(id: "t", title: "T", projectName: "c3d4e5f6-a7b8-4c9d-8e0f-1a2b3c4d5e6f",
                                      machineName: "cc-linux-01", previewText: "", runState: .idle, unreadCount: 0, isPinned: false)
        XCTAssertEqual(ThreadHeaderLogic.subtitle(snapshot: snapshot, projectLabel: uuidNamed.projectLabel, machineName: "cc-linux-01"), "cc-linux-01")
    }

    /// P10T1-01: a side chat started in the Preview demo opens (it was "Thread <id>-side not found").
    func testPreviewSideChatChildOpens() async throws {
        let client = PreviewGoatCoreClient()
        let child = try await client.startSideChat(threadID: "thr-keychain", prompt: "why?")
        let detail = try await client.loadThreadDetail(threadID: child.id, machineID: child.machineID)
        XCTAssertEqual(detail.summary.id, child.id)
    }

    /// P10T1-10: the Preview has one project-id space. Thread chrome and Git status name the project of the
    /// thread record they belong to (RN reads the thread shell's projectId, `useOpenPullRequest.ts:66-72`).
    func testPreviewChromeAndGitStatusUseTheThreadRecordProject() async throws {
        let client = PreviewGoatCoreClient()
        let threads = PreviewGoatCoreFixtures.sampleThreads + PreviewGoatCoreFixtures.samplePage2Threads
        XCTAssertFalse(threads.isEmpty)
        for thread in threads {
            let chrome = try await client.loadThreadChrome(threadID: thread.id)
            XCTAssertEqual(chrome.projectId, thread.projectID, "chrome project for \(thread.id)")
        }
        for thread in threads where ["thr-keychain", "thr-ci-nightly"].contains(thread.id) {
            let ref = GoatThreadRef(environmentId: thread.machineID, threadId: thread.id)
            let status = try await client.loadThreadGitStatus(thread: ref)
            XCTAssertEqual(status.projectId, thread.projectID, "git status project for \(thread.id)")
            XCTAssertEqual(status.pr?.projectId, thread.projectID, "open PR project for \(thread.id)")
            XCTAssertEqual(Set(status.linkedPullRequests.map(\.projectId)), [thread.projectID], "linked PRs for \(thread.id)")
        }
        let unknown = try await client.loadThreadChrome(threadID: "thr-not-in-preview")
        XCTAssertNil(unknown.projectId, "a thread the Preview does not know has no project")
    }
}
