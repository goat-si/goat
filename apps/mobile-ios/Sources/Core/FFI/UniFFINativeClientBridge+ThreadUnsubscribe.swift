import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Ends a feed on the Rust handle that opened it. The session coordinator keeps its own handle with its own counter, so
/// its subscription ids name other feeds on the wire: sending those would end the thread cards or the inbox instead.
protocol NativeTopicUnsubscribeBridge: AnyObject, Sendable {
    /// `paramsJSON` is the exact text the feed was opened with.
    func unsubscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?) throws
}

#if canImport(GoatClientCore)
extension UniFFINativeClientBridge: NativeTopicUnsubscribeBridge {
    func unsubscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?) throws {
        let scopeID = Self.boundedSubscriptionScopeID(environmentID: environmentID, topic: topic, paramsJSON: paramsJSON)
        lock.withLock { _ = threadSubscriptionIDByScope.removeValue(forKey: scopeID) }
        for frame in try handle.rpc().removeScope(scopeId: scopeID) where frame.socketId == socketID {
            try handle.sendText(socketId: frame.socketId, text: frame.payloadJson)
        }
    }
}

extension UniFFINativeClientBridge: NativeTopicSubscriptionIDBridge {
    private static let maxThreadSubscriptionIDs = 64

    func noteThreadSubscription(_ subscriptionID: String?, scopeID: String) {
        lock.withLock {
            if threadSubscriptionIDByScope.count >= Self.maxThreadSubscriptionIDs, threadSubscriptionIDByScope[scopeID] == nil {
                threadSubscriptionIDByScope.removeAll()
            }
            threadSubscriptionIDByScope[scopeID] = subscriptionID
        }
    }

    func subscriptionID(environmentID: String, topic: String, paramsJSON: String?) -> String? {
        let scopeID = Self.boundedSubscriptionScopeID(environmentID: environmentID, topic: topic, paramsJSON: paramsJSON)
        return lock.withLock { threadSubscriptionIDByScope[scopeID] }
    }
}
#endif

/// Which compression the host granted on each socket, for the thread open log line.
final class LiveTransportGrants: @unchecked Sendable {
    static let shared = LiveTransportGrants()
    private static let limit = 64
    private let lock = NSLock()
    private var grants: [String: String] = [:]
    private var order: [String] = []

    /// `negotiationLog` is the line `formatTransportNegotiatedLog` wrote, which ends with what was granted.
    func note(socketID: String, negotiationLog: String) {
        guard let range = negotiationLog.range(of: "granted=", options: .backwards) else { return }
        lock.withLock {
            if grants.updateValue(String(negotiationLog[range.upperBound...]), forKey: socketID) == nil { order.append(socketID) }
            if order.count > Self.limit { grants.removeValue(forKey: order.removeFirst()) }
        }
    }

    func grant(socketID: String) -> String { lock.withLock { grants[socketID] } ?? "unknown" }
}
