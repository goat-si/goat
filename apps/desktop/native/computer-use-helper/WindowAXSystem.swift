import ApplicationServices
import Carbon.HIToolbox
import CoreGraphics
import Darwin
import Foundation

// The live AX adapter: a dedicated observer runloop, the system accessibility calls, and the
// AXObserver subscription. Fixtures replace all of this through WindowAXFunctions.
func makeWindowSettleWatch(pid: Int32, windowID: UInt32, permitted: @escaping () -> Bool) -> SettleWatch {
  WindowAXWatch(pid: pid, windowID: windowID, api: SystemWindowAX(), executor: WindowAXRunLoop(),
    permitted: permitted)
}

func makeAXRevisionSource(pid: Int32) -> AXRevisionSource? {
  WindowAXRevision(pid: pid, api: SystemWindowAX(), executor: WindowAXRunLoop(),
    secureInput: { IsSecureEventInputEnabled() },
    watchExit: { exited in
      let source = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: .global())
      source.setEventHandler(handler: exited)
      source.resume()
      return { source.cancel() }
    })
}

final class WindowAXRunLoop: WindowAXExecutor {
  private static let maxDrainPasses = 32
  private let lock = NSLock()
  private var loop: CFRunLoop?
  private var pending: [() -> Void] = []
  private var finished = false

  func start(_ body: @escaping () -> Void) {
    Thread.detachNewThread { [self] in
      let current = CFRunLoopGetCurrent()!
      var context = CFRunLoopSourceContext()
      let keepAlive = CFRunLoopSourceCreate(nil, 0, &context)!
      CFRunLoopAddSource(current, keepAlive, .defaultMode)
      lock.lock()
      let alreadyFinished = finished
      if !alreadyFinished { loop = current }
      let work = alreadyFinished ? [] : pending
      pending = []
      lock.unlock()
      if !alreadyFinished {
        body()
        for item in work { item() }
      }
      lock.lock()
      let shouldRun = !finished
      lock.unlock()
      if shouldRun { CFRunLoopRun() }
      CFRunLoopRemoveSource(current, keepAlive, .defaultMode)
      CFRunLoopSourceInvalidate(keepAlive)
      lock.lock()
      loop = nil
      pending = []
      lock.unlock()
    }
  }

  func enqueue(_ body: @escaping () -> Void) {
    lock.lock()
    defer { lock.unlock() }
    guard !finished else { return }
    if let loop {
      CFRunLoopPerformBlock(loop, CFRunLoopMode.defaultMode.rawValue, body)
      CFRunLoopWakeUp(loop)
    } else { pending.append(body) }
  }

  func finish() {
    lock.lock()
    finished = true
    pending = []
    let activeLoop = loop
    lock.unlock()
    if let activeLoop {
      CFRunLoopStop(activeLoop)
      CFRunLoopWakeUp(activeLoop)
    }
  }

  func drainPending() -> Bool {
    var drained = false
    for _ in 0..<Self.maxDrainPasses {
      if CFRunLoopRunInMode(.defaultMode, 0, true) != .handledSource { drained = true; break }
    }
    lock.lock()
    let ended = finished
    lock.unlock()
    // A finish during a pass stopped only that pass. The thread's own loop must stop as well.
    if ended { CFRunLoopStop(CFRunLoopGetCurrent()) }
    return drained && !ended
  }
}

private final class SystemWindowAX: WindowAXFunctions {
  private func ax(_ element: WindowAXElement) -> AXUIElement? {
    guard CFGetTypeID(element.reference) == AXUIElementGetTypeID() else { return nil }
    return unsafeBitCast(element.reference, to: AXUIElement.self)
  }

  func trusted() -> Bool { AXIsProcessTrusted() }

  func ownerPID(_ windowID: UInt32) -> Int32? {
    guard let rows = CGWindowListCopyWindowInfo(.optionIncludingWindow, windowID) as? [[String: Any]],
      rows.count == 1, let row = rows.first,
      (row[kCGWindowNumber as String] as? NSNumber)?.uint32Value == windowID,
      let owner = row[kCGWindowOwnerPID as String] as? NSNumber
    else { return nil }
    return owner.int32Value
  }

  func application(_ pid: Int32) -> WindowAXElement? {
    let (app, releaseLease) = AXPidRefcountPool.shared.acquireApplication(pid: pid)
    defer { releaseLease() }
    return WindowAXElement(app)
  }

