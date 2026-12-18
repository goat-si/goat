import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// SQLite `0xdead10cc` hardening contract shared between `GoatSuspensionDriver` and Rust `ConversationCache`.
public struct SQLiteSuspensionPolicy: Sendable, Equatable {
    /// Bounded quiesce-and-close deadline during `didEnterBackground` (milliseconds).
    public let backgroundQuiesceDeadlineMs: Int
    /// Immediate close deadline when iOS invokes the background task expiration handler (milliseconds).
    public let expirationDeadlineMs: Int
    /// Connection grace duration started at `willResignActive` (seconds).
    public let resignActiveGraceSeconds: TimeInterval
    /// Background quiesce marks mirrored with Android (`10s` peer release, `30s` direct close).
    public let peerReleaseMarkMs: Int
    public let directCloseMarkMs: Int
    /// SQLite pragmas/flags required to prevent WAL lock retention and mmap pages across iOS suspension:
    /// `SQLITE_FCNTL_PERSIST_WAL` / `NO_CKPT_ON_CLOSE=1` and `PRAGMA mmap_size = 0`.
    public let disableCheckpointOnClose: Bool
    public let mmapSizeBytes: Int
    /// Connections reopen lazily on first access after returning to foreground rather than eagerly on resume.
    public let lazyReopenOnForeground: Bool

    public static let `default` = SQLiteSuspensionPolicy(
        backgroundQuiesceDeadlineMs: 1_500,
        expirationDeadlineMs: 0,
        resignActiveGraceSeconds: 5.0,
        peerReleaseMarkMs: 10_000,
        directCloseMarkMs: 30_000,
        disableCheckpointOnClose: true,
        mmapSizeBytes: 0,
        lazyReopenOnForeground: true
    )

    public init(
        backgroundQuiesceDeadlineMs: Int,
        expirationDeadlineMs: Int,
        resignActiveGraceSeconds: TimeInterval,
        peerReleaseMarkMs: Int,
        directCloseMarkMs: Int,
        disableCheckpointOnClose: Bool,
        mmapSizeBytes: Int,
        lazyReopenOnForeground: Bool
    ) {
        self.backgroundQuiesceDeadlineMs = backgroundQuiesceDeadlineMs
        self.expirationDeadlineMs = expirationDeadlineMs
        self.resignActiveGraceSeconds = resignActiveGraceSeconds
        self.peerReleaseMarkMs = peerReleaseMarkMs
        self.directCloseMarkMs = directCloseMarkMs
        self.disableCheckpointOnClose = disableCheckpointOnClose
        self.mmapSizeBytes = mmapSizeBytes
        self.lazyReopenOnForeground = lazyReopenOnForeground
    }
}

/// Lifecycle states reported to suspension targets.
public enum SuspensionLifecycleState: Sendable, Equatable {
    case active
    case inactive
    case background
}

/// Begins and ends OS background tasks covering SQLite quiesce-and-close and connection grace.
public protocol SuspensionBackgroundTaskRunner: AnyObject, Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int?
    func end(_ taskID: Int)
}

/// Cancellable handle returned by `SuspensionTimerScheduler`.
public protocol SuspensionCancellable: AnyObject, Sendable {
    func cancel()
}

/// Injectable timer scheduler so 5s grace and 10s/30s quiesce marks are tested deterministically without sleeping.
public protocol SuspensionTimerScheduler: AnyObject, Sendable {
    func schedule(after delaySeconds: TimeInterval, execute: @escaping @Sendable () -> Void) -> any SuspensionCancellable
}

/// Default `DispatchQueue`-backed timer scheduler.
public final class DispatchSuspensionTimerScheduler: SuspensionTimerScheduler {
    private final class WorkItemHandle: SuspensionCancellable, @unchecked Sendable {
        private let item: DispatchWorkItem
        init(_ item: DispatchWorkItem) { self.item = item }
        func cancel() { item.cancel() }
    }

    private let queue: DispatchQueue

    public init(queue: DispatchQueue) {
        self.queue = queue
    }

