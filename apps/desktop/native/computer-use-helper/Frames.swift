// Live pictures of single windows for GOAT's desktop computer use sessions (#1370).
//
// Every request checks Screen Recording, session lock, app approval and the window owner.
// The host can request owner view on this stream for a human viewer. Older requests retain
// secure-field, private-title and protected-app checks. Capturing a single SCWindow leaves
// overlays out of the picture. GOAT and its driver remain excluded to prevent feedback.

import AppKit
import CoreGraphics
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

/// The protocol's limits (PREVIEW_SESSION_FRAME_LIMITS in packages/contracts previewSession.ts).
let frameMaxWidth = 480
let frameMinIntervalMs = 500
let frameMaxBytes = 256 * 1024
/// Shareable-content cache TTL (750ms, within the 500-1000ms freshness window).
let frameShareableContentCacheTtlNs: UInt64 = 750_000_000
/// Wall-clock watchdog guarding ScreenCaptureKit completion callbacks.
let frameCaptureWatchdogMs = 3_000

/// Outcome of a watchdog-guarded asynchronous completion.
enum WatchdogOutcome<Value> {
  case completed(Value)
  case timedOut
}

/// Structured failure for a ScreenCaptureKit lookup or screenshot call, preserving `NSError`
/// domain and code alongside timeout stage diagnostics.
struct FrameCaptureFailure: Equatable {
  let timedOut: Bool
  let stage: String
  let errorDomain: String?
  let errorCode: Int?

  static func timeout(stage: String) -> FrameCaptureFailure {
    FrameCaptureFailure(timedOut: true, stage: stage, errorDomain: nil, errorCode: nil)
  }

  static func fromError(_ error: Error?, stage: String) -> FrameCaptureFailure {
    let nsError = error as NSError?
    return FrameCaptureFailure(
      timedOut: false,
      stage: stage,
      errorDomain: nsError?.domain,
      errorCode: nsError?.code)
  }

  var errorDescriptionSuffix: String {
    guard let errorDomain, let errorCode else { return "" }
    return " (\(errorDomain) code \(errorCode))"
  }
}

/// One-shot completion token guarded by an `NSLock` + `DispatchSourceTimer` watchdog.
/// Guarantees `completion` executes at most once: either with the producer's result or with
/// `.timedOut` after `timeoutMs`, cancelling the watchdog on normal completion and dropping
/// any late callback that arrives after timeout.
final class OneShotWatchdog<Value>: @unchecked Sendable {
  private let lock = NSLock()
  private var completed = false
  private var timer: DispatchSourceTimer?
  private var completion: ((WatchdogOutcome<Value>) -> Void)?

  init(
    queue: DispatchQueue,
    timeoutMs: Int = frameCaptureWatchdogMs,
    completion: @escaping (WatchdogOutcome<Value>) -> Void
  ) {
    self.completion = completion
    let source = DispatchSource.makeTimerSource(queue: queue)
    source.schedule(deadline: .now() + .milliseconds(max(1, timeoutMs)))
    // Strong capture keeps the watchdog alive even if the producer drops its closure; both
    // `finish` and `fireTimeout` cancel and nil `timer` to break the cycle immediately.
    source.setEventHandler {
      self.fireTimeout()
    }
    self.timer = source
    source.resume()
  }

  @discardableResult
  func finish(_ value: Value) -> Bool {
    let callback: ((WatchdogOutcome<Value>) -> Void)?
    lock.lock()
    if completed {
      callback = nil
    } else {
      completed = true
      timer?.cancel()
      timer = nil
      callback = completion
      completion = nil
    }
    lock.unlock()
    guard let callback else { return false }
    callback(.completed(value))
    return true
  }

  private func fireTimeout() {
    let callback: ((WatchdogOutcome<Value>) -> Void)?
    lock.lock()
    if completed {
      callback = nil
    } else {
      completed = true
      timer?.cancel()
      timer = nil
      callback = completion
      completion = nil
    }
    lock.unlock()
    callback?(.timedOut)
  }

  deinit {
    lock.lock()
    timer?.cancel()
    timer = nil
    lock.unlock()
  }
}

/// Whether this macOS can capture one window to an image (SCScreenshotManager, macOS 14).
var frameCaptureAvailable: Bool {
  if #available(macOS 14.0, *) { return true }
  return false
}

struct FrameTarget {
  let key: String
  let ownerView: Bool
  // Kept as sent and compared widened: a value past pid_t or CGWindowID matches no window
  // (windowGone) instead of trapping on a narrowing conversion.
  let pid: Int
  let windowId: Int
  /// Bundle ids the control approved; nil when every app the driver admits is allowed.
  let apps: [String]?
  let maxWidth: Int
  let intervalMs: Int

