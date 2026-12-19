import ExpoModulesCore
import Foundation
#if canImport(WatchConnectivity)
import WatchConnectivity
#endif

public final class GoatWatchBridgeModule: Module {
  /// Hard UTF-8 byte ceiling for WatchConnectivity `updateApplicationContext` payloads.
  public static let maxApplicationContextBytes = 4096
  /// Maximum pending cold-launch `transferUserInfo` approval replies retained until JS observes events.
  public static let maxBufferedUserInfoReplies = 32
  /// Bounded deadline for JS to settle a live `sendMessage` approval reply before replying retryable timeout.
  public static let approvalReplyTimeoutSeconds: TimeInterval = 12.0

  /// Shared serial queue across module instances to serialize WCSession.default delegate installation and teardown.
  private static let watchQueue = DispatchQueue(label: "si.goat.watch-bridge", qos: .utility)
  private var isObservingEvents = false
  private var bufferedUserInfoReplies: [[String: Any]] = []
  #if canImport(WatchConnectivity)
  private var delegateProxy: WatchSessionDelegateProxy?
  private var pendingReplyHandlers: [String: (([String: Any]) -> Void)] = [:]
  private var pendingReplyTimeouts: [String: DispatchWorkItem] = [:]
  #endif

  public func definition() -> ModuleDefinition {
    Name("GoatWatchBridge")

    Events("onWatchApprovalReply", "onWatchReachabilityChanged")

    OnStartObserving {
      Self.watchQueue.async { [weak self] in
        guard let self else { return }
        self.isObservingEvents = true
        let queued = self.bufferedUserInfoReplies
        self.bufferedUserInfoReplies.removeAll()
        for payload in queued {
          self.sendEvent("onWatchApprovalReply", payload)
        }
      }
    }

    OnStopObserving {
      Self.watchQueue.async { [weak self] in
        self?.isObservingEvents = false
      }
    }

    OnCreate {
      Self.watchQueue.async { [weak self] in
        self?.activateSessionIfSupported()
      }
    }

    OnDestroy {
      Self.watchQueue.async {
        self.isObservingEvents = false
        self.bufferedUserInfoReplies.removeAll()
        #if canImport(WatchConnectivity)
        if WCSession.isSupported(), let proxy = self.delegateProxy, WCSession.default.delegate === proxy {
          WCSession.default.delegate = nil
        }
        self.delegateProxy?.clearHandlers()
        self.delegateProxy = nil
        for (_, timeout) in self.pendingReplyTimeouts {
          timeout.cancel()
        }
        self.pendingReplyTimeouts.removeAll()
        for (_, handler) in self.pendingReplyHandlers {
          handler(["accepted": false, "status": "module_destroyed", "retryable": true])
        }
        self.pendingReplyHandlers.removeAll()
        #endif
      }
    }

    AsyncFunction("getSessionState") { () -> [String: Any] in
      #if canImport(WatchConnectivity)
      guard WCSession.isSupported() else {
        return [
          "supported": false,
          "paired": false,
          "watchAppInstalled": false,
          "reachable": false,
        ]
      }
      self.activateSessionIfSupported()
      let session = WCSession.default
      return [
        "supported": true,
        "paired": session.isPaired,
        "watchAppInstalled": session.isWatchAppInstalled,
        "reachable": session.isReachable,
      ]
      #else
      return [
        "supported": false,
        "paired": false,
        "watchAppInstalled": false,
        "reachable": false,
      ]
      #endif
    }.runOnQueue(Self.watchQueue)

    AsyncFunction("updateApplicationContext") { (contextJson: String) -> Bool in
      guard contextJson.utf8.count <= Self.maxApplicationContextBytes else {
        throw GoatWatchBridgeException.payloadExceedsLimit(
          bytes: contextJson.utf8.count,
          limit: Self.maxApplicationContextBytes
        )
      }
      #if canImport(WatchConnectivity)
      guard WCSession.isSupported() else { return false }
      self.activateSessionIfSupported()
      let session = WCSession.default
      guard session.activationState == .activated, session.isPaired, session.isWatchAppInstalled else {
        return false
      }
      try session.updateApplicationContext(["payload": contextJson])
      return true
      #else
      return false
      #endif
    }.runOnQueue(Self.watchQueue)

    AsyncFunction("acknowledgeApprovalReply") { (replyId: String, accepted: Bool, status: String) -> Bool in
      #if canImport(WatchConnectivity)
      self.pendingReplyTimeouts.removeValue(forKey: replyId)?.cancel()
      guard let replyHandler = self.pendingReplyHandlers.removeValue(forKey: replyId) else {
        return false
      }
      replyHandler([
        "accepted": accepted,
        "status": status,
        "retryable": !accepted && status == "failed",
      ])
      return true
      #else
      return false
      #endif
    }.runOnQueue(Self.watchQueue)
  }

  private func activateSessionIfSupported() {
    #if canImport(WatchConnectivity)
    guard WCSession.isSupported() else { return }
    let session = WCSession.default
    if delegateProxy == nil {
      let proxy = WatchSessionDelegateProxy(
        queue: Self.watchQueue,
        onUserInfoApproval: { [weak self] payload in
          self?.handleIncomingUserInfoApprovalLocked(payload)
        },
        onInteractiveApproval: { [weak self] payload, replyHandler in
          self?.handleIncomingInteractiveApprovalLocked(payload, replyHandler: replyHandler)
        },
        onReachabilityChanged: { [weak self] state in
          guard let self, self.isObservingEvents else { return }
          self.sendEvent("onWatchReachabilityChanged", state)
        }
      )
      delegateProxy = proxy
      session.delegate = proxy
    }
    if session.activationState != .activated {
      session.activate()
    }
    #endif
  }

