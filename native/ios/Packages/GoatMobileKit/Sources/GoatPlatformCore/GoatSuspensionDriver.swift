import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Shared background quiesce marks aligned with Android's BackgroundQuiesce policy:
/// 10s peer release, 30s direct socket close.
public enum GoatBackgroundQuiescePolicy {
  public static let peerReleaseMs = 10_000
  public static let directCloseMs = 30_000
  public static let marksMs: [Int] = [peerReleaseMs, directCloseMs]
  /// Grace window after willResignActive so connections flush cleanly without risking 0xdead10cc.
  public static let resignGraceSeconds: TimeInterval = 5.0
}

/// Expo-free lifecycle driver for `NativeSuspension` (preventing iOS `0xdead10cc` SQLite suspension crashes)
/// plus 10s / 30s background quiesce marks and Low Power Mode reporting.
///
/// Replaces the Expo-only lifecycle glue (`GoatBackgroundGraceSubscriber` + `GoatBackgroundQuiesceModule`)
/// for standalone native iOS apps (`apps/mobile-ios`). Every state transition is lock-guarded and
/// delegates participant work onto `NativeSuspension`'s own serial lifecycle queue; no call ever
/// parks the calling thread.
public final class GoatSuspensionDriver: @unchecked Sendable {
  public struct QuiesceMarkEvent: Sendable, Equatable {
    public let markMs: Int
    public let lowPowerMode: Bool

    public init(markMs: Int, lowPowerMode: Bool) {
      self.markMs = markMs
      self.lowPowerMode = lowPowerMode
    }
  }

  private let suspension: NativeSuspension
  private let tasks: any BackgroundTaskRunner
  private let graceQueue: DispatchQueue
  private let quiesceQueue: DispatchQueue
  private let graceDuration: TimeInterval
  private let marksMs: [Int]
  private let lowPowerProvider: @Sendable () -> Bool

  private let lock = NSLock()
  private var graceTaskId: Int?
  private var graceTimeout: DispatchWorkItem?
  private var isBackgrounded = false
  private var quiesceGeneration: UInt64 = 0
  private var scheduledMarks: [DispatchWorkItem] = []
  private var onQuiesceMark: (@Sendable (QuiesceMarkEvent) -> Void)?
  private var onLowPowerChange: (@Sendable (Bool) -> Void)?
  private var started = false
  #if canImport(UIKit)
  private var observers: [NSObjectProtocol] = []
  private var observedNotificationCenter: NotificationCenter?
  #endif

  public init(
    suspension: NativeSuspension = .shared,
    tasks: any BackgroundTaskRunner,
    graceQueue: DispatchQueue = .main,
    quiesceQueue: DispatchQueue = DispatchQueue(label: "si.goat.suspension-driver.quiesce", qos: .utility),
    graceDuration: TimeInterval = GoatBackgroundQuiescePolicy.resignGraceSeconds,
    marksMs: [Int] = GoatBackgroundQuiescePolicy.marksMs,
    lowPowerProvider: @escaping @Sendable () -> Bool = { ProcessInfo.processInfo.isLowPowerModeEnabled }
  ) {
    self.suspension = suspension
    self.tasks = tasks
    self.graceQueue = graceQueue
    self.quiesceQueue = quiesceQueue
    self.graceDuration = graceDuration
    self.marksMs = marksMs
    self.lowPowerProvider = lowPowerProvider
  }

  deinit {
    stop()
  }

  /// Registers optional observers for 10s/30s quiesce marks and Low Power Mode changes.
  public func setCallbacks(
    onQuiesceMark: (@Sendable (QuiesceMarkEvent) -> Void)? = nil,
    onLowPowerChange: (@Sendable (Bool) -> Void)? = nil
  ) {
    lock.lock()
    self.onQuiesceMark = onQuiesceMark
    self.onLowPowerChange = onLowPowerChange
    lock.unlock()
  }

  /// Call once at launch (e.g., `application(_:didFinishLaunchingWithOptions:)` or SwiftUI App init)
  /// before any `SuspensionParticipant` opens a SQLite connection.
  public func handleDidFinishLaunching(inBackground: Bool) {
    suspension.launched(inBackground: inBackground)
  }

  /// `UIApplication.willResignActiveNotification`: notifies `NativeSuspension` first (pausing writes),
  /// then acquires a bounded background grace task whose expiration handler triggers immediate
  /// `backgroundTimeExpiring()` close.
  public func handleWillResignActive() {
    suspension.willResignActive()
    lock.lock()
    if graceTaskId != nil {
      lock.unlock()
      return
    }
    lock.unlock()

    guard let id = tasks.begin(name: "GOAT connection grace", expiration: { [weak self] in
      self?.handleGraceTaskExpired()
    }) else {
      return
    }

    let timeout = DispatchWorkItem { [weak self] in
      self?.endGraceTask(expectedId: id)
    }

    var duplicate = false
    lock.lock()
    if graceTaskId == nil {
      graceTaskId = id
      graceTimeout = timeout
    } else {
      duplicate = true
    }
    lock.unlock()

    if duplicate {
      graceQueue.async { [tasks] in tasks.end(id) }
      return
    }
    graceQueue.asyncAfter(deadline: .now() + graceDuration, execute: timeout)
  }

  /// `UIApplication.didEnterBackgroundNotification`: runs `NativeSuspension.didEnterBackground(tasks:)`
  /// under a dedicated background task covering SQLite quiesce & close, and schedules 10s/30s marks.
  public func handleDidEnterBackground() {
    suspension.didEnterBackground(tasks: tasks)
    scheduleQuiesceMarks()
  }

  /// `UIApplication.willEnterForegroundNotification`: cancels pending quiesce marks and notifies
  /// `NativeSuspension` so participants may reopen lazily.
  public func handleWillEnterForeground() {
    suspension.willEnterForeground()
    cancelQuiesceMarks()
  }