    public func schedule(after delaySeconds: TimeInterval, execute: @escaping @Sendable () -> Void) -> any SuspensionCancellable {
        let item = DispatchWorkItem(block: execute)
        let clampedMs = max(0, Int((delaySeconds * 1_000).rounded()))
        queue.asyncAfter(deadline: .now() + .milliseconds(clampedMs), execute: item)
        return WorkItemHandle(item)
    }
}

/// Protocol seam binding `GoatSuspensionDriver` to `NativeSuspension.shared` (M2-A) or Rust `ConversationCache` (M1-INT).
public protocol SuspensionQuiesceTarget: AnyObject, Sendable {
    var currentState: SuspensionLifecycleState { get }
    var isQuiescent: Bool { get }
    var openConnectionCount: Int { get }
    func launched(inBackground: Bool)
    func willResignActive()
    func didEnterBackground(tasks: any SuspensionBackgroundTaskRunner, deadlineMs: Int)
    func backgroundTimeExpiring()
    func willEnterForeground()
    func didBecomeActive()
}

/// Individual resource (e.g. Rust `ConversationCache` SQLite pool) coordinated by `SerialSuspensionCoordinator`.
public protocol SuspensionQuiesceParticipant: AnyObject, Sendable {
    /// `willResignActive`: pause new writes and refuse optional work (`pause_writes`).
    func pauseWrites()
    /// `didEnterBackground` / expiration: quiesce and close all SQLite file handles for `generation` within `deadlineMs`.
    /// Passing `deadlineMs == 0` forces immediate close on expiration.
    func quiesceAndClose(generation: UInt64, deadlineMs: Int)
    /// `willEnterForeground`: mark foreground transition; connections reopen lazily on demand.
    func willEnterForeground()
    /// `didBecomeActive`: resume normal write admission (lazy reopen).
    func didBecomeActive()
    /// Current count of open SQLite/file handles held by this participant (`0` required for iOS suspension).
    var openConnectionCount: Int { get }
}

/// Serial-queue suspension coordinator implementing `SuspensionQuiesceTarget` for standalone builds and tests.
/// Mirrors `NativeSuspension` + SQLite `0xdead10cc` hardening:
/// - `willResignActive` -> `pauseWrites()`
/// - `didEnterBackground` -> lock-guarded `beginBackgroundTask` + `quiesceAndClose(gen, 1500ms)`
/// - expiration -> `quiesceAndClose(gen, 0)` + unconditionally ends background task
/// - `willEnterForeground` / `didBecomeActive` -> ends any open background task and enables lazy reopen
public final class SerialSuspensionCoordinator: SuspensionQuiesceTarget, @unchecked Sendable {
    private struct OpenTask {
        let id: Int
        let runner: any SuspensionBackgroundTaskRunner
        let epoch: UInt64
    }

    private let lock = NSLock()
    private let queue: DispatchQueue
    private let endQueue: DispatchQueue
    private var participants: [ObjectIdentifier: any SuspensionQuiesceParticipant] = [:]
    private var order: [ObjectIdentifier] = []
    private var state: SuspensionLifecycleState = .active
    private var backgroundEpoch: UInt64 = 0
    private var openTask: OpenTask?

    public init(
        queue: DispatchQueue = DispatchQueue(label: "si.goat.native.suspension", qos: .userInitiated),
        endQueue: DispatchQueue = .main
    ) {
        self.queue = queue
        self.endQueue = endQueue
    }

    public var currentState: SuspensionLifecycleState {
        lock.withLock { state }
    }

    public var openConnectionCount: Int {
        let snapshot = lock.withLock { snapshotLocked() }
        return snapshot.reduce(0) { $0 + $1.openConnectionCount }
    }

    public var isQuiescent: Bool {
        openConnectionCount == 0
    }

    public var hasOpenBackgroundTask: Bool {
        lock.withLock { openTask != nil }
    }

    @discardableResult
    public func register(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        let id = ObjectIdentifier(participant)
        return lock.withLock {
            guard participants[id] == nil else { return false }
            switch state {
            case .active:
                break
            case .inactive:
                participant.pauseWrites()
            case .background:
                participant.quiesceAndClose(generation: backgroundEpoch, deadlineMs: 0)
            }
            participants[id] = participant
            order.append(id)
            return true
        }
    }

