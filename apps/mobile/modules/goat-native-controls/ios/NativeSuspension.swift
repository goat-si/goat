import Foundation

/// Something native that holds files iOS must see closed before it suspends the app (PRD Part 12 P12-15): the Rust
/// conversation cache's SQLite connections, whose WAL locks get a suspended app killed with 0xdead10cc.
///
/// NativeSuspension calls every method on its own serial lifecycle queue, in the order the app lifecycle happened,
/// never on the main thread. Each call may block for its bounded work (the cache's drain: 20 ms plus the close).
public protocol SuspensionParticipant: AnyObject, Sendable {
  /// willResignActive: refuse optional work.
  func willResignActive()
  /// didEnterBackground: finish or cancel admitted work and close every file handle; return once closed.
  func didEnterBackground()
  /// The background task is about to expire: close now.
  func backgroundTimeExpiring()
  /// willEnterForeground.
  func willEnterForeground()
  /// didBecomeActive.
  func didBecomeActive()
  /// No open file handle and no lock: the app may be suspended.
  var isQuiescent: Bool { get }
}

/// Begins and ends the background task that covers the close: UIApplication in the app, a recorder in tests.
public protocol BackgroundTaskRunner: AnyObject, Sendable {
  /// A new task, or nil when iOS refuses one. iOS calls expiration on the main thread when background time runs out.
  func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int?
  func end(_ task: Int)
}

/// Where the app is in its lifecycle, as the hooks below last reported it.
public enum AppLifecycleState: Sendable, Equatable {
  case active
  case inactive
  case background
}

/// Drives every SuspensionParticipant from the app lifecycle (iOS hooks: GoatBackgroundGraceSubscriber and
/// GoatBackgroundQuiesceModule). With no participant, which is every build where mobile.conversationCache is "off",
/// the hooks only record the state: no queue work, no background task. Android twin: goat-pen's NativeSuspension.kt.
///
/// The background task starts at didEnterBackground only when a participant exists and ends only after every
/// participant reports quiescent, or when background time expires, after the participants were told to close now
/// (on the lifecycle queue, so after a running drain; the drain is bounded and never needs shortening there).
/// A participant that registers is brought to the current state before register returns, so a cache started in the
/// background never opens. No hook waits on another thread: the hooks enqueue and return.
public final class NativeSuspension: @unchecked Sendable {
  public static let shared = NativeSuspension()

  private struct OpenTask {
    let id: Int
    let runner: BackgroundTaskRunner
    /// The background this task covers; a drain from an earlier background never ends it.
    let epoch: UInt64
  }

  private let lock = NSLock()
  private let queue: DispatchQueue
  private let endQueue: DispatchQueue
  private var participants: [ObjectIdentifier: any SuspensionParticipant] = [:]
  private var order: [ObjectIdentifier] = []
  private var state: AppLifecycleState = .active
  private var backgroundEpoch: UInt64 = 0
  private var task: OpenTask?

  /// endQueue runs UIApplication.endBackgroundTask (main in the app).
  public init(
    queue: DispatchQueue = DispatchQueue(label: "si.goat.native-suspension", qos: .userInitiated),
    endQueue: DispatchQueue = .main
  ) {
    self.queue = queue
    self.endQueue = endQueue
  }

  public var currentState: AppLifecycleState {
    lock.lock()
    defer { lock.unlock() }
    return state
  }

  public var participantCount: Int {
    lock.lock()
    defer { lock.unlock() }
    return participants.count
  }

  /// A background task is open now.
  public var hasOpenTask: Bool {
    lock.lock()
    defer { lock.unlock() }
    return task != nil
  }

  /// The state at launch (a background launch: silent push, background fetch), before any participant registers.
  public func launched(inBackground: Bool) {
    lock.lock()
    state = inBackground ? .background : .active
    lock.unlock()
  }

