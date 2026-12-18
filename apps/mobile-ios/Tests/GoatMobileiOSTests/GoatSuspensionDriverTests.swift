import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class FakeBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    private let lock = NSLock()
    private var nextID: Int = 1
    private(set) var activeTasks: [Int: (name: String, expiration: @Sendable () -> Void)] = [:]
    private(set) var beganCount: Int = 0
    private(set) var endedCount: Int = 0

    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
        lock.withLock {
            let id = nextID
            nextID += 1
            beganCount += 1
            activeTasks[id] = (name: name, expiration: expiration)
            return id
        }
    }

    func end(_ taskID: Int) {
        lock.withLock {
            if activeTasks.removeValue(forKey: taskID) != nil {
                endedCount += 1
            }
        }
    }

    var activeTaskCount: Int {
        lock.withLock { activeTasks.count }
    }

    func expireAll() {
        let expirations = lock.withLock { Array(activeTasks.values.map(\.expiration)) }
        for expiration in expirations {
            expiration()
        }
    }
}

private final class FakeTimerScheduler: SuspensionTimerScheduler, @unchecked Sendable {
    final class ScheduledTimer: SuspensionCancellable, @unchecked Sendable {
        let delaySeconds: TimeInterval
        private let lock = NSLock()
        private var cancelled = false
        private let action: @Sendable () -> Void

        init(delaySeconds: TimeInterval, action: @escaping @Sendable () -> Void) {
            self.delaySeconds = delaySeconds
            self.action = action
        }

        var isCancelled: Bool {
            lock.withLock { cancelled }
        }

        func cancel() {
            lock.withLock { cancelled = true }
        }

        func fireIfActive() {
            let shouldRun = lock.withLock { !cancelled }
            if shouldRun {
                action()
            }
        }
    }

    private let lock = NSLock()
    private(set) var timers: [ScheduledTimer] = []

    func schedule(after delaySeconds: TimeInterval, execute: @escaping @Sendable () -> Void) -> any SuspensionCancellable {
        let timer = ScheduledTimer(delaySeconds: delaySeconds, action: execute)
        lock.withLock { timers.append(timer) }
        return timer
    }

    func fireAll(matchingDelay delaySeconds: TimeInterval? = nil) {
        let snapshot = lock.withLock { timers }
        for timer in snapshot {
            if let delaySeconds, abs(timer.delaySeconds - delaySeconds) > 0.001 {
                continue
            }
            timer.fireIfActive()
        }
    }
}

private final class MockSQLiteParticipant: SuspensionQuiesceParticipant, @unchecked Sendable {
    private let lock = NSLock()
    private var openHandles: Int
    private(set) var events: [String] = []
    private(set) var lastQuiesceGeneration: UInt64 = 0
    private(set) var lastQuiesceDeadlineMs: Int?
    var holdOpenUntilExpiration: Bool = false

    init(initialOpenHandles: Int = 2) {
        self.openHandles = initialOpenHandles
    }

    var openConnectionCount: Int {
        lock.withLock { openHandles }
    }

    /// Simulates lazy SQLite reopen when foreground UI accesses cached data.
    func openLazilyOnDemand(handles: Int = 2) {
        lock.withLock {
            openHandles = handles
        }
    }

    func pauseWrites() {
        lock.withLock {
            events.append("pauseWrites")
        }
    }

    func quiesceAndClose(generation: UInt64, deadlineMs: Int) {
        lock.withLock {
            lastQuiesceGeneration = generation
            lastQuiesceDeadlineMs = deadlineMs
            events.append("quiesce(\(generation),\(deadlineMs))")
            if !holdOpenUntilExpiration || deadlineMs == 0 {
                openHandles = 0
            }
        }
    }

    func willEnterForeground() {
        lock.withLock {
            events.append("willEnterForeground")
        }
    }

    func didBecomeActive() {
        lock.withLock {
            events.append("didBecomeActive")
        }
    }
}

