// Strictly public macOS 15+ SCRecordingOutput single-window recording behind a macOS-13-safe
// facade so the helper compiles with -target *-apple-macos13.0 and weak-links ScreenCaptureKit.
//
// Security invariants:
// - Never accepts caller-supplied arbitrary file paths: all output is created inside a helper-owned
//   0700 base directory verified with O_NOFOLLOW + fstat (S_IFDIR, uid == euid, mode & 0o077 == 0)
//   + realpath, inside a fresh CSPRNG 0700 subdirectory (mkdir fails closed on EEXIST).
// - Unlinks aborted/failed files via unlinkat(dirfd, filename, 0) after lstat (S_IFREG, nlink == 1).
// - Max 1 concurrent recording; hard duration cap (max 300s) and hard size cap (max 200 MiB).
// - Continuous 200ms privacy/lock/secure-input/window-owner watchdog + app termination observer;
//   any privacy transition immediately stops SCStream and unlinks the partial recording.

import AppKit
import AVFoundation
import CoreGraphics
import Darwin
import Foundation
import ScreenCaptureKit

struct NativeRecordingPolicy {
  static let defaultMaxDurationSec = 60
  static let hardMaxDurationSec = 300
  static let defaultMaxBytes: Int64 = 50 * 1024 * 1024
  static let hardMaxBytes: Int64 = 200 * 1024 * 1024
  static let allowedExtensions: Set<String> = ["mp4", "mov"]

  struct StartRequest: Equatable {
    let pid: Int
    let windowId: Int
    let apps: [String]?
    let maxDurationSec: Int
    let maxBytes: Int64
    let fileExtension: String
    let privateMode: Bool?
  }

  static func parseStart(_ params: [String: Any]) -> Result<StartRequest, HelperError> {
    guard let pid = params["pid"] as? Int, pid > 0,
      let windowId = params["windowId"] as? Int, windowId > 0
    else {
      return .failure(
        HelperError(code: "bad_request", message: "startRecording needs positive pid and windowId."))
    }
    if params["outputPath"] != nil || params["path"] != nil {
      return .failure(
        HelperError(
          code: "bad_request",
          message: "startRecording does not accept caller-supplied file paths."))
    }
    if let apps = params["apps"], !(apps is [String]) {
      return .failure(HelperError(code: "bad_request", message: "apps must be a string array."))
    }
    let rawDuration = params["maxDurationSec"] as? Int ?? defaultMaxDurationSec
    let duration = max(1, min(rawDuration, hardMaxDurationSec))
    let rawBytes = (params["maxBytes"] as? NSNumber)?.int64Value ?? defaultMaxBytes
    let maxBytes = max(1024 * 1024, min(rawBytes, hardMaxBytes))
    let ext = (params["format"] as? String ?? "mp4").trimmingCharacters(in: .whitespacesAndNewlines)
      .lowercased()
    guard allowedExtensions.contains(ext) else {
      return .failure(
        HelperError(code: "bad_request", message: "format must be mp4 or mov."))
    }
    return .success(
      StartRequest(
        pid: pid,
        windowId: windowId,
        apps: params["apps"] as? [String],
        maxDurationSec: duration,
        maxBytes: maxBytes,
        fileExtension: ext,
        privateMode: params["privateMode"] as? Bool))
  }

  /// Verifies an existing directory is owned by current euid, mode 0700 (no group/other bits),
  /// not a symlink (via O_NOFOLLOW), and returns its canonical realpath.
  static func verifyPrivateDirectory(_ path: String) -> String? {
    let fd = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    guard fd >= 0 else { return nil }
    defer { close(fd) }
    var st = stat()
    guard fstat(fd, &st) == 0 else { return nil }
    guard (st.st_mode & S_IFMT) == S_IFDIR,
      st.st_uid == geteuid(),
      (st.st_mode & 0o077) == 0
    else { return nil }
    guard let resolved = realpath(path, nil) else { return nil }
    defer { free(resolved) }
    return String(cString: resolved)
  }