  func pid(_ element: WindowAXElement) -> Int32? {
    guard let element = ax(element) else { return nil }
    var pid: pid_t = 0
    return AXUIElementGetPid(element, &pid) == .success ? pid : nil
  }

  /// Resolves an AXWindow element's CGWindowID strictly via public CoreGraphics + Accessibility APIs
  /// (CGWindowListCopyWindowInfo(.optionAll) + kAXPositionAttribute / kAXSizeAttribute / kAXTitleAttribute).
  /// Strictly public APIs only: matches AX window bounds and title against
  /// `CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID)` via `WindowAXWindowMatch`.
  func windowID(_ element: WindowAXElement) -> UInt32? {
    guard let axElement = ax(element) else { return nil }
    var ownerPid: pid_t = 0
    guard AXUIElementGetPid(axElement, &ownerPid) == .success, ownerPid > 0 else { return nil }
    guard let frame = axWindowFrame(axElement) else { return nil }
    var titleRef: CFTypeRef?
    let title: String? =
      AXIPC.copy(axElement, kAXTitleAttribute, &titleRef) == .success
      ? (titleRef as? String)
      : nil
    let rawWindows =
      CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID) as? [[String: Any]]
    let records = WindowAXWindowMatch.parseRecords(rawWindows)
    let snapshot = PublicAXWindowSnapshot(pid: ownerPid, frame: frame, title: title)
    return WindowAXWindowMatch.matchWindowID(axWindow: snapshot, cgWindows: records)
  }

  private func axWindowFrame(_ element: AXUIElement) -> CGRect? {
    var posRef: CFTypeRef?
    var sizeRef: CFTypeRef?
    guard
      AXIPC.copy(element, kAXPositionAttribute, &posRef) == .success,
      AXIPC.copy(element, kAXSizeAttribute, &sizeRef) == .success,
      let posRef, let sizeRef,
      CFGetTypeID(posRef) == AXValueGetTypeID(),
      CFGetTypeID(sizeRef) == AXValueGetTypeID()
    else { return nil }
    var origin = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(unsafeBitCast(posRef, to: AXValue.self), .cgPoint, &origin),
      AXValueGetValue(unsafeBitCast(sizeRef, to: AXValue.self), .cgSize, &size)
    else { return nil }
    let rect = CGRect(origin: origin, size: size)
    return WindowAXWindowMatch.isValidFrame(rect) ? rect : nil
  }

  func attribute(_ element: WindowAXElement, _ name: String) -> WindowAXAttribute {
    guard let element = ax(element) else { return .failure }
    var value: CFTypeRef?
    let error = AXIPC.copy(element, name, &value)
    if error == .noValue { return .absent }
    if error == .attributeUnsupported { return .unsupported }
    guard error == .success else { return .error(error.rawValue) }
    guard let value else { return .failure }
    if CFGetTypeID(value) == AXUIElementGetTypeID() { return .element(WindowAXElement(value)) }
    if let string = value as? String { return .string(string) }
    if CFGetTypeID(value) == CFBooleanGetTypeID() {
      return .flag(CFBooleanGetValue(unsafeBitCast(value, to: CFBoolean.self)))
    }
    if CFGetTypeID(value) == CFArrayGetTypeID(), let values = value as? [CFTypeRef] {
      guard values.allSatisfy({ CFGetTypeID($0) == AXUIElementGetTypeID() }) else { return .failure }
      return .elements(values.map(WindowAXElement.init))
    }
    return .failure
  }

  func childCount(_ element: WindowAXElement) -> WindowAXCount {
    guard let element = ax(element) else { return .error(AXError.illegalArgument.rawValue) }
    var count: CFIndex = 0
    let error = AXIPC.count(element, kAXChildrenAttribute, &count)
    if error == .noValue { return .absent }
    if error == .attributeUnsupported { return .unsupported }
    return error == .success ? .count(count) : .error(error.rawValue)
  }

  func children(_ element: WindowAXElement, max: Int) -> WindowAXAttribute {
    guard let element = ax(element), max > 0 else { return .failure }
    var values: CFArray?
    let error = AXIPC.copyValues(element, kAXChildrenAttribute, max: max, &values)
    if error == .noValue { return .absent }
    if error == .attributeUnsupported { return .unsupported }
    guard error == .success else { return .error(error.rawValue) }
    guard let list = values as? [CFTypeRef] else { return .failure }
    guard list.allSatisfy({ CFGetTypeID($0) == AXUIElementGetTypeID() }) else { return .failure }
    return .elements(list.map(WindowAXElement.init))
  }

  func observer(_ pid: Int32, _ receive: @escaping (WindowAXElement, String) -> Void)
    -> WindowAXSubscription? {
    SystemWindowAXSubscription(pid: pid, receive: receive)
  }
}