  init?(_ object: [String: Any], ownerView: Bool) {
    guard let key = object["key"] as? String, !key.isEmpty,
      let pid = object["pid"] as? Int, pid > 0,
      // Window 0 is valid on the wire and simply matches no window: windowGone, not a bad request.
      let windowId = object["windowId"] as? Int, windowId >= 0,
      let maxWidth = object["maxWidth"] as? Int, maxWidth > 0,
      let intervalMs = object["intervalMs"] as? Int, intervalMs > 0
    else { return nil }
    if let apps = object["apps"], !(apps is [String]) { return nil }
    self.key = key
    self.ownerView = ownerView
    self.pid = pid
    self.windowId = windowId
    self.apps = object["apps"] as? [String]
    self.maxWidth = min(maxWidth, frameMaxWidth)
    self.intervalMs = max(intervalMs, frameMinIntervalMs)
  }
}

/**
 * Captures each requested window every interval until the host replaces or clears the request.
 * A request replaces the previous one whole; nothing captured for an older request is sent after
 * the newer one is answered. A reason for no picture is sent once per change.
 */
final class FrameCapture {
  let queue = DispatchQueue(label: "si.goat.goat2.computer-use.frames")
  private var framesId: Int?
  private var privateModeOverride: Bool?
  private var timers: [String: DispatchSourceTimer] = [:]
  private var targetsByKey: [String: FrameTarget] = [:]
  private var busy: Set<String> = []
  private var told: [String: String] = [:]
  /// Single-flight `SCShareableContent` lookup shared by targets ticking in the same generation.
  private final class ShareableContentFetch {
    let generation: UInt64
    var waiters: [(SCShareableContent?, FrameCaptureFailure?) -> Void]

    init(
      generation: UInt64,
      waiters: [(SCShareableContent?, FrameCaptureFailure?) -> Void]
    ) {
      self.generation = generation
      self.waiters = waiters
    }
  }

  /// Read and written on `queue` only.
  private var repeats = FrameRepeatGate()
  private var cachedShareableContent: SCShareableContent?
  private var cachedShareableContentAtNs: UInt64 = 0
  private var shareableContentGeneration: UInt64 = 0
  private var inFlightShareableFetch: ShareableContentFetch?
  private var workspaceObservers: [NSObjectProtocol] = []