  /// Creates a fresh CSPRNG 0700 subdirectory inside `baseDir` (fails closed on EEXIST).
  static func allocateRecordingTarget(
    baseDir: String,
    token: String,
    fileExtension: String
  ) -> (dirPath: String, fileName: String, filePath: String)? {
    guard allowedExtensions.contains(fileExtension),
      !token.isEmpty,
      token.utf8.allSatisfy({
        ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5A)
          || ($0 >= 0x61 && $0 <= 0x7A) || $0 == 0x2D || $0 == 0x5F
      })
    else { return nil }
    guard let verifiedBase = verifyPrivateDirectory(baseDir) else { return nil }
    let subDir = (verifiedBase as NSString).appendingPathComponent("rec-\(token)")
    guard mkdir(subDir, 0o700) == 0 else { return nil }
    guard let verifiedSub = verifyPrivateDirectory(subDir) else {
      _ = rmdir(subDir)
      return nil
    }
    let fileName = "window.\(fileExtension)"
    let filePath = (verifiedSub as NSString).appendingPathComponent(fileName)
    return (verifiedSub, fileName, filePath)
  }

  /// Safely unlinks a regular file (st_nlink == 1, S_IFREG) inside a verified 0700 directory via
  /// `unlinkat`, then removes the empty subdirectory.
  @discardableResult
  static func safeUnlinkRecording(dirPath: String, fileName: String) -> Bool {
    guard !fileName.contains("/"), fileName != ".", fileName != ".." else { return false }
    let dirFd = open(dirPath, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    guard dirFd >= 0 else { return false }
    defer { close(dirFd) }
    var dirStat = stat()
    guard fstat(dirFd, &dirStat) == 0,
      (dirStat.st_mode & S_IFMT) == S_IFDIR,
      dirStat.st_uid == geteuid(),
      (dirStat.st_mode & 0o077) == 0
    else { return false }
    var fileStat = stat()
    var unlinked = false
    if fstatat(dirFd, fileName, &fileStat, AT_SYMLINK_NOFOLLOW) == 0 {
      if (fileStat.st_mode & S_IFMT) == S_IFREG && fileStat.st_nlink == 1 {
        unlinked = (unlinkat(dirFd, fileName, 0) == 0)
      }
    } else {
      unlinked = (errno == ENOENT)
    }
    _ = rmdir(dirPath)
    return unlinked
  }
}

/// Pure recording lifecycle state machine for unit tests.
struct NativeRecordingState: Equatable {
  enum Phase: String, Equatable {
    case idle
    case recording
    case aborted
  }

  private(set) var phase: Phase = .idle
  private(set) var recordingId: String?
  private(set) var pid: Int?
  private(set) var windowId: Int?
  private(set) var abortReason: String?

  mutating func begin(recordingId: String, pid: Int, windowId: Int) -> Bool {
    guard phase == .idle else { return false }
    self.phase = .recording
    self.recordingId = recordingId
    self.pid = pid
    self.windowId = windowId
    self.abortReason = nil
    return true
  }

  mutating func abort(reason: String) -> String? {
    guard phase == .recording else { return nil }
    let id = recordingId
    phase = .aborted
    abortReason = reason
    recordingId = nil
    pid = nil
    windowId = nil
    return id
  }

  mutating func stop() -> String? {
    guard phase == .recording else { return nil }
    let id = recordingId
    phase = .idle
    recordingId = nil
    pid = nil
    windowId = nil
    return id
  }

  mutating func reset() {
    phase = .idle
    recordingId = nil
    pid = nil
    windowId = nil
    abortReason = nil
  }
}

/// macOS-13-safe controller facade; live SCRecordingOutput lives inside @available(macOS 15.0, *).
final class NativeRecordingController {
  static var isAvailable: Bool {
    if #available(macOS 15.0, *) { return true }
    return false
  }

  private let impl: AnyObject?
  private let baseDir: String