    @discardableResult
    public func unregister(_ participant: any SuspensionQuiesceParticipant) -> Bool {
        let id = ObjectIdentifier(participant)
        return lock.withLock {
            guard participants.removeValue(forKey: id) != nil else { return false }
            order.removeAll { $0 == id }
            return true
        }
    }

    public func afterQueuedCalls(_ work: @escaping @Sendable () -> Void) {
        queue.async(execute: work)
    }

    public func launched(inBackground: Bool) {
        lock.withLock {
            state = inBackground ? .background : .active
            if inBackground {
                backgroundEpoch &+= 1
            }
        }
    }

    public func willResignActive() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            if state == .active {
                state = .inactive
            }
            return snapshotLocked()
        }
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.pauseWrites()
            }
        }
    }

    public func didEnterBackground(tasks: any SuspensionBackgroundTaskRunner, deadlineMs: Int) {
        let (epoch, current, needsTask) = lock.withLock { () -> (UInt64, [any SuspensionQuiesceParticipant], Bool) in
            state = .background
            backgroundEpoch &+= 1
            let snapshot = snapshotLocked()
            return (backgroundEpoch, snapshot, !snapshot.isEmpty && openTask == nil)
        }

        guard !current.isEmpty else { return }

        if needsTask {
            if let taskID = tasks.begin(name: "GOAT SQLite quiesce", expiration: { [weak self] in
                self?.backgroundTimeExpiring()
            }) {
                let shouldEndImmediately = lock.withLock { () -> Bool in
                    // Foreground or another task raced before `begin` returned.
                    guard state == .background, backgroundEpoch == epoch, openTask == nil else {
                        return true
                    }
                    openTask = OpenTask(id: taskID, runner: tasks, epoch: epoch)
                    return false
                }
                if shouldEndImmediately {
                    endQueue.async { tasks.end(taskID) }
                }
            }
        } else {
            lock.withLock {
                if let existing = openTask, state == .background, backgroundEpoch == epoch {
                    openTask = OpenTask(id: existing.id, runner: existing.runner, epoch: epoch)
                }
            }
        }

        queue.async { [weak self] in
            for participant in current {
                participant.quiesceAndClose(generation: epoch, deadlineMs: deadlineMs)
            }
            if current.allSatisfy({ $0.openConnectionCount == 0 }) {
                self?.endTask(matchingEpoch: epoch)
            }
        }
    }

    public func backgroundTimeExpiring() {
        let (epoch, current, inBackground) = lock.withLock { () -> (UInt64, [any SuspensionQuiesceParticipant], Bool) in
            (backgroundEpoch, snapshotLocked(), state == .background)
        }
        queue.async { [weak self] in
            if inBackground {
                for participant in current {
                    participant.quiesceAndClose(generation: epoch, deadlineMs: 0)
                }
            }
            self?.endTask(matchingEpoch: nil)
        }
    }

    public func willEnterForeground() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            state = .inactive
            backgroundEpoch &+= 1
            return snapshotLocked()
        }
        endTask(matchingEpoch: nil)
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.willEnterForeground()
            }
        }
    }

    public func didBecomeActive() {
        let current = lock.withLock { () -> [any SuspensionQuiesceParticipant] in
            state = .active
            return snapshotLocked()
        }
        guard !current.isEmpty else { return }
        queue.async {
            for participant in current {
                participant.didBecomeActive()
            }
        }
    }

    private func snapshotLocked() -> [any SuspensionQuiesceParticipant] {
        order.compactMap { participants[$0] }
    }

    private func endTask(matchingEpoch epoch: UInt64?) {
        let toEnd = lock.withLock { () -> OpenTask? in
            guard let existing = openTask else { return nil }
            if let epoch, existing.epoch != epoch {
                return nil
            }
            openTask = nil
            return existing
        }
        guard let toEnd else { return }
        endQueue.async {
            toEnd.runner.end(toEnd.id)
        }
    }
}

