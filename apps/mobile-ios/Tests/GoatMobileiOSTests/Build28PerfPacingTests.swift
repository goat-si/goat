import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// How often an open thread asks its machine for something: page reads while a turn runs, and the device poll.
@MainActor
final class Build28PerfPacingTests: XCTestCase {
    // MARK: Page reads

    private final class PageLog {
        var newest = 0, reads = 0, seen = 0
    }

    func testFiftyEventsInFiveSecondsReadAtMostElevenPages() async throws {
        let coalescer = LiveRefreshCoalescer(minIntervalMs: ThreadDetailViewModel.liveRefreshRestMs)
        let log = PageLog()
        for event in 1...50 {
            log.newest = event
            coalescer.schedule(debounceMs: 100) {
                log.reads += 1
                log.seen = log.newest
                try? await Task.sleep(for: .milliseconds(50))  // discipline-allow: test-fixed-sleep the time the fake page takes
            }
            try await Task.sleep(for: .milliseconds(100))  // discipline-allow: test-fixed-sleep the events are spread over five seconds
        }
        await coalescer.waitForIdle()
        XCTAssertLessThanOrEqual(log.reads, 11)
        XCTAssertGreaterThanOrEqual(log.reads, 5, "A running turn still updates")
        XCTAssertEqual(log.seen, 50, "The last read covers the last event")
    }

    /// The wait of an event that arrives right after a pass, the shortest of a few tries on a busy machine.
    private func wait(urgent: Bool, tries: Int) async -> Duration {
        var shortest = Duration.seconds(60)
        for _ in 0..<tries {
            let coalescer = LiveRefreshCoalescer(minIntervalMs: 500)
            coalescer.schedule(debounceMs: 0) {}
            await coalescer.waitForIdle()
            let asked = ContinuousClock.now
            var ran = asked
            coalescer.schedule(debounceMs: 150, urgent: urgent) { ran = .now }
            coalescer.schedule(debounceMs: 100) { ran = .now }
            await coalescer.waitForIdle()
            shortest = min(shortest, ran - asked)
        }
        return shortest
    }

    func testAnUrgentEventSkipsTheRestAndAPlainOneDoesNotHoldItBack() async {
        let urgent = await wait(urgent: true, tries: 5)
        XCTAssertLessThanOrEqual(urgent, .milliseconds(100))
        let plain = await wait(urgent: false, tries: 1)
        XCTAssertGreaterThanOrEqual(plain, .milliseconds(450))
    }

    func testAnUrgentEventDuringAPassRunsRightAfterIt() async {
        var shortest = Duration.seconds(60)
        for _ in 0..<5 {
            let coalescer = LiveRefreshCoalescer(minIntervalMs: 500)
            var ended = ContinuousClock.now, ran = ended
            coalescer.schedule(debounceMs: 0) {
                coalescer.schedule(debounceMs: 80, urgent: true) { ran = .now }
                coalescer.schedule(debounceMs: 100) { ran = .now }
                ended = .now
            }
            await coalescer.waitForIdle()
            shortest = min(shortest, ran - ended)
        }
        XCTAssertLessThanOrEqual(shortest, .milliseconds(100))
    }

    private static let note: [AnyHashable: Any] = ["threadId": SlowNetHost.threadID, "rawThreadId": "thr-1", "environmentId": "env-1"]

    private func reads(in milliseconds: Int, of host: SlowNetHost) async throws -> Int {
        let before = host.bridge.newestPages.count
        try await Task.sleep(for: .milliseconds(milliseconds))  // discipline-allow: test-fixed-sleep counts what happens in a set time
        return host.bridge.newestPages.count - before
    }