  init(goatPids: Set<Int>) {
    let dir = (NSTemporaryDirectory() as NSString)
      .appendingPathComponent("goat2-cua-rec-\(geteuid())-\(getpid())")
    _ = mkdir(dir, 0o700)
    self.baseDir = dir
    if #available(macOS 15.0, *) {
      self.impl = NativeRecordingImpl15(baseDir: dir, goatPids: goatPids)
    } else {
      self.impl = nil
    }
  }

  func start(_ params: [String: Any]) throws -> [String: Any] {
    guard #available(macOS 15.0, *), let recorder = impl as? NativeRecordingImpl15 else {
      throw HelperError(
        code: "unsupported",
        message: "Native SCRecordingOutput requires macOS 15.0 or newer.")
    }
    return try recorder.start(params)
  }

  func stop(_ params: [String: Any]) throws -> [String: Any] {
    guard #available(macOS 15.0, *), let recorder = impl as? NativeRecordingImpl15 else {
      return ["stopped": false, "reason": "unsupported"]
    }
    return try recorder.stop(params)
  }

  func status() -> [String: Any] {
    guard #available(macOS 15.0, *), let recorder = impl as? NativeRecordingImpl15 else {
      return ["available": false, "active": false]
    }
    return recorder.status()
  }

  func abortIfActive(reason: String) {
    if #available(macOS 15.0, *), let recorder = impl as? NativeRecordingImpl15 {
      recorder.abortIfActive(reason: reason)
    }
  }

  func end() {
    abortIfActive(reason: "shutdown")
    _ = rmdir(baseDir)
  }
}

@available(macOS 15.0, *)
private final class NativeRecordingImpl15: NSObject, SCRecordingOutputDelegate {
  private let queue = DispatchQueue(label: "si.goat.goat2.computer-use.native-recording")
  private let baseDir: String
  private let goatPids: Set<Int>
  private var state = NativeRecordingState()
  private var activeStream: SCStream?
  private var activeOutput: SCRecordingOutput?
  private var activeRequest: NativeRecordingPolicy.StartRequest?
  private var activeDirPath: String?
  private var activeFileName: String?
  private var activeFilePath: String?
  private var activeBundleId: String?
  private var startedAtMonotonic: UInt64 = 0
  private var watchdog: DispatchSourceTimer?
  private var terminationObserver: NSObjectProtocol?

  init(baseDir: String, goatPids: Set<Int>) {
    self.baseDir = baseDir
    self.goatPids = goatPids
    super.init()
    terminationObserver = NSWorkspace.shared.notificationCenter.addObserver(
      forName: NSWorkspace.didTerminateApplicationNotification,
      object: nil,
      queue: nil
    ) { [weak self] notification in
      guard
        let app = notification.userInfo?[NSWorkspace.applicationUserInfoKey]
          as? NSRunningApplication
      else { return }
      self?.handleTerminated(pid: Int(app.processIdentifier))
    }
  }

  deinit {
    if let observer = terminationObserver {
      NSWorkspace.shared.notificationCenter.removeObserver(observer)
    }
  }

  private func goatOwns(pid: Int, bundleId: String?) -> Bool {
    let ownerPids = Set(goatPids.compactMap { Int32(exactly: $0) })
    let ownership = PidOwnership.classify(
      targetPid: Int32(clamping: pid),
      ownerPids: ownerPids,
      referenceBundlePath: Bundle.main.executablePath)
    if ownership.kind == .selfOrDescendant || ownership.kind == .sameBundleFamily { return true }
    return HostIdentity.ownsWindow(
      ownerPid: pid,
      ownerBundleId: bundleId
        ?? NSRunningApplication(processIdentifier: pid_t(clamping: pid))?.bundleIdentifier,
      goatPids: goatPids)
  }