#if canImport(UIKit)
/// Production UIKit background task runner.
public final class UIKitSuspensionBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    public static let shared = UIKitSuspensionBackgroundTaskRunner()

    public init() {}

    public func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
        let start: @Sendable () -> Int? = {
            MainActor.assumeIsolated {
                let task = UIApplication.shared.beginBackgroundTask(withName: name, expirationHandler: expiration)
                return task == .invalid ? nil : task.rawValue
            }
        }
        if Thread.isMainThread {
            return start()
        }
        return DispatchQueue.main.sync(execute: start)
    }

    public func end(_ taskID: Int) {
        let finish: @Sendable () -> Void = {
            MainActor.assumeIsolated {
                UIApplication.shared.endBackgroundTask(UIBackgroundTaskIdentifier(rawValue: taskID))
            }
        }
        if Thread.isMainThread {
            finish()
        } else {
            DispatchQueue.main.async(execute: finish)
        }
    }
}
#endif

/// Expo-free iOS lifecycle driver combining `GoatBackgroundGraceSubscriber` (5s `willResignActive` grace task)
/// and `GoatBackgroundQuiesceModule` (`didEnterBackground` / `willEnterForeground` + 10s/30s quiesce marks + Low Power Mode).
///
/// Prevents iOS `0xdead10cc` termination by driving `SuspensionQuiesceTarget` (`NativeSuspension.shared` / Rust `ConversationCache`).
public final class GoatSuspensionDriver: @unchecked Sendable {
    public let target: any SuspensionQuiesceTarget
    public let policy: SQLiteSuspensionPolicy
    private let taskRunner: any SuspensionBackgroundTaskRunner
    private let graceScheduler: any SuspensionTimerScheduler
    private let marksScheduler: any SuspensionTimerScheduler
    private let notificationCenter: NotificationCenter
    private let onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)?
    private let onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)?

    private let lock = NSLock()
    private var graceTaskID: Int?
    private var graceTimer: (any SuspensionCancellable)?
    private var isBackgrounded = false
    private var marksGeneration: UInt64 = 0
    private var scheduledMarkTimers: [any SuspensionCancellable] = []
    private var notificationObservers: [any NSObjectProtocol] = []

    public init(
        target: any SuspensionQuiesceTarget,
        taskRunner: any SuspensionBackgroundTaskRunner,
        policy: SQLiteSuspensionPolicy = .default,
        graceScheduler: any SuspensionTimerScheduler = DispatchSuspensionTimerScheduler(queue: .main),
        marksScheduler: any SuspensionTimerScheduler = DispatchSuspensionTimerScheduler(
            queue: DispatchQueue(label: "si.goat.native.background-quiesce", qos: .utility)
        ),
        notificationCenter: NotificationCenter = .default,
        onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)? = nil,
        onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)? = nil
    ) {
        self.target = target
        self.taskRunner = taskRunner
        self.policy = policy
        self.graceScheduler = graceScheduler
        self.marksScheduler = marksScheduler
        self.notificationCenter = notificationCenter
        self.onQuiesceMark = onQuiesceMark
        self.onLowPowerModeChanged = onLowPowerModeChanged
    }

    deinit {
        stopObservingLifecycle()
    }

    public var hasOpenGraceTask: Bool {
        lock.withLock { graceTaskID != nil }
    }

    /// Call from `UIApplicationDelegate.application(_:didFinishLaunchingWithOptions:)`.
    public func handleDidFinishLaunching(inBackground: Bool) {
        target.launched(inBackground: inBackground)
        startObservingLifecycle()
    }

    /// Call from `UIApplicationDelegate.applicationWillResignActive(_:)`.
    public func handleWillResignActive() {
        target.willResignActive()

        let shouldBegin = lock.withLock { graceTaskID == nil }
        guard shouldBegin else { return }

        guard let taskID = taskRunner.begin(name: "GOAT connection grace", expiration: { [weak self] in
            self?.target.backgroundTimeExpiring()
            self?.endGraceTask()
        }) else {
            return
        }

        let timer = graceScheduler.schedule(after: policy.resignActiveGraceSeconds) { [weak self] in
            self?.endGraceTask()
        }

        let raced = lock.withLock { () -> Bool in
            guard graceTaskID == nil else {
                return true
            }
            graceTaskID = taskID
            graceTimer = timer
            return false
        }

        if raced {
            timer.cancel()
            taskRunner.end(taskID)
        }
    }

    /// Invoked on `UIApplication.didEnterBackgroundNotification`.
    public func handleDidEnterBackground() {
        target.didEnterBackground(tasks: taskRunner, deadlineMs: policy.backgroundQuiesceDeadlineMs)
        scheduleQuiesceMarks()
    }

    /// Invoked on `UIApplication.willEnterForegroundNotification`.
    public func handleWillEnterForeground() {
        cancelQuiesceMarks()
        target.willEnterForeground()
    }

    /// Call from `UIApplicationDelegate.applicationDidBecomeActive(_:)`.
    public func handleDidBecomeActive() {
        cancelQuiesceMarks()
        target.didBecomeActive()
        endGraceTask()
    }

    /// Registers `NotificationCenter` observers for background, foreground, and Low Power Mode transitions.
    public func startObservingLifecycle() {
        let alreadyRegistered = lock.withLock { !notificationObservers.isEmpty }
        guard !alreadyRegistered else { return }

        var newObservers: [any NSObjectProtocol] = []
        #if canImport(UIKit)
        newObservers.append(
            notificationCenter.addObserver(
                forName: UIApplication.didEnterBackgroundNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleDidEnterBackground()
            }
        )
        newObservers.append(
            notificationCenter.addObserver(
                forName: UIApplication.willEnterForegroundNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleWillEnterForeground()
            }
        )
        #endif
        newObservers.append(
            notificationCenter.addObserver(
                forName: Notification.Name.NSProcessInfoPowerStateDidChange,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
                self?.onLowPowerModeChanged?(lowPower)
            }
        )

        let discard = lock.withLock { () -> [any NSObjectProtocol] in
            guard notificationObservers.isEmpty else {
                return newObservers
            }
            notificationObservers = newObservers
            return []
        }
        for observer in discard {
            notificationCenter.removeObserver(observer)
        }
    }

    /// Removes lifecycle observers and cancels pending timers.
    public func stopObservingLifecycle() {
        let observers = lock.withLock { () -> [any NSObjectProtocol] in
            let current = notificationObservers
            notificationObservers.removeAll()
            return current
        }
        for observer in observers {
            notificationCenter.removeObserver(observer)
        }
        cancelQuiesceMarks()
        endGraceTask()
    }

    private func endGraceTask() {
        let (taskID, timer) = lock.withLock { () -> (Int?, (any SuspensionCancellable)?) in
            let currentTask = graceTaskID
            let currentTimer = graceTimer
            graceTaskID = nil
            graceTimer = nil
            return (currentTask, currentTimer)
        }
        timer?.cancel()
        if let taskID {
            taskRunner.end(taskID)
        }
    }

    private func scheduleQuiesceMarks() {
        let currentGeneration: UInt64? = lock.withLock {
            guard !isBackgrounded else { return nil }
            isBackgrounded = true
            marksGeneration &+= 1
            return marksGeneration
        }
        guard let generation = currentGeneration else { return }

        let marks = [policy.peerReleaseMarkMs, policy.directCloseMarkMs]
        var handles: [any SuspensionCancellable] = []
        for markMs in marks {
            let handle = marksScheduler.schedule(after: TimeInterval(markMs) / 1_000.0) { [weak self] in
                guard let self else { return }
                let stillValid = self.lock.withLock {
                    self.isBackgrounded && self.marksGeneration == generation
                }
                guard stillValid else { return }
                self.onQuiesceMark?(markMs, ProcessInfo.processInfo.isLowPowerModeEnabled)
            }
            handles.append(handle)
        }

        let shouldCancel = lock.withLock { () -> Bool in
            guard isBackgrounded && marksGeneration == generation else {
                return true
            }
            scheduledMarkTimers.append(contentsOf: handles)
            return false
        }
        if shouldCancel {
            for handle in handles {
                handle.cancel()
            }
        }
    }

    private func cancelQuiesceMarks() {
        let timers = lock.withLock { () -> [any SuspensionCancellable] in
            isBackgrounded = false
            marksGeneration &+= 1
            let current = scheduledMarkTimers
            scheduledMarkTimers.removeAll()
            return current
        }
        for timer in timers {
            timer.cancel()
        }
    }
}