    func testAnApprovalAndAFinishedReplyAreReadDuringTheRest() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...3))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()

        await vm.requestLiveRefreshAndWait()
        vm.handleLiveThreadNotification(Self.note)
        let plain = try await reads(in: 250, of: host)
        XCTAssertEqual(plain, 0, "An event of a running turn waits for the rest")

        host.bridge.setLog(SlowNetHost.messages(1...3) + [SlowNetHost.approval(4)])
        host.sendCard(["openAsks": 1])
        await host.client.waitForDrainIdle()
        await vm.requestLiveRefreshAndWait()
        host.sendCard(["openAsks": 2])
        await host.client.waitForDrainIdle()
        vm.handleLiveThreadNotification(Self.note)
        let asked = try await reads(in: 250, of: host)
        XCTAssertGreaterThanOrEqual(asked, 1, "Another question does not wait")
        await vm.waitForLiveRefreshIdle()

        await vm.requestLiveRefreshAndWait()
        var delta = Self.note
        delta["deltaText"] = "Done."
        delta["deltaIsFinal"] = true
        delta["deltaItemId"] = "m9"
        vm.handleLiveThreadNotification(delta)
        let finished = try await reads(in: 250, of: host)
        XCTAssertGreaterThanOrEqual(finished, 1, "A finished reply does not wait")
    }

    // MARK: The end of a reply

    func testAFinishedReplyIsNotParsedForACacheItsRowNeverReads() async throws {
        let host = try await SlowNetHost(), bridge = RustThreadSessionBridge()
        host.bridge.setLog(SlowNetHost.messages(1...3))
        let vm = ThreadDetailViewModel(threadID: SlowNetHost.threadID, machineID: "env-1", client: host.client, threadSessionBridge: bridge)
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        let text = "The reply \(UUID().uuidString) ends here."
        var note = Self.note
        note["deltaText"] = text
        note["deltaIsFinal"] = false
        note["deltaItemId"] = "m9"
        vm.handleLiveThreadNotification(note)
        XCTAssertEqual(vm.streamingTailText, text)
        XCTAssertEqual(try bridge.flushDueSessionDeltas(nowMs: 9_000_000_000_000).count, 0, "No second buffer fills up unread")
        note["deltaText"] = ""
        note["deltaIsFinal"] = true
        let before = MarkdownBlockParser.cacheStats().count
        vm.handleLiveThreadNotification(note)
        XCTAssertTrue(vm.messages.contains { $0.body == text && !$0.isStreaming })
        XCTAssertEqual(MarkdownBlockParser.cacheStats().count, before)
    }

    // MARK: Device poll

    private func hourOfReads(_ device: CountingDevices) async -> Int {
        let clock = SkippingClock(end: .seconds(3_600))
        let model = ThreadFloatingControlModel(clock: clock)
        let run = Task {
            await model.run(environmentID: "e", threadID: "t", client: UnconfiguredGoatCoreClient(), live: LiveSurfaceClients(device: device))
        }
        await waitUntilPolled("The hour passes") { clock.isOver }
        run.cancel()
        await run.value
        return device.reads
    }

    func testAnHourWithoutADeviceReadsAtMostSixtyTimes() async {
        let reads = await hourOfReads(CountingDevices())
        XCTAssertLessThanOrEqual(reads, 60)
        XCTAssertGreaterThanOrEqual(reads, 59)
    }

    func testADeviceIsReadEveryFiveSeconds() async {
        let reads = await hourOfReads(CountingDevices(sessions: 1))
        XCTAssertEqual(reads, 720)
    }

    func testAFailedReadIsTriedAgainSoonAndThenLessOften() async {
        let device = CountingDevices(failures: 2, sessions: 1)
        let clock = SkippingClock(end: .seconds(21))
        let model = ThreadFloatingControlModel(clock: clock)
        let run = Task {
            await model.run(environmentID: "e", threadID: "t", client: UnconfiguredGoatCoreClient(), live: LiveSurfaceClients(device: device))
        }
        await waitUntilPolled("The time passes") { clock.isOver }
        XCTAssertEqual(clock.pauses, [5, 10, 5, 5].map { .seconds($0) }, "Two failures, then a device")
        run.cancel()
        await run.value
    }

    func testTheReturnToTheAppAndAnotherThreadReadAtOnce() async {
        let device = CountingDevices(), center = NotificationCenter.default
        let name = Notification.Name("b28.return.\(UUID().uuidString)")
        let model = ThreadFloatingControlModel(clock: SkippingClock(end: .zero), foregroundNotification: name)
        func run(_ thread: String) -> Task<Void, Never> {
            Task { await model.run(environmentID: "e", threadID: thread, client: UnconfiguredGoatCoreClient(), live: LiveSurfaceClients(device: device)) }
        }
        let first = run("one")
        await waitUntilPolled("The first read") { device.threads == ["one"] }
        await waitUntilPolled("The return is heard") {
            center.post(name: name, object: nil)
            return device.reads >= 2
        }
        first.cancel()
        await first.value
        let second = run("two")
        await waitUntilPolled("The other thread is read") { device.threads.last == "two" }
        second.cancel()
        await second.value
    }
}