  func start(_ params: [String: Any]) throws -> [String: Any] {
    let req = try NativeRecordingPolicy.parseStart(params).get()
    guard CGPreflightScreenCaptureAccess() else {
      throw HelperError(code: "screenRecordingNotGranted", message: "Screen Recording is off.")
    }
    if let sessionRefusal = HelperSafety.frameSessionRefusal(
      sessionInfo: CGSessionCopyCurrentDictionary() as? [String: Any])
    {
      throw HelperError(code: sessionRefusal, message: "Session state refuses recording.")
    }
    let alreadyActive: Bool = queue.sync { state.phase == .recording }
    if alreadyActive {
      throw HelperError(code: "busy", message: "A native recording is already active.")
    }

    // Resolve the single SCWindow via public SCShareableContent.
    final class Box: @unchecked Sendable { var result: Result<(SCWindow, String), HelperError>? }
    let box = Box()
    let sem = DispatchSemaphore(value: 0)
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) {
      [weak self] content, error in
      defer { sem.signal() }
      guard let self else {
        box.result = .failure(HelperError(code: "internal", message: "Recorder ended."))
        return
      }
      if let refusal = HelperSafety.shareableContentRefusal(
        contentPresent: content != nil, errorCode: (error as NSError?)?.code)
      {
        box.result = .failure(HelperError(code: refusal, message: "Cannot enumerate windows."))
        return
      }
      guard let window = content?.windows.first(where: { Int($0.windowID) == req.windowId }),
        let owner = window.owningApplication, Int(owner.processID) == req.pid
      else {
        box.result = .failure(HelperError(code: "windowGone", message: "Target window not found."))
        return
      }
      let privateMode = HelperSafety.isPrivateModeEnabled(override: req.privateMode)
      if let refusal = HelperSafety.frameWindowRefusal(
        ownerBundleId: owner.bundleIdentifier,
        approvedApps: req.apps,
        isOwnedByHost: self.goatOwns(pid: req.pid, bundleId: owner.bundleIdentifier),
        sessionInfo: CGSessionCopyCurrentDictionary() as? [String: Any],
        focus: focusedSecureField(),
        targetPid: req.pid,
        windowTitle: window.title,
        privateModeEnabled: privateMode)
      {
        box.result = .failure(
          HelperError(
            code: refusal,
            message: refusal == "appNotApproved"
              ? HelperSafety.excludedAppRefusalMessage(
                bundleId: owner.bundleIdentifier,
                defaultMessage: "Window refused for recording.")
              : "Window refused for recording."))
        return
      }
      box.result = .success((window, owner.bundleIdentifier))
    }
    guard sem.wait(timeout: .now() + 10) == .success, let resolved = box.result else {
      throw HelperError(code: "timeout", message: "Timed out finding target window.")
    }
    let (window, bundleId) = try resolved.get()

    let recId = randomToken()
    guard
      let target = NativeRecordingPolicy.allocateRecordingTarget(
        baseDir: baseDir, token: recId, fileExtension: req.fileExtension)
    else {
      throw HelperError(
        code: "io_error", message: "Could not allocate private 0700 recording directory.")
    }

    let filter = SCContentFilter(desktopIndependentWindow: window)
    let streamConfig = SCStreamConfiguration()
    let frame = window.frame
    let scale = FrameScale.displayBackingScale(for: frame)
    let dims = FrameScale.captureDimensions(windowFrame: frame, maxWidth: 1920, scaleFactor: scale)
    streamConfig.width = max(2, dims.width - (dims.width % 2))
    streamConfig.height = max(2, dims.height - (dims.height % 2))
    streamConfig.showsCursor = false
    streamConfig.ignoreShadowsSingleWindow = true

    let recConfig = SCRecordingOutputConfiguration()
    recConfig.outputURL = URL(fileURLWithPath: target.filePath)
    recConfig.outputFileType = (req.fileExtension == "mov") ? .mov : .mp4
    recConfig.videoCodecType = .h264

    let recOutput = SCRecordingOutput(configuration: recConfig, delegate: self)
    let stream = SCStream(filter: filter, configuration: streamConfig, delegate: nil)

