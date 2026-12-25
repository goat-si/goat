import CryptoKit
import Foundation

/// What a live client remembers for its Inbox: the requests it read from threads, and the keys of answers whose outcome is not
/// known. It ends with the client.
final class InboxClientMemory: @unchecked Sendable {
    private static let limit = 256
    private let lock = NSLock()
    private struct Key: Hashable { let itemID: String, requestID: String }
    private var requests: [Key: InboxResolutionMeta] = [:]
    private var newestByItem: [String: Key] = [:]
    private var requestOrder: [Key] = []
    private var answerKeys: [String: String] = [:]
    private var answerOrder: [String] = []
    private var freshLists: Set<String> = []

    // MARK: Lists asked for on purpose

    /// Start of the `subId` of a list that someone waits for.
    static let freshListPrefix = "fresh-inbox-"

    static func isFreshList(_ subID: String?) -> Bool { subID?.hasPrefix(freshListPrefix) == true }
    static func freshPartsKey(_ environmentID: String) -> String { environmentID + "\u{0}fresh" }

    /// A complete list arrived for this subscription.
    func noteList(subID: String) {
        guard Self.isFreshList(subID) else { return }
        lock.withLock { _ = freshLists.insert(subID) }
    }

    func takeFreshList(_ subID: String) -> Bool { lock.withLock { freshLists.remove(subID) != nil } }

    // MARK: Requests

    func record(_ meta: InboxResolutionMeta) {
        let id = Key(itemID: meta.itemID, requestID: meta.requestID)
        lock.withLock {
            if requests.updateValue(meta, forKey: id) == nil { requestOrder.append(id) }
            newestByItem[meta.itemID] = id
            guard requestOrder.count > Self.limit else { return }
            let oldest = requestOrder.removeFirst()
            guard let dropped = requests.removeValue(forKey: oldest), newestByItem[dropped.itemID] == oldest else { return }
            newestByItem[dropped.itemID] = nil
        }
    }

    /// The request an answer names, or the last one read for the item when it names none.
    func request(itemID: String, requestID: String?) -> InboxResolutionMeta? {
        lock.withLock {
            (requestID.map { Key(itemID: itemID, requestID: $0) } ?? newestByItem[itemID]).flatMap { requests[$0] }
        }
    }

    /// The thread has no request for this item any more.
    func forget(itemID: String) { lock.withLock { newestByItem[itemID] = nil } }

    // MARK: Answers

    /// One key for one command. The host runs a repeated key once. Only a digest is kept, because an answer can be a secret.
    func answerKey(for command: String) -> String {
        let digest = Self.digest(command)
        return lock.withLock {
            if let known = answerKeys[digest] { return known }
            let key = UUID().uuidString
            answerKeys[digest] = key
            answerOrder.append(digest)
            if answerOrder.count > Self.limit { answerKeys[answerOrder.removeFirst()] = nil }
            return key
        }
    }

    /// The command was carried out or refused. The host repeats a stored refusal for a key it knows, so the next try needs a new one.
    func settle(_ command: String) {
        let digest = Self.digest(command)
        lock.withLock {
            guard answerKeys.removeValue(forKey: digest) != nil else { return }
            answerOrder.removeAll { $0 == digest }
        }
    }

    private static func digest(_ command: String) -> String {
        SHA256.hash(data: Data(command.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    // MARK: One per client

    private final class Store: @unchecked Sendable {
        let lock = NSLock()
        let table = NSMapTable<LiveGoatCoreClientFrames, InboxClientMemory>.weakToStrongObjects()
    }

    private static let store = Store()

    static func of(_ frames: LiveGoatCoreClientFrames) -> InboxClientMemory {
        store.lock.withLock {
            if let known = store.table.object(forKey: frames) { return known }
            let created = InboxClientMemory()
            store.table.setObject(created, forKey: frames)
            return created
        }
    }
}
