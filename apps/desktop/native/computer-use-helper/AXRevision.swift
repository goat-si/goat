import Foundation

/// One persistent observer for one process. Its callback only counts: it makes no accessibility
/// request and does not guess which window changed, so any change in the app makes every tree read
/// before it too old to stand for the present.
final class WindowAXRevision: AXRevisionSource {
  static let extra = ["AXCreated", "AXSelectedRowsChanged", "AXRowExpanded", "AXRowCollapsed"]

  let id = String(UUID().uuidString.prefix(8)).lowercased()
  private let pid: Int32
  private let api: WindowAXFunctions
  private let executor: WindowAXExecutor
  private let secureInput: () -> Bool
  private let watchExit: (@escaping () -> Void) -> (() -> Void)
  private let lock = NSLock()
  private var active = true
  private var started = false
  private var ready = false
  private var count: UInt64 = 0
  private var ended: (() -> Void)?
  private var subscription: WindowAXSubscription?
  private var cancelExit: (() -> Void)?
  // Confined to the observer thread.
  private var app: WindowAXElement?
  private var focus: WindowAXElement?
  private var focusID = 0

  init(pid: Int32, api: WindowAXFunctions, executor: WindowAXExecutor,
    secureInput: @escaping () -> Bool, watchExit: @escaping (@escaping () -> Void) -> (() -> Void)) {
    self.pid = pid
    self.api = api
    self.executor = executor
    self.secureInput = secureInput
    self.watchExit = watchExit
  }

  private var isActive: Bool { lock.lock(); defer { lock.unlock() }; return active }

  func start(ended: @escaping () -> Void) {
    lock.lock()
    guard active, !started else { lock.unlock(); return }
    started = true
    self.ended = ended
    lock.unlock()
    executor.start { [self] in setup() }
    let cancel = watchExit { [weak self] in self?.finish(notify: true) }
    lock.lock()
    let live = active
    if live { cancelExit = cancel }
    lock.unlock()
    if !live { cancel() }
  }

  func stop() { finish(notify: false) }

  private func finish(notify: Bool) {
    lock.lock()
    guard active else { lock.unlock(); return }
    active = false
    ready = false
    let callback = notify ? ended : nil
    ended = nil
    let observer = subscription
    let cancel = cancelExit
    cancelExit = nil
    let wasStarted = started
    lock.unlock()
    // Local and immediate: no callback counts after this, even while the thread is busy.
    observer?.invalidate()
    cancel?()
    if wasStarted { executor.enqueue { [self] in cleanup() } }
    callback?()
  }

  private func cleanup() {
    lock.lock()
    let observer = subscription
    subscription = nil
    lock.unlock()
    observer?.invalidate()
    observer?.detach()
    app = nil
    focus = nil
    executor.finish()
  }

  private func setup() {
    guard isActive else { return }
    guard api.trusted(), let app = api.application(pid),
      let observer = api.observer(pid, { [weak self] _, _ in self?.note() })
    else { return finish(notify: true) }
    self.app = app
    lock.lock()
    subscription = observer
    let live = active
    lock.unlock()
    guard live else { observer.invalidate(); return }
    for name in WindowAXWatch.required {
      guard isActive else { return }
      guard observer.add(app, notification: name) else { return finish(notify: true) }
    }
    for name in WindowAXWatch.optional + Self.extra {
      guard isActive else { return }
      if case .failed = observer.addOptional(app, notification: name) { return finish(notify: true) }
    }
    observer.attach()
    lock.lock()
    ready = active
    lock.unlock()
  }

  private func note() {
    lock.lock()
    count += 1
    lock.unlock()
  }

  func probe(window: UInt32, _ done: @escaping (AXRevisionProbe?) -> Void) {
    guard isActive else { return done(nil) }
    executor.enqueue { [self] in done(look(window)) }
  }

  private func look(_ window: UInt32) -> AXRevisionProbe? {
    lock.lock()
    let live = active && ready
    lock.unlock()
    guard live, let app, api.trusted(), !secureInput(), api.ownerPID(window) == pid,
      case .element(let focused) = api.attribute(app, "AXFocusedUIElement"), isPlain(focused)
    else { return nil }
    if focus?.same(focused) != true { focus = focused; focusID += 1 }
    // Callbacks already waiting for this thread belong to the time this answer speaks about.
    guard executor.drainPending() else { return nil }
    lock.lock()
    defer { lock.unlock() }
    return active && ready ? AXRevisionProbe(count: count, focus: focusID) : nil
  }

  /// The rule the settle check applies to a focused element itself.
  private func isPlain(_ element: WindowAXElement) -> Bool {
    guard case .string(let role) = api.attribute(element, "AXRole"), !role.isEmpty,
      role != "AXUnknown", role != "AXSecureTextField"
    else { return false }
    switch api.attribute(element, "AXSubrole") {
    case .string(let subrole): return subrole != "AXSecureTextField"
    case .absent, .unsupported: return role != "AXTextField"
    default: return false
    }
  }
}