    do {
      try stream.addRecordingOutput(recOutput)
    } catch {
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: target.dirPath, fileName: target.fileName)
      throw HelperError(code: "recording_failed", message: "Failed to attach SCRecordingOutput.")
    }

    final class StartBox: @unchecked Sendable { var err: Error? }
    let startBox = StartBox()
    let startSem = DispatchSemaphore(value: 0)
    stream.startCapture { err in
      startBox.err = err
      startSem.signal()
    }
    guard startSem.wait(timeout: .now() + 10) == .success, startBox.err == nil else {
      try? stream.removeRecordingOutput(recOutput)
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: target.dirPath, fileName: target.fileName)
      throw HelperError(code: "recording_failed", message: "Failed to start SCStream capture.")
    }

    let began: Bool = queue.sync {
      if state.phase == .aborted {
        state = NativeRecordingState()
      }
      guard state.phase == .idle else { return false }
      _ = state.begin(recordingId: recId, pid: req.pid, windowId: req.windowId)
      activeStream = stream
      activeOutput = recOutput
      activeRequest = req
      activeDirPath = target.dirPath
      activeFileName = target.fileName
      activeFilePath = target.filePath
      activeBundleId = bundleId
      startedAtMonotonic = monotonicNanoseconds()
      startWatchdogLocked()
      return true
    }
    if !began {
      let stopSem = DispatchSemaphore(value: 0)
      stream.stopCapture { _ in stopSem.signal() }
      _ = stopSem.wait(timeout: .now() + 2)
      try? stream.removeRecordingOutput(recOutput)
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: target.dirPath, fileName: target.fileName)
      throw HelperError(code: "busy", message: "A native recording became active concurrently.")
    }

    return [
      "recordingId": recId,
      "pid": req.pid,
      "windowId": req.windowId,
      "format": req.fileExtension,
      "maxDurationSec": req.maxDurationSec,
    ]
  }

  func stop(_ params: [String: Any]) throws -> [String: Any] {
    let requestedId = params["recordingId"] as? String
    let discard = params["discard"] as? Bool == true
    let discardReason =
      (params["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    let snapshot: (stream: SCStream, output: SCRecordingOutput?, id: String, dir: String, file: String, path: String, req: NativeRecordingPolicy.StartRequest, bundleId: String?)? =
      queue.sync {
        guard state.phase == .recording, let currentId = state.recordingId,
          requestedId == nil || requestedId == currentId,
          let stream = activeStream, let dir = activeDirPath, let file = activeFileName,
          let path = activeFilePath, let req = activeRequest
        else { return nil }
        let bundle = activeBundleId
        let out = activeOutput
        stopWatchdogLocked()
        if discard {
          _ = state.abort(reason: (discardReason?.isEmpty == false ? discardReason! : "discarded"))
        } else {
          _ = state.stop()
        }
        clearActiveLocked()
        return (stream, out, currentId, dir, file, path, req, bundle)
      }
    guard let snapshot else {
      return ["stopped": false, "reason": "not_recording"]
    }

    let stopSem = DispatchSemaphore(value: 0)
    snapshot.stream.stopCapture { _ in stopSem.signal() }
    _ = stopSem.wait(timeout: .now() + 5)
    if let out = snapshot.output {
      try? snapshot.stream.removeRecordingOutput(out)
    }

    if discard {
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: snapshot.dir, fileName: snapshot.file)
      return [
        "stopped": true,
        "recordingId": snapshot.id,
        "aborted": true,
        "discarded": true,
        "reason": (discardReason?.isEmpty == false ? discardReason! : "discarded"),
      ]
    }

    // Post-stop privacy & size verification; unlink on any violation.
    if let refusal = postStopRefusal(req: snapshot.req, bundleId: snapshot.bundleId) {
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: snapshot.dir, fileName: snapshot.file)
      return ["stopped": true, "recordingId": snapshot.id, "aborted": true, "reason": refusal]
    }
    var st = stat()
    guard lstat(snapshot.path, &st) == 0,
      (st.st_mode & S_IFMT) == S_IFREG,
      st.st_size > 0,
      st.st_size <= snapshot.req.maxBytes
    else {
      NativeRecordingPolicy.safeUnlinkRecording(dirPath: snapshot.dir, fileName: snapshot.file)
      return [
        "stopped": true, "recordingId": snapshot.id, "aborted": true, "reason": "size_limit_or_empty",
      ]
    }
    return [
      "stopped": true,
      "recordingId": snapshot.id,
      "aborted": false,
      "outputPath": snapshot.path,
      "bytes": Int64(st.st_size),
    ]
  }

  func status() -> [String: Any] {
    queue.sync {
      var out: [String: Any] = [
        "available": true,
        "active": state.phase == .recording,
        "phase": state.phase.rawValue,
      ]
      if let id = state.recordingId { out["recordingId"] = id }
      if let pid = state.pid { out["pid"] = pid }
      if let wid = state.windowId { out["windowId"] = wid }
      if let reason = state.abortReason { out["abortReason"] = reason }
      return out
    }
  }

  func abortIfActive(reason: String) {
    let target: (stream: SCStream, output: SCRecordingOutput?, dir: String, file: String)? =
      queue.sync {
        guard state.phase == .recording, let stream = activeStream,
          let dir = activeDirPath, let file = activeFileName
        else { return nil }
        let out = activeOutput
        stopWatchdogLocked()
        _ = state.abort(reason: reason)
        clearActiveLocked()
        return (stream, out, dir, file)
      }
    guard let target else { return }
    let sem = DispatchSemaphore(value: 0)
    target.stream.stopCapture { _ in sem.signal() }
    _ = sem.wait(timeout: .now() + 2)
    if let out = target.output {
      try? target.stream.removeRecordingOutput(out)
    }
    NativeRecordingPolicy.safeUnlinkRecording(dirPath: target.dir, fileName: target.file)
  }

  private func handleTerminated(pid: Int) {
    let shouldAbort: Bool = queue.sync { state.phase == .recording && state.pid == pid }
    if shouldAbort { abortIfActive(reason: "windowGone") }
  }

  private func startWatchdogLocked() {
    stopWatchdogLocked()
    let timer = DispatchSource.makeTimerSource(queue: queue)
    timer.schedule(deadline: .now() + .milliseconds(200), repeating: .milliseconds(200))
    timer.setEventHandler { [weak self] in self?.watchdogTickLocked() }
    timer.resume()
    watchdog = timer
  }

  private func stopWatchdogLocked() {
    watchdog?.cancel()
    watchdog = nil
  }

  private func clearActiveLocked() {
    activeStream = nil
    activeOutput = nil
    activeRequest = nil
    activeDirPath = nil
    activeFileName = nil
    activeFilePath = nil
    activeBundleId = nil
    startedAtMonotonic = 0
  }

  private func watchdogTickLocked() {
    guard state.phase == .recording, let req = activeRequest, let path = activeFilePath else {
      return
    }
    let elapsedSec = Int((monotonicNanoseconds() - startedAtMonotonic) / 1_000_000_000)
    if elapsedSec >= req.maxDurationSec {
      DispatchQueue.global().async { [weak self] in self?.abortIfActive(reason: "duration_limit") }
      return
    }
    var st = stat()
    if lstat(path, &st) == 0 && st.st_size > req.maxBytes {
      DispatchQueue.global().async { [weak self] in self?.abortIfActive(reason: "size_limit") }
      return
    }
    if let refusal = postStopRefusal(req: req, bundleId: activeBundleId) {
      DispatchQueue.global().async { [weak self] in self?.abortIfActive(reason: refusal) }
    }
  }

  private func postStopRefusal(
    req: NativeRecordingPolicy.StartRequest, bundleId: String?
  ) -> String? {
    let sessionInfo = CGSessionCopyCurrentDictionary() as? [String: Any]
    if let sessionRefusal = HelperSafety.frameSessionRefusal(sessionInfo: sessionInfo) {
      return sessionRefusal
    }
    if HelperSafety.isPrivate(focusedSecureField(), targetPid: req.pid) {
      return "private"
    }
    guard let wid = CGWindowID(exactly: req.windowId) else { return "windowGone" }
    let list = CGWindowListCopyWindowInfo([.optionIncludingWindow], wid) as? [[String: Any]]
    return HelperSafety.postCaptureWindowRefusal(
      windowInfo: list?.first,
      expectedPid: req.pid,
      expectedWindowId: req.windowId,
      ownerBundleId: bundleId,
      privateMode: HelperSafety.isPrivateModeEnabled(override: req.privateMode),
      sessionInfo: sessionInfo,
      isOwnedByHost: { ownerPid in self.goatOwns(pid: ownerPid, bundleId: nil) })
  }

  func recordingOutput(_ recordingOutput: SCRecordingOutput, didFailWithError error: Error) {
    DispatchQueue.global().async { [weak self] in self?.abortIfActive(reason: "recording_error") }
  }
}
