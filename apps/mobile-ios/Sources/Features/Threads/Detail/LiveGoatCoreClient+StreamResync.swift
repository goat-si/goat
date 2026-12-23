import Foundation
import ObjectiveC

/// The host's name of each open thread stream, which `resync_item` needs and which its errors carry. The bridge tells it when
/// the stream opens. Without that the frames of the stream do.
final class ThreadStreamSubscriptions: @unchecked Sendable {
    private struct Stream { let subID: String; let socketID: String; let isFromBridge: Bool }
    private let lock = NSLock()
    private var streams: [String: Stream] = [:]

    private static func slot(_ environmentID: String, _ key: String) -> String { "\(environmentID)|\(key)" }

    func note(_ subID: String, environmentID: String, key: String, socketID: String, isFromBridge: Bool = false) {
        lock.withLock {
            let slot = Self.slot(environmentID, key)
            // Frames of a feed that was just replaced can still arrive, and they name the old one.
            if !isFromBridge, let known = streams[slot], known.isFromBridge, known.socketID == socketID { return }
            if streams.count >= 64, streams[slot] == nil { streams.removeAll() }
            streams[slot] = Stream(subID: subID, socketID: socketID, isFromBridge: isFromBridge)
        }
    }

    func forget(environmentID: String, key: String) { lock.withLock { _ = streams.removeValue(forKey: Self.slot(environmentID, key)) } }

    /// The thread a subscription belongs to.
    func key(subID: String, environmentID: String, socketID: String) -> String? {
        let prefix = Self.slot(environmentID, "")
        return lock.withLock {
            streams.first { $0.value.subID == subID && $0.value.socketID == socketID && $0.key.hasPrefix(prefix) }
                .map { String($0.key.dropFirst(prefix.count)) }
        }
    }

    /// Nil once the connection it was opened on is gone.
    func subID(environmentID: String, key: String, socketID: String) -> String? {
        lock.withLock { streams[Self.slot(environmentID, key)].flatMap { $0.socketID == socketID ? $0.subID : nil } }
    }
}

private enum ThreadStreamAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
}

extension LiveGoatCoreClient {
    var threadStreams: ThreadStreamSubscriptions {
        lock.withLock {
            if let existing = objc_getAssociatedObject(self, &ThreadStreamAssociation.key) as? ThreadStreamSubscriptions { return existing }
            let created = ThreadStreamSubscriptions()
            objc_setAssociatedObject(self, &ThreadStreamAssociation.key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }

    /// Asks for an item's text from its start, because a piece of it got lost. False when there is no open stream to ask on.
    func resyncStream(threadID: String, machineID: String?, itemID: String) -> Bool {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let socketID = lock.withLock({ socketIDByEnv[target.transportEnvironmentID] }),
              let subID = threadStreams.subID(environmentID: target.transportEnvironmentID, key: target.subscriptionKey, socketID: socketID)
        else { return false }
        let frame = LiveGoatCoreClientProjections.encodeJSON(["type": "resync_item", "subId": subID, "itemId": itemID])
        return (try? bridge.sendRawText(socketID: socketID, text: frame)) != nil
    }
}