  #if canImport(WatchConnectivity)
  private func handleIncomingUserInfoApprovalLocked(_ payload: [String: Any]) {
    if isObservingEvents {
      sendEvent("onWatchApprovalReply", payload)
      return
    }
    if bufferedUserInfoReplies.count >= Self.maxBufferedUserInfoReplies {
      bufferedUserInfoReplies.removeFirst()
    }
    bufferedUserInfoReplies.append(payload)
  }

  private func handleIncomingInteractiveApprovalLocked(
    _ payload: [String: Any],
    replyHandler: @escaping ([String: Any]) -> Void
  ) {
    guard isObservingEvents else {
      // No JS observer attached: decline with retryable so Watch falls back to durable transferUserInfo.
      replyHandler(["accepted": false, "status": "no_listener", "retryable": true])
      return
    }
    let replyId = UUID().uuidString
    pendingReplyHandlers[replyId] = replyHandler
    let timeout = DispatchWorkItem { [weak self] in
      guard let self else { return }
      self.pendingReplyTimeouts.removeValue(forKey: replyId)
      if let handler = self.pendingReplyHandlers.removeValue(forKey: replyId) {
        handler(["accepted": false, "status": "timeout", "retryable": true])
      }
    }
    pendingReplyTimeouts[replyId] = timeout
    Self.watchQueue.asyncAfter(deadline: .now() + Self.approvalReplyTimeoutSeconds, execute: timeout)

    var enriched = payload
    enriched["replyId"] = replyId
    sendEvent("onWatchApprovalReply", enriched)
  }
  #endif
}

private enum GoatWatchBridgeException: Error, LocalizedError {
  case payloadExceedsLimit(bytes: Int, limit: Int)

  var errorDescription: String? {
    switch self {
    case .payloadExceedsLimit(let bytes, let limit):
      return "Watch applicationContext payload is \(bytes) UTF-8 bytes; maximum is \(limit) bytes."
    }
  }
}

#if canImport(WatchConnectivity)
private final class WatchSessionDelegateProxy: NSObject, WCSessionDelegate {
  private let queue: DispatchQueue
  private var onUserInfoApproval: (([String: Any]) -> Void)?
  private var onInteractiveApproval: (([String: Any], @escaping ([String: Any]) -> Void) -> Void)?
  private var onReachabilityChanged: (([String: Any]) -> Void)?

  init(
    queue: DispatchQueue,
    onUserInfoApproval: @escaping ([String: Any]) -> Void,
    onInteractiveApproval: @escaping ([String: Any], @escaping ([String: Any]) -> Void) -> Void,
    onReachabilityChanged: @escaping ([String: Any]) -> Void
  ) {
    self.queue = queue
    self.onUserInfoApproval = onUserInfoApproval
    self.onInteractiveApproval = onInteractiveApproval
    self.onReachabilityChanged = onReachabilityChanged
    super.init()
  }

  /// Must be called on `queue`.
  func clearHandlers() {
    onUserInfoApproval = nil
    onInteractiveApproval = nil
    onReachabilityChanged = nil
  }

  func session(
    _ session: WCSession,
    activationDidCompleteWith activationState: WCSessionActivationState,
    error: Error?
  ) {
    let state = Self.snapshot(session)
    queue.async { [weak self] in
      self?.onReachabilityChanged?(state)
    }
  }

  func sessionDidBecomeInactive(_ session: WCSession) {}

  func sessionDidDeactivate(_ session: WCSession) {
    session.activate()
  }

  func sessionReachabilityDidChange(_ session: WCSession) {
    let state = Self.snapshot(session)
    queue.async { [weak self] in
      self?.onReachabilityChanged?(state)
    }
  }

  func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
    guard let approval = Self.extractApprovalPayload(from: userInfo) else { return }
    queue.async { [weak self] in
      self?.onUserInfoApproval?(approval)
    }
  }

  func session(
    _ session: WCSession,
    didReceiveMessage message: [String: Any],
    replyHandler: @escaping ([String: Any]) -> Void
  ) {
    guard let approval = Self.extractApprovalPayload(from: message) else {
      replyHandler(["accepted": false, "status": "invalid_payload", "retryable": false])
      return
    }
    queue.async { [weak self] in
      guard let self, let handler = self.onInteractiveApproval else {
        replyHandler(["accepted": false, "status": "module_destroyed", "retryable": true])
        return
      }
      handler(approval, replyHandler)
    }
  }

  private static func snapshot(_ session: WCSession) -> [String: Any] {
    return [
      "supported": true,
      "paired": session.isPaired,
      "watchAppInstalled": session.isWatchAppInstalled,
      "reachable": session.isReachable,
    ]
  }

  private static func extractApprovalPayload(from dict: [String: Any]) -> [String: Any]? {
    if let nested = dict["approvalReply"] as? [String: Any] {
      return nested
    }
    if dict["approvalId"] is String, dict["actionToken"] is String {
      return dict
    }
    return nil
  }
}
#endif
