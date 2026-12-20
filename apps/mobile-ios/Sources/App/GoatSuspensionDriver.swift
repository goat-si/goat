import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Notification names observed by `GoatSuspensionDriver` (defaults to `UIApplication.*Notification` on iOS,
/// injectable in unit tests so scene-based notification delivery is verified deterministically on macOS & iOS).
public struct SuspensionLifecycleNotifications: Sendable {
    public let willResignActive: Notification.Name
    public let didEnterBackground: Notification.Name
    public let willEnterForeground: Notification.Name
    public let didBecomeActive: Notification.Name
    public let powerStateDidChange: Notification.Name

    public init(
        willResignActive: Notification.Name,
        didEnterBackground: Notification.Name,
        willEnterForeground: Notification.Name,
        didBecomeActive: Notification.Name,
        powerStateDidChange: Notification.Name = .NSProcessInfoPowerStateDidChange
    ) {
        self.willResignActive = willResignActive
        self.didEnterBackground = didEnterBackground
        self.willEnterForeground = willEnterForeground
        self.didBecomeActive = didBecomeActive
        self.powerStateDidChange = powerStateDidChange
    }

    #if canImport(UIKit)
    public static let uiKitDefault = SuspensionLifecycleNotifications(
        willResignActive: UIApplication.willResignActiveNotification,
        didEnterBackground: UIApplication.didEnterBackgroundNotification,
        willEnterForeground: UIApplication.willEnterForegroundNotification,
        didBecomeActive: UIApplication.didBecomeActiveNotification,
        powerStateDidChange: .NSProcessInfoPowerStateDidChange
    )
    #else
    public static let platformDefault = SuspensionLifecycleNotifications(
        willResignActive: Notification.Name("si.goat.native.willResignActive"),
        didEnterBackground: Notification.Name("si.goat.native.didEnterBackground"),
        willEnterForeground: Notification.Name("si.goat.native.willEnterForeground"),
        didBecomeActive: Notification.Name("si.goat.native.didBecomeActive"),
        powerStateDidChange: .NSProcessInfoPowerStateDidChange
    )
    #endif
}

/// Expo-free iOS lifecycle driver combining `GoatBackgroundGraceSubscriber` (5s `willResignActive` grace task)
/// and `GoatBackgroundQuiesceModule` (`didEnterBackground` / `willEnterForeground` + 10s/30s quiesce marks + Low Power Mode).
///
/// Observes ALL FOUR `UIApplication` lifecycle notifications (`willResignActive`, `didEnterBackground`,
/// `willEnterForeground`, `didBecomeActive`) so scene-based SwiftUI apps (`UIApplicationSceneManifest`)
/// never miss `willResignActive` / `didBecomeActive`. Transitions are deduplicated so delegate + notification
/// calls never double-fire.
public final class GoatSuspensionDriver: @unchecked Sendable {
    public let target: any SuspensionQuiesceTarget
    public let policy: SQLiteSuspensionPolicy
    private let taskRunner: any SuspensionBackgroundTaskRunner
    private let graceScheduler: any SuspensionTimerScheduler
    private let marksScheduler: any SuspensionTimerScheduler
    private let notificationCenter: NotificationCenter
    private let notifications: SuspensionLifecycleNotifications
    private let lowPowerModeProvider: @Sendable () -> Bool

    private let lock = NSLock()
    private var onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)?
    private var onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)?
    private var observedState: SuspensionLifecycleState = .active
    private var graceGeneration: UInt64 = 0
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
        notifications: SuspensionLifecycleNotifications? = nil,
        onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)? = nil,
        onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)? = nil,
        lowPowerModeProvider: @escaping @Sendable () -> Bool = { ProcessInfo.processInfo.isLowPowerModeEnabled }
    ) {
        self.target = target
        self.taskRunner = taskRunner
        self.policy = policy
        self.graceScheduler = graceScheduler
        self.marksScheduler = marksScheduler
        self.notificationCenter = notificationCenter
        if let notifications {
            self.notifications = notifications
        } else {
            #if canImport(UIKit)
            self.notifications = .uiKitDefault
            #else
            self.notifications = .platformDefault
            #endif
        }
        self.onQuiesceMark = onQuiesceMark
        self.onLowPowerModeChanged = onLowPowerModeChanged
        self.lowPowerModeProvider = lowPowerModeProvider
    }

    /// Replaces the 10s/30s quiesce-mark and Low Power Mode handlers after initialization.
    public func setQuiesceHandlers(
        onQuiesceMark: (@Sendable (_ markMs: Int, _ lowPowerMode: Bool) -> Void)?,
        onLowPowerModeChanged: (@Sendable (_ lowPowerMode: Bool) -> Void)?
    ) {
        lock.withLock {
            self.onQuiesceMark = onQuiesceMark
            self.onLowPowerModeChanged = onLowPowerModeChanged
        }
    }

    public var isLowPowerModeEnabled: Bool {
        lowPowerModeProvider()
    }

    deinit {
        stopObservingLifecycle()
    }

    public var hasOpenGraceTask: Bool {
        lock.withLock { graceTaskID != nil }
    }

    /// Call from `UIApplicationDelegate.application(_:didFinishLaunchingWithOptions:)`.
    public func handleDidFinishLaunching(inBackground: Bool) {
        lock.withLock {
            observedState = inBackground ? .background : .active
        }
        target.launched(inBackground: inBackground)
        startObservingLifecycle()
    }

    /// Triggered by `UIApplication.willResignActiveNotification` (and safely idempotent if also called via delegate).
    public func handleWillResignActive() {
        let shouldDispatch = lock.withLock { () -> Bool in
            guard observedState == .active else { return false }
            observedState = .inactive
            return true
        }
        guard shouldDispatch else { return }

        target.willResignActive()

        let generation: UInt64? = lock.withLock {
            guard graceTaskID == nil else { return nil }
            graceGeneration &+= 1
            return graceGeneration
        }
        guard let generation else { return }

        guard let taskID = taskRunner.begin(name: "GOAT connection grace", expiration: { [weak self] in
            self?.handleGraceExpiration(expectedGeneration: generation)
        }) else {
            return
        }

        let timer = graceScheduler.schedule(after: policy.resignActiveGraceSeconds) { [weak self] in
            self?.endGraceTask(expectedGeneration: generation)
        }

        let raced = lock.withLock { () -> Bool in
            guard graceTaskID == nil && observedState != .active && graceGeneration == generation else {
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

    /// Triggered by `UIApplication.didEnterBackgroundNotification`.
    public func handleDidEnterBackground() {
        let shouldDispatch = lock.withLock { () -> Bool in
            guard observedState != .background else { return false }
            observedState = .background
            return true
        }
        guard shouldDispatch else { return }

        target.didEnterBackground(tasks: taskRunner, deadlineMs: policy.backgroundQuiesceDeadlineMs)
        scheduleQuiesceMarks()
    }

    /// Triggered by `UIApplication.willEnterForegroundNotification`.
    public func handleWillEnterForeground() {
        let shouldDispatch = lock.withLock { () -> Bool in
            guard observedState == .background else { return false }
            observedState = .inactive
            return true
        }
        guard shouldDispatch else { return }

        cancelQuiesceMarks()
        target.willEnterForeground()
    }

    /// Triggered by `UIApplication.didBecomeActiveNotification` (and safely idempotent if also called via delegate).
    public func handleDidBecomeActive() {
        let shouldDispatch = lock.withLock { () -> Bool in
            guard observedState != .active else { return false }
            observedState = .active
            return true
        }
        guard shouldDispatch else { return }

        cancelQuiesceMarks()
        target.didBecomeActive()
        endGraceTask()
    }

    /// Registers `NotificationCenter` observers for all 4 app lifecycle phases plus Low Power Mode.
    public func startObservingLifecycle() {
        let alreadyRegistered = lock.withLock { !notificationObservers.isEmpty }
        guard !alreadyRegistered else { return }

        let newObservers: [any NSObjectProtocol] = [
            notificationCenter.addObserver(
                forName: notifications.willResignActive,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleWillResignActive()
            },
            notificationCenter.addObserver(
                forName: notifications.didEnterBackground,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleDidEnterBackground()
            },
            notificationCenter.addObserver(
                forName: notifications.willEnterForeground,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleWillEnterForeground()
            },
            notificationCenter.addObserver(
                forName: notifications.didBecomeActive,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.handleDidBecomeActive()
            },
            notificationCenter.addObserver(
                forName: notifications.powerStateDidChange,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                guard let self else { return }
                let lowPower = self.lowPowerModeProvider()
                let handler = self.lock.withLock { self.onLowPowerModeChanged }
                handler?(lowPower)
            },
        ]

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

    private func handleGraceExpiration(expectedGeneration: UInt64) {
        let (taskID, timer) = lock.withLock { () -> (Int?, (any SuspensionCancellable)?) in
            guard graceGeneration == expectedGeneration, let currentTask = graceTaskID else {
                return (nil, nil)
            }
            let currentTimer = graceTimer
            graceGeneration &+= 1
            graceTaskID = nil
            graceTimer = nil
            return (currentTask, currentTimer)
        }
        // Stale expiration callback from an earlier grace generation: reject BOTH side effects.
        guard let taskID else { return }
        timer?.cancel()
        target.backgroundTimeExpiring()
        taskRunner.end(taskID)
    }

    private func endGraceTask(expectedGeneration: UInt64? = nil) {
        let (taskID, timer) = lock.withLock { () -> (Int?, (any SuspensionCancellable)?) in
            if let expectedGeneration, graceGeneration != expectedGeneration {
                return (nil, nil)
            }
            let currentTask = graceTaskID
            let currentTimer = graceTimer
            graceGeneration &+= 1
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
                let (stillValid, handler) = self.lock.withLock {
                    (self.isBackgrounded && self.marksGeneration == generation, self.onQuiesceMark)
                }
                guard stillValid else { return }
                handler?(markMs, self.lowPowerModeProvider())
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
