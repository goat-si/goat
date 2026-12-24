import Foundation

// P12-15: the conversation cache host under NativeSuspension, against the real library. 50 lifecycle cycles through
// the same hooks the app calls; the background task ends only after the host holds no connection; an expiration ends
// a task a stuck participant kept open; a participant that registers during a background launch stays closed; the
// database files carry completeUntilFirstUserAuthentication.

/// Records background tasks; checks at every end that the participants it guards are quiescent.
final class RecordingTasks: BackgroundTaskRunner, @unchecked Sendable {
  private let condition = NSCondition()
  private var nextId = 1
  private var begun = 0
  private var ended: [Int] = []
  private var endedWhileOpen = 0
  private var expirations: [@Sendable () -> Void] = []
  var quiescent: @Sendable () -> Bool = { true }

  func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
    condition.lock()
    defer { condition.unlock() }
    begun += 1
    nextId += 1
    expirations.append(expiration)
    return nextId
  }

  func end(_ task: Int) {
    let quiet = quiescent()
    condition.lock()
    ended.append(task)
    if !quiet { endedWhileOpen += 1 }
    condition.broadcast()
    condition.unlock()
  }

  var begunCount: Int { condition.lock(); defer { condition.unlock() }; return begun }
  var endedCount: Int { condition.lock(); defer { condition.unlock() }; return ended.count }
  var endedBeforeQuiescent: Int { condition.lock(); defer { condition.unlock() }; return endedWhileOpen }

  /// The expiration handler iOS would call for the last task.
  func expireLast() {
    condition.lock()
    let last = expirations.last
    condition.unlock()
    last?()
  }

  /// Waits at most 10 s until count tasks have ended.
  func waitEnded(_ count: Int) -> Bool {
    let deadline = Date().addingTimeInterval(10)
    condition.lock()
    defer { condition.unlock() }
    while ended.count < count {
      if !condition.wait(until: deadline) { return ended.count >= count }
    }
    return true
  }
}

/// A participant whose close never finishes until the expiration handler tells it to close now.
final class StuckParticipant: SuspensionParticipant, @unchecked Sendable {
  private let lock = NSLock()
  private var expired = false
  func willResignActive() {}
  func didEnterBackground() {}
  func backgroundTimeExpiring() { lock.lock(); expired = true; lock.unlock() }
  func willEnterForeground() {}
  func didBecomeActive() {}
  var isQuiescent: Bool { lock.lock(); defer { lock.unlock() }; return expired }
}

/// Every call queued on the suspension's lifecycle queue so far has run.
func settle(_ suspension: NativeSuspension) {
  let done = DispatchSemaphore(value: 0)
  suspension.afterQueuedCalls { done.signal() }
  expect(done.wait(timeout: .now() + 10) == .success, "the lifecycle queue drained")
}

func protection(_ url: URL) -> FileProtectionType? {
  (try? FileManager.default.attributesOfItem(atPath: url.path))?[.protectionKey] as? FileProtectionType
}