  /// `UIApplication.didBecomeActiveNotification`: resumes active state and releases any open grace task.
  public func handleDidBecomeActive() {
    suspension.didBecomeActive()
    endGraceTask(expectedId: nil)
  }

  /// Explicit expiration hook (used by the grace task expiration handler and unit tests).
  public func handleGraceTaskExpired() {
    suspension.backgroundTimeExpiring()
    endGraceTask(expectedId: nil)
  }

  /// Dispatches a Low Power Mode notification to any registered listener.
  public func handleLowPowerModeChanged() {
    let enabled = lowPowerProvider()
    lock.lock()
    let callback = onLowPowerChange
    lock.unlock()
    callback?(enabled)
  }

  /// Cancels pending timers and removes any OS notification observers.
  public func stop() {
    endGraceTask(expectedId: nil)
    cancelQuiesceMarks()
    #if canImport(UIKit)
    lock.lock()
    let existing = observers
    let center = observedNotificationCenter ?? .default
    observers.removeAll()
    observedNotificationCenter = nil
    started = false
    lock.unlock()
    for observer in existing {
      center.removeObserver(observer)
    }
    #else
    lock.lock()
    started = false
    lock.unlock()
    #endif
  }

  private func endGraceTask(expectedId: Int?) {
    lock.lock()
    guard let openId = graceTaskId, expectedId == nil || expectedId == openId else {
      lock.unlock()
      return
    }
    let timeout = graceTimeout
    graceTaskId = nil
    graceTimeout = nil
    lock.unlock()

    timeout?.cancel()
    graceQueue.async { [tasks] in
      tasks.end(openId)
    }
  }

  private func scheduleQuiesceMarks() {
    let items: [(Int, DispatchWorkItem)]
    lock.lock()
    if isBackgrounded {
      lock.unlock()
      return
    }
    isBackgrounded = true
    quiesceGeneration &+= 1
    let generation = quiesceGeneration
    items = marksMs.map { markMs in
      let item = DispatchWorkItem { [weak self] in
        guard let self else { return }
        self.lock.lock()
        let active = self.isBackgrounded && self.quiesceGeneration == generation
        let callback = self.onQuiesceMark
        self.lock.unlock()
        guard active else { return }
        callback?(QuiesceMarkEvent(markMs: markMs, lowPowerMode: self.lowPowerProvider()))
      }
      return (markMs, item)
    }
    scheduledMarks = items.map(\.1)
    lock.unlock()

    for (markMs, item) in items {
      quiesceQueue.asyncAfter(deadline: .now() + .milliseconds(markMs), execute: item)
    }
  }

  private func cancelQuiesceMarks() {
    lock.lock()
    isBackgrounded = false
    quiesceGeneration &+= 1
    let items = scheduledMarks
    scheduledMarks.removeAll()
    lock.unlock()

    for item in items {
      item.cancel()
    }
  }
}

#if canImport(UIKit)
/// `UIApplication` background task runner for `NativeSuspension` and `GoatSuspensionDriver`.
/// Both `begin` and `end` execute on the main actor.
public final class UIKitBackgroundTasks: BackgroundTaskRunner, @unchecked Sendable {
  public static let shared = UIKitBackgroundTasks()

  public init() {}

  public func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
    MainActor.assumeIsolated {
      let task = UIApplication.shared.beginBackgroundTask(withName: name, expirationHandler: expiration)
      return task == .invalid ? nil : task.rawValue
    }
  }

  public func end(_ task: Int) {
    MainActor.assumeIsolated {
      UIApplication.shared.endBackgroundTask(UIBackgroundTaskIdentifier(rawValue: task))
    }
  }
}

public extension GoatSuspensionDriver {
  /// Process-wide driver backed by `NativeSuspension.shared` and `UIKitBackgroundTasks.shared`.
  static let shared = GoatSuspensionDriver(
    suspension: .shared,
    tasks: UIKitBackgroundTasks.shared
  )

  /// Subscribes to `UIApplication` lifecycle notifications and Low Power Mode changes on the main
  /// queue and records the initial launch state. Safe to call multiple times (idempotent).
  @MainActor
  func startObservingApplication(
    _ application: UIApplication? = nil,
    notificationCenter: NotificationCenter = .default
  ) {
    let app = application ?? UIApplication.shared
    lock.lock()
    if started {
      lock.unlock()
      return
    }
    started = true
    lock.unlock()

    handleDidFinishLaunching(inBackground: app.applicationState == .background)

    let willResign = notificationCenter.addObserver(
      forName: UIApplication.willResignActiveNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.handleWillResignActive()
    }
    let didEnterBg = notificationCenter.addObserver(
      forName: UIApplication.didEnterBackgroundNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.handleDidEnterBackground()
    }
    let willEnterFg = notificationCenter.addObserver(
      forName: UIApplication.willEnterForegroundNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.handleWillEnterForeground()
    }
    let didBecomeActive = notificationCenter.addObserver(
      forName: UIApplication.didBecomeActiveNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.handleDidBecomeActive()
    }
    let powerState = notificationCenter.addObserver(
      forName: Notification.Name.NSProcessInfoPowerStateDidChange,
      object: nil,
      queue: nil
    ) { [weak self] _ in
      self?.handleLowPowerModeChanged()
    }

    lock.lock()
    if started {
      observers = [willResign, didEnterBg, willEnterFg, didBecomeActive, powerState]
      observedNotificationCenter = notificationCenter
      lock.unlock()
    } else {
      lock.unlock()
      for observer in [willResign, didEnterBg, willEnterFg, didBecomeActive, powerState] {
        notificationCenter.removeObserver(observer)
      }
    }
  }
}
#endif
