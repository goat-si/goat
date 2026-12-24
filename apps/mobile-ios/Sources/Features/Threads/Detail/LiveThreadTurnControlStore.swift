import Foundation

/// The turn control state of every live card, by the socket's machine, the thread's own machine and the thread.
/// `LiveSubscriptionHub` feeds it each frame before the card stores read it.
final class LiveThreadTurnControlStore: @unchecked Sendable {
    static let shared = LiveThreadTurnControlStore()

    private struct Key: Hashable {
        let transport: String
        let node: String?
        let threadID: String
    }

    private struct Bucket {
        weak var client: LiveGoatCoreClient?
        var states: [Key: ThreadTurnControlState] = [:]
    }

    private let lock = NSLock()
    private var buckets: [ObjectIdentifier: Bucket] = [:]

    func ingest(frameType: String, root: [String: Any], environmentID: String, client: LiveGoatCoreClient) {
        LiveThreadFirstSeenStore.shared.ingest(
            frameType: frameType, root: root, transport: environmentID,
            node: node(of: root, transport: environmentID, client: client), client: client
        )
        let cards: [[String: Any]]
        switch frameType {
        case "card_changed", "thread_caught_up": cards = (root["card"] as? [String: Any]).map { [$0] } ?? []
        case "cards_changed", "cards_reset": cards = (root["cards"] as? [[String: Any]]) ?? []
        case "card_removed": cards = []
        default: return
        }
        let frameNode = node(of: root, transport: environmentID, client: client)
        let entries = cards.compactMap { card -> (Key, ThreadTurnControlState)? in
            guard let id = ThreadTurnControlState.text(card["id"]) ?? ThreadTurnControlState.text(card["threadId"]) else { return nil }
            let owner = node(of: card, transport: environmentID, client: client) ?? frameNode
            return (Key(transport: environmentID, node: owner, threadID: id), ThreadTurnControlState(card: card))
        }
        let changed: [Key] = lock.withLock {
            buckets = buckets.filter { $0.value.client != nil }
            var bucket = buckets[ObjectIdentifier(client)] ?? Bucket(client: client)
            var changed: [Key] = []
            if frameType == "cards_reset" {
                // A reset with a machine replaces that machine's cards only.
                let kept = Set(entries.map(\.0))
                for key in bucket.states.keys where key.transport == environmentID && !kept.contains(key) {
                    guard frameNode == nil || key.node == frameNode else { continue }
                    bucket.states[key] = nil
                    changed.append(key)
                }
            } else if frameType == "card_removed", let id = ThreadTurnControlState.text(root["threadId"]) {
                bucket.states[Key(transport: environmentID, node: frameNode, threadID: id)] = nil
            }
            for (key, state) in entries {
                let previous = bucket.states[key]
                guard previous != state else { continue }
                bucket.states[key] = state
                if previous != nil || state.hasLiveControl { changed.append(key) }
            }
            buckets[ObjectIdentifier(client)] = bucket
            return changed
        }
        for key in changed {
            let owner = key.node ?? key.transport
            guard client.isThreadObservedForCardNotifications(environmentID: owner, rawThreadID: key.threadID) else { continue }
            client.notifyThreadChanged(environmentID: owner, rawThreadID: key.threadID)
        }
    }

    func state(for client: LiveGoatCoreClient, transport: String, node: String?, threadID: String) -> ThreadTurnControlState? {
        lock.withLock {
            guard let bucket = buckets[ObjectIdentifier(client)], bucket.client === client else { return nil }
            return bucket.states[Key(transport: transport, node: node, threadID: threadID)]
        }
    }

    /// The machine a card belongs to when it is not the one this socket is connected to.
    private func node(of object: [String: Any], transport: String, client: LiveGoatCoreClient) -> String? {
        guard let node = ThreadTurnControlState.text((object["machine"] as? [String: Any])?["nodeId"]), node != transport,
              client.frames.catalog.transportEnvironmentID(forLocalNodeID: node) != transport else { return nil }
        return node
    }
}

extension ThreadTurnControlState {
    /// Something the thread screen shows right now.
    var hasLiveControl: Bool {
        runStop != nil || providerWait != nil || goal != nil || persistencePausedRunID != nil || followUpMode != nil || canPromoteToSteer == false
    }
}

extension LiveGoatCoreClient {
    func threadTurnControl(threadID: String, machineID: String?) -> ThreadTurnControlState? {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return nil }
        return LiveThreadTurnControlStore.shared.state(
            for: self, transport: target.transportEnvironmentID, node: target.remoteMachineNodeID, threadID: target.wireThreadID
        )
    }
}
