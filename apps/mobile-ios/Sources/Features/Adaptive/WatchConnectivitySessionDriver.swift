// WatchConnectivity session driver.
// Port of origin/goat2:apps/mobile/modules/goat-watch-bridge/ios/GoatWatchBridgeModule.swift.

#if canImport(WatchConnectivity) && os(iOS)
import Foundation
import WatchConnectivity
#endif

#if canImport(WatchConnectivity) && os(iOS)
private final class WatchPayloadBox: @unchecked Sendable {
    let value: [String: Any]
    init(_ value: [String: Any]) { self.value = value }
}

private final class WatchReplyBox: @unchecked Sendable {
    private let handler: ([String: Any]) -> Void
    init(_ handler: @escaping ([String: Any]) -> Void) { self.handler = handler }
    func call(_ payload: [String: Any]) { handler(payload) }
}

private final class WatchConnectivityDelegateProxy: NSObject, WCSessionDelegate, @unchecked Sendable {
    var onUserInfo: (@Sendable (WatchPayloadBox) -> Void)?
    var onInteractive: (@Sendable (WatchPayloadBox, WatchReplyBox) -> Void)?

    func session(
        _ session: WCSession,
        activationDidCompleteWith activationState: WCSessionActivationState,
        error: (any Error)?
    ) {}

    func sessionDidBecomeInactive(_ session: WCSession) {}

    func sessionDidDeactivate(_ session: WCSession) {
        session.activate()
    }

    func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
        guard let payload = Self.extract(userInfo) else { return }
        onUserInfo?(WatchPayloadBox(payload))
    }

    func session(
        _ session: WCSession,
        didReceiveMessage message: [String: Any],
        replyHandler: @escaping ([String: Any]) -> Void
    ) {
        guard let payload = Self.extract(message) else {
            replyHandler(["accepted": false, "status": "invalid_payload", "retryable": false])
            return
        }
        if let onInteractive {
            onInteractive(WatchPayloadBox(payload), WatchReplyBox(replyHandler))
        } else {
            replyHandler(["accepted": false, "status": "module_destroyed", "retryable": true])
        }
    }

    private static func extract(_ dict: [String: Any]) -> [String: Any]? {
        if let nested = dict["approvalReply"] as? [String: Any] {
            return nested
        }
        if dict["approvalId"] is String, dict["actionToken"] is String {
            return dict
        }
        return nil
    }
}

@MainActor
public final class WatchConnectivitySessionDriver: WatchSessionDriving {
    private let queue = DispatchQueue(label: "si.goat.watch-bridge")
    private let proxy = WatchConnectivityDelegateProxy()
    private let mailbox = WatchApprovalReplyMailbox()
    private let sessionAllowed: Bool

    public init(
        allowSimulator: Bool = false,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        let isTestHost = NSClassFromString("XCTestCase") != nil
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
        #if targetEnvironment(simulator)
        let allowed = !isTestHost && allowSimulator
        #else
        let allowed = !isTestHost
        #endif
        self.sessionAllowed = allowed
        let proxy = proxy
        let queue = queue
        proxy.onUserInfo = { [weak self] box in
            Task { @MainActor in
                self?.mailbox.receiveUserInfo(box.value)
            }
        }
        proxy.onInteractive = { [weak self] box, reply in
            Task { @MainActor in
                guard let self else {
                    reply.call(["accepted": false, "status": "module_destroyed", "retryable": true])
                    return
                }
                self.mailbox.receiveInteractive(box.value) { payload in
                    reply.call(payload)
                }
            }
        }
        guard allowed else { return }
        queue.async {
            guard WCSession.isSupported() else { return }
            let session = WCSession.default
            session.delegate = proxy
            if session.activationState != .activated {
                session.activate()
            }
        }
    }

    public var isSupported: Bool {
        sessionAllowed && WCSession.isSupported()
    }

    public func sessionState() async -> WatchSessionState {
        guard sessionAllowed, WCSession.isSupported() else {
            return WatchSessionState(supported: false, paired: false, watchAppInstalled: false)
        }
        let proxy = proxy
        let queue = queue
        return await withCheckedContinuation { continuation in
            queue.async {
                let session = WCSession.default
                if session.delegate == nil {
                    session.delegate = proxy
                }
                if session.activationState != .activated {
                    session.activate()
                }
                continuation.resume(
                    returning: WatchSessionState(
                        supported: true,
                        paired: session.isPaired,
                        watchAppInstalled: session.isWatchAppInstalled,
                        reachable: session.isReachable
                    )
                )
            }
        }
    }

    public func updateApplicationContext(_ json: String) async -> Bool {
        guard json.utf8.count <= WatchApplicationContext.maxBytes else { return false }
        guard sessionAllowed, WCSession.isSupported() else { return false }
        let proxy = proxy
        let queue = queue
        return await withCheckedContinuation { continuation in
            queue.async {
                let session = WCSession.default
                if session.delegate == nil {
                    session.delegate = proxy
                }
                if session.activationState != .activated {
                    session.activate()
                }
                guard session.activationState == .activated, session.isPaired, session.isWatchAppInstalled else {
                    continuation.resume(returning: false)
                    return
                }
                do {
                    let context: [String: Any] = ["payload": json]
                    try session.updateApplicationContext(context)
                    continuation.resume(returning: true)
                } catch {
                    continuation.resume(returning: false)
                }
            }
        }
    }

    public func setApprovalReplyListener(_ listener: (@MainActor (WatchIncomingReply) -> Void)?) {
        mailbox.setListener(listener)
    }

    public func acknowledgeApprovalReply(replyID: String, accepted: Bool, status: String) async {
        _ = mailbox.acknowledge(replyID: replyID, accepted: accepted, status: status)
    }

    /// Without a call to this, the mailbox answers the Watch when it goes away with this driver.
    public func invalidate() {
        mailbox.invalidate()
    }

}
#endif
