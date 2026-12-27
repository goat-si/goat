import XCTest
#if canImport(GoatClientCore)
import GoatClientCore
#endif
@testable import GoatMobileiOSCore

private final class RecordingLiveWork: LiveWorkReading, @unchecked Sendable {
    private let lock = NSLock()
    private var subscription: String?
    private var shown: [FfiLiveWork] = []

    func subscribed(subId: String) { lock.withLock { subscription = subId; shown = [] } }
    func applyFrameJson(frameJson: String) -> Bool {
        lock.withLock {
            guard let subscription, frameJson.contains("\"subId\":\"\(subscription)\"") else { return false }
            shown = [FfiLiveWork(
                taskId: "task-1", isWorkflow: false, isPending: false, itemId: nil, parentTaskId: nil, title: "Review", progress: nil,
                lastToolName: nil, lastToolSummary: nil, tokens: nil, toolCalls: nil, durationMs: nil,
                startedAt: "2026-12-27T10:00:00Z", stopTarget: nil, workflow: nil
            )]
            return true
        }
    }
    func items() -> [FfiLiveWork] { lock.withLock { shown } }
    func hiddenCount() -> UInt32 { 0 }
}

final class ThreadLiveWorkStoreTests: XCTestCase {
    private let caughtUp = #"{"type":"thread_caught_up","subId":"sub","threadId":"thread","lastSeq":1}"#
    private let frame = #"{"type":"thread_live_work","subId":"sub","threadId":"thread","work":{"revision":1,"items":[],"total":0}}"#

    private func makeFrames() -> (LiveGoatCoreClientFrames, LiveThreadWorkStore) {
        let frames = LiveGoatCoreClientFrames()
        let store = LiveThreadWorkStore { RecordingLiveWork() }
        frames.threadWork = store
        return (frames, store)
    }

    private func receive(_ json: String, _ frames: LiveGoatCoreClientFrames) {
        frames.handleInboundFrame(environmentID: "env", socketID: "socket", rawJSON: json, machineNameLookup: { $0 })
    }

    func testTheWorkAfterCatchUpIsShownUntilTheNextCatchUp() {
        let (frames, store) = makeFrames()
        receive(frame, frames)
        XCTAssertTrue(store.work(environmentID: "env", threadID: "thread").isEmpty, "no subscription yet")
        receive(caughtUp, frames)
        receive(frame, frames)
        XCTAssertEqual(store.work(environmentID: "env", threadID: "thread").items.map(\.taskId), ["task-1"])
        receive(caughtUp, frames)
        XCTAssertTrue(store.work(environmentID: "env", threadID: "thread").isEmpty, "the host sends nothing when nothing runs")
    }

    func testALostConnectionClearsOnlyItsOwnThreads() {
        let store = LiveThreadWorkStore { RecordingLiveWork() }
        for env in ["env", "other"] {
            store.caughtUp(environmentID: env, transportID: env, threadID: "thread", subID: "sub")
            store.apply(frameJSON: frame, environmentID: env, threadID: "thread")
        }
        store.disconnected(transportID: "env")
        XCTAssertTrue(store.work(environmentID: "env", threadID: "thread").isEmpty)
        XCTAssertFalse(store.work(environmentID: "other", threadID: "thread").isEmpty)
    }

    /// The snapshot has to stay behind the `thread_caught_up` it belongs to, so both take the same queue.
    func testLiveWorkSharesTheQueueOfCatchUp() {
        typealias Lane = UniFFINativeClientBridge.InboundFrameLaneClassifier
        XCTAssertEqual(Lane.classify(rawJSON: frame), Lane.classify(rawJSON: caughtUp))
    }
}
