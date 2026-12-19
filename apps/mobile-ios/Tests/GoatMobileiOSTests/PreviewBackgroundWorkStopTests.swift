import XCTest
@testable import GoatMobileiOSCore

/// The demo client answers a background Stop the way a host does: the stop call returns, then the same subscription
/// sends an update without the stopped work (RN reads it back from the thread's pendingBackgroundTasks).
final class PreviewBackgroundWorkStopTests: XCTestCase {
    @MainActor
    func testStopClearsTheDemoThreadsBackgroundWorkThroughTheOpenSubscription() async throws {
        let client = PreviewGoatCoreClient()
        let thread = PreviewGoatCoreClient.backgroundWorkDemoThreadID
        let seen = Received()
        let listener = Task { @MainActor in
            for try await work in client.subscribeThreadBackgroundWork(environmentID: "cc-linux-01", threadID: thread) {
                seen.counts.append(work.items.count)
            }
        }
        defer { listener.cancel() }
        try await waitUntil { seen.counts == [3] }

        try await client.interruptThreadTurn(environmentID: "cc-linux-01", threadID: thread)
        try await waitUntil { seen.counts.last == 0 }
        XCTAssertEqual(seen.counts, [3, 0], "the open subscription reports the stopped work as gone")

        // A screen opened afterwards sees the stopped state too.
        var reopened = client.subscribeThreadBackgroundWork(environmentID: "cc-linux-01", threadID: thread).makeAsyncIterator()
        let again = try await reopened.next()
        XCTAssertEqual(again?.items.count, 0)
    }

    @MainActor
    private func waitUntil(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        // discipline-allow: test-fixed-sleep bounded poll of a condition (at most 2 s), no read after a fixed sleep
        for _ in 0..<200 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), "condition not met within 2 s", file: file, line: line)
    }
}

@MainActor private final class Received { var counts: [Int] = [] }
