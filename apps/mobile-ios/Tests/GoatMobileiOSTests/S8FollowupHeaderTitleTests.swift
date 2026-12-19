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
}