final class GoatSuspensionDriverTests: XCTestCase {
    func testFiftyCycleBackgroundForegroundQuiesceGuaranteesZeroOpenConnectionsAndZeroTaskLeaks() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.suspension.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.suspension.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let graceScheduler = FakeTimerScheduler()
        let marksScheduler = FakeTimerScheduler()

        let cacheA = MockSQLiteParticipant(initialOpenHandles: 2)
        let cacheB = MockSQLiteParticipant(initialOpenHandles: 1)
        XCTAssertTrue(coordinator.register(cacheA))
        XCTAssertTrue(coordinator.register(cacheB))
        XCTAssertEqual(coordinator.openConnectionCount, 3)

        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: taskRunner,
            policy: .default,
            graceScheduler: graceScheduler,
            marksScheduler: marksScheduler
        )
        driver.handleDidFinishLaunching(inBackground: false)

        var previousGeneration: UInt64 = 0
        for cycle in 1...50 {
            // Simulate lazy SQLite connections reopened during active foreground usage
            cacheA.openLazilyOnDemand(handles: 2)
            cacheB.openLazilyOnDemand(handles: 1)
            XCTAssertEqual(coordinator.openConnectionCount, 3)

            driver.handleWillResignActive()
            XCTAssertTrue(driver.hasOpenGraceTask, "Cycle \(cycle): grace task should start on willResignActive")

            driver.handleDidEnterBackground()
            drainQueues(lifecycleQueue, endQueue)

            XCTAssertEqual(
                coordinator.openConnectionCount,
                0,
                "Cycle \(cycle): 0xdead10cc violation — SQLite handles still open in background"
            )
            XCTAssertTrue(coordinator.isQuiescent, "Cycle \(cycle): coordinator must report quiescent")
            XCTAssertEqual(cacheA.lastQuiesceDeadlineMs, 1_500)
            XCTAssertEqual(cacheB.lastQuiesceDeadlineMs, 1_500)
            XCTAssertGreaterThan(cacheA.lastQuiesceGeneration, previousGeneration)
            XCTAssertEqual(cacheA.lastQuiesceGeneration, UInt64(2 * cycle - 1))
            previousGeneration = cacheA.lastQuiesceGeneration
            XCTAssertFalse(coordinator.hasOpenBackgroundTask, "Cycle \(cycle): cache-close task must end once quiescent")

            driver.handleWillEnterForeground()
            driver.handleDidBecomeActive()
            drainQueues(lifecycleQueue, endQueue)

            // Lazy reopen invariant: foreground resume itself must NOT eagerly open SQLite handles.
            XCTAssertEqual(coordinator.openConnectionCount, 0)
            XCTAssertFalse(driver.hasOpenGraceTask, "Cycle \(cycle): grace task must end on didBecomeActive")
            XCTAssertEqual(taskRunner.activeTaskCount, 0, "Cycle \(cycle): zero leaked background tasks")
        }

        XCTAssertEqual(taskRunner.beganCount, taskRunner.endedCount)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
        driver.stopObservingLifecycle()
    }

    func testBackgroundLaunchKeepsLateRegisteredParticipantClosedImmediately() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.bglaunch.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.bglaunch.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: FakeBackgroundTaskRunner(),
            graceScheduler: FakeTimerScheduler(),
            marksScheduler: FakeTimerScheduler()
        )

        driver.handleDidFinishLaunching(inBackground: true)
        XCTAssertEqual(coordinator.currentState, .background)

        let lateParticipant = MockSQLiteParticipant(initialOpenHandles: 3)
        coordinator.register(lateParticipant)

        XCTAssertEqual(lateParticipant.openConnectionCount, 0)
        XCTAssertEqual(lateParticipant.lastQuiesceDeadlineMs, 0)
        XCTAssertTrue(coordinator.isQuiescent)
        driver.stopObservingLifecycle()
    }

    func testBackgroundTaskExpirationForcesImmediateZeroDeadlineCloseAndEndsTask() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.expire.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.expire.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let participant = MockSQLiteParticipant(initialOpenHandles: 2)
        participant.holdOpenUntilExpiration = true
        coordinator.register(participant)

        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: taskRunner,
            graceScheduler: FakeTimerScheduler(),
            marksScheduler: FakeTimerScheduler()
        )
        driver.handleDidFinishLaunching(inBackground: false)
        driver.handleDidEnterBackground()
        drainQueues(lifecycleQueue, endQueue)

        // Participant refused the 1500ms close, so the background task remains open until expiration.
        XCTAssertEqual(participant.openConnectionCount, 2)
        XCTAssertTrue(coordinator.hasOpenBackgroundTask)
        XCTAssertEqual(taskRunner.activeTaskCount, 1)

        // Simulate iOS invoking background task expiration handler.
        taskRunner.expireAll()
        drainQueues(lifecycleQueue, endQueue)

        XCTAssertEqual(participant.lastQuiesceDeadlineMs, 0)
        XCTAssertEqual(participant.openConnectionCount, 0)
        XCTAssertFalse(coordinator.hasOpenBackgroundTask)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
        driver.stopObservingLifecycle()
    }

    func testGraceTaskExpiresAfterFiveSecondsAndQuiesceMarksCancelOnForeground() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.marks.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.marks.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let graceScheduler = FakeTimerScheduler()
        let marksScheduler = FakeTimerScheduler()

        final class MarkRecorder: @unchecked Sendable {
            private let lock = NSLock()
            private var values: [Int] = []
            func append(_ mark: Int) { lock.withLock { values.append(mark) } }
            var snapshot: [Int] { lock.withLock { values } }
        }
        let recorder = MarkRecorder()

        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: taskRunner,
            graceScheduler: graceScheduler,
            marksScheduler: marksScheduler,
            onQuiesceMark: { markMs, _ in
                recorder.append(markMs)
            }
        )

        driver.handleDidFinishLaunching(inBackground: false)
        driver.handleWillResignActive()
        XCTAssertTrue(driver.hasOpenGraceTask)
        XCTAssertEqual(graceScheduler.timers.first?.delaySeconds, 5.0)

        // Fire the 5s grace timeout -> grace task ends cleanly.
        graceScheduler.fireAll(matchingDelay: 5.0)
        XCTAssertFalse(driver.hasOpenGraceTask)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)

        // Enter background -> fire 10s mark, then return to foreground before 30s mark.
        driver.handleDidEnterBackground()
        marksScheduler.fireAll(matchingDelay: 10.0)
        XCTAssertEqual(recorder.snapshot, [10_000])

        driver.handleWillEnterForeground()
        marksScheduler.fireAll(matchingDelay: 30.0)
        XCTAssertEqual(
            recorder.snapshot,
            [10_000],
            "30s direct-close mark must not fire after returning to foreground"
        )
        driver.stopObservingLifecycle()
    }

    func testSQLiteSuspensionPolicyMatchesHardeningContract() {
        let policy = SQLiteSuspensionPolicy.default
        XCTAssertEqual(policy.backgroundQuiesceDeadlineMs, 1_500)
        XCTAssertEqual(policy.expirationDeadlineMs, 0)
        XCTAssertEqual(policy.resignActiveGraceSeconds, 5.0)
        XCTAssertEqual(policy.peerReleaseMarkMs, 10_000)
        XCTAssertEqual(policy.directCloseMarkMs, 30_000)
        XCTAssertTrue(policy.disableCheckpointOnClose)
        XCTAssertEqual(policy.mmapSizeBytes, 0)
        XCTAssertTrue(policy.lazyReopenOnForeground)
    }

    private func drainQueues(_ q1: DispatchQueue, _ q2: DispatchQueue) {
        q1.sync {}
        q2.sync {}
        q1.sync {}
        q2.sync {}
    }
}