extension SmokeMain {
  static func conversationCache() throws {
    let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("goat-cache-smoke-\(getpid())")
    defer { try? FileManager.default.removeItem(at: root) }
    let directory = root.appendingPathComponent(GoatConversationCacheHost.directoryName)
    let host = try GoatConversationCacheHost(directory: directory)
    // This smoke opens the conversation cache only, never the shell store beside it.
    let files = GoatConversationCacheHost.databaseFiles(in: directory).filter { $0.lastPathComponent.hasPrefix(GoatConversationCacheHost.fileName) }
    expect(!FileManager.default.fileExists(atPath: files[0].path), "the host opens no file before the first use")
    expect(protection(directory) == .completeUntilFirstUserAuthentication, "directory class: \(String(describing: protection(directory)))")
    expect(
      (try? directory.resourceValues(forKeys: [.isExcludedFromBackupKey]))?.isExcludedFromBackup == true,
      "the cache directory is excluded from backups")

    let tasks = RecordingTasks()
    let suspension = NativeSuspension(endQueue: DispatchQueue(label: "smoke.end-task"))
    // No participant: the hooks only record the state.
    suspension.willResignActive()
    suspension.didEnterBackground(tasks: tasks)
    suspension.willEnterForeground()
    suspension.didBecomeActive()
    expect(tasks.begunCount == 0 && !suspension.hasOpenTask, "no participant, no background task")

    expect(suspension.register(host), "the host registers")
    tasks.quiescent = { host.isQuiescent }
    let text = "{\"text\":\"안녕하세요 😀\"}"
    for cycle in 0..<50 {
      let seq = UInt64(cycle + 1)
      expect(try host.saveBaseline(scope: "thread", seq: seq, payload: text, essential: false) == .saved, "cycle \(cycle): save")
      let loaded = try host.loadBaseline(scope: "thread")
      expect(loaded?.seq == seq && loaded?.payload == text, "cycle \(cycle): load \(String(describing: loaded))")
      expect(!host.isQuiescent, "cycle \(cycle): open while active")
      if cycle == 0 {
        for file in files {
          expect(FileManager.default.fileExists(atPath: file.path), "\(file.lastPathComponent) exists once open")
          expect(protection(file) == .completeUntilFirstUserAuthentication, "\(file.lastPathComponent) class: \(String(describing: protection(file)))")
        }
      }
      if cycle == 1 {
        // The files exist now, so the return re-applied the class and the backup exclusion to each of them.
        for file in files {
          expect(protection(file) == .completeUntilFirstUserAuthentication, "\(file.lastPathComponent) class after a return")
          expect(
            (try? file.resourceValues(forKeys: [.isExcludedFromBackupKey]))?.isExcludedFromBackup == true,
            "\(file.lastPathComponent) is excluded from backups")
        }
      }

      suspension.willResignActive()
      settle(suspension)
      expect(
        try host.saveBaseline(scope: "thread", seq: seq, payload: text, essential: false) == .deferred(reason: "paused"),
        "cycle \(cycle): optional save deferred while resigning")
      expect(try host.saveBaseline(scope: "thread", seq: seq, payload: text, essential: true) == .saved, "cycle \(cycle): essential save")

      suspension.didEnterBackground(tasks: tasks)
      expect(tasks.waitEnded(cycle + 1), "cycle \(cycle): the background task ended")
      expect(host.isQuiescent, "cycle \(cycle): no connection after the background task")
      if cycle == 0 {
        // Marked on the first background, before the app can be suspended with them.
        for file in files where FileManager.default.fileExists(atPath: file.path) {
          expect(
            (try? file.resourceValues(forKeys: [.isExcludedFromBackupKey]))?.isExcludedFromBackup == true,
            "\(file.lastPathComponent) is excluded from backups after the first background")
        }
      }
      expect(
        try host.saveBaseline(scope: "thread", seq: seq, payload: text, essential: true) == .deferred(reason: "suspended"),
        "cycle \(cycle): nothing admitted in the background")

      suspension.willEnterForeground()
      suspension.didBecomeActive()
      settle(suspension)
      expect(host.cache.generation() == UInt64(cycle) + 2, "cycle \(cycle): one generation per return, got \(host.cache.generation())")
    }
    expect(tasks.begunCount == 50 && tasks.endedBeforeQuiescent == 0, "50 tasks, each ended only when quiescent: \(tasks.endedBeforeQuiescent)")

    // A participant that cannot close keeps the task open until it expires; expiration tells it to close now and ends it.
    let stuck = StuckParticipant()
    let stuckTasks = RecordingTasks()
    let stuckSuspension = NativeSuspension(endQueue: DispatchQueue(label: "smoke.end-stuck"))
    stuckSuspension.register(stuck)
    stuckSuspension.willResignActive()
    stuckSuspension.didEnterBackground(tasks: stuckTasks)
    settle(stuckSuspension)
    expect(stuckSuspension.hasOpenTask && stuckTasks.endedCount == 0, "the task stays open while a participant is not quiescent")
    stuckTasks.expireLast()
    expect(stuckTasks.waitEnded(1), "the expiration ends the task")
    expect(stuck.isQuiescent, "the expiration told the participant to close now")

    // A background launch: a host registered then is in the background before register returns, so a save right
    // after it (no wait for the lifecycle queue) is refused and opens nothing.
    let lateDirectory = root.appendingPathComponent("late")
    let late = try GoatConversationCacheHost(directory: lateDirectory)
    // Its lifecycle queue is held, so only a catch-up that register does itself can reach the host before the save.
    let lateQueue = DispatchQueue(label: "smoke.lifecycle-late")
    lateQueue.suspend()
    let launch = NativeSuspension(queue: lateQueue, endQueue: DispatchQueue(label: "smoke.end-late"))
    launch.launched(inBackground: true)
    launch.register(late)
    expect(
      try late.saveBaseline(scope: "thread", seq: 1, payload: text, essential: true) == .deferred(reason: "suspended"),
      "a background launch admits nothing")
    expect(
      !FileManager.default.fileExists(atPath: GoatConversationCacheHost.databaseFiles(in: lateDirectory)[0].path),
      "a background launch creates no database file")
    expect(!launch.hasOpenTask, "a participant registered in the background holds nothing, so no task")
    lateQueue.resume()
    launch.willEnterForeground()
    launch.didBecomeActive()
    settle(launch)
    expect(try late.saveBaseline(scope: "thread", seq: 1, payload: text, essential: false) == .saved, "the first return opens it")
    try late.clear()
    expect(try late.scopes().isEmpty, "clear removes every scope")

    // Started while the app resigns: refused optional work opens nothing, essential work is admitted.
    let resigningDirectory = root.appendingPathComponent("resigning")
    let resigning = try GoatConversationCacheHost(directory: resigningDirectory)
    let resigningQueue = DispatchQueue(label: "smoke.lifecycle-resigning")
    resigningQueue.suspend()
    let inactive = NativeSuspension(queue: resigningQueue, endQueue: DispatchQueue(label: "smoke.end-inactive"))
    inactive.launched(inBackground: false)
    inactive.willResignActive()
    inactive.register(resigning)
    expect(
      try resigning.saveBaseline(scope: "thread", seq: 1, payload: text, essential: false) == .deferred(reason: "paused"),
      "a participant registered while resigning is paused at once")
    expect(
      !FileManager.default.fileExists(atPath: GoatConversationCacheHost.databaseFiles(in: resigningDirectory)[0].path),
      "a refused optional save creates no database file")
    expect(try resigning.saveBaseline(scope: "thread", seq: 1, payload: text, essential: true) == .saved, "essential work is admitted")
    expect(resigning.cache.shutdown().openConnectionsAfter == 0, "close leaves no connection (resigning)")
    resigningQueue.resume()

    expect(suspension.unregister(host), "the host unregisters")
    expect(host.cache.shutdown().openConnectionsAfter == 0, "close leaves no connection")
    expect(late.cache.shutdown().openConnectionsAfter == 0, "close leaves no connection (late)")
    print("smoke: conversation cache ok (50 cycles)")
  }
}