  init() {
    let center = NSWorkspace.shared.notificationCenter
    workspaceObservers.append(
      center.addObserver(
        forName: NSWorkspace.didTerminateApplicationNotification,
        object: nil,
        queue: nil
      ) { [weak self] notification in
        if let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey]
          as? NSRunningApplication
        {
          self?.handleApplicationTerminated(pid: Int(app.processIdentifier))
        } else {
          self?.invalidateShareableContentCache()
        }
      })
    workspaceObservers.append(
      center.addObserver(
        forName: NSWorkspace.didLaunchApplicationNotification,
        object: nil,
        queue: nil
      ) { [weak self] _ in
        self?.invalidateShareableContentCache()
      })
    workspaceObservers.append(
      center.addObserver(
        forName: NSWorkspace.activeSpaceDidChangeNotification,
        object: nil,
        queue: nil
      ) { [weak self] _ in
        self?.invalidateShareableContentCache()
      })
  }

  deinit {
    let center = NSWorkspace.shared.notificationCenter
    for observer in workspaceObservers {
      center.removeObserver(observer)
    }
  }

  private func invalidateShareableContentCache() {
    queue.async { [weak self] in
      self?.invalidateShareableContentCacheOnQueue()
    }
  }

  private func invalidateShareableContentCacheOnQueue() {
    cachedShareableContent = nil
    cachedShareableContentAtNs = 0
    shareableContentGeneration &+= 1
    inFlightShareableFetch = nil
  }

  /// Push-based immediate app termination handler: invalidates cached shareable content and avoids
  /// waiting up to 500ms for the next poll tick when a watched desktop app exits.
  func handleApplicationTerminated(pid: Int) {
    queue.async { [weak self] in
      guard let self else { return }
      self.invalidateShareableContentCacheOnQueue()
      guard let framesId = self.framesId else { return }
      let matching = self.targetsByKey.values.filter { $0.pid == pid }
      for target in matching {
        self.timers.removeValue(forKey: target.key)?.cancel()
        self.targetsByKey.removeValue(forKey: target.key)
        self.busy.remove(target.key)
        self.unavailable(target, "windowGone", framesId: framesId)
      }
    }
  }
  /// GOAT's own processes: the app that launched this helper, its launcher, and this service.
  private let goatPids: Set<Int> = Set(
    [
      Int(ProcessInfo.processInfo.environment[HostIdentity.hostPidVariable] ?? ""),
      Int(getppid()), Int(getpid()),
    ].compactMap { $0 }.filter { $0 > 1 })

  private func goatOwns(pid: Int, bundleId: String?) -> Bool {
    let ownerPids = Set(goatPids.compactMap { Int32(exactly: $0) })
    let ownership = PidOwnership.classify(
      targetPid: Int32(clamping: pid),
      ownerPids: ownerPids,
      referenceBundlePath: Bundle.main.executablePath)
    return HostIdentity.ownsWindow(
      ownerPid: pid,
      ownerBundleId: bundleId
        ?? NSRunningApplication(processIdentifier: pid_t(clamping: pid))?.bundleIdentifier,
      goatPids: goatPids,
      isDescendantOfHost: ownership.kind == .selfOrDescendant || ownership.kind == .sameBundleFamily)
  }

  func frames(_ params: [String: Any]) throws -> [String: Any] {
    guard let framesId = params["framesId"] as? Int,
      let list = params["targets"] as? [[String: Any]]
    else { throw HelperError(code: "bad_request", message: "frames needs a framesId and targets.") }
    let privateMode = params["privateMode"] as? Bool
    let ownerView = HelperSafety.isOwnerView(params)
    let targets = try list.map { object -> FrameTarget in
      guard let target = FrameTarget(object, ownerView: ownerView) else {
        throw HelperError(code: "bad_request", message: "A frames target is malformed.")
      }
      return target
    }
    queue.sync {
      stopOnQueue()
      self.framesId = framesId
      self.privateModeOverride = privateMode
      for target in targets {
        timers[target.key]?.cancel()
        targetsByKey[target.key] = target
        let source = DispatchSource.makeTimerSource(queue: queue)
        source.schedule(deadline: .now(), repeating: .milliseconds(target.intervalMs))
        source.setEventHandler { [weak self] in self?.tick(target, framesId: framesId) }
        source.resume()
        timers[target.key] = source
      }
    }
    return ["framesId": framesId]
  }

  /// Stops every capture; safe to call when none runs.
  func end() { queue.sync { stopOnQueue() } }

  private func stopOnQueue() {
    for timer in timers.values { timer.cancel() }
    timers = [:]
    targetsByKey = [:]
    busy = []
    told = [:]
    repeats.forgetAll()
    invalidateShareableContentCacheOnQueue()
    framesId = nil
    privateModeOverride = nil
  }

  private func currentSessionInfo() -> [String: Any]? {
    CGSessionCopyCurrentDictionary() as? [String: Any]
  }

  /// Returns cached `SCShareableContent` within TTL, joins an in-flight lookup for the same
  /// invalidation generation, or launches a single-flight lookup guarded by the 3s watchdog.
  private func requestShareableContent(
    _ completion: @escaping (SCShareableContent?, FrameCaptureFailure?) -> Void
  ) {
    let nowNs = DispatchTime.now().uptimeNanoseconds
    if let cached = cachedShareableContent,
      nowNs >= cachedShareableContentAtNs,
      nowNs - cachedShareableContentAtNs < frameShareableContentCacheTtlNs
    {
      completion(cached, nil)
      return
    }
    if let inFlight = inFlightShareableFetch, inFlight.generation == shareableContentGeneration {
      inFlight.waiters.append(completion)
      return
    }
    let generation = shareableContentGeneration
    let fetch = ShareableContentFetch(generation: generation, waiters: [completion])
    inFlightShareableFetch = fetch
    let watchdog = OneShotWatchdog<(SCShareableContent?, Error?)>(
      queue: queue, timeoutMs: frameCaptureWatchdogMs
    ) { [weak self] outcome in
      guard let self else { return }
      self.queue.async {
        if self.inFlightShareableFetch === fetch {
          self.inFlightShareableFetch = nil
        }
        let waiters = fetch.waiters
        fetch.waiters = []
        switch outcome {
        case .timedOut:
          let failure = FrameCaptureFailure.timeout(stage: "shareableContent")
          for waiter in waiters { waiter(nil, failure) }
        case .completed(let result):
          let (content, error) = result
          if let content {
            if self.shareableContentGeneration == generation {
              self.cachedShareableContent = content
              self.cachedShareableContentAtNs = DispatchTime.now().uptimeNanoseconds
            }
            for waiter in waiters { waiter(content, nil) }
          } else {
            let failure = FrameCaptureFailure.fromError(error, stage: "shareableContent")
            for waiter in waiters { waiter(nil, failure) }
          }
        }
      }
    }
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) {
      content, error in
      watchdog.finish((content, error))
    }
  }

  private func tick(_ target: FrameTarget, framesId: Int) {
    guard self.framesId == framesId, !busy.contains(target.key) else { return }
    // Before anything else, so no grant or lookup is ever spent on GOAT's own or blocked windows.
    let targetBundleId =
      NSRunningApplication(processIdentifier: pid_t(clamping: target.pid))?.bundleIdentifier
    if goatOwns(pid: target.pid, bundleId: targetBundleId)
      || HelperSafety.frameAppBlocked(targetBundleId, ownerView: target.ownerView)
    {
      return unavailable(target, "appNotApproved", framesId: framesId)
    }
    // Read CGSessionCopyCurrentDictionary once per tick and thread it through pre-capture checks.
    let sessionInfo = currentSessionInfo()
    if let sessionRefusal = HelperSafety.frameSessionRefusal(
      sessionInfo: sessionInfo, ownerView: target.ownerView)
    {
      return unavailable(target, sessionRefusal, framesId: framesId)
    }
    if !CGPreflightScreenCaptureAccess() {
      return unavailable(target, "screenRecordingNotGranted", framesId: framesId)
    }
    guard #available(macOS 14.0, *) else {
      return unavailable(target, "unsupported", framesId: framesId)
    }
    if isPrivate(target, sessionInfo: sessionInfo) {
      return unavailable(target, "private", framesId: framesId)
    }
    busy.insert(target.key)
    requestShareableContent { [weak self] content, failure in
      guard let self else { return }
      // A replaced request's lookup touches nothing: busy belongs to the request in force.
      // Also bail if termination already removed this target so captureFailed cannot overwrite windowGone.
      guard self.framesId == framesId, self.targetsByKey[target.key] != nil else { return }
      if let failure, failure.timedOut {
        self.busy.remove(target.key)
        return self.unavailable(target, "captureTimedOut", framesId: framesId, failure: failure)
      }
      if let refusal = HelperSafety.shareableContentRefusal(
        contentPresent: content != nil, errorCode: failure?.errorCode)
      {
        self.busy.remove(target.key)
        return self.unavailable(target, refusal, framesId: framesId, failure: failure)
      }
      guard let window = content?.windows.first(where: { Int($0.windowID) == target.windowId }),
        let owner = window.owningApplication, Int(owner.processID) == target.pid
      else {
        self.busy.remove(target.key)
        return self.unavailable(target, "windowGone", framesId: framesId)
      }
      if let refusal = HelperSafety.frameWindowRefusal(
        ownerBundleId: owner.bundleIdentifier,
        approvedApps: target.apps,
        isOwnedByHost: self.goatOwns(pid: target.pid, bundleId: owner.bundleIdentifier),
        sessionInfo: sessionInfo,
        focus: target.ownerView ? .none : focusedSecureField(),
        targetPid: target.pid,
        windowTitle: window.title,
        privateModeEnabled: self.privateModeEnabled, ownerView: target.ownerView)
      {
        self.busy.remove(target.key)
        return self.unavailable(target, refusal, framesId: framesId)
      }
      self.capture(window, target, bundleId: owner.bundleIdentifier, framesId: framesId)
    }
  }

  private var privateModeEnabled: Bool {
    HelperSafety.isPrivateModeEnabled(override: privateModeOverride)
  }

  /// Preserve the original privacy checks for requests without explicit owner view.
  private func isPrivate(
    _ target: FrameTarget,
    title: String? = nil,
    bundleId: String? = nil,
    sessionInfo: [String: Any]?
  ) -> Bool {
    if target.ownerView { return false }
    if HelperSafety.sessionSecureInputPid(sessionInfo) != nil { return true }
    if HelperSafety.isPrivate(focusedSecureField(), targetPid: target.pid) { return true }
    guard privateModeEnabled else { return false }
    if HelperSafety.isPrivateBrowsingTitle(title, bundleId: bundleId) { return true }
    return false
  }

  @available(macOS 14.0, *)
  private func capture(_ window: SCWindow, _ target: FrameTarget, bundleId: String, framesId: Int) {
    // Taken before the pixels are, so a cursor that moves during the capture counts as newer.
    let capturedAt = Int((Date().timeIntervalSince1970 * 1000).rounded(.down))
    captureImage(window, maxWidth: target.maxWidth) { [weak self] image, failure in
      guard let self else { return }
      self.queue.async {
        // A replaced request's capture neither clears the new one's busy flag nor says anything.
        // Also bail if termination already removed this target so captureFailed cannot overwrite windowGone.
        guard self.framesId == framesId, self.targetsByKey[target.key] != nil else { return }
        self.busy.remove(target.key)
        if let failure, failure.timedOut {
          return self.unavailable(target, "captureTimedOut", framesId: framesId, failure: failure)
        }
        let postSessionInfo = self.currentSessionInfo()
        // Re-check the request's policy and window identity after the asynchronous capture.
        if let sessionRefusal = HelperSafety.frameSessionRefusal(
          sessionInfo: postSessionInfo, ownerView: target.ownerView)
        {
          return self.unavailable(target, sessionRefusal, framesId: framesId)
        }
        if self.isPrivate(
          target, title: window.title, bundleId: bundleId, sessionInfo: postSessionInfo)
        {
          return self.unavailable(target, "private", framesId: framesId)
        }
        if let refusal = self.postCaptureWindowRefusal(
          target, bundleId: bundleId, sessionInfo: postSessionInfo)
        {
          return self.unavailable(target, refusal, framesId: framesId)
        }
        guard let image else {
          let reason =
            failure?.errorCode == HelperSafety.screenCaptureUserDeclined
            ? "screenRecordingNotGranted" : "captureFailed"
          return self.unavailable(target, reason, framesId: framesId, failure: failure)
        }
        // Only a picture every check above let through is hashed, and a still window costs no
        // encoding and no message.
        let hash = framePixelHash(image)
        let nowMs = DispatchTime.now().uptimeNanoseconds / 1_000_000
        if self.repeats.isRepeat(target.key, hash: hash, nowMs: nowMs) { return }
        guard let data = jpeg(image) else {
          return self.unavailable(target, "captureFailed", framesId: framesId)
        }
        self.repeats.emitted(target.key, hash: hash, nowMs: nowMs)
        self.told[target.key] = nil
        emit([
          "type": "frame", "framesId": framesId, "key": target.key,
          "width": image.width, "height": image.height, "data": data.base64EncodedString(),
          "capturedAt": capturedAt,
        ])
      }
    }
  }

  private func postCaptureWindowRefusal(
    _ target: FrameTarget,
    bundleId: String,
    sessionInfo: [String: Any]?
  ) -> String? {
    guard let windowId = CGWindowID(exactly: target.windowId) else { return "windowGone" }
    let list = CGWindowListCopyWindowInfo([.optionIncludingWindow], windowId) as? [[String: Any]]
    return HelperSafety.postCaptureWindowRefusal(
      windowInfo: list?.first,
      expectedPid: target.pid,
      expectedWindowId: target.windowId,
      ownerBundleId: bundleId,
      privateMode: self.privateModeEnabled,
      sessionInfo: sessionInfo,
      ownerView: target.ownerView,
      isOwnedByHost: { ownerPid in
        self.goatOwns(pid: ownerPid, bundleId: nil)
      })
  }

  /// One window on its own, guarded by a 3s watchdog and one-shot completion token that preserves
  /// `NSError` domain and code on failure.
  @available(macOS 14.0, *)
  private func captureImage(
    _ window: SCWindow,
    maxWidth: Int,
    timeoutMs: Int = frameCaptureWatchdogMs,
    _ completion: @escaping (CGImage?, FrameCaptureFailure?) -> Void
  ) {
    let filter = SCContentFilter(desktopIndependentWindow: window)
    let configuration = SCStreamConfiguration()
    let frame = window.frame
    let scale = FrameScale.displayBackingScale(for: frame)
    let dimensions = FrameScale.captureDimensions(
      windowFrame: frame, maxWidth: maxWidth, scaleFactor: scale)
    configuration.width = dimensions.width
    configuration.height = dimensions.height
    configuration.showsCursor = false
    configuration.ignoreShadowsSingleWindow = true
    let watchdog = OneShotWatchdog<(CGImage?, Error?)>(queue: queue, timeoutMs: timeoutMs) {
      outcome in
      switch outcome {
      case .timedOut:
        completion(nil, .timeout(stage: "captureImage"))
      case .completed(let result):
        let (image, error) = result
        if let image {
          completion(image, nil)
        } else {
          completion(nil, .fromError(error, stage: "captureImage"))
        }
      }
    }
    SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration) {
      image, error in
      watchdog.finish((image, error))
    }
  }

  /// The readiness check's capture: one of GOAT's own windows, through the lookup and capture
  /// every live picture uses, in this process. A capture that would abort the helper (the
  /// CGS_REQUIRE_INIT crash, exit 134) aborts the check instead of the first live picture. Only
  /// the size leaves this process; GOAT's windows are never pictured (#1321), so another app's
  /// window is refused here.
  func captureCheck(_ params: [String: Any]) throws -> [String: Any] {
    guard let pid = params["pid"] as? Int, pid > 0, let windowId = params["windowId"] as? Int,
      windowId >= 0
    else { throw HelperError(code: "bad_request", message: "captureCheck needs a pid and windowId.") }
    guard #available(macOS 14.0, *) else {
      throw HelperError(code: "unsupported", message: "This macOS cannot capture windows.")
    }
    if !CGPreflightScreenCaptureAccess() {
      throw HelperError(code: "screenRecordingNotGranted", message: "Screen Recording is off.")
    }
    final class Answer: @unchecked Sendable { var value: Result<[String: Any], HelperError>? }
    let answer = Answer()
    let done = DispatchSemaphore(value: 0)
    let fail = { (code: String, message: String) in
      answer.value = .failure(HelperError(code: code, message: message))
      done.signal()
    }
    let lookupWatchdog = OneShotWatchdog<(SCShareableContent?, Error?)>(
      queue: queue, timeoutMs: frameCaptureWatchdogMs
    ) { [weak self] outcome in
      guard let self else { return fail("internal", "The capture check ended.") }
      switch outcome {
      case .timedOut:
        return fail("captureTimedOut", "Shareable window lookup timed out.")
      case .completed(let result):
        let (content, error) = result
        let failure = FrameCaptureFailure.fromError(error, stage: "shareableContent")
        if failure.errorCode == HelperSafety.screenCaptureUserDeclined {
          return fail("screenRecordingNotGranted", "Screen Recording permission was declined.")
        }
        if let refusal = HelperSafety.shareableContentRefusal(
          contentPresent: content != nil, errorCode: failure.errorCode)
        {
          let message =
            refusal == "screenRecordingNotGranted"
            ? "Screen Recording permission was declined."
            : "Could not list shareable windows\(failure.errorDescriptionSuffix)."
          return fail(refusal, message)
        }
        guard let window = content?.windows.first(where: { Int($0.windowID) == windowId }),
          let owner = window.owningApplication, Int(owner.processID) == pid
        else { return fail("windowGone", "The window is gone.") }
        guard self.goatOwns(pid: pid, bundleId: owner.bundleIdentifier) else {
          return fail("appNotApproved", "The capture check only takes GOAT's own windows.")
        }
        self.captureImage(window, maxWidth: 64) { image, captureFailure in
          if let captureFailure, captureFailure.timedOut {
            return fail("captureTimedOut", "The capture check timed out.")
          }
          guard let image else {
            return fail(
              "captureFailed",
              "The capture returned no image\(captureFailure?.errorDescriptionSuffix ?? "").")
          }
          answer.value = .success(["width": image.width, "height": image.height])
          done.signal()
        }
      }
    }
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) {
      content, error in
      lookupWatchdog.finish((content, error))
    }
    guard done.wait(timeout: .now() + 10) == .success, let result = answer.value else {
      throw HelperError(code: "timeout", message: "The capture check did not finish.")
    }
    return try result.get()
  }

  /// One-shot ephemeral final window screenshot: strictly in-memory single-window capture via
  /// `SCContentFilter(desktopIndependentWindow:)` with zero disk writes and zero retained buffers,
  /// enforcing both pre-capture and post-capture privacy, host-ownership, and session-lock checks.
  /// Captures the frame with a bounded JPEG byte limit (256 KiB default for live thumbnails;
  /// ephemeral full-window screenshots pass a larger in-memory cap).
  func captureEphemeralFrame(_ params: [String: Any]) throws -> [String: Any] {
    let requestedMaxWidth = params["maxWidth"] as? Int ?? 1280
    let taken = try captureGuardedWindow(
      params, method: "captureEphemeralFrame", maxWidth: max(64, min(requestedMaxWidth, 1920)),
      timeout: 10)
    guard let data = jpeg(taken.image, maxBytes: 2 * 1024 * 1024) else {
      throw HelperError(code: "captureFailed", message: "The ephemeral capture returned no image.")
    }
    return [
      "ephemeral": true,
      "pid": taken.pid,
      "windowId": taken.windowId,
      "width": taken.image.width,
      "height": taken.image.height,
      "mimeType": "image/jpeg",
      "data": data.base64EncodedString(),
      "capturedAt": taken.capturedAt,
      "windowBounds": [
        "x": taken.frame.origin.x, "y": taken.frame.origin.y,
        "width": taken.frame.size.width, "height": taken.frame.size.height,
      ],
    ]
  }

  /// Finds text in one window for app.findText: the same guarded capture as above, read by Vision in
  /// this process. The picture is never encoded, stored or sent. The caller has admitted the app.
  func findWindowText(_ params: [String: Any]) throws -> [String: Any] {
    do {
      let query = try WindowTextQuery(params)
      var found = try WindowTextFinder.shared.find(query) { [self] left in
        let taken: GuardedCapture
        do {
          taken = try captureGuardedWindow(
            params, method: "findWindowText", maxWidth: WindowTextPicture.maxPixelWidth,
            timeout: left)
        } catch let error as HelperError where error.code == "timeout" {
          // The capture had the rest of the budget: the call's own answer is "timed out".
          throw CancellationError()
        }
        // Points are only good while the window is where the picture was taken.
        guard let after = taken.boundsAfter, abs(after.minX - taken.frame.minX) <= 1,
          abs(after.minY - taken.frame.minY) <= 1, abs(after.width - taken.frame.width) <= 1,
          abs(after.height - taken.frame.height) <= 1
        else { throw HelperError(code: "windowMoved", message: "The window moved during capture.") }
        return WindowTextCapture(image: taken.image, frame: taken.frame)
      }
      found["pid"] = params["pid"]
      found["windowId"] = params["windowId"]
      return found
    } catch let error as WindowTextError {
      throw HelperError(code: error.code, message: error.message)
    }
  }

  struct GuardedCapture {
    let image: CGImage
    let pid: Int
    let windowId: Int
    /// The window's place when its picture was requested, and once it was back.
    let frame: CGRect
    let boundsAfter: CGRect?
    let capturedAt: Int
  }

  /// One window's picture, with the privacy, host-ownership and session checks before and after it.
  private func captureGuardedWindow(
    _ params: [String: Any], method: String, maxWidth: Int, timeout: TimeInterval
  ) throws -> GuardedCapture {
    guard let pid = params["pid"] as? Int, pid > 0,
      let windowId = params["windowId"] as? Int, windowId > 0
    else {
      throw HelperError(
        code: "bad_request", message: "\(method) needs positive pid and windowId.")
    }
    if let apps = params["apps"], !(apps is [String]) {
      throw HelperError(code: "bad_request", message: "apps must be a string array.")
    }
    let approvedApps = params["apps"] as? [String]
    let privateMode = HelperSafety.isPrivateModeEnabled(override: params["privateMode"] as? Bool)

    guard #available(macOS 14.0, *) else {
      throw HelperError(code: "unsupported", message: "This macOS cannot capture windows.")
    }
    let targetBundleId =
      NSRunningApplication(processIdentifier: pid_t(clamping: pid))?.bundleIdentifier
    if goatOwns(pid: pid, bundleId: targetBundleId)
      || HelperSafety.isBlockedApp(
        bundleId: targetBundleId,
        extraBlocked: Set(DisplayMaskPolicy.defaultExcludedBundleIds))
    {
      throw HelperError(code: "appNotApproved", message: "Window is excluded from capture.")
    }
    if let sessionRefusal = HelperSafety.frameSessionRefusal(sessionInfo: currentSessionInfo()) {
      throw HelperError(code: sessionRefusal, message: "Session state refuses capture.")
    }
    guard CGPreflightScreenCaptureAccess() else {
      throw HelperError(code: "screenRecordingNotGranted", message: "Screen Recording is off.")
    }
    if HelperSafety.isPrivate(focusedSecureField(), targetPid: pid) {
      throw HelperError(code: "private", message: "A secure field is focused.")
    }

    final class Answer: @unchecked Sendable { var value: Result<GuardedCapture, HelperError>? }
    let answer = Answer()
    let done = DispatchSemaphore(value: 0)
    let fail = { (code: String, message: String) in
      answer.value = .failure(HelperError(code: code, message: message))
      done.signal()
    }
    let capturedAt = Int((Date().timeIntervalSince1970 * 1000).rounded(.down))
    let totalBudgetNs = UInt64(max(1, Int((timeout * 1_000).rounded(.down)))) * 1_000_000
    let deadlineNs = DispatchTime.now().uptimeNanoseconds &+ totalBudgetNs
    let watchdogBudgetMs = min(frameCaptureWatchdogMs, max(1, Int((timeout * 1_000).rounded(.down))))
    let lookupWatchdog = OneShotWatchdog<(SCShareableContent?, Error?)>(
      queue: queue, timeoutMs: watchdogBudgetMs
    ) { [weak self] outcome in
      guard let self else { return fail("internal", "The capture ended.") }
      switch outcome {
      case .timedOut:
        return fail("timeout", "Shareable window lookup timed out.")
      case .completed(let result):
        let (content, error) = result
        let failure = FrameCaptureFailure.fromError(error, stage: "shareableContent")
        if let refusal = HelperSafety.shareableContentRefusal(
          contentPresent: content != nil, errorCode: failure.errorCode)
        {
          return fail(refusal, "Could not enumerate shareable windows\(failure.errorDescriptionSuffix).")
        }
        guard let window = content?.windows.first(where: { Int($0.windowID) == windowId }),
          let owner = window.owningApplication, Int(owner.processID) == pid
        else { return fail("windowGone", "The window is gone.") }
        if let refusal = HelperSafety.frameWindowRefusal(
          ownerBundleId: owner.bundleIdentifier,
          approvedApps: approvedApps,
          isOwnedByHost: self.goatOwns(pid: pid, bundleId: owner.bundleIdentifier),
          sessionInfo: self.currentSessionInfo(),
          focus: focusedSecureField(),
          targetPid: pid,
          windowTitle: window.title,
          privateModeEnabled: privateMode)
        {
          return fail(refusal, "Window refused for ephemeral capture.")
        }
        let nowNs = DispatchTime.now().uptimeNanoseconds
        let remainingMs =
          deadlineNs > nowNs ? Int((deadlineNs - nowNs) / 1_000_000) : 0
        guard remainingMs > 0 else {
          return fail("timeout", "The ephemeral capture timed out.")
        }
        self.captureImage(
          window, maxWidth: maxWidth, timeoutMs: min(frameCaptureWatchdogMs, remainingMs)
        ) {
          image, captureFailure in
          if let captureFailure, captureFailure.timedOut {
            return fail("timeout", "The ephemeral capture timed out.")
          }
          guard let image else {
            return fail(
              "captureFailed",
              "The ephemeral capture returned no image\(captureFailure?.errorDescriptionSuffix ?? "").")
          }
          let sessionNow = self.currentSessionInfo()
          if let sessionRefusal = HelperSafety.frameSessionRefusal(sessionInfo: sessionNow) {
            return fail(sessionRefusal, "Session state changed during capture.")
          }
          if HelperSafety.isPrivate(focusedSecureField(), targetPid: pid) {
            return fail("private", "Secure field focused during capture.")
          }
          var boundsAfter: CGRect?
          if let wid = CGWindowID(exactly: windowId) {
            let list = CGWindowListCopyWindowInfo([.optionIncludingWindow], wid) as? [[String: Any]]
            if let postRefusal = HelperSafety.postCaptureWindowRefusal(
              windowInfo: list?.first,
              expectedPid: pid,
              expectedWindowId: windowId,
              ownerBundleId: owner.bundleIdentifier,
              privateMode: privateMode,
              sessionInfo: sessionNow,
              isOwnedByHost: { ownerPid in self.goatOwns(pid: ownerPid, bundleId: nil) })
            {
              return fail(postRefusal, "Window changed during capture.")
            }
            boundsAfter = (list?.first?[kCGWindowBounds as String] as? NSDictionary)
              .flatMap { CGRect(dictionaryRepresentation: $0) }
          }
          answer.value = .success(
            GuardedCapture(
              image: image, pid: pid, windowId: windowId, frame: window.frame,
              boundsAfter: boundsAfter, capturedAt: capturedAt))
          done.signal()
        }
      }
    }
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) {
      content, error in
      lookupWatchdog.finish((content, error))
    }
    guard done.wait(timeout: .now() + timeout) == .success, let result = answer.value else {
      throw HelperError(code: "timeout", message: "The ephemeral capture timed out.")
    }
    return try result.get()
  }

  private func unavailable(
    _ target: FrameTarget,
    _ reason: String,
    framesId: Int,
    failure: FrameCaptureFailure? = nil
  ) {
    // Every refusal, a closed window and a failed capture: the viewer no longer shows the last frame.
    repeats.forget(target.key)
    let dedupKey =
      failure.map {
        "\(reason):\($0.stage):\($0.errorDomain ?? ""):\($0.errorCode.map(String.init) ?? "")"
      } ?? reason
    guard told[target.key] != dedupKey else { return }
    told[target.key] = dedupKey
    var payload: [String: Any] = [
      "type": "frameUnavailable",
      "framesId": framesId,
      "key": target.key,
      "reason": reason,
    ]
    if let failure {
      payload["stage"] = failure.stage
      if failure.timedOut {
        payload["timeoutMs"] = frameCaptureWatchdogMs
      }
      if let errorDomain = failure.errorDomain {
        payload["errorDomain"] = errorDomain
      }
      if let errorCode = failure.errorCode {
        payload["errorCode"] = errorCode
      }
    }
    emit(payload)
  }
}

/// JPEG bytes within the frame size limit, lowering quality once before giving up.
func jpeg(_ image: CGImage, maxBytes: Int = frameMaxBytes) -> Data? {
  for quality in [0.6, 0.35] {
    let data = NSMutableData()
    guard
      let destination = CGImageDestinationCreateWithData(
        data, UTType.jpeg.identifier as CFString, 1, nil)
    else { return nil }
    CGImageDestinationAddImage(
      destination, image, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
    guard CGImageDestinationFinalize(destination) else { return nil }
    if data.length <= maxBytes { return data as Data }
  }
  return nil
}