private final class WindowAXCallbackBox {
  var receive: ((WindowAXElement, String) -> Void)?
  init(_ receive: @escaping (WindowAXElement, String) -> Void) { self.receive = receive }
}

private final class SystemWindowAXSubscription: WindowAXSubscription {
  private let fenceLock = NSLock()
  private var source: CFRunLoopSource?
  private var invalidated = false
  private var detached = false
  private var observer: AXObserver?
  private let context: UnsafeMutableRawPointer
  private var registrations: [(WindowAXElement, String)] = []
  private var loop: CFRunLoop?

  init?(pid: Int32, receive: @escaping (WindowAXElement, String) -> Void) {
    context = Unmanaged.passRetained(WindowAXCallbackBox(receive)).toOpaque()
    let result = AXObserverCreate(pid, { _, element, name, refcon in
      guard let refcon else { return }
      let box = Unmanaged<WindowAXCallbackBox>.fromOpaque(refcon).retain().takeRetainedValue()
      box.receive?(WindowAXElement(element), name as String)
      withExtendedLifetime(box) {}
    }, &observer)
    guard result == .success, let observer else {
      Unmanaged<WindowAXCallbackBox>.fromOpaque(context).release()
      return nil
    }
    source = AXObserverGetRunLoopSource(observer)
  }

  deinit {
    detach()
  }

  private var isInvalidated: Bool {
    fenceLock.lock()
    defer { fenceLock.unlock() }
    return invalidated
  }

  func add(_ element: WindowAXElement, notification: String) -> Bool {
    guard !isInvalidated, let observer, CFGetTypeID(element.reference) == AXUIElementGetTypeID() else {
      return false
    }
    let ax = unsafeBitCast(element.reference, to: AXUIElement.self)
    AXIPC.limitMessaging(ax)
    guard AXObserverAddNotification(observer, ax, notification as CFString, context) == .success else {
      return false
    }
    registrations.append((element, notification))
    return true
  }

  func addOptional(_ element: WindowAXElement, notification: String) -> WindowAXAddResult {
    guard !isInvalidated, let observer, CFGetTypeID(element.reference) == AXUIElementGetTypeID() else {
      return .failed(AXError.illegalArgument.rawValue)
    }
    let ax = unsafeBitCast(element.reference, to: AXUIElement.self)
    AXIPC.limitMessaging(ax)
    let status = AXObserverAddNotification(observer, ax, notification as CFString, context)
    switch status {
    case .success:
      registrations.append((element, notification))
      return .added
    case .notificationUnsupported, .attributeUnsupported,
      .notImplemented, .notificationAlreadyRegistered:
      return .unsupported
    default:
      return .failed(status.rawValue)
    }
  }

  func attach() {
    fenceLock.lock()
    defer { fenceLock.unlock() }
    guard !invalidated, !detached, let source else { return }
    loop = CFRunLoopGetCurrent()
    CFRunLoopAddSource(loop, source, .defaultMode)
  }

  func invalidate() {
    // This local CF operation must remain independent of any blocking AX messaging on the runloop.
    fenceLock.lock()
    defer { fenceLock.unlock() }
    guard !invalidated else { return }
    invalidated = true
    if let source { CFRunLoopSourceInvalidate(source) }
  }

  func detach() {
    fenceLock.lock()
    guard !detached else {
      fenceLock.unlock()
      return
    }
    detached = true
    invalidated = true
    let source = self.source
    let attachedLoop = loop
    self.source = nil
    loop = nil
    fenceLock.unlock()

    if let source { CFRunLoopSourceInvalidate(source) }
    // Callbacks and teardown share one runloop. Retire delivery before removing its source/refcon.
    Unmanaged<WindowAXCallbackBox>.fromOpaque(context).takeUnretainedValue().receive = nil
    if let source, let attachedLoop { CFRunLoopRemoveSource(attachedLoop, source, .defaultMode) }
    if let observer {
      for (element, notification) in registrations {
        let ax = unsafeBitCast(element.reference, to: AXUIElement.self)
        AXObserverRemoveNotification(observer, ax, notification as CFString)
      }
      self.observer = nil
    }
    registrations = []
    // The callback owns a temporary retain while unwinding; invalidating the source fences new ones.
    Unmanaged<WindowAXCallbackBox>.fromOpaque(context).release()
  }
}
