import Foundation
import XCTest
@testable import GoatMobileiOSCore

private final class FakeBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    private let lock = NSLock()
    private var nextID: Int = 1
    private(set) var activeTasks: [Int: (name: String, expiration: @Sendable () -> Void)] = [:]
    private(set) var allExpirations: [Int: @Sendable () -> Void] = [:]
    private(set) var beganCount: Int = 0
    private(set) var endedCount: Int = 0

    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
        lock.withLock {
            let id = nextID
            nextID += 1
            beganCount += 1
            activeTasks[id] = (name: name, expiration: expiration)
            allExpirations[id] = expiration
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

    func isActive(_ taskID: Int) -> Bool {
        lock.withLock { activeTasks[taskID] != nil }
    }

    func expireTask(id: Int) {
        let handler = lock.withLock { allExpirations[id] }
        handler?()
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
    private(set) var interruptedGenerations: [UInt64] = []
    var holdOpenUntilExpiration: Bool = false

    // Optional deterministic drain blocker for testing off-queue expiration interruption.
    var drainStartedSignal: DispatchSemaphore?
    var drainReleaseGate: DispatchSemaphore?

    init(initialOpenHandles: Int = 2) {
        self.openHandles = initialOpenHandles
    }

    var openConnectionCount: Int {
        lock.withLock { openHandles }
    }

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
        let (started, gate) = lock.withLock { (drainStartedSignal, drainReleaseGate) }
        if let started, let gate, deadlineMs > 0 {
            lock.withLock {
                drainStartedSignal = nil
                drainReleaseGate = nil
            }
            started.signal()
            gate.wait()
        }

        lock.withLock {
            lastQuiesceGeneration = generation
            lastQuiesceDeadlineMs = deadlineMs
            events.append("quiesce(\(generation),\(deadlineMs))")
            if !holdOpenUntilExpiration || deadlineMs == 0 {
                openHandles = 0
            }
        }
    }

    func interruptActiveDrain(generation: UInt64) {
        let gate = lock.withLock { () -> DispatchSemaphore? in
            interruptedGenerations.append(generation)
            openHandles = 0
            return drainReleaseGate
        }
        gate?.signal()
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

            XCTAssertEqual(coordinator.openConnectionCount, 0)
            XCTAssertFalse(driver.hasOpenGraceTask, "Cycle \(cycle): grace task must end on didBecomeActive")
            XCTAssertEqual(taskRunner.activeTaskCount, 0, "Cycle \(cycle): zero leaked background tasks")
        }

        XCTAssertEqual(taskRunner.beganCount, taskRunner.endedCount)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
        driver.stopObservingLifecycle()
    }

    func testSceneNotificationDrivenLifecycleDrivesAllFourPhasesWithoutDelegateCallbacks() {
        let center = NotificationCenter()
        let names = SuspensionLifecycleNotifications(
            willResignActive: Notification.Name("test.scene.willResignActive"),
            didEnterBackground: Notification.Name("test.scene.didEnterBackground"),
            willEnterForeground: Notification.Name("test.scene.willEnterForeground"),
            didBecomeActive: Notification.Name("test.scene.didBecomeActive")
        )
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.scene.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.scene.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let participant = MockSQLiteParticipant(initialOpenHandles: 2)
        coordinator.register(participant)

        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: taskRunner,
            graceScheduler: FakeTimerScheduler(),
            marksScheduler: FakeTimerScheduler(),
            notificationCenter: center,
            notifications: names
        )
        driver.handleDidFinishLaunching(inBackground: false)

        // Post notifications only (no delegate callbacks, matching SwiftUI scene-based apps).
        center.post(name: names.willResignActive, object: nil)
        // Duplicate call via delegate must be deduplicated cleanly.
        driver.handleWillResignActive()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertEqual(coordinator.currentState, .inactive)
        XCTAssertTrue(driver.hasOpenGraceTask)
        XCTAssertEqual(participant.events.filter { $0 == "pauseWrites" }.count, 1)

        center.post(name: names.didEnterBackground, object: nil)
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertEqual(coordinator.currentState, .background)
        XCTAssertEqual(participant.openConnectionCount, 0)

        center.post(name: names.willEnterForeground, object: nil)
        center.post(name: names.didBecomeActive, object: nil)
        // Duplicate active notification must not double-dispatch.
        driver.handleDidBecomeActive()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertEqual(coordinator.currentState, .active)
        XCTAssertFalse(driver.hasOpenGraceTask)
        XCTAssertEqual(participant.events.filter { $0 == "didBecomeActive" }.count, 1)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
        driver.stopObservingLifecycle()
    }

    func testExpirationInterruptsBlockedDrainImmediatelyOffSerialQueue() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.blocked.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.blocked.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let participant = MockSQLiteParticipant(initialOpenHandles: 2)

        let started = DispatchSemaphore(value: 0)
        let gate = DispatchSemaphore(value: 0)
        participant.drainStartedSignal = started
        participant.drainReleaseGate = gate
        coordinator.register(participant)

        coordinator.didEnterBackground(tasks: taskRunner, deadlineMs: 1_500)
        // Wait until serial lifecycle queue is deterministically blocked inside the 1,500 ms drain.
        XCTAssertEqual(started.wait(timeout: .now() + .seconds(2)), .success)
        XCTAssertEqual(participant.openConnectionCount, 2)
        XCTAssertTrue(coordinator.hasOpenBackgroundTask)

        // Expiration fires while the serial queue is blocked -> MUST interrupt immediately off-queue!
        taskRunner.expireAll()
        XCTAssertEqual(participant.openConnectionCount, 0)
        XCTAssertEqual(participant.interruptedGenerations, [1])

        // Release gate and drain to verify clean task closure.
        gate.signal()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertFalse(coordinator.hasOpenBackgroundTask)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
    }

    func testStaleExpirationFromEarlierBackgroundNeverEndsNewerBackgroundTask() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.epoch.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.epoch.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let participant = MockSQLiteParticipant(initialOpenHandles: 2)
        participant.holdOpenUntilExpiration = true
        coordinator.register(participant)

        // Background A begins task #1 (epoch 1) and blocks drain A.
        let startedA = DispatchSemaphore(value: 0)
        let gateA = DispatchSemaphore(value: 0)
        participant.drainStartedSignal = startedA
        participant.drainReleaseGate = gateA
        coordinator.didEnterBackground(tasks: taskRunner, deadlineMs: 1_500)
        XCTAssertEqual(startedA.wait(timeout: .now() + .seconds(2)), .success)

        // Foreground interrupts epoch 1 (ends task #1), then Background B starts task #2 (epoch 3).
        coordinator.willEnterForeground()
        coordinator.didBecomeActive()
        coordinator.didEnterBackground(tasks: taskRunner, deadlineMs: 1_500)
        XCTAssertTrue(taskRunner.isActive(2), "Background B task #2 must be active")

        // Stale expiration callback from task #1 (epoch 1) fires late!
        taskRunner.expireTask(id: 1)
        gateA.signal()
        drainQueues(lifecycleQueue, endQueue)

        // Background B's task #2 MUST NOT have been ended by stale expiration A.
        XCTAssertTrue(taskRunner.isActive(2), "Stale expiration from Background A must NEVER end Background B's task")
        XCTAssertTrue(coordinator.hasOpenBackgroundTask)

        // Now expire task #2 cleanly.
        taskRunner.expireTask(id: 2)
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertEqual(participant.openConnectionCount, 0)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)
    }

    func testStaleGraceExpirationFromBackgroundANeverInterruptsOrEndsBackgroundB() {
        let lifecycleQueue = DispatchQueue(label: "si.goat.tests.grace-epoch.lifecycle")
        let endQueue = DispatchQueue(label: "si.goat.tests.grace-epoch.end")
        let coordinator = SerialSuspensionCoordinator(queue: lifecycleQueue, endQueue: endQueue)
        let taskRunner = FakeBackgroundTaskRunner()
        let graceScheduler = FakeTimerScheduler()
        let participant = MockSQLiteParticipant(initialOpenHandles: 2)
        participant.holdOpenUntilExpiration = true
        coordinator.register(participant)

        let driver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: taskRunner,
            graceScheduler: graceScheduler,
            marksScheduler: FakeTimerScheduler()
        )
        driver.handleDidFinishLaunching(inBackground: false)

        // Background A: task #1 (grace) + task #2 (cache quiesce, epoch 1)
        driver.handleWillResignActive()
        driver.handleDidEnterBackground()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertTrue(taskRunner.isActive(1))
        XCTAssertTrue(taskRunner.isActive(2))

        // Return to foreground active: ends #1 and #2 cleanly
        driver.handleWillEnterForeground()
        driver.handleDidBecomeActive()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertFalse(taskRunner.isActive(1))
        XCTAssertFalse(taskRunner.isActive(2))

        // Background B: task #3 (grace) + task #4 (cache quiesce, epoch 3)
        driver.handleWillResignActive()
        driver.handleDidEnterBackground()
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertTrue(taskRunner.isActive(3))
        XCTAssertTrue(taskRunner.isActive(4))

        // Stale grace expiration from Background A (#1) fires late -> MUST reject BOTH side effects!
        taskRunner.expireTask(id: 1)
        drainQueues(lifecycleQueue, endQueue)

        XCTAssertTrue(taskRunner.isActive(3), "Stale grace expiration #1 must not end Background B grace task #3")
        XCTAssertTrue(taskRunner.isActive(4), "Stale grace expiration #1 must not end Background B cache task #4")
        XCTAssertTrue(participant.interruptedGenerations.isEmpty, "Stale grace expiration #1 must not interrupt generation 3")

        // Stale 5s grace timer from Background A must also be ignored
        graceScheduler.timers.first?.fireIfActive()
        XCTAssertTrue(taskRunner.isActive(3))

        // Real expiration of Background B's grace task #3 closes cleanly
        taskRunner.expireTask(id: 3)
        drainQueues(lifecycleQueue, endQueue)
        XCTAssertEqual(participant.interruptedGenerations, [3])
        XCTAssertEqual(participant.openConnectionCount, 0)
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

        graceScheduler.fireAll(matchingDelay: 5.0)
        XCTAssertFalse(driver.hasOpenGraceTask)
        XCTAssertEqual(taskRunner.activeTaskCount, 0)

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
