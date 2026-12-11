import ExpoModulesCore
import Foundation
#if canImport(WatchConnectivity)
import WatchConnectivity
#endif

public final class GoatWatchBridgeModule: Module {
  /// Hard UTF-8 byte ceiling for WatchConnectivity `updateApplicationContext` payloads.
  public static let maxApplicationContextBytes = 4096

  private let watchQueue = DispatchQueue(label: "si.goat.watch-bridge", qos: .utility)
  #if canImport(WatchConnectivity)
  private var delegateProxy: WatchSessionDelegateProxy?
  #endif

  public func definition() -> ModuleDefinition {
    Name("GoatWatchBridge")

    Events("onWatchApprovalReply", "onWatchReachabilityChanged")

    OnCreate {
      self.watchQueue.async { [weak self] in
        self?.activateSessionIfSupported()
      }
    }

    OnDestroy {
      #if canImport(WatchConnectivity)
      self.watchQueue.async { [weak self] in
        self?.delegateProxy?.clearHandlers()
        self?.delegateProxy = nil
      }
      #endif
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
    }.runOnQueue(self.watchQueue)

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
    }.runOnQueue(self.watchQueue)
  }

  private func activateSessionIfSupported() {
    #if canImport(WatchConnectivity)
    guard WCSession.isSupported() else { return }
    let session = WCSession.default
    if delegateProxy == nil {
      let proxy = WatchSessionDelegateProxy(
        onApprovalReply: { [weak self] payload in
          self?.sendEvent("onWatchApprovalReply", payload)
        },
        onReachabilityChanged: { [weak self] state in
          self?.sendEvent("onWatchReachabilityChanged", state)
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
  private var onApprovalReply: (([String: Any]) -> Void)?
  private var onReachabilityChanged: (([String: Any]) -> Void)?

  init(
    onApprovalReply: @escaping ([String: Any]) -> Void,
    onReachabilityChanged: @escaping ([String: Any]) -> Void
  ) {
    self.onApprovalReply = onApprovalReply
    self.onReachabilityChanged = onReachabilityChanged
    super.init()
  }

  func clearHandlers() {
    onApprovalReply = nil
    onReachabilityChanged = nil
  }

  func session(
    _ session: WCSession,
    activationDidCompleteWith activationState: WCSessionActivationState,
    error: Error?
  ) {
    emitReachability(session)
  }

  func sessionDidBecomeInactive(_ session: WCSession) {}

  func sessionDidDeactivate(_ session: WCSession) {
    session.activate()
  }

  func sessionReachabilityDidChange(_ session: WCSession) {
    emitReachability(session)
  }

  func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
    if let approval = extractApprovalPayload(from: userInfo) {
      onApprovalReply?(approval)
    }
  }

  func session(
    _ session: WCSession,
    didReceiveMessage message: [String: Any],
    replyHandler: @escaping ([String: Any]) -> Void
  ) {
    if let approval = extractApprovalPayload(from: message) {
      onApprovalReply?(approval)
      replyHandler(["accepted": true])
    } else {
      replyHandler(["accepted": false])
    }
  }

  private func emitReachability(_ session: WCSession) {
    onReachabilityChanged?([
      "supported": true,
      "paired": session.isPaired,
      "watchAppInstalled": session.isWatchAppInstalled,
      "reachable": session.isReachable,
    ])
  }

  private func extractApprovalPayload(from dict: [String: Any]) -> [String: Any]? {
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
