import XCTest
@testable import GoatMobileiOSCore

/// Follow-up to #6702, keeper device run on 199585f931, item 3: a thread just started from a New thread draft showed
/// no header title. On the live client the host has no title yet (native start_thread sends no titleSeed); RN's header
/// falls back to "Thread" when the thread has no title (ThreadRouteScreen.tsx:279, 1196).
final class S8FollowupHeaderTitleTests: XCTestCase {
    func testABlankThreadTitleReadsThread() {
        let snapshot = ThreadChromeSnapshot(threadID: "t1")
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: snapshot, threadTitle: ""), "Thread")
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: snapshot, threadTitle: "  \n"), "Thread")
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: snapshot, threadTitle: "Fix login"), "Fix login")
    }

    /// Parity pass 17 P17D-01: until the host titles the thread (on live it reports the raw thread id), RN shows the
    /// unsent title from the first message (pending-thread-creation.ts:224, projectThreadStartTurn.ts:91-108), with
    /// 'Thread' only as the last fallback (ThreadRouteScreen.tsx:1196).
    func testAnUntitledThreadShowsRNsUnsentTitleChain() {
        let snapshot = ThreadChromeSnapshot(threadID: "mac-studio::thr-9f1c")
        let scoped = "mac-studio::thr-9f1c"
        func title(_ threadTitle: String, _ prompt: ThreadUnsentTitle.Prompt?) -> String {
            ThreadHeaderLogic.title(snapshot: snapshot, threadTitle: threadTitle, threadID: scoped, firstPrompt: prompt)
        }
        let prompt = ThreadUnsentTitle.Prompt(text: "  Fix the   login\nflow ")
        XCTAssertEqual(title("", prompt), "Fix the login flow", "no title yet: the prompt")
        XCTAssertEqual(title("thr-9f1c", prompt), "Fix the login flow", "the raw thread id is not a title")
        XCTAssertEqual(title(scoped, prompt), "Fix the login flow", "nor the scoped id")
        XCTAssertEqual(title("", ThreadUnsentTitle.Prompt(text: " ", attachmentCount: 2)), "2 attachments")
        XCTAssertEqual(title("", ThreadUnsentTitle.Prompt(text: "", attachmentCount: 1)), "1 attachment")
        XCTAssertEqual(title("", ThreadUnsentTitle.Prompt(text: "")), "New thread")
        let long = String(repeating: "word ", count: 30)
        XCTAssertEqual(title("thr-9f1c", ThreadUnsentTitle.Prompt(text: long)).count, 72, "69 characters and ...")
        XCTAssertEqual(title("thr-9f1c", nil), "Thread", "nothing to derive from: the last fallback")
        XCTAssertEqual(title("Fix login", prompt), "Fix login", "a real title wins")
    }

    /// With #6759's message attachments, an attachment-only first message titles an untitled thread by its count.
    func testTheFirstPromptCountsTheMessagesAttachments() {
        func file(_ id: String) -> ThreadMessageAttachment {
            ThreadMessageAttachment(id: id, kind: .file, name: "\(id).log", mimeType: "text/plain", sizeBytes: 10)
        }
        let messages = [
            ThreadMessageItem(id: "m0", role: .assistant, authorLabel: "GOAT", body: "Hi", timestampLabel: "", isStreaming: false),
            ThreadMessageItem(id: "m1", role: .user, authorLabel: "You", body: " ", timestampLabel: "", isStreaming: false,
                              attachments: [file("a"), file("b")]),
        ]
        let prompt = ThreadHeaderLogic.firstPrompt(in: messages)
        XCTAssertEqual(prompt?.attachmentCount, 2)
        XCTAssertEqual(
            ThreadHeaderLogic.title(snapshot: ThreadChromeSnapshot(threadID: "t1"), threadTitle: "", threadID: "t1", firstPrompt: prompt),
            "2 attachments"
        )
    }
}

