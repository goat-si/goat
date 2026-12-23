import XCTest
@testable import GoatMobileiOSCore

/// A reader that goes away while its stream is being written. Swift ends the stream under the reader's task lock, and a write
/// that wakes the reader needs that lock too. A stream whose end waits for its writer's lock can then stop both for good, one
/// of them the main thread.
final class Build26StreamCancelTests: XCTestCase {
    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var value = false
        var isSet: Bool { lock.withLock { value } }
        func set() { lock.withLock { value = true } }
    }

    /// Fails after a time instead of holding the run.
    private func race(rounds: Int = 4_000, read: @escaping @Sendable () -> Task<Void, Never>, write: @escaping @Sendable () -> Void) async {
        let finished = expectation(description: "Every reader could leave"), stop = Flag()
        Thread.detachNewThread { while !stop.isSet { write() } }
        Thread.detachNewThread {
            for round in 0..<rounds {
                let reader = read()
                usleep(UInt32(round % 60))
                reader.cancel()
            }
            finished.fulfill()
        }
        await fulfillment(of: [finished], timeout: 40)
        stop.set()
    }

    func testABotChatCanBeLeftWhileItsPageArrives() async {
        let current = Build24Box<LiveBotChatFeed?>(nil)
        await race(read: {
            let target = LiveGoatCoreClient.ConfirmedBotTarget(
                botEnvironmentID: "env", transportEnvironmentID: "env", rawBotID: "goat", sessionThreadID: "chat", threadID: "chat", projectID: "",
                remoteMachine: nil, expectedPoolOwner: nil, profile: [:]
            )
            let feed = LiveBotChatFeed(botID: "goat", chatID: "chat", target: target, messages: LiveBotOpenMessages(), askForWhole: { _ in false })
            let stream = AsyncThrowingStream<GoatBotStreamEvent, any Error> {
                feed.attach($0, reloads: GoatBotChatReloads { true }, readsAtOnce: false)
            }
            current.value = feed
            return Task { do { for try await _ in stream {} } catch {} }
        }, write: { current.value?.deliver(GoatBotChatSnapshot(botID: "goat", chatID: "chat", rows: [])) })
    }

    func testTheWorkOfABotCanBeLeftWhileItChanges() async {
        let broker = LiveBotWorkBroker()
        await race(read: {
            let stream = broker.subscribe(environmentID: "env", botID: "goat")
            return Task { for await _ in stream {} }
        }, write: { broker.handleHostStatus(["botStallAlerts": true], environmentID: "env") })
    }

    func testTheOutputOfAToolCanBeLeftWhileItGrows() async {
        let router = LiveToolOutputRouter(), store = LiveThreadRuntimeStore(), count = Build24Box(0)
        router.register(store)
        await race(read: {
            let stream = router.updates(environmentID: "env", threadID: "thr", itemID: "item")
            return Task { for await _ in stream {} }
        }, write: {
            count.value += 1
            router.receive(LiveToolOutputDelta(environmentID: "env", threadID: "thr", itemID: "item", offsetUTF16: 0, text: "\(count.value)", replace: true))
        })
        withExtendedLifetime(store) {}
    }
}