private extension ThreadDetailViewModel {
    /// Leaves the thread right after a page read, at the start of the rest.
    func requestLiveRefreshAndWait() async {
        requestLiveRefresh(debounceMs: 0)
        await waitForLiveRefreshIdle()
    }
}

/// A clock whose pauses take no time until `end`. The pause that would pass it lasts until it is cancelled.
private final class SkippingClock: Clock, @unchecked Sendable {
    struct Instant: InstantProtocol {
        var offset: Duration
        func advanced(by duration: Duration) -> Self { Self(offset: offset + duration) }
        func duration(to other: Self) -> Duration { other.offset - offset }
        static func < (lhs: Self, rhs: Self) -> Bool { lhs.offset < rhs.offset }
    }

    private let lock = NSLock()
    private let end: Duration
    private var offset = Duration.zero
    private var storedPauses: [Duration] = []
    private var over = false

    init(end: Duration) { self.end = end }

    var now: Instant { lock.withLock { Instant(offset: offset) } }
    var minimumResolution: Duration { .zero }
    var isOver: Bool { lock.withLock { over } }
    var pauses: [Duration] { lock.withLock { storedPauses } }

    // discipline-allow: test-fixed-sleep the clock's own function, which lets no time pass
    func sleep(until deadline: Instant, tolerance: Duration?) async throws {
        let passes = lock.withLock { () -> Bool in
            storedPauses.append(deadline.offset - offset)
            guard deadline.offset < end else { over = true; return false }
            offset = deadline.offset
            return true
        }
        guard !passes else { return await Task.yield() }
        // discipline-allow: test-fixed-sleep ends with the cancellation
        try await Task.sleep(for: .seconds(600))
    }
}

private final class CountingDevices: DevicePreviewClientProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var asked: [String] = []
    private var failures: Int
    private let sessions: Int

    init(failures: Int = 0, sessions: Int = 0) {
        self.failures = failures
        self.sessions = sessions
    }

    var threads: [String] { lock.withLock { asked } }
    var reads: Int { threads.count }

    func loadSnapshot(threadId: String) async throws -> DeviceServiceSnapshot {
        let fails = lock.withLock { () -> Bool in
            asked.append(threadId)
            guard failures > 0 else { return false }
            failures -= 1
            return true
        }
        if fails { throw URLError(.timedOut) }
        return DeviceServiceSnapshot(hosts: [], devices: [], sessions: (0..<sessions).map {
            DeviceSessionRecord(threadId: threadId, hostId: "h", deviceId: "d\($0)", platform: .ios, openedAt: "0")
        })
    }
    func liveAccess() async -> DeviceLiveAccessReading { .unsupported }
    func openStream(deviceKey: String) async throws -> AsyncStream<DeviceStreamEvent> { AsyncStream { $0.finish() } }
    func send(_ command: DeviceInputCommand, deviceKey: String) async throws {}
    func shutdown(deviceKey: String) async throws {}
    func retryHost(hostId: String) async throws {}
    func inspectTools() async throws {}
}