  /// Adds a participant and brings it to the current state at once, on the caller's thread and under the registry
  /// lock, so it never runs work in a state it has not been told about (a background launch, a cache started while
  /// resigning). Register a participant before it opens anything: that catch-up call must not block, and it must not
  /// call back into NativeSuspension. False when already registered.
  @discardableResult
  public func register(_ participant: any SuspensionParticipant) -> Bool {
    let id = ObjectIdentifier(participant)
    lock.lock()
    defer { lock.unlock() }
    if participants[id] != nil { return false }
    switch state {
    case .active:
      break
    case .inactive:
      participant.willResignActive()
    case .background:
      participant.didEnterBackground()
    }
    participants[id] = participant
    order.append(id)
    return true
  }

  /// Stops calling the participant. A call already queued for it still runs.
  @discardableResult
  public func unregister(_ participant: any SuspensionParticipant) -> Bool {
    let id = ObjectIdentifier(participant)
    lock.lock()
    defer { lock.unlock() }
    guard participants.removeValue(forKey: id) != nil else { return false }
    order.removeAll { $0 == id }
    return true
  }

  private func snapshotLocked() -> [any SuspensionParticipant] {
    order.compactMap { participants[$0] }
  }

  /// Runs on the lifecycle queue after the queued calls before it. Tests wait on it.
  public func afterQueuedCalls(_ work: @escaping @Sendable () -> Void) {
    queue.async(execute: work)
  }

  // MARK: Hooks (main thread in the app)

  /// UIApplication willResignActive.
  public func willResignActive() {
    lock.lock()
    if state == .active { state = .inactive }
    let current = snapshotLocked()
    lock.unlock()
    guard !current.isEmpty else { return }
    queue.async {
      for participant in current { participant.willResignActive() }
    }
  }

  /// UIApplication didEnterBackground: begins the task (when a participant exists), drains every participant on the
  /// lifecycle queue, and ends the task once all of them are quiescent.
  public func didEnterBackground(tasks: BackgroundTaskRunner) {
    lock.lock()
    state = .background
    backgroundEpoch &+= 1
    let epoch = backgroundEpoch
    let current = snapshotLocked()
    let needsTask = !current.isEmpty && task == nil
    lock.unlock()
    guard !current.isEmpty else { return }
    if needsTask, let id = tasks.begin(name: "GOAT cache close", expiration: { [weak self] in self?.backgroundTimeExpiring() }) {
      lock.lock()
      if task == nil {
        task = OpenTask(id: id, runner: tasks, epoch: epoch)
        lock.unlock()
      } else {
        lock.unlock()
        endQueue.async { tasks.end(id) }
      }
    } else {
      lock.lock()
      if let open = task { task = OpenTask(id: open.id, runner: open.runner, epoch: epoch) }
      lock.unlock()
    }
    queue.async { [weak self] in
      for participant in current { participant.didEnterBackground() }
      if current.allSatisfy({ $0.isQuiescent }) {
        self?.endTask(epoch: epoch)
      }
    }
  }

  /// The background task's expiration handler (main thread): every participant closes now on the lifecycle queue,
  /// then the task ends whatever they report, as iOS requires.
  public func backgroundTimeExpiring() {
    lock.lock()
    let current = snapshotLocked()
    let inBackground = state == .background
    lock.unlock()
    queue.async { [weak self] in
      if inBackground {
        for participant in current { participant.backgroundTimeExpiring() }
      }
      self?.endTask(epoch: nil)
    }
  }

  /// UIApplication willEnterForeground: the app will not be suspended now, so an open task ends.
  public func willEnterForeground() {
    lock.lock()
    state = .inactive
    backgroundEpoch &+= 1
    let current = snapshotLocked()
    lock.unlock()
    endTask(epoch: nil)
    guard !current.isEmpty else { return }
    queue.async {
      for participant in current { participant.willEnterForeground() }
    }
  }

  /// UIApplication didBecomeActive.
  public func didBecomeActive() {
    lock.lock()
    state = .active
    let current = snapshotLocked()
    lock.unlock()
    guard !current.isEmpty else { return }
    queue.async {
      for participant in current { participant.didBecomeActive() }
    }
  }

  /// Ends the open task when it covers epoch (nil: whichever task is open).
  private func endTask(epoch: UInt64?) {
    lock.lock()
    guard let open = task, epoch == nil || open.epoch == epoch else {
      lock.unlock()
      return
    }
    task = nil
    lock.unlock()
    endQueue.async { open.runner.end(open.id) }
  }
}
